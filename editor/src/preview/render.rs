//! ブロックの並びを描く。
use std::sync::atomic::{AtomicU64, Ordering};

use eframe::egui::epaint::text::{CharIndex, LayoutJob, TextFormat};
use eframe::egui::text_selection::LabelSelectionState;
use eframe::egui::{
    self, Align2, Color32, FontId, Frame, Margin, OpenUrl, Rect, Sense, Stroke, StrokeKind, pos2, vec2,
};
use pulldown_cmark::Alignment;

use super::parse::{Block, Inlines, Kind, Marker, image_label, image_url_label};
use crate::commands::AppAction;
use crate::editor::code_job;
use crate::theme::{self, Theme};

/// 本文の最大の幅。
const MAX_WIDTH: f32 = 860.0;
const MARGIN: f32 = 28.0;
/// 箇条書き 1 段の字下げと、引用 1 段の字下げ。
const INDENT: f32 = 24.0;
const QUOTE: f32 = 18.0;

// A small table already needs very little work. For longer tables retain
// only measured row offsets, never a second copy of the cell text or galleys.
const TABLE_CACHE_MIN_ROWS: usize = 32;
const TABLE_ROW_OVERSCAN: f32 = 200.0;

struct TableRows {
    cell_width: u32,
    min_height: u32,
    // offsets[r] is the top of row r relative to the first row. The final
    // entry includes the complete table height, with inter-row gaps included.
    offsets: Vec<f32>,
}

impl TableRows {
    fn matches(&self, cell_width: f32, min_height: f32, rows: usize) -> bool {
        self.cell_width == cell_width.to_bits()
            && self.min_height == min_height.to_bits()
            && self.offsets.len() == rows + 1
    }

    fn visible_rows(&self, origin_y: f32, clip: Rect) -> std::ops::Range<usize> {
        let rows = self.offsets.len() - 1;
        let top = clip.top() - origin_y;
        let bottom = clip.bottom() - origin_y;
        let start = self.offsets[1..].partition_point(|end| *end < top);
        let end = self.offsets[..rows].partition_point(|start| *start <= bottom);
        start.min(end)..end
    }
}

/// 前回の描画で分かったこと。
#[derive(Default)]
pub struct Layout {
    /// タブごとにスクロール位置と列幅を分ける番号。
    id: Option<u64>,
    /// 各ブロックの高さ(下の余白を含む)。
    heights: Vec<Option<f32>>,
    /// 色を付けたコードブロック。
    code: std::collections::HashMap<usize, LayoutJob>,
    /// Long-table height measurements, keyed by exact block identity.
    table_rows: std::collections::HashMap<usize, TableRows>,
    /// 高さを測ったときの幅（丸めずに保持）。
    width: u32,
    /// Font size, theme name, DPI, and installed font/language revision.
    key: (u32, String, u32, u64),
    /// この見出し(アンカー名)までスクロールする。
    anchor: Option<String>,
}

