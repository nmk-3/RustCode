//! 右下の通知。
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align2, Frame, Id, Margin, Rect, Sense, Stroke, vec2};

use super::icons::{self, Icon};
use super::{statusbar, widgets};
use crate::app::App;
use crate::i18n::{mark, t, t_dyn};

const LIFETIME: Duration = Duration::from_secs(7);
const WIDTH: f32 = 380.0;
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

    pub(crate) fn toasts(&mut self, ctx: &egui::Context) {
        self.toasts.retain(|(_, at)| at.elapsed() < LIFETIME);
        if self.toasts.is_empty() {
            return;
        }
        let mut closed = None;
        let mut hovered = None;
        let bottom = if self.settings.show_status_bar && !self.chrome.zen { statusbar::HEIGHT } else { 0.0 };
        let area = egui::Area::new(Id::unique("toasts"))
            .order(egui::Order::Foreground)
            .anchor(Align2::RIGHT_BOTTOM, [-12.0, -(bottom + 10.0)])
            .show(ctx, |ui| {
                for (index, (notice, _)) in self.toasts.iter().enumerate() {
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
                            ui.set_width(WIDTH);
                            ui.horizontal_top(|ui| {
                                let (rect, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
                                icons::paint(ui.painter(), kind, rect.center(), accent, 1.1);
                                ui.vertical(|ui| {
                                    ui.set_width(WIDTH - 60.0);
                                    ui.add_space(1.0);
                                    ui.add(egui::Label::new(message).wrap());
                                });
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
        } else if self.toasts.len() > 1
            && area.response.rect.height() > ctx.content_rect().height() - bottom - 10.0
        {
            // 画面に入りきらないときは、古いものから隠す。履歴にはすでに残っている。
            self.toasts.remove(0);
            ctx.request_repaint();
        }
        // いちばん早く消える通知の時刻にもう一度描く。
        if let Some(wait) = self.toasts.iter().map(|t| LIFETIME.saturating_sub(t.1.elapsed())).min() {
            ctx.request_repaint_after(wait.max(Duration::from_millis(200)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn severity_follows_the_wording() {
        assert_eq!(severity("Cannot save: x"), Icon::Error);
        assert_eq!(severity("Please open a folder first"), Icon::Warning);
        assert_eq!(severity("Plugins reloaded"), Icon::Info);
    }
}
