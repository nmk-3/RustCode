//! 右下の通知。
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align2, Frame, Id, Margin, Rect, Sense, Stroke, vec2};

use super::icons::{self, Icon};
use super::{statusbar, widgets};
use crate::app::App;
use crate::i18n::{mark, t, t_dyn};

const LIFETIME: Duration = Duration::from_secs(7);
// Keep the former maximum width, including the frame. Compact messages only
// reserve their actual text width; the icon, close button and margins are fixed.
const MAX_WIDTH: f32 = 406.0;
const FRAME_WIDTH: f32 = 26.0; // 16 + 8 inner margins and two 1px strokes
const ICON_WIDTH: f32 = 20.0;
const GAP: f32 = 8.0;
const CLOSE_WIDTH: f32 = 26.0;
const MAX_ROWS: usize = 4;

fn message_galley(ui: &egui::Ui, message: &str, color: egui::Color32, width: f32, height: f32) -> Arc<egui::Galley> {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let row_height = ui.fonts_mut(|fonts| fonts.row_height(&font));
    let text_width = ((width - 24.0).min(MAX_WIDTH) - FRAME_WIDTH - ICON_WIDTH - CLOSE_WIDTH - 2.0 * GAP).max(1.0);
    let preview = message.char_indices().nth(2048)
        .map_or_else(|| message.to_owned(), |(end, _)| format!("{}…", &message[..end]));
    let mut job = egui::text::LayoutJob::simple(preview, font, color, text_width);
    // Long messages remain intact in history. A bounded preview keeps the
    // toast's close button usable instead of displacing it below the window.
    job.wrap.max_rows = (((height - 48.0) / row_height.max(1.0)).floor() as usize).clamp(1, MAX_ROWS);
    ui.painter().layout_job(job)
}
/// 履歴に残す件数。
const MAX_HISTORY: usize = 50;

#[derive(Debug)]
pub(crate) struct Notification {
    pub(crate) message: String,
    pub(crate) kind: Icon,
}

/// 文面から、通知の種類を選ぶ(通知する側は文字列だけを渡すため)。
/// 単語は英語(小文字)で持ち、表示言語の訳があればそれも見る。
pub(super) fn severity(message: &str) -> Icon {
    const FAILED: [&str; 9] = [
        mark("cannot"),
        mark("could not"),
        mark("failed"),
        mark("error"),
        mark("not found"),
        mark("unknown"),
        mark("invalid"),
        mark("no such"),
        mark("there is no"),
    ];
    const CAUTION: [&str; 6] =
        [mark("truncated"), mark("stopped"), mark("aborted"), mark("warning"), mark("please"), mark("first")];
    let english = crate::i18n::effective_language() == crate::i18n::DEFAULT_LANGUAGE;
    let lower = message.to_lowercase();
    let hits = |words: &[&str]| {
        words.iter().any(|w| lower.contains(w) || (!english && message.contains(&t_dyn(w))))
    };
    if hits(&FAILED) {
        Icon::Error
    } else if hits(&CAUTION) {
        Icon::Warning
    } else {
        Icon::Info
    }
}

impl App {
    pub(crate) fn notify(&mut self, message: impl Into<String>) {
        let message = message.into();
        let kind = severity(&message);
        self.notify_as(kind, message);
    }

    pub(crate) fn notify_as(&mut self, kind: Icon, message: impl Into<String>) {
        let notice = Arc::new(Notification { message: message.into(), kind });
        let history = &mut self.chrome.notification_history;
        if history.len() == MAX_HISTORY {
            history.pop_front();
        }
        history.push_back(Arc::clone(&notice));
        if self.toasts.len() == 5 {
            self.toasts.remove(0);
        }
        self.toasts.push((notice, Instant::now()));
    }

    fn repaint_at_toast_expiration(&self, ctx: &egui::Context) {
        if let Some(wait) = self.toasts.iter().map(|t| LIFETIME.saturating_sub(t.1.elapsed())).min() {
            ctx.request_repaint_after(wait.max(Duration::from_millis(200)));
        }
    }