impl Layout {
    pub fn invalidate(&mut self) {
        self.heights.clear();
        self.code.clear();
        self.table_rows.clear();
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
        let mut table_rows = std::mem::take(&mut self.table_rows);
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
                if let Some(rows) = table_rows.remove(&j) { self.table_rows.insert(i, rows); }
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
        let dpi = ui.ctx().pixels_per_point().to_bits();
        let fonts = crate::i18n::revision();
        if layout.key.0 != size.to_bits() || layout.key.1 != theme.name
            || layout.key.2 != dpi || layout.key.3 != fonts
        {
            layout.key.0 = size.to_bits();
            layout.key.1.clone_from(&theme.name);
            layout.key.2 = dpi;
            layout.key.3 = fonts;
            layout.invalidate();
        }
        // 幅が変わっても、色付けはやり直さない。
        if layout.width != width.to_bits() {
            layout.width = width.to_bits();
            layout.heights.clear();
            layout.table_rows.clear();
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
                Kind::Heading { level, inlines, marker } => {
                    let scale = [2.1, 1.6, 1.3, 1.14, 1.0, 0.92][(*level - 1).min(5)];
                    ui.add_space(if index == 0 { 0.0 } else { self.size * 0.6 });
                    if let Some(marker) = marker {
                        // The usual marker stays in the list gutter, aligned
                        // with the first line of the larger heading.
                        let at = ui.cursor().min + vec2(0.0, self.size * (scale - 1.0) * 0.82);
                        self.marker(ui, *marker, block.depth, at);
                    }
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
                Kind::Table { align, rows } => self.table(ui, index, align, rows, color, layout),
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
            let text = span.display_text();
            let length = text.chars().count();
            if let Some(url) = &span.link {
                format.color = ui.visuals().hyperlink_color;
                format.underline = Stroke::new(1.0, format.color.gamma_multiply(0.6));
                links.push((chars..chars + length, url));
            }
            chars += length;
            job.append(text.as_ref(), 0.0, format);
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

    fn table(&mut self, ui: &mut egui::Ui, index: usize, align: &[Alignment], rows: &[Vec<Inlines>], color: Color32, layout: &mut Layout) {
        const GAP: f32 = 16.0;
        const ROW_GAP: f32 = 6.0;
        const FRAME_MARGIN: f32 = 10.0;
        let columns = align.len().max(rows.iter().map(Vec::len).max().unwrap_or(0)).max(1);
        let gaps = columns.saturating_sub(1) as f32 * GAP;
        let cell = ((ui.available_width() - 2.0 * (FRAME_MARGIN + 1.0) - gaps) / columns as f32)
            .floor().max(80.0);
        let width = cell * columns as f32 + gaps;
        let theme = self.theme;
        egui::ScrollArea::horizontal().id_salt(("preview-table", index)).show(ui, |ui| {
            let frame = Frame::new().stroke(Stroke::new(1.0, theme.border_soft())).corner_radius(8.0).inner_margin(FRAME_MARGIN);
            frame.show(ui, |ui| {
                ui.set_min_width(width);
                ui.spacing_mut().item_spacing.y = 0.0;
                let first_y = ui.next_widget_position().y;
                let min_height = ui.spacing().interact_size.y;
                let cache_allowed = rows.len() >= TABLE_CACHE_MIN_ROWS && !ui.is_sizing_pass();
                let known = if cache_allowed {
                    layout.table_rows.get(&index).filter(|m| m.matches(cell, min_height, rows.len()))
                } else {
                    None
                };
                // Cross-widget selection needs every label while selecting
                // or copying. A pointer gesture outside this table is not
                // evidence of selection here (e.g. the outer scrollbar).
                // Egui only exposes a global has_selection(), so an existing
                // selection anywhere remains a conservative full-draw path.
                let selecting = ui.style().interaction.selectable_labels && known.is_some_and(|metrics| {
                    let content = Rect::from_min_size(ui.next_widget_position(),
                        vec2(width, metrics.offsets[rows.len()]));
                    let hit = ui.ctx().layer_transform_to_global(ui.layer_id()).unwrap_or_default()
                        * ui.clip_rect().intersect(content);
                    ui.input(|i| (i.pointer.any_down() || i.pointer.any_pressed())
                        && i.pointer.press_origin().or_else(|| i.pointer.interact_pos())
                            .is_none_or(|pos| hit.contains(pos)))
                        || ui.ctx().plugin::<LabelSelectionState>().lock().has_selection()
                });
                let cached = known.filter(|_| !selecting);
                let range = cached.map_or(0..rows.len(), |m| {
                    m.visible_rows(first_y, ui.clip_rect().expand(TABLE_ROW_OVERSCAN))
                });
                let mut measured = (cache_allowed && known.is_none()).then(|| {
                    let mut offsets = Vec::with_capacity(rows.len() + 1);
                    offsets.push(0.0);
                    offsets
                });
                let mut geometry_changed = false;
                if let Some(metrics) = cached
                    && range.start > 0
                {
                    ui.add_space(metrics.offsets[range.start]);
                }
                for (offset, row) in rows[range.clone()].iter().enumerate() {
                    let r = range.start + offset;
                    let origin = ui.next_widget_position();
                    // Use the same explicit column positions in every row. Grid's previous-frame
                    // column measurements can be narrower than the laid-out cell, especially when
                    // the available width changes or the cell uses right/center alignment.
                    let stripe = (r % 2 == 1).then(|| ui.painter().add(egui::Shape::Noop));
                    let mut height = min_height;
                    for (c, inlines) in row.iter().enumerate() {
                        let alignment = match align.get(c) {
                            Some(Alignment::Right) => egui::Align::Max,
                            Some(Alignment::Center) => egui::Align::Center,
                            _ => egui::Align::Min,
                        };
                        let min = origin + vec2(c as f32 * (cell + GAP), 0.0);
                        let rect = Rect::from_min_size(min, vec2(cell, f32::INFINITY));
                        let mut child = ui.new_child(egui::UiBuilder::new()
                            .scope_id(ui.make_persistent_id(("preview-cell", r, c)))
                            .max_rect(rect)
                            .layout(egui::Layout::top_down(alignment)));
                        child.set_width(cell);
                        // Keep exceptional over-wide glyphs and inline decoration from entering
                        // neighboring columns; normal text still wraps inside the whole width.
                        child.set_clip_rect(ui.clip_rect().intersect(rect));
                        self.text(&mut child, inlines, self.size, color, r == 0);
                        height = height.max(child.min_rect().bottom() - origin.y);
                    }
                    let rect = Rect::from_min_size(origin, vec2(width, height));
                    ui.advance_cursor_after_rect(rect);
                    if let Some(stripe) = stripe {
                        ui.painter().set(stripe, egui::Shape::rect_filled(
                            rect.expand2(vec2(2.0, ROW_GAP * 0.5)), 2.0, ui.visuals().grid_stripe_fill(),
                        ));
                    }
                    if r + 1 < rows.len() {
                        ui.add_space(ROW_GAP);
                    }
                    let end = ui.next_widget_position().y;
                    if let Some(offsets) = &mut measured {
                        offsets.push(end - first_y);
                    }
                    if let Some(metrics) = known {
                        let expected = metrics.offsets[r + 1] - metrics.offsets[r];
                        // A renderer/style geometry change not covered by the
                        // key must remeasure rather than keep stale offsets.
                        geometry_changed |= (end - origin.y - expected).abs() > 0.1;
                    }
                }
                if let Some(metrics) = cached
                    && range.end < rows.len()
                {
                    ui.add_space(metrics.offsets[rows.len()] - metrics.offsets[range.end]);
                }
                if let Some(offsets) = measured {
                    layout.table_rows.insert(index, TableRows {
                        cell_width: cell.to_bits(), min_height: min_height.to_bits(), offsets,
                    });
                } else if geometry_changed {
                    layout.table_rows.remove(&index);
                    ui.ctx().request_repaint();
                }
            });
        });
    }

    /// 画像は読み込まず、代わりの枠を出す。
    fn image(&mut self, ui: &mut egui::Ui, alt: &str, url: &str) {
        let theme = self.theme;
        let width = ui.available_width().min(360.0);
        let (rect, response) = ui.allocate_exact_size(vec2(width, 44.0), Sense::hover());
        response.on_hover_text(image_url_label(url).into_owned());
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
        let label = image_label(alt, url);
        painter.text(
            pos2(icon.right() + 10.0, rect.center().y),
            Align2::LEFT_CENTER,
            label.as_ref(),
            FontId::proportional(self.size),
            theme.text_dim,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_shape_bounds(shape: &egui::Shape, text: &str) -> Option<Rect> {
        match shape {
            egui::Shape::Text(t) if t.galley.text() == text => Some(t.visual_bounding_rect()),
            egui::Shape::Vec(items) => items.iter().find_map(|shape| text_shape_bounds(shape, text)),
            _ => None,
        }
    }

    fn cell_bounds(shapes: &[egui::epaint::ClippedShape], label: &str, visible: bool) -> Option<Rect> {
        shapes.iter().find_map(|shape| {
            let bounds = text_shape_bounds(&shape.shape, label)?;
            (!visible || shape.clip_rect.intersects(bounds)).then_some(bounds)
        })
    }

    fn bullet_positions(shape: &egui::Shape, out: &mut Vec<egui::Pos2>) {
        match shape {
            egui::Shape::Circle(circle) if (circle.radius - 2.8).abs() < 0.01 || (circle.radius - 2.6).abs() < 0.01 => {
                out.push(circle.center);
            }
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| bullet_positions(shape, out)),
            _ => {}
        }
    }

    #[test]
    fn list_heading_markers_draw_next_to_content_without_empty_followup() {
        let source = "# Top\n\n- ## First\n  - ### Nested\n  - Child\n- Plain\n\n  ## Later\n\n3. ### Ordered\n4. Next\n";
        let blocks = crate::preview::parse::parse(source);
        let ctx = egui::Context::default();
        let theme = Theme::dark();
        theme.apply(&ctx);
        let mut layout = Layout::default();
        let mut actions = Vec::new();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(860.0, 1000.0))),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            ui.style_mut().interaction.selectable_labels = true;
            show(ui, &theme, &blocks, &mut layout, 14.0, &mut actions);
        });
        let mut bullets = Vec::new();
        output.shapes.iter().for_each(|shape| bullet_positions(&shape.shape, &mut bullets));
        assert_eq!(bullets.len(), 4, "one marker for each actual bullet item");
        let bounds = |label: &str| cell_bounds(&output.shapes, label, true).unwrap_or_else(|| panic!("missing {label}"));
        for label in ["First", "Nested", "Child", "Plain"] {
            let text = bounds(label);
            assert!(bullets.iter().any(|p| p.x < text.left()
                && (text.top() - 6.0..=text.bottom() + 6.0).contains(&p.y)),
                "{label} missing its own marker: {bullets:?}");
        }
        for label in ["Top", "Later"] {
            let text = bounds(label);
            assert!(!bullets.iter().any(|p| (text.top() - 2.0..=text.bottom() + 2.0).contains(&p.y)),
                "heading {label} must not have another bullet");
        }
        for (number, label) in [("3.", "Ordered"), ("4.", "Next")] {
            let mark = bounds(number);
            let text = bounds(label);
            assert!(mark.right() <= text.left());
            assert!((text.top() - 6.0..=text.bottom() + 6.0).contains(&mark.center().y));
        }
        assert_eq!(heading_index(&blocks, "first"), Some(1));
        output.textures_delta.clear();
        assert!(actions.is_empty());
    }

