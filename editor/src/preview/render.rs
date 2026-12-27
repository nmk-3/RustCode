//! ブロックの並びを描く。
use std::sync::atomic::{AtomicU64, Ordering};

use eframe::egui::epaint::text::{CharIndex, LayoutJob, TextFormat};
use eframe::egui::text_selection::LabelSelectionState;
use eframe::egui::{
    self, Align2, Color32, FontId, Frame, Margin, OpenUrl, Rect, Sense, Stroke, StrokeKind, pos2, vec2,
};
use pulldown_cmark::Alignment;

use super::parse::{Block, Inlines, Kind, Marker};
use crate::commands::AppAction;
use crate::editor::code_job;
use crate::theme::{self, Theme};

/// 本文の最大の幅。
const MAX_WIDTH: f32 = 860.0;
const MARGIN: f32 = 28.0;
/// 箇条書き 1 段の字下げと、引用 1 段の字下げ。
const INDENT: f32 = 24.0;
const QUOTE: f32 = 18.0;

/// 前回の描画で分かったこと。
#[derive(Default)]
pub struct Layout {
    /// タブごとにスクロール位置と列幅を分ける番号。
    id: Option<u64>,
    /// 各ブロックの高さ(下の余白を含む)。
    heights: Vec<Option<f32>>,
    /// 色を付けたコードブロック。
    code: std::collections::HashMap<usize, LayoutJob>,
    /// 高さを測ったときの幅。
    width: u32,
    /// 色を付けたときの (文字の大きさ, テーマ名)。
    key: (u32, String),
    /// この見出し(アンカー名)までスクロールする。
    anchor: Option<String>,
}

impl Layout {
    pub fn invalidate(&mut self) {
        self.heights.clear();
        self.code.clear();
    }

    /// Moving an unchanged suffix to new indices does not change its layout.
    /// Keep only blocks with exact structural equality; never reuse a cached
    /// code job for a different language, body, quote or list depth.
    pub(super) fn reconcile(&mut self, old: &[Block], new: &[Block]) {
        let prefix = old.iter().zip(new).take_while(|(a, b)| a == b).count();
        let suffix = old[prefix..].iter().rev().zip(new[prefix..].iter().rev())
            .take_while(|(a, b)| a == b).count();
        let heights = std::mem::take(&mut self.heights);
        let mut code = std::mem::take(&mut self.code);
        self.heights = vec![None; new.len()];
        for (i, block) in new.iter().enumerate() {
            let previous = if i < prefix {
                Some(i)
            } else if i >= new.len() - suffix {
                Some(old.len() - (new.len() - i))
            } else if old.len() == new.len() && old.get(i) == Some(block) {
                Some(i)
            } else {
                None
            };
            if let Some(j) = previous {
                self.heights[i] = heights.get(j).copied().flatten();
                if let Some(job) = code.remove(&j) { self.code.insert(i, job); }
            }
        }
    }
}

struct Painter<'a> {
    theme: &'a Theme,
    size: f32,
    actions: &'a mut Vec<AppAction>,
    anchor: Option<String>,
}

pub fn show(
    ui: &mut egui::Ui,
    theme: &Theme,
    blocks: &[Block],
    layout: &mut Layout,
    size: f32,
    actions: &mut Vec<AppAction>,
) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let id = *layout.id.get_or_insert_with(|| NEXT.fetch_add(1, Ordering::Relaxed));
    egui::ScrollArea::vertical().id_salt(("preview", id)).auto_shrink(false).show(ui, |ui| {
        let width = (ui.available_width() - MARGIN * 2.0).clamp(100.0, MAX_WIDTH);
        if layout.key.0 != size.to_bits() || layout.key.1 != theme.name {
            layout.key.0 = size.to_bits();
            layout.key.1.clone_from(&theme.name);
            layout.invalidate();
        }
        // 幅が変わっても、色付けはやり直さない。
        if layout.width != width.round() as u32 {
            layout.width = width.round() as u32;
            layout.heights.clear();
        }
        layout.heights.resize(blocks.len(), None);
        let left = ui.max_rect().left() + ((ui.available_width() - width) / 2.0).max(MARGIN);
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.add_space(20.0);
        if blocks.is_empty() {
            ui.vertical_centered(|ui| ui.colored_label(theme.text_dim, crate::i18n::t("Nothing to preview")));
        }
        // 見出しへ移動するときは、全部を描いて位置を調べる。
        let target = layout.anchor.take().and_then(|target| heading_index(blocks, &target));
        let visible = ui.clip_rect().expand(200.0);
        let mut painter = Painter { theme, size, actions, anchor: None };
        for (i, block) in blocks.iter().enumerate() {
            let top = ui.cursor().top();
            if target != Some(i)
                && let Some(height) = layout.heights[i]
                && (top + height < visible.top() || top > visible.bottom())
            {
                ui.add_space(height);
                continue;
            }
            let area = Rect::from_min_size(pos2(left, top), vec2(width, f32::INFINITY));
            let inner = ui.scope_builder(
                egui::UiBuilder::new().max_rect(area).id_salt(("preview-block", i)),
                |ui| painter.block(ui, block, i, layout),
            );
            ui.add_space(gap_after(&block.kind, size));
            layout.heights[i] = Some(ui.cursor().top() - top);
            if Some(i) == target {
                ui.scroll_to_rect(inner.response.rect, Some(egui::Align::Min));
            }
        }
        layout.anchor = painter.anchor;
        if layout.anchor.is_some() {
            ui.ctx().request_repaint();
        }
        ui.add_space(40.0);
    });
}