    pub(crate) fn toasts(&mut self, ctx: &egui::Context) {
        let count = self.toasts.len();
        self.toasts.retain(|(_, at)| at.elapsed() < LIFETIME);
        if self.toasts.len() != count {
            ctx.request_repaint(); // the status-bar dot was drawn before expiration
        }
        if self.toasts.is_empty() {
            return;
        }
        // History is already showing these notices. Hide only their overlay;
        // continue aging them and never remove history entries or change unread state.
        if self.notification_history_visible(ctx) {
            self.repaint_at_toast_expiration(ctx);
            return;
        }
        let mut closed = None;
        let mut hovered = None;
        let bottom = if self.settings.show_status_bar && !self.chrome.zen { statusbar::HEIGHT } else { 0.0 };
        let screen = ctx.content_rect();
        let height = screen.height() - bottom - 10.0;
        let area = egui::Area::new(Id::unique("toasts"))
            .order(egui::Order::Foreground)
            .anchor(Align2::RIGHT_BOTTOM, [-12.0, -(bottom + 10.0)])
            .layout(egui::Layout::top_down(egui::Align::Max))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                let previews: Vec<_> = self.toasts.iter()
                    .map(|(notice, _)| message_galley(ui, &notice.message, self.theme.text, screen.width(), height))
                    .collect();
                // Measure from the newest card before drawing, including chrome,
                // animation and spacing. Older overflowing previews are dropped as
                // before, but never drawn outside the window or removed from history.
                let mut first = previews.len() - 1;
                let cost = |galley: &Arc<egui::Galley>| galley.size().y.max(24.0) + 54.0;
                let mut used = cost(&previews[first]);
                while first > 0 && used + cost(&previews[first - 1]) <= height {
                    first -= 1;
                    used += cost(&previews[first]);
                }
                let width = previews[first..].iter().map(|g| g.size().x).fold(0.0_f32, f32::max);
                ui.set_width(width + FRAME_WIDTH + ICON_WIDTH + CLOSE_WIDTH + 2.0 * GAP);
                for (index, ((notice, _), galley)) in self.toasts.iter().zip(previews).enumerate().skip(first) {
                    let message = &notice.message;
                    // 同じ文面が同時に出ても、ID が重ならないようにする。
                    let nth = self.toasts[..index].iter().filter(|t| t.0.message == *message).count();
                    let appear = widgets::enter(ui.ctx(), Id::unique(("toast", message, nth)));
                    ui.set_opacity(appear);
                    ui.add_space((1.0 - appear) * 14.0);
                    let kind = notice.kind;
                    let accent = match kind {
                        Icon::Error => self.theme.error,
                        Icon::Warning => self.theme.warning,
                        _ => self.theme.info,
                    };
                    let response = Frame::new()
                        .fill(self.theme.popup_bg)
                        .stroke(Stroke::new(1.0, self.theme.border_strong()))
                        .corner_radius(10.0)
                        .shadow(self.theme.elevation(crate::theme::Elevation::Medium))
                        .inner_margin(Margin { left: 16, right: 8, top: 10, bottom: 10 })
                        .show(ui, |ui| {
                            // 外側は右寄せなので、そのまま横に並べると右から左になる(左右が逆)。
                            // 中身ぴったりの幅を取り、左から順に「アイコン・本文・閉じる」を置く。
                            let size = vec2(
                                ICON_WIDTH + galley.size().x + CLOSE_WIDTH + 2.0 * GAP,
                                galley.size().y.max(24.0),
                            );
                            ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Min), |ui| {
                                ui.spacing_mut().item_spacing.x = GAP;
                                let (rect, _) = ui.allocate_exact_size(vec2(ICON_WIDTH, ICON_WIDTH), Sense::hover());
                                icons::paint(ui.painter(), kind, rect.center(), accent, 1.1);
                                ui.add(egui::Label::new(galley));
                                if widgets::icon_button(ui, &self.theme, Icon::Close, &t("Close")).clicked() {
                                    closed = Some(index);
                                }
                            });
                        })
                        .response;
                    // 左端のアクセントの縁(種類の色)。
                    let edge = Rect::from_min_max(
                        response.rect.left_top() + vec2(0.0, 8.0),
                        response.rect.left_bottom() + vec2(3.5, -8.0),
                    );
                    ui.painter().rect_filled(edge, 2.0, accent);
                    ui.add_space(6.0);
                    if response.contains_pointer() {
                        hovered = Some(index);
                    }
                }
                first
            });
        // 読んでいる間は消さない。
        if let Some(index) = hovered
            && let Some(toast) = self.toasts.get_mut(index)
        {
            toast.1 = Instant::now();
        }
        if let Some(closed) = closed {
            self.toasts.remove(closed);
            ctx.request_repaint();
        }
        if area.inner > 0 {
            self.toasts.drain(..area.inner);
            ctx.request_repaint();
        }
        // いちばん早く消える通知の時刻にもう一度描く。
        self.repaint_at_toast_expiration(ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toast_preview_is_compact_and_bounded_by_window_and_rows() {
        egui::__run_test_ui(|ui| {
            let short = message_galley(ui, "Saved.", egui::Color32::WHITE, 640.0, 400.0);
            assert!(short.size().x + FRAME_WIDTH + ICON_WIDTH + CLOSE_WIDTH + 2.0 * GAP < 220.0);
            let long = "very long message\n".repeat(600);
            for (width, height) in [(640.0, 400.0), (260.0, 140.0)] {
                let galley = message_galley(ui, &long, egui::Color32::WHITE, width, height);
                assert!(galley.elided && galley.rows.len() <= MAX_ROWS);
                assert!(galley.size().x + FRAME_WIDTH + ICON_WIDTH + CLOSE_WIDTH + 2.0 * GAP <= width - 24.0);
            }
        });
    }

    #[test]
    fn severity_follows_the_wording() {
        assert_eq!(severity("Cannot save: x"), Icon::Error);
        assert_eq!(severity("Please open a folder first"), Icon::Warning);
        assert_eq!(severity("Plugins reloaded"), Icon::Info);
    }
}