    #[test]
    fn list_heading_duplicate_anchors_ignore_markers() {
        let blocks = crate::preview::parse::parse("# Repeat\n\n- ## Repeat\n  - ### Repeat\n\n# Repeat");
        for (index, id) in ["repeat", "repeat-1", "repeat-2", "repeat-3"].into_iter().enumerate() {
            assert_eq!(heading_index(&blocks, id), Some(index));
        }
    }

    fn heading_first_row(shape: &egui::Shape, text: &str) -> Option<Rect> {
        match shape {
            egui::Shape::Text(t) if t.galley.text() == text => {
                assert!(t.galley.rows.len() > 1, "heading should wrap in the narrow test");
                t.galley.rows.first().map(|row| row.rect().translate(t.pos.to_vec2()))
            }
            egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| heading_first_row(shape, text)),
            _ => None,
        }
    }

    #[test]
    fn narrow_wrapped_list_heading_markers_fit_the_first_line() {
        let titles = [
            "A large heading that wraps into several ordinary lines of text",
            "A tiny heading that likewise wraps into several ordinary lines of text",
        ];
        let blocks = crate::preview::parse::parse(&format!("- # {}\n- ###### {}\n", titles[0], titles[1]));
        let ctx = egui::Context::default();
        let theme = Theme::dark();
        theme.apply(&ctx);
        let mut layout = Layout::default();
        let mut actions = Vec::new();
        let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(260.0, 900.0));
        let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
        let mut output = ctx.run_ui(input, |ui| {
            ui.style_mut().interaction.selectable_labels = true;
            show(ui, &theme, &blocks, &mut layout, 14.0, &mut actions);
        });
        let mut bullets = Vec::new();
        for shape in &output.shapes { bullet_positions(&shape.shape, &mut bullets); }
        assert_eq!(bullets.len(), 2);
        for (title, marker) in titles.into_iter().zip(bullets) {
            let first_row = output.shapes.iter().find_map(|shape| heading_first_row(&shape.shape, title)).expect(title);
            assert!(marker.x < first_row.left() && screen.contains(marker));
            // The current list marker offset is typographic approximation,
            // not a per-font glyph baseline. Keep it inside the first row,
            // rather than centered across a multiline heading.
            assert!((first_row.top()..=first_row.bottom()).contains(&marker.y));
        }
        output.textures_delta.clear();
        assert!(actions.is_empty());
    }

    #[test]
    fn markdown_table_columns_remain_separate_after_resize() {
        let source = "| レビュー元 | 元報告の項目数 | この台帳でのID |\n| :--- | :---: | ---: |\n| Dot 夜間レビュー | 64件 | D01〜D64 |\n| Claude 全体精査 | 33 （表は32行、g3-2/g5-1が同じ行） mixed text | F-patches-1 |\n| LongUnbrokenIdentifier0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ | 153項目ID／152行 | tail |";
        let blocks = crate::preview::parse::parse(source);
        let cell_labels = [
            ["レビュー元", "元報告の項目数", "この台帳でのID"],
            ["Dot 夜間レビュー", "64件", "D01〜D64"],
            ["Claude 全体精査", "33 （表は32行、g3-2/g5-1が同じ行） mixed text", "F-patches-1"],
            ["LongUnbrokenIdentifier0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ", "153項目ID／152行", "tail"],
        ];
        let theme = Theme::dark();
        let ctx = egui::Context::default();
        theme.apply(&ctx);
        crate::theme::install_fonts(&ctx);
        let mut layout = Layout::default();
        let mut actions = Vec::new();
        // Start wide, shrink to a horizontally scrollable table, then expand again.
        // Reuse the same context/layout to exercise stale layout state on the resize frame.
        for (step, (width, size)) in [(860.0, 14.0), (260.0, 14.0), (720.0, 18.0), (720.0, 18.0)].into_iter().enumerate() {
            let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 1200.0));
            let input = egui::RawInput { screen_rect: Some(screen), time: Some(step as f64), ..Default::default() };
            let mut output = ctx.run_ui(input, |ui| show(ui, &theme, &blocks, &mut layout, size, &mut actions));
            let assert_separate = |shapes: &[egui::epaint::ClippedShape], wide: bool| {
                for labels in cell_labels {
                    let bounds = labels.map(|label| cell_bounds(shapes, label, !wide));
                    if wide {
                        assert!(bounds.iter().all(Option::is_some), "frame {step}: missing cells {labels:?}");
                    }
                    let drawn: Vec<_> = bounds.into_iter().flatten().collect();
                    for cells in drawn.windows(2) {
                        assert!(cells[0].right() <= cells[1].left(), "frame {step}: overlapping cells {cells:?}");
                    }
                }
            };
            assert_separate(&output.shapes, step != 1);
            let x = if step == 1 {
                assert!(cell_bounds(&output.shapes, cell_labels[0][0], true).is_some());
                cell_bounds(&output.shapes, cell_labels[0][1], true).expect("middle header visible").left()
            } else { 0.0 };
            output.textures_delta.clear();
            if step == 1 {
                let mut moved = x;
                let mut right_visible = false;
                // A real pointer scroll inside the narrow preview must reveal more of the table.
                for frame in 0..6 {
                    let events = if frame == 0 {
                        vec![
                            egui::Event::PointerMoved(pos2(90.0, 45.0)),
                            egui::Event::MouseWheel {
                                unit: egui::MouseWheelUnit::Point,
                                delta: vec2(-200.0, 0.0),
                                phase: egui::TouchPhase::Move,
                                source: egui::MouseWheelSource::Wheel,
                                modifiers: egui::Modifiers::NONE,
                            },
                        ]
                    } else { Vec::new() };
                    let input = egui::RawInput {
                        screen_rect: Some(screen), time: Some(1.0 + (frame + 1) as f64 / 20.0),
                        events, ..Default::default()
                    };
                    let mut output = ctx.run_ui(input, |ui| show(ui, &theme, &blocks, &mut layout, size, &mut actions));
                    assert_separate(&output.shapes, false);
                    if let Some(bounds) = cell_bounds(&output.shapes, cell_labels[0][1], true) {
                        moved = moved.min(bounds.left());
                    }
                    right_visible |= cell_bounds(&output.shapes, cell_labels[0][2], true).is_some();
                    output.textures_delta.clear();
                }
                assert!(moved < x - 1.0, "narrow table did not scroll horizontally: {x} -> {moved}");
                assert!(right_visible, "horizontal scrolling never revealed the final column");
            }
        }
    }

    fn ordinary_table_source(rows: usize) -> String {
        let mut markdown = "| Row | Details | Link |\n| :--- | :---: | ---: |\n".to_owned();
        for i in 0..rows {
            let detail = if i % 4 == 0 { "日本語の説明 mixed English with wrapping and ordinary words" } else { "短い説明" };
            markdown.push_str(&format!("| Row {i:02} | {detail} | [Jump {i:02}](#after) |\n"));
        }
        markdown.push_str("\n# After\n");
        markdown
    }

    fn ordinary_table_frame(
        ctx: &egui::Context, theme: &Theme, blocks: &[Block], layout: &mut Layout,
        geometry: (f32, f32, f64), events: Vec<egui::Event>,
    ) -> Vec<egui::epaint::ClippedShape> {
        let (width, size, time) = geometry;
        let mut actions = Vec::new();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 480.0))),
            time: Some(time), events, ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            // Match the actual editor preview, not the generic theme default.
            ui.style_mut().interaction.selectable_labels = true;
            show(ui, theme, blocks, layout, size, &mut actions);
        });
        output.textures_delta.clear();
        assert!(actions.is_empty());
        output.shapes
    }

    fn drawn_table_rows(shapes: &[egui::epaint::ClippedShape], rows: usize) -> Vec<usize> {
        (0..rows).filter(|i| cell_bounds(shapes, &format!("Row {i:02}"), false).is_some()).collect()
    }

    #[test]
    fn ordinary_long_table_virtualizes_only_warm_offscreen_rows() {
        let rows = 64;
        let blocks = crate::preview::parse::parse(&ordinary_table_source(rows));
        let ctx = egui::Context::default();
        let theme = Theme::dark();
        theme.apply(&ctx);
        let mut layout = Layout::default();
        ordinary_table_frame(&ctx, &theme, &blocks, &mut layout, (720.0, 14.0, 0.0), Vec::new());
        let measured = layout.table_rows[&0].offsets.clone();
        assert_eq!(measured.len(), rows + 2);
        let height = layout.heights[0].unwrap();
        let shapes = ordinary_table_frame(&ctx, &theme, &blocks, &mut layout, (720.0, 14.0, 0.1), Vec::new());
        let drawn = drawn_table_rows(&shapes, rows);
        assert!(drawn.contains(&0) && drawn.len() < rows / 2, "{drawn:?}");
        assert!(!drawn.contains(&(rows - 1)));
        assert!((layout.heights[0].unwrap() - height).abs() < 0.1);
        assert_eq!(layout.table_rows[&0].offsets, measured);

        // Ordinary scrolling reaches later rows without rendering every row.
        let wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point, delta: vec2(0.0, -1200.0),
            phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        };
        ordinary_table_frame(&ctx, &theme, &blocks, &mut layout, (720.0, 14.0, 0.2),
            vec![egui::Event::PointerMoved(pos2(350.0, 200.0)), wheel]);
        let mut shapes = ordinary_table_frame(&ctx, &theme, &blocks, &mut layout, (720.0, 14.0, 0.3), Vec::new());
        for frame in 1..16 {
            shapes = ordinary_table_frame(&ctx, &theme, &blocks, &mut layout,
                (720.0, 14.0, 0.3 + frame as f64 * 0.05), Vec::new());
        }
        let drawn = drawn_table_rows(&shapes, rows);
        assert!(drawn.iter().any(|&i| i > 20) && drawn.len() < rows / 2, "{drawn:?}");
        assert!(!drawn.contains(&0));
        assert!((layout.heights[0].unwrap() - height).abs() < 0.1);

        // Use a real visible row's link, with no external navigation.
        let link = drawn.iter().find_map(|i| cell_bounds(&shapes, &format!("Jump {i:02}"), true)
            .map(|bounds| bounds.center())
            .filter(|center| (70.0..410.0).contains(&center.y)))
            .expect("a visible link");
        let click = |pressed| egui::Event::PointerButton {
            pos: link, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
        };
        ordinary_table_frame(&ctx, &theme, &blocks, &mut layout, (720.0, 14.0, 1.2),
            vec![egui::Event::PointerMoved(link), click(true)]);
        ordinary_table_frame(&ctx, &theme, &blocks, &mut layout, (720.0, 14.0, 1.3), vec![click(false)]);
        assert_eq!(layout.anchor.as_deref(), Some("after"));
        ctx.plugin::<LabelSelectionState>().lock().clear_selection();
        let mut shapes = ordinary_table_frame(&ctx, &theme, &blocks, &mut layout, (720.0, 14.0, 1.4), Vec::new());
        for frame in 1..12 {
            shapes = ordinary_table_frame(&ctx, &theme, &blocks, &mut layout,
                (720.0, 14.0, 1.4 + frame as f64 * 0.1), Vec::new());
        }
        assert!(cell_bounds(&shapes, "After", true).is_some(), "the internal anchor must reach the following heading");
        assert!(drawn_table_rows(&shapes, rows).contains(&(rows - 1)));
        assert!((layout.heights[0].unwrap() - height).abs() < 0.1);
    }

    #[test]
    fn ordinary_table_scrollbar_drag_stays_virtualized() {
        let rows = 64;
        let blocks = crate::preview::parse::parse(&ordinary_table_source(rows));
        let ctx = egui::Context::default();
        let theme = Theme::dark();
        theme.apply(&ctx);
        let mut layout = Layout::default();
        ordinary_table_frame(&ctx, &theme, &blocks, &mut layout, (720.0, 14.0, 0.0), Vec::new());
        // Activate the normal floating vertical scrollbar outside the table.
        let hover = pos2(710.0, 65.0);
        let mut shapes = ordinary_table_frame(&ctx, &theme, &blocks, &mut layout, (720.0, 14.0, 0.1),
            vec![egui::Event::PointerMoved(hover)]);
        for frame in 1..5 {
            shapes = ordinary_table_frame(&ctx, &theme, &blocks, &mut layout,
                (720.0, 14.0, 0.1 + frame as f64 * 0.1), Vec::new());
        }
        let bar = shapes.iter().filter_map(|shape| match &shape.shape {
            egui::Shape::Rect(shape) if shape.rect.width() <= 12.0 && shape.rect.height() >= 30.0
                && shape.rect.height() < 240.0 && shape.rect.right() > 690.0 => Some(shape.rect),
            _ => None,
        }).max_by(|a, b| a.height().total_cmp(&b.height())).expect("visible vertical scroll handle");
        let from = bar.center();
        let to = from + vec2(0.0, 150.0);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
        };
        let pressed = ordinary_table_frame(&ctx, &theme, &blocks, &mut layout, (720.0, 14.0, 0.6),
            vec![egui::Event::PointerMoved(from), button(from, true)]);
        assert!(drawn_table_rows(&pressed, rows).len() < rows / 2, "scrollbar press is not text selection");
        let dragged = ordinary_table_frame(&ctx, &theme, &blocks, &mut layout, (720.0, 14.0, 0.7),
            vec![egui::Event::PointerMoved(to)]);
        assert!(drawn_table_rows(&dragged, rows).len() < rows / 2, "scrollbar drag is not text selection");
        ordinary_table_frame(&ctx, &theme, &blocks, &mut layout, (720.0, 14.0, 0.8), vec![button(to, false)]);
        let after = ordinary_table_frame(&ctx, &theme, &blocks, &mut layout, (720.0, 14.0, 0.9), Vec::new());
        let drawn = drawn_table_rows(&after, rows);
        assert!(drawn.iter().any(|&i| i > 20) && drawn.len() < rows / 2, "{drawn:?}");
    }

    #[test]
    fn ordinary_table_cross_row_selection_keeps_all_labels_for_copy() {
        let rows = 48;
        let blocks = crate::preview::parse::parse(&ordinary_table_source(rows));
        let ctx = egui::Context::default();
        let theme = Theme::dark();
        theme.apply(&ctx);
        let mut layout = Layout::default();
        ordinary_table_frame(&ctx, &theme, &blocks, &mut layout, (720.0, 14.0, 0.0), Vec::new());
        let shapes = ordinary_table_frame(&ctx, &theme, &blocks, &mut layout, (720.0, 14.0, 0.1), Vec::new());
        let a = cell_bounds(&shapes, "Row 00", true).expect("first row visible");
        let b = cell_bounds(&shapes, "Row 02", true).expect("third row visible");
        let from = pos2(a.left() + 1.0, a.center().y);
        let to = pos2(b.right() - 1.0, b.center().y);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
        };
        ordinary_table_frame(&ctx, &theme, &blocks, &mut layout, (720.0, 14.0, 0.2),
            vec![egui::Event::PointerMoved(from), button(from, true)]);
        ordinary_table_frame(&ctx, &theme, &blocks, &mut layout, (720.0, 14.0, 0.3),
            vec![egui::Event::PointerMoved(to)]);
        ordinary_table_frame(&ctx, &theme, &blocks, &mut layout, (720.0, 14.0, 0.4), vec![button(to, false)]);
        assert!(ctx.plugin::<LabelSelectionState>().lock().has_selection());

        let mut actions = Vec::new();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(720.0, 480.0))),
            time: Some(0.5), events: vec![egui::Event::Copy], ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            ui.style_mut().interaction.selectable_labels = true;
            show(ui, &theme, &blocks, &mut layout, 14.0, &mut actions);
        });
        assert!(output.platform_output.commands.iter().any(|command|
            matches!(command, egui::OutputCommand::CopyText(text) if text.contains("Row 01"))));
        assert_eq!(drawn_table_rows(&output.shapes, rows).len(), rows, "selection must keep all rows available");
        output.textures_delta.clear();
        assert!(actions.is_empty());
        ctx.plugin::<LabelSelectionState>().lock().clear_selection();
        let warm = ordinary_table_frame(&ctx, &theme, &blocks, &mut layout, (720.0, 14.0, 0.6), Vec::new());
        assert!(drawn_table_rows(&warm, rows).len() < rows / 2);
    }

    #[test]
    fn ordinary_table_cache_remeasures_after_resize_theme_font_and_edit() {
        let rows = 48;
        let source = ordinary_table_source(rows);
        let blocks = crate::preview::parse::parse(&source);
        let ctx = egui::Context::default();
        let dark = Theme::dark();
        dark.apply(&ctx);
        let mut layout = Layout::default();
        ordinary_table_frame(&ctx, &dark, &blocks, &mut layout, (800.0, 14.0, 0.0), Vec::new());
        let before = layout.table_rows[&0].offsets.last().copied().unwrap();
        let cell = layout.table_rows[&0].cell_width;

        let light = Theme::light();
        light.apply(&ctx);
        ordinary_table_frame(&ctx, &light, &blocks, &mut layout, (800.0, 14.0, 0.05), Vec::new());
        assert_eq!(layout.key.1, light.name);
        assert!((layout.table_rows[&0].offsets.last().copied().unwrap() - before).abs() < 0.1);
        ordinary_table_frame(&ctx, &light, &blocks, &mut layout, (800.0, 18.0, 0.1), Vec::new());
        assert!(layout.table_rows[&0].offsets.last().copied().unwrap() > before,
            "same-width larger font requires new row heights");
        ctx.set_pixels_per_point(1.25);
        ordinary_table_frame(&ctx, &light, &blocks, &mut layout, (800.0, 18.0, 0.15), Vec::new());
        assert_eq!(layout.key.2, ctx.pixels_per_point().to_bits());
        ordinary_table_frame(&ctx, &light, &blocks, &mut layout, (390.0, 18.0, 0.2), Vec::new());
        let after = layout.table_rows[&0].offsets.last().copied().unwrap();
        assert_ne!(layout.table_rows[&0].cell_width, cell);
        assert!(after > before);
        let shapes = ordinary_table_frame(&ctx, &light, &blocks, &mut layout, (390.0, 18.0, 0.3), Vec::new());
        assert!(drawn_table_rows(&shapes, rows).len() < rows / 2);
        let header = ["Row", "Details", "Link"];
        let bounds = header.map(|label| cell_bounds(&shapes, label, false).expect(label));
        assert!(bounds.windows(2).all(|w| w[0].right() <= w[1].left()));

        ordinary_table_frame(&ctx, &light, &blocks, &mut layout, (260.0, 18.0, 0.4), Vec::new());
        let narrow = ordinary_table_frame(&ctx, &light, &blocks, &mut layout, (260.0, 18.0, 0.5), Vec::new());
        let start_x = cell_bounds(&narrow, "Details", true).expect("middle header").left();
        let wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point, delta: vec2(-180.0, 0.0),
            phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        };
        ordinary_table_frame(&ctx, &light, &blocks, &mut layout, (260.0, 18.0, 0.6),
            vec![egui::Event::PointerMoved(pos2(90.0, 45.0)), wheel]);
        let mut moved = ordinary_table_frame(&ctx, &light, &blocks, &mut layout, (260.0, 18.0, 0.7), Vec::new());
        for frame in 1..7 {
            moved = ordinary_table_frame(&ctx, &light, &blocks, &mut layout,
                (260.0, 18.0, 0.7 + frame as f64 * 0.05), Vec::new());
        }
        assert!(cell_bounds(&moved, "Details", true).expect("middle header after scroll").left() < start_x - 1.0);
        assert!(cell_bounds(&moved, "Link", true).is_some(), "the final column becomes visible");
        assert!(drawn_table_rows(&moved, rows).len() < rows / 2);

        let changed = crate::preview::parse::parse(&source.replace("短い説明", "編集済み説明"));
        layout.reconcile(&blocks, &changed);
        assert!(!layout.table_rows.contains_key(&0), "changed rows must remeasure");

        let small = crate::preview::parse::parse(&ordinary_table_source(3));
        layout.reconcile(&changed, &small);
        ordinary_table_frame(&ctx, &light, &small, &mut layout, (390.0, 18.0, 1.2), Vec::new());
        assert!(layout.table_rows.is_empty(), "small tables need no row cache");
    }

    #[test]
    fn image_placeholder_and_inline_display_use_only_short_labels() {
        let long_alt = "図🙂".repeat(60);
        let data = "data:image/png;base64,AA==";
        let markdown = format!("![]({data})\n\n| image |\n| --- |\n| ![]({data}) |\n\n# Picture ![{long_alt}](picture.png)\n\n![図](picture.png)");
        let blocks = crate::preview::parse::parse(&markdown);
        let theme = Theme::dark();
        let ctx = egui::Context::default();
        theme.apply(&ctx);
        let mut layout = Layout::default();
        let mut actions = Vec::new();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(860.0, 1200.0))),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| show(ui, &theme, &blocks, &mut layout, 14.0, &mut actions));
        let contains = |label: &str| output.shapes.iter().any(|s| text_shape_bounds(&s.shape, label).is_some());
        // Both the block placeholder and the table cell independently draw
        // the bounded label; neither produces a full payload text shape.
        assert!(output.shapes.iter().filter(|s| text_shape_bounds(&s.shape, "data:…").is_some()).count() >= 2);
        assert!(contains(&format!("Picture {}", image_label(&long_alt, ""))));
        assert!(contains("図"));
        assert!(!contains(data));
        assert!(!contains(&format!("Picture {long_alt}")));
        output.textures_delta.clear();
        assert!(actions.is_empty());
    }

    #[test]
    fn abbreviated_image_heading_keeps_original_anchor() {
        let long_alt = "図".repeat(100);
        let blocks = crate::preview::parse::parse(&format!("# Picture ![{long_alt}](picture.png)\n\n# Short ![図](figure.png)"));
        assert_eq!(heading_index(&blocks, &format!("picture-{long_alt}")), Some(0));
        assert_eq!(heading_index(&blocks, "short-図"), Some(1));
    }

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