/// ブロックの下の余白。
fn gap_after(kind: &Kind, size: f32) -> f32 {
    match kind {
        Kind::Item { .. } => size * 0.3,
        Kind::Heading { .. } => size * 0.7,
        _ => size * 0.9,
    }
}

/// Resolve IDs only when following a link, counting duplicates in document order.
fn heading_index(blocks: &[Block], target: &str) -> Option<usize> {
    let mut used = std::collections::HashMap::<String, usize>::new();
    for (index, block) in blocks.iter().enumerate() {
        let Kind::Heading { inlines, .. } = &block.kind else { continue };
        let base = anchor_of(inlines);
        let id = if let Some(&next) = used.get(&base) {
            let mut suffix = next;
            loop {
                let id = format!("{base}-{suffix}");
                suffix += 1;
                if !used.contains_key(&id) {
                    used.insert(base, suffix);
                    break id;
                }
            }
        } else { base };
        if id == target { return Some(index); }
        used.insert(id, 1);
    }
    None
}

/// GitHub と同じ形の見出しのアンカー名。
fn anchor_of(inlines: &Inlines) -> String {
    inlines
        .iter()
        .flat_map(|s| s.text.chars())
        .filter_map(|c| match c {
            ' ' => Some('-'),
            '-' | '_' => Some(c),
            c if c.is_alphanumeric() => c.to_lowercase().next(),
            _ => None,
        })
        .collect()
}

fn percent_decode(text: &str) -> String {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&b, tail)) = rest.split_first() {
        // `from_str_radix` は "+1" も受け付けるので、16 進の数字だけにする。
        let hex = tail
            .get(..2)
            .filter(|h| h.iter().all(u8::is_ascii_hexdigit))
            .and_then(|h| std::str::from_utf8(h).ok());
        match hex.filter(|_| b == b'%').and_then(|h| u8::from_str_radix(h, 16).ok()) {
            Some(decoded) => {
                bytes.push(decoded);
                rest = &tail[2..];
            }
            None => {
                bytes.push(b);
                rest = tail;
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

impl Painter<'_> {
    fn block(&mut self, ui: &mut egui::Ui, block: &Block, index: usize, layout: &mut Layout) {
        let theme = self.theme;
        let left = ui.cursor().left();
        let top = ui.cursor().top();
        // 入れ子が深くても、本文は枠の中に残す。
        let indent = (block.quote as f32 * QUOTE + block.depth as f32 * INDENT).min((ui.available_width() - 60.0).max(0.0));
        let width = (ui.available_width() - indent).max(60.0);
        let area = Rect::from_min_size(pos2(left + indent, top), vec2(width, f32::INFINITY));
        let color = if block.quote > 0 { theme.text_dim } else { theme.text };
        let response = ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
            ui.set_width(width);
            match &block.kind {
                Kind::Paragraph(inlines) => {
                    self.text(ui, inlines, self.size + 0.5, color, false);
                }
                Kind::Heading { level, inlines } => {
                    let scale = [2.1, 1.6, 1.3, 1.14, 1.0, 0.92][(*level - 1).min(5)];
                    ui.add_space(if index == 0 { 0.0 } else { self.size * 0.6 });
                    self.text(ui, inlines, self.size * scale, color, true);
                    if *level <= 2 {
                        ui.add_space(6.0);
                        let y = ui.cursor().top();
                        ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, theme.border_soft()));
                        ui.add_space(1.0);
                    }
                }
                Kind::Item { marker, inlines } => {
                    let at = ui.cursor().min;
                    self.marker(ui, *marker, block.depth, at);
                    self.text(ui, inlines, self.size + 0.5, color, false);
                }
                Kind::Code { language, text } => self.code(ui, index, language, text, layout),
                Kind::Table { align, rows } => self.table(ui, index, align, rows, color),
                Kind::Rule => {
                    ui.add_space(4.0);
                    let y = ui.cursor().top();
                    ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(2.0, theme.border));
                    ui.add_space(6.0);
                }
                Kind::Image { alt, url } => self.image(ui, alt, url),
            }
        });
        // 引用の左の線。前後の引用とつながるように、下の余白まで伸ばす。
        let bottom = response.response.rect.bottom() + gap_after(&block.kind, self.size);
        for level in 0..block.quote.min((indent / QUOTE).ceil() as usize) {
            let x = left + level as f32 * QUOTE + 2.0;
            let bar = Rect::from_min_max(pos2(x, top), pos2(x + 3.0, bottom));
            ui.painter().rect_filled(bar, 1.5, theme.accent.gamma_multiply(0.55));
        }
    }

    fn marker(&self, ui: &egui::Ui, marker: Marker, depth: usize, at: egui::Pos2) {
        let theme = self.theme;
        let center = pos2(at.x - 12.0, at.y + self.size * 0.82);
        let painter = ui.painter();
        match marker {
            Marker::Bullet => match depth {
                1 => {
                    painter.circle_filled(center, 2.8, theme.text_dim);
                }
                2 => {
                    painter.circle_stroke(center, 2.6, Stroke::new(1.2, theme.text_dim));
                }
                _ => {
                    painter.rect_filled(Rect::from_center_size(center, vec2(4.5, 4.5)), 0.0, theme.text_dim);
                }
            },
            Marker::Number(number) => {
                painter.text(
                    pos2(at.x - 6.0, center.y),
                    Align2::RIGHT_CENTER,
                    format!("{number}."),
                    FontId::proportional(self.size),
                    theme.text_dim,
                );
            }
            Marker::Task(done) => {
                let rect = Rect::from_center_size(center, vec2(12.0, 12.0));
                let fill = if done { theme.accent } else { theme.widget_bg };
                painter.rect(rect, 3.0, fill, Stroke::new(1.0, theme.widget_border), StrokeKind::Inside);
                if done {
                    let stroke = Stroke::new(1.6, theme::readable_on(theme.accent));
                    let points = [center + vec2(-3.5, 0.0), center + vec2(-1.0, 2.8), center + vec2(3.5, -2.8)];
                    painter.line(points.to_vec(), stroke);
                }
            }
            Marker::None => {}
        }
    }

    /// 書式付きの 1 段落。リンクは押せる。
    fn text(&mut self, ui: &mut egui::Ui, inlines: &Inlines, size: f32, color: Color32, heading: bool) {
        let theme = self.theme;
        let mut job = LayoutJob::default();
        // (文字の範囲, リンク先)。
        let mut links = Vec::new();
        let mut chars = 0;
        for span in inlines {
            let bold = heading || span.style.bold;
            let font = if span.style.code {
                FontId::monospace(size * 0.93)
            } else if bold {
                theme::semibold(ui.ctx(), size)
            } else {
                FontId::proportional(size)
            };
            let mut format = TextFormat {
                font_id: font,
                color: if bold { theme.raised(color, 0.25) } else { color },
                italics: span.style.italic,
                line_height: Some((size * 1.68).round()),
                ..Default::default()
            };
            if span.style.code {
                format.background = theme.raised(theme.editor_bg, 0.1);
                format.expand_bg = 2.0;
            }
            if span.style.strike {
                format.strikethrough = Stroke::new(1.0, color);
            }
            let length = span.text.chars().count();
            if let Some(url) = &span.link {
                format.color = ui.visuals().hyperlink_color;
                format.underline = Stroke::new(1.0, format.color.gamma_multiply(0.6));
                links.push((chars..chars + length, url));
            }
            chars += length;
            job.append(&span.text, 0.0, format);
        }
        let mut label = egui::Label::new(job).wrap();
        if !links.is_empty() {
            label = label.sense(Sense::click());
        }
        let (position, galley, response) = label.layout_in_ui(ui);
        if ui.style().interaction.selectable_labels {
            // ドラッグで選んでコピーできるようにする。
            LabelSelectionState::label_text_selection(ui, &response, position, galley.clone(), color, Stroke::NONE);
        } else {
            ui.painter().galley(position, galley.clone(), color);
        }
        if links.is_empty() {
            return;
        }
        let under = |pointer: egui::Pos2| {
            let local = pointer - position;
            let cursor = galley.cursor_from_pos(local).index;
            links.iter().find(|(range, _)| {
                // 行の右の余白は押せないように、文字の矩形を調べる。
                (cursor.0.saturating_sub(1)..=cursor.0).filter(|i| range.contains(i)).any(|i| {
                    let a = galley.pos_from_cursor(egui::text::CCursor::new(CharIndex(i)));
                    let b = galley.pos_from_cursor(egui::text::CCursor::new(CharIndex(i + 1)));
                    let right = if b.min.y == a.min.y { b.min.x } else { a.min.x + size };
                    Rect::from_min_max(a.min, pos2(right, a.max.y)).contains(local.to_pos2())
                })
            })
        };
        let Some((_, url)) = response.hover_pos().and_then(under) else { return };
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        let clicked = response.clicked();
        response.on_hover_text_at_pointer(url.as_str());
        if !clicked {
            return;
        }
        if let Some(anchor) = url.strip_prefix('#') {
            self.anchor = Some(percent_decode(anchor).to_lowercase());
        } else if ["http://", "https://", "mailto:"].iter().any(|scheme| url.starts_with(scheme)) {
            // 文書の内容は信用できないので、ウェブ以外(file: など)は開かない。
            ui.ctx().open_url(OpenUrl::new_tab(url.as_str()));
        } else {
            self.actions.push(AppAction::Notify(crate::i18n::tf("This link cannot be opened from the preview: {url}", &[("url", &url)])));
        }
    }

    fn code(&mut self, ui: &mut egui::Ui, index: usize, language: &str, text: &str, layout: &mut Layout) {
        let theme = self.theme;
        let size = self.size;
        let job = layout
            .code
            .entry(index)
            .or_insert_with(|| code_job(language, text, theme.syntax_key(), theme.text, FontId::monospace(size)))
            .clone();
        let frame = Frame::new()
            .fill(theme.layer(crate::theme::Layer::Raised))
            .stroke(Stroke::new(1.0, theme.border_soft()))
            .corner_radius(10.0)
            .inner_margin(Margin::symmetric(16, 12));
        let response = frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::horizontal().id_salt(("preview-code", index)).show(ui, |ui| {
                ui.add(egui::Label::new(job).extend().selectable(true));
            });
        });
        let rect = response.response.rect;
        if !ui.rect_contains_pointer(rect) {
            if !language.is_empty() {
                ui.painter().text(
                    rect.right_top() + vec2(-10.0, 6.0),
                    Align2::RIGHT_TOP,
                    language,
                    FontId::proportional(11.0),
                    theme.text_dim,
                );
            }
            return;
        }
        // 訳した文字に合わせて幅を広げる。
        let label = crate::i18n::t("Copy");
        let measured = ui.painter().layout_no_wrap(label.to_string(), egui::TextStyle::Button.resolve(ui.style()), theme.text);
        let width = (measured.size().x + 24.0).max(56.0);
        let button = Rect::from_min_size(rect.right_top() + vec2(-6.0 - width, 6.0), vec2(width, 22.0));
        if ui.put(button, egui::Button::new(label.as_ref()).small()).clicked() {
            ui.ctx().copy_text(text.to_owned());
            self.actions.push(AppAction::Notify(crate::i18n::t("Code copied").into_owned()));
        }
    }

    fn table(&mut self, ui: &mut egui::Ui, index: usize, align: &[Alignment], rows: &[Vec<Inlines>], color: Color32) {
        let columns = rows.iter().map(Vec::len).max().unwrap_or(0).max(1);
        let cell = ((ui.available_width() - 24.0) / columns as f32 - 16.0).max(80.0);
        let theme = self.theme;
        egui::ScrollArea::horizontal().id_salt(("preview-table", index)).show(ui, |ui| {
            let frame = Frame::new().stroke(Stroke::new(1.0, theme.border_soft())).corner_radius(8.0).inner_margin(10.0);
            frame.show(ui, |ui| {
                egui::Grid::new(("preview-grid", index))
                    .striped(true)
                    .spacing(vec2(16.0, 6.0))
                    .max_col_width(cell)
                    .show(ui, |ui| {
                        for (r, row) in rows.iter().enumerate() {
                            for (c, inlines) in row.iter().enumerate() {
                                let layout = match align.get(c) {
                                    Some(Alignment::Right) => egui::Layout::right_to_left(egui::Align::Min),
                                    Some(Alignment::Center) => egui::Layout::top_down(egui::Align::Center),
                                    _ => egui::Layout::top_down(egui::Align::Min),
                                };
                                ui.with_layout(layout, |ui| {
                                    self.text(ui, inlines, self.size, color, r == 0);
                                });
                            }
                            ui.end_row();
                        }
                    });
            });
        });
    }

    /// 画像は読み込まず、代わりの枠を出す。
    fn image(&mut self, ui: &mut egui::Ui, alt: &str, url: &str) {
        let theme = self.theme;
        let width = ui.available_width().min(360.0);
        let (rect, response) = ui.allocate_exact_size(vec2(width, 44.0), Sense::hover());
        response.on_hover_text(url);
        let painter = ui.painter_at(rect);
        painter.rect(rect, 6.0, theme.raised(theme.editor_bg, 0.04), Stroke::new(1.0, theme.border), StrokeKind::Inside);
        let icon = Rect::from_min_size(rect.min + vec2(12.0, 13.0), vec2(22.0, 18.0));
        let stroke = Stroke::new(1.2, theme.text_dim);
        painter.rect_stroke(icon, 2.0, stroke, StrokeKind::Inside);
        painter.circle_stroke(icon.min + vec2(6.0, 6.0), 2.0, stroke);
        painter.line(
            vec![
                icon.left_bottom() + vec2(3.0, -2.0),
                icon.left_bottom() + vec2(10.0, -9.0),
                icon.left_bottom() + vec2(14.0, -5.0),
                icon.left_bottom() + vec2(17.0, -8.0),
                icon.right_bottom() + vec2(-2.0, -5.0),
            ],
            stroke,
        );
        let label = if alt.is_empty() { url } else { alt };
        painter.text(
            pos2(icon.right() + 10.0, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(self.size),
            theme.text_dim,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anchor_targets_only_match_headings_when_requested() {
        let blocks = crate::preview::parse::parse("# Hello, *World*!\n\nHello, World!");
        assert_eq!(heading_index(&blocks, "hello-world"), Some(0));
        assert_eq!(heading_index(&blocks, "other"), None);
    }

    #[test]
    fn heading_anchors_skip_used_suffixes_and_target_the_first_exact_id() {
        let blocks = crate::preview::parse::parse("# Setup\n\n## Setup-1\n\n## Setup\n\n## Setup");
        for (i, id) in ["setup", "setup-1", "setup-2", "setup-3"].into_iter().enumerate() {
            assert_eq!(heading_index(&blocks, id), Some(i));
        }
        let blocks = crate::preview::parse::parse("# Setup\n\n# Setup\n\n# Setup-1");
        assert_eq!(heading_index(&blocks, "setup-1-1"), Some(2));
    }
}

#[cfg(test)]
#[test]
fn preview_reuses_unchanged_block_caches_when_indices_shift() {
    let old = super::parse::parse("before\n\n```rust\nfn a() {}\n```\n\nafter\n");
    let new = super::parse::parse("before\n\ninserted\n\n```rust\nfn a() {}\n```\n\nafter\n");
    let mut layout = Layout { heights: vec![Some(10.0), Some(20.0), Some(30.0)], ..Default::default() };
    layout.code.insert(1, LayoutJob::default());
    layout.reconcile(&old, &new);
    assert_eq!(layout.heights, vec![Some(10.0), None, Some(20.0), Some(30.0)]);
    assert!(layout.code.contains_key(&2));
    assert!(!layout.code.contains_key(&1));
}
