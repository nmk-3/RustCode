//! 本文の周りの描画: 行の位置、背景の強調、行番号、ミニマップ。
use std::ops::Range;

use eframe::egui::epaint::text::{CharIndex, Row, cursor::LayoutCursor};
use eframe::egui::{self, Color32, FontId, Galley, Mesh, Pos2, Rect, Sense, pos2, vec2};

use crate::git::{LineMarker, MarkerKind};
use crate::theme::Theme;

/// ミニマップの 1 行の高さ。
const MINI_ROW: f32 = 2.0;
/// ミニマップに描く 1 行あたりの最大文字数。
const MINI_COLUMNS: usize = 140;

/// ギャレーの表示行(折り返し後)と本文の位置の対応。
pub struct Rows {
    /// 各表示行の先頭の文字インデックス。
    starts: Vec<usize>,
    /// 各表示行が属する論理行(0 始まり)。
    pub lines: Vec<usize>,
}

impl Rows {
    pub fn new(galley: &Galley) -> Self {
        let mut starts = Vec::with_capacity(galley.rows.len());
        let mut lines = Vec::with_capacity(galley.rows.len());
        let (mut at, mut line) = (0, 0);
        for row in &galley.rows {
            starts.push(at);
            lines.push(line);
            at += row.char_count_excluding_newline().0 + usize::from(row.ends_with_newline);
            line += usize::from(row.ends_with_newline);
        }
        Self { starts, lines }
    }

    /// 画面(`clip`)に見える表示行。
    pub fn visible(galley: &Galley, origin: Pos2, clip: Rect) -> Range<usize> {
        let first = galley.rows.partition_point(|r| origin.y + r.max_y() < clip.top());
        let end = galley.rows.partition_point(|r| origin.y + r.min_y() <= clip.bottom());
        first..end.max(first)
    }

    /// 文字位置がある表示行。
    pub fn row_of(&self, index: usize) -> usize {
        self.starts.partition_point(|&s| s <= index).saturating_sub(1)
    }

    // Identical to cursor_from_pos((MAX, y)).index for an editor galley, without
    // scanning preceding glyphs/rows. Logical row boxes are ordered vertically.
    // At shared boundaries egui picks the first row, and in a gap, ties go up.
    pub fn right_edge_at_y(&self, galley: &Galley, y: f32) -> usize {
        let Some(first) = galley.rows.first() else { return 0 };
        let n = galley.rows.len();
        let last = &galley.rows[n - 1];
        if y < first.min_y() - 5.0 { return 0; }
        if y > last.max_y() + 5.0 {
            return self.starts[n - 1] + last.char_count_including_newline().0;
        }
        let mut row = galley.rows.partition_point(|r| r.max_y() < y).min(n - 1);
        if row > 0 && y < galley.rows[row].min_y()
            && y - galley.rows[row - 1].max_y() <= galley.rows[row].min_y() - y
        {
            row -= 1;
        }
        self.starts[row] + galley.rows[row].char_count_excluding_newline().0
    }

    /// 表示行 `row` の先頭の文字インデックス。
    pub fn start_of(&self, row: usize) -> usize {
        self.starts.get(row).copied().unwrap_or(usize::MAX)
    }

    /// 文字範囲を覆う矩形を、見えている行の分だけ追加する。
    pub fn range_rects(
        &self,
        galley: &Galley,
        origin: Pos2,
        visible: &Range<usize>,
        range: Range<usize>,
        out: &mut Vec<Rect>,
    ) {
        let first = self.starts.partition_point(|&s| s <= range.start).saturating_sub(1);
        for i in first.max(visible.start)..visible.end.min(galley.rows.len()) {
            let start = self.starts[i];
            if start >= range.end {
                break;
            }
            let row = &galley.rows[i];
            if row.folded { continue; }
            let count = row.char_count_excluding_newline().0;
            let from = range.start.saturating_sub(start).min(count);
            let to = (range.end - start).min(count);
            let left = row.pos.x + row.x_offset(CharIndex(from));
            let mut right = row.pos.x + row.x_offset(CharIndex(to));
            // 改行も範囲に含まれる場合は少し伸ばして示す。
            if row.ends_with_newline && range.end > start + count && range.start <= start + count {
                right += 6.0;
            }
            if right > left {
                out.push(Rect::from_min_max(
                    origin + vec2(left, row.min_y()),
                    origin + vec2(right, row.max_y()),
                ));
            }
        }
    }
}

/// 行番号。折り返した行は最初の表示行にだけ番号を付ける。
#[allow(clippy::too_many_arguments)]
pub fn gutter(
    painter: &egui::Painter,
    rect: Rect,
    theme: &Theme,
    font: &FontId,
    galley: &Galley,
    rows: &Rows,
    origin: Pos2,
    current_line: usize,
) {
    let painter = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
    for i in Rows::visible(galley, origin, rect) {
        if galley.rows[i].folded || (i > 0 && rows.lines[i - 1] == rows.lines[i]) {
            continue;
        }
        let line = rows.lines[i];
        let color = if line == current_line { theme.line_number_active } else { theme.line_number };
        painter.text(
            pos2(rect.right() - 12.0, origin.y + galley.rows[i].rect().center().y),
            egui::Align2::RIGHT_CENTER,
            line + 1,
            font.clone(),
            color,
        );
    }
}

/// git の変更の印。行番号の列の左端に描く。
pub fn line_markers(
    painter: &egui::Painter,
    rect: Rect,
    theme: &Theme,
    galley: &Galley,
    rows: &Rows,
    origin: Pos2,
    markers: &[LineMarker],
) {
    if markers.is_empty() {
        return;
    }
    let painter = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
    for i in Rows::visible(galley, origin, rect) {
        if galley.rows[i].folded { continue; }
        let line = rows.lines[i] + 1;
        let first_row = i == 0 || rows.lines[i - 1] != rows.lines[i];
        let row = galley.rows[i].rect().translate(origin.to_vec2());
        for marker in markers {
            let x = rect.left() + 1.0;
            match marker.kind {
                MarkerKind::Added | MarkerKind::Modified => {
                    if (marker.start..=marker.end).contains(&line) {
                        let color =
                            if marker.kind == MarkerKind::Added { theme.git_added } else { theme.git_modified };
                        let bar = Rect::from_min_max(pos2(x, row.top()), pos2(x + 3.0, row.bottom()));
                        painter.rect_filled(bar, 1.5, color);
                    }
                }
                MarkerKind::Deleted => {
                    // 末尾の削除は、最終行の下に描く。
                    let last = i + 1 == galley.rows.len() && marker.start == line + 1;
                    if (marker.start == line && first_row) || last {
                        let y = if last { row.bottom() } else { row.top() };
                        painter.add(egui::Shape::convex_polygon(
                            vec![pos2(x, y - 4.0), pos2(x + 5.0, y), pos2(x, y + 4.0)],
                            theme.git_deleted,
                            egui::Stroke::NONE,
                        ));
                    }
                }
            }
        }
    }
}

pub struct Scroll {
    pub offset: f32,
    pub view: f32,
    pub content: f32,
    pub folded: bool,
}

/// Layout row/column endpoints captured at the actual clipped text paint,
/// not the final document selection (which may belong to an inactive pane).
#[derive(Clone, Copy)]
pub(super) struct PaintedSelection {
    range: [LayoutCursor; 2],
    foreground: Color32,
    background: Color32,
}
impl PaintedSelection {
    pub(super) fn new((range, foreground, background): ([LayoutCursor; 2], Color32, Color32)) -> Self {
        Self { range, foreground, background }
    }
    fn columns(self, row: usize, row_len: usize) -> Option<Range<usize>> {
        let [first,last] = self.range;
        (first.row..=last.row).contains(&row).then(|| {
            let start = if row == first.row { first.column.0 } else { 0 };
            let end = if row == last.row { last.column.0 } else { row_len };
            start..end
        })
    }
}
/// The eager selector recolors a *vertex* interval, not a Unicode scalar
/// interval: invisible glyphs can refer to the next vertex, or the background
/// quad appended for this row. Match that rule without copying a row mesh.
fn minimap_color(row: &Row, vertex: usize, selected: Option<(Range<usize>, PaintedSelection)>, fallback: Color32,
    virtual_vertex: Option<(Option<Color32>, usize)>,
) -> Color32 {
    if let Some((cols, selection)) = selected {
        let glyph_end = virtual_vertex.map_or(row.visuals.glyph_vertex_range.end, |(_,end)| end);
        let vertex_of = |i: usize| row.glyphs.get(i).map_or(glyph_end, |g| g.first_vertex as usize);
        if !row.glyphs.is_empty() && (vertex_of(cols.start)..vertex_of(cols.end)).contains(&vertex) {
            return selection.foreground;
        }
        // The eager paint appends a background quad even on empty rows.
        // On already-painted rows the quad is already in the mesh.
        if vertex == virtual_vertex.map_or(row.visuals.mesh.vertices.len(), |(_,end)| end) {
            return selection.background;
        }
    }
    virtual_vertex.map_or_else(
        || row.visuals.mesh.vertices.get(vertex).map_or(fallback, |v| v.color),
        |(color,_)| color.unwrap_or(fallback),
    )
}

/// The slider has a finite physical travel even when the document scroll
/// range is very large. Use those two ranges directly instead of subtracting
/// nearly equal per-point scales.
struct MinimapSlider {
    top: f32,
    height: f32,
    travel: f64,
    max_scroll: f32,
}

impl MinimapSlider {
    fn new(rect_height: f32, line_height: f32, overflow: f32, scroll: &Scroll, max_scroll: f32) -> Self {
        let rect_height = if rect_height.is_finite() { rect_height.max(0.0) } else { 0.0 };
        let valid = line_height.is_finite() && line_height > 0.0
            && scroll.view.is_finite() && scroll.view > 0.0;
        let height = if valid {
            (scroll.view / line_height * MINI_ROW).clamp(0.0, rect_height)
        } else {
            rect_height
        };
        let available = f64::from((rect_height - height).max(0.0));
        let travel = if valid && max_scroll.is_finite() && max_scroll > 0.0 {
            if overflow > 0.0 {
                // The mini-document fills the track. Both endpoints must
                // stay inside it, even when the editor has a blank tail.
                available
            } else {
                // Short documents retain their existing scaled positioning
                // instead of spreading a few lines over the full track.
                (f64::from(max_scroll) * f64::from(MINI_ROW) / f64::from(line_height)).min(available)
            }
        } else {
            0.0
        };
        let ratio = if travel > 0.0 && scroll.offset.is_finite() {
            (f64::from(scroll.offset) / f64::from(max_scroll)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        Self { top: (ratio * travel) as f32, height, travel, max_scroll }
    }

    fn grab_at(&self, y: f32) -> f32 {
        let inside = y - self.top;
        // Keep the exact offset within the thumb when grabbed; a click
        // outside it moves the thumb center to the requested position.
        if (0.0..=self.height).contains(&inside) { inside } else { self.height / 2.0 }
    }

    fn scroll_at(&self, y: f32, held: f32) -> Option<f32> {
        if self.travel <= 0.0 || !y.is_finite() || !held.is_finite() {
            return None;
        }
        // A viewport resize during a drag can shrink the thumb. Clamp the
        // old grab point to the current thumb without moving ordinary drags.
        let fraction = ((f64::from(y) - f64::from(held.clamp(0.0, self.height))) / self.travel)
            .clamp(0.0, 1.0);
        Some((fraction * f64::from(self.max_scroll)) as f32)
    }
}

/// ミニマップを描き、クリックやドラッグで指定されたスクロール位置を返す。
#[allow(clippy::too_many_arguments)]
pub(super) fn minimap(
    ui: &mut egui::Ui,
    rect: Rect,
    theme: &Theme,
    galley: &Galley,
    scroll: Scroll,
    line_height: f32,
    char_width: f32,
    grab: &mut Option<f32>,
    // (表示行の範囲, 色)。一致箇所などを帯で示す。
    highlights: &[(Range<usize>, Color32)],
    painted_selection: Option<PaintedSelection>,
) -> Option<f32> {
    let response = ui.interact(rect, ui.scope_id().with("rustcode-minimap"), Sense::click_and_drag());
    let max_scroll = (scroll.content - scroll.view).max(0.0);
    let visible_rows = scroll.folded.then(|| {
        galley.rows.iter().enumerate().filter_map(|(i,r)| (!r.folded).then_some(i)).collect::<Vec<_>>()
    });
    let row_count = visible_rows.as_ref().map_or(galley.rows.len(), Vec::len);
    let source_row = |i| visible_rows.as_ref().map_or(i, |rows| rows[i]);
    let mapped = |i| visible_rows.as_ref().map_or(i, |rows| rows.partition_point(|r| *r < i));
    let content = row_count as f32 * MINI_ROW;
    let overflow = (content - rect.height()).max(0.0);
    let ratio = if max_scroll > 0.0 { (scroll.offset / max_scroll).clamp(0.0, 1.0) } else { 0.0 };
    let shift = ratio * overflow;
    let slider_geometry = MinimapSlider::new(rect.height(), line_height, overflow, &scroll, max_scroll);

    let painter = ui.painter_at(rect);
    let first = (shift / MINI_ROW) as usize;
    let last = (first + (rect.height() / MINI_ROW) as usize + 2).min(row_count);
    let scale = 1.0 / char_width.max(1.0);
    let mut mesh = Mesh::default();
    for (rows, color) in highlights {
        let from = mapped(rows.start).max(first);
        let to = mapped(rows.end).min(last);
        if from < to {
            let top = rect.top() + from as f32 * MINI_ROW - shift;
            let bottom = rect.top() + to as f32 * MINI_ROW - shift;
            mesh.add_colored_rect(Rect::from_x_y_ranges(rect.x_range(), top..=bottom.max(top + MINI_ROW)), *color);
        }
    }
    let mut fallback_galley = None;
    for visual in first..last {
        let i = source_row(visual);
        let row = &galley.rows[i];
        let y = rect.top() + visual as f32 * MINI_ROW - shift;
        // 同じ色で続く文字は 1 つの矩形にまとめる。
        let mut run: Option<(f32, f32, Color32)> = None;
        let mut flush = |run: Option<(f32, f32, Color32)>| {
            if let Some((left, right, color)) = run {
                let min = pos2(rect.left() + 4.0 + left * scale, y);
                let max = pos2((rect.left() + 4.0 + right * scale).min(rect.right()), y + MINI_ROW - 0.5);
                mesh.add_colored_rect(Rect::from_min_max(min, max), color);
            }
        };
        let selected = painted_selection.and_then(|s| s.columns(i, row.char_count_excluding_newline().0).map(|cols| (cols,s)));
        // Rich undecorated rows already retain the exact eager virtual
        // vertex indices and colors, including zero-ink scalars and selection
        // boundaries. Only the old plain path may require materialization.
        let mut direct_colors = row.rich_editor_sample_colors();
        let direct_end = row.rich_editor_vertex_end();
        let sampled = (direct_end.is_none() && selected.is_some()
            && row.char_count_excluding_newline().0 > 0
            && row.visuals.mesh.vertices.is_empty()).then(|| {
                ui.fonts_mut(|fonts| {
                    galley.editor_row_for_sampling(i,fonts).unwrap_or_else(|| {
                        // Match the TextEdit's eager fallback on an unexpected
                        // reconstruction mismatch, at most once in this pass.
                        fallback_galley.get_or_insert_with(|| fonts.layout_job((*galley.job).clone()))
                            .rows[i].row.clone()
                    })
                })
            });
        let metrics = sampled.as_deref().unwrap_or(&row.row);
        for (ch, x, advance, first_vertex) in metrics.cell_metrics().take(MINI_COLUMNS) {
            let direct = direct_colors.as_mut().zip(direct_end).map(|(colors,end)| (colors.next().flatten(),end));
            if ch.is_whitespace() {
                flush(run.take());
                continue;
            }
            let color = minimap_color(metrics, first_vertex as usize, selected.clone(), theme.text, direct)
                .gamma_multiply(0.7);
            let left = row.pos.x + x;
            let right = left + advance;
            match &mut run {
                Some(r) if r.2 == color => r.1 = right,
                _ => {
                    flush(run.take());
                    run = Some((left, right, color));
                }
            }
        }
        flush(run.take());
    }
    painter.add(mesh);

    let alpha = if response.hovered() || grab.is_some() { 40 } else { 22 };
    let tint = if theme.dark { Color32::from_white_alpha(alpha) } else { Color32::from_black_alpha(alpha) };
    let slider = Rect::from_min_size(pos2(rect.left(), rect.top() + slider_geometry.top),
        vec2(rect.width(), slider_geometry.height));
    painter.rect_filled(slider, 3.0, tint);

    if response.hovered() {
        let wheel = ui.input(|i| i.smooth_scroll_delta().y);
        if wheel != 0.0 {
            return Some((scroll.offset - wheel).clamp(0.0, max_scroll));
        }
    }
    let pointer = response.interact_pointer_pos().filter(|_| response.is_pointer_button_down_on());
    let Some(pointer) = pointer else {
        *grab = None;
        return None;
    };
    let y = pointer.y - rect.top();
    let held = *grab.get_or_insert_with(|| slider_geometry.grab_at(y));
    slider_geometry.scroll_at(y, held)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::epaint::text::{LayoutJob, TextFormat, cursor::CCursor};
    use egui::text_selection::{CCursorRange, visuals::paint_text_selection};
    use std::sync::Arc;

    fn virtual_minimap_slider(rows: usize, rect_height: f32, scroll: &Scroll, line_height: f32) -> MinimapSlider {
        let overflow = (rows as f32 * MINI_ROW - rect_height).max(0.0);
        MinimapSlider::new(rect_height, line_height, overflow, scroll, (scroll.content - scroll.view).max(0.0))
    }

    #[test]
    fn minimap_normalized_slider_maps_virtual_scroll_range_without_cutoff() {
        // These are just scalar inputs; no large document or galley is made.
        for rows in [100, 100_000, 200_000] {
            let content = rows as f32 * 20.0;
            let max = content - 400.0;
            let scroll = Scroll { offset: max / 2.0, view: 400.0, content, folded: false };
            let slider = virtual_minimap_slider(rows, 400.0, &scroll, 20.0);
            let expected_travel = if rows == 100 { 160.0 } else { 360.0 };
            assert_eq!(slider.height, 40.0);
            assert_eq!(slider.travel, expected_travel);
            assert!((slider.top - expected_travel as f32 / 2.0).abs() <= 0.01);
            let held = slider.grab_at(slider.top + 12.0);
            assert_eq!(held, 12.0);
            assert!((slider.scroll_at(slider.top + held, held).unwrap() - max / 2.0).abs() <= 1.0);
            assert_eq!(slider.scroll_at(-100.0, held), Some(0.0));
            assert_eq!(slider.scroll_at(1000.0, held), Some(max));
            let quarter = slider.scroll_at(expected_travel as f32 / 4.0 + held, held).unwrap();
            assert!((quarter - max / 4.0).abs() <= 1.0);
        }
    }

    #[test]
    fn minimap_slider_bounds_short_tail_and_zero_travel() {
        // A short file can still scroll a little due to the editor's normal
        // blank space after the last line. Keep the short-file scale.
        let short = Scroll { offset: 50.0, view: 400.0, content: 500.0, folded: false };
        let slider = virtual_minimap_slider(6, 400.0, &short, 20.0);
        assert_eq!((slider.top, slider.height, slider.travel), (5.0, 40.0, 10.0));
        assert_eq!(slider.grab_at(100.0), 20.0);
        assert_eq!(slider.scroll_at(25.0, 20.0), Some(50.0));
        // The grab point can be larger after the viewport shrinks.
        assert_eq!(slider.scroll_at(45.0, 60.0), Some(50.0));

        // Even with the normal editor scroll tail, the thumb remains entirely
        // in the minimap at the end of a long document.
        let tail = Scroll { offset: 20_000.0, view: 400.0, content: 20_400.0, folded: false };
        let slider = virtual_minimap_slider(1000, 400.0, &tail, 20.0);
        assert_eq!(slider.top + slider.height, 400.0);
        assert_eq!(slider.scroll_at(slider.top + 20.0, 20.0), Some(20_000.0));

        let no_scroll = Scroll { offset: 0.0, view: 400.0, content: 160.0, folded: false };
        assert_eq!(virtual_minimap_slider(8, 400.0, &no_scroll, 20.0).scroll_at(20.0, 0.0), None);
        for (height, line) in [(0.0, 20.0), (20.0, 20.0), (400.0, 0.0)] {
            let slider = virtual_minimap_slider(1000, height, &tail, line);
            assert!(slider.top >= 0.0 && slider.top + slider.height <= height);
            assert_eq!(slider.scroll_at(20.0, 0.0), None);
        }
        let empty_view = Scroll { offset: 0.0, view: 0.0, content: 500.0, folded: false };
        assert_eq!(virtual_minimap_slider(25, 400.0, &empty_view, 20.0).scroll_at(20.0, 0.0), None);
    }

    #[test]
    fn minimap_ordinary_small_document_click_drag_release_and_wheel() {
        let ctx = egui::Context::default();
        let theme = Theme::dark();
        let rect = Rect::from_min_size(pos2(10.0, 10.0), vec2(84.0, 180.0));
        let mut job = LayoutJob::default();
        job.append(&"row\n".repeat(36), 0.0, TextFormat {
            font_id: FontId::monospace(14.0), line_height: Some(20.0), color: Color32::WHITE,
            ..Default::default()
        });
        let frame = |grab: &mut Option<f32>, offset: f32, time: f64, events: Vec<egui::Event>| {
            let mut next = None;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(200.0, 220.0))),
                time: Some(time), events, ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                let galley = ui.fonts_mut(|fonts| fonts.layout_job(job.clone()));
                let scroll = Scroll { offset, view: 80.0, content: galley.size().y, folded: false };
                next = minimap(ui, rect, &theme, &galley, scroll, 20.0, 8.0, grab, &[], None);
            });
            output.textures_delta.clear();
            next
        };
        let mut grab = None;
        assert_eq!(frame(&mut grab, 0.0, 0.0, Vec::new()), None);
        let from = rect.left_top() + vec2(20.0, 28.0);
        let to = from + vec2(0.0, 10.0);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
        };
        let clicked = frame(&mut grab, 0.0, 0.1,
            vec![egui::Event::PointerMoved(from), button(from, true)]).expect("minimap click");
        assert!((clicked - 240.0).abs() < 0.1);
        assert_eq!(grab, Some(4.0));
        let dragged = frame(&mut grab, clicked, 0.2, vec![egui::Event::PointerMoved(to)]).expect("minimap drag");
        assert!((dragged - 340.0).abs() < 0.1);
        assert_eq!(frame(&mut grab, dragged, 0.3, vec![button(to, false)]), None);
        assert_eq!(grab, None);
        let wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point, delta: vec2(0.0, -30.0),
            phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        };
        let wheeled = frame(&mut grab, 100.0, 0.4,
            vec![egui::Event::PointerMoved(to), wheel]).expect("ordinary wheel");
        assert!(wheeled > 100.0 && wheeled <= 660.0);
    }

    #[test]
    fn minimap_selection_matches_old_full_mesh_across_viewport_boundaries() {
        let ctx = egui::Context::default();
        ctx.run_ui(Default::default(), |ui| {
            let text = "a\t日 e\u{301} β\u{200b} xyz  \u{200b}\n\nwide characters 🦀\t\n\u{200b}omega\n".repeat(90);
            for wrap in [f32::INFINITY, 70.0] {
                for styled in [false,true] {
                    let mut job = LayoutJob::default();
                    job.wrap.max_width = wrap;
                    let ink = Color32::from_rgb(42,98,185);
                    let mut fmt = TextFormat { font_id: FontId::monospace(14.), color: ink, ..Default::default() };
                    if styled {
                        fmt.underline = egui::Stroke::new(1.0, Color32::YELLOW);
                        fmt.background = Color32::from_rgb(60,40,24);
                    }
                    job.append(&text,0.0,fmt);
                    for visual in [egui::Visuals::light(),egui::Visuals::dark()] {
                        let full = ui.fonts_mut(|f| f.layout_job(job.clone()));
                        let original = ui.fonts_mut(|f| f.layout_editor_metrics(job.clone()));
                        let [start,end] = [3,text.chars().count()-11];
                        for range in [
                            CCursorRange::two(CCursor::new(0), full.end()),
                            CCursorRange::two(CCursor::new(start),CCursor::new(end)),
                            CCursorRange::two(CCursor::new(end),CCursor::new(start)),
                            CCursorRange::two(CCursor::new(4),CCursor::new(11)),
                            CCursorRange::two(CCursor::new(1),CCursor::new(text.find('\n').map(|i| text[..i].chars().count()).unwrap()+1)),
                        ] {
                            let [lo,hi] = range.sorted_cursors();
                            let mut reference = full.clone();
                            paint_text_selection(&mut reference,&visual,&range,None);
                            let selection = PaintedSelection::new((
                                [full.layout_from_cursor(lo),full.layout_from_cursor(hi)],
                                visual.selection.stroke.color,visual.selection.bg_fill
                            ));
                            let mut clipped = original.clone();
                            ui.fonts_mut(|f| Galley::prepare_editor_meshes(&mut clipped,f,0.,64.));
                            let mut checked = 0;
                            for i in 0..reference.rows.len() {
                                let p = &clipped.rows[i];
                                let selected = selection.columns(i,p.char_count_excluding_newline().0)
                                    .map(|cols| (cols,selection));
                                if selected.is_none() {continue;}
                                let sampled = (p.visuals.mesh.vertices.is_empty())
                                    .then(|| ui.fonts_mut(|f| clipped.editor_row_for_sampling(i,f).unwrap()));
                                let row = sampled.as_deref().unwrap_or(&p.row);
                                for ((ch, x, advance, v),(rch,rx,radvance,rv)) in row.cell_metrics().take(MINI_COLUMNS)
                                    .zip(reference.rows[i].cell_metrics().take(MINI_COLUMNS))
                                {
                                    assert_eq!((ch,x,advance),(rch,rx,radvance));
                                    if ch.is_whitespace() {continue;}
                                    let expected = reference.rows[i].visuals.mesh.vertices.get(rv as usize)
                                        .map_or(ink, |v| v.color);
                                    assert_eq!(minimap_color(row,v as usize,selected.clone(),ink,None),expected,
                                        "row={i} ch={ch:?} styled={styled} wrap={wrap} range={range:?}");
                                    checked+=1;
                                }
                            }
                            assert!(checked>0);
                            if !styled {
                                assert!(original.num_indices==0);
                                assert!(!Arc::ptr_eq(&reference,&original));
                            }
                        }
                    }
                }
            }
        }).textures_delta.clear();
    }
    #[test]
    fn rich_deferred_exact_rows_tessellation_and_minimap() {
        use egui::epaint::{ClippedShape, Tessellator, text::{FontDefinitions, Fonts, TextOptions, ViewportKey}};
        use egui::epaint::text::cursor::CCursor;
        let options = TextOptions::default();
        let mut fonts = Fonts::new(options, FontDefinitions::default());
        fonts.begin_pass(options, ViewportKey::default());
        for dpi in [1.0, 1.25, 2.0] {
            let mut view = fonts.with_pixels_per_point(dpi);
            for width in [f32::INFINITY, 82.0] {
                for decorated in [false, true] {
                    let mut job = LayoutJob {
                        keep_trailing_whitespace: true,
                        wrap: egui::epaint::text::TextWrapping { max_width: width, ..Default::default() },
                        ..Default::default()
                    };
                    let mut fmt = TextFormat { font_id: FontId::monospace(14.0), line_height: Some(19.0), ..Default::default() };
                    // Different-color child paragraphs with identical geometry
                    // must never alias the old single-format compact cache.
                    fmt.color = Color32::WHITE;
                    job.append("same same same\n", 0.0, fmt.clone());
                    fmt.color = Color32::from_rgba_premultiplied(55, 82, 99, 128);
                    job.append("same same same\n", 0.0, fmt.clone());
                    for i in 0..16 {
                        fmt.color = Color32::from_rgb(42 + i, 95, 182);
                        job.append("ffi -> a\t日 e\u{301} ", 0.0, fmt.clone());
                        fmt.color = Color32::PLACEHOLDER;
                        fmt.extra_letter_spacing = 1.25;
                        job.append("🦀\u{200b} 한국어  ", 0.0, fmt.clone());
                        fmt.extra_letter_spacing = 0.0;
                        fmt.color = Color32::from_rgba_premultiplied(15, 20, 10, 0);
                        job.append("-> tail\n\n", 0.0, fmt.clone());
                    }
                    if decorated {
                        job.sections[1].format.italics = true;
                        job.sections[2].format.background = Color32::DARK_GRAY;
                        job.sections[2].format.underline = egui::Stroke::new(1.0, Color32::YELLOW);
                    }
                    let full = view.layout_job(job.clone());
                    // Existing plain and generic entry points remain eager
                    // for multisection jobs (including >1 MiB tabbed files).
                    assert!(Arc::ptr_eq(&view.layout_editor_metrics(job.clone()), &full));
                    let base = view.layout_rich_editor_metrics(job.clone());
                    if decorated {
                        assert!(Arc::ptr_eq(&base, &full)); // unsupported styles stay eager
                        continue;
                    }
                    assert_eq!(base.num_vertices, 0);
                    assert_eq!(base.num_indices, 0);
                    assert_eq!((base.rect, base.mesh_bounds, base.intrinsic_size(), base.end()),
                               (full.rect, full.mesh_bounds, full.intrinsic_size(), full.end()));
                    assert_eq!(base.rows.len(), full.rows.len());
                    for (i, (a, b)) in base.rows.iter().zip(&full.rows).enumerate() {
                        assert_eq!((a.pos, a.ends_with_newline, a.size, a.visuals.mesh_bounds),
                                   (b.pos, b.ends_with_newline, b.size, b.visuals.mesh_bounds));
                        assert_eq!(a.text(), b.text());
                        assert_eq!(a.cell_metrics().map(|(c,x,w,_)| (c,x.to_bits(),w.to_bits())).collect::<Vec<_>>(),
                                   b.cell_metrics().map(|(c,x,w,_)| (c,x.to_bits(),w.to_bits())).collect::<Vec<_>>());
                        let actual = base.editor_row_for_sampling(i, &mut view).unwrap();
                        assert_eq!(actual.visuals, b.visuals, "row={i} width={width} dpi={dpi}");
                        assert_eq!(actual.cell_metrics().collect::<Vec<_>>(), b.cell_metrics().collect::<Vec<_>>());
                        if let Some(colors) = a.rich_editor_sample_colors() {
                            assert_eq!(a.rich_editor_vertex_end(), Some(b.visuals.glyph_vertex_range.end));
                            assert_eq!(a.cell_metrics().collect::<Vec<_>>(), b.cell_metrics().collect::<Vec<_>>());
                            assert_eq!(colors.collect::<Vec<_>>(),
                                b.glyphs.iter().map(|g| b.visuals.mesh.vertices.get(g.first_vertex as usize).map(|v| v.color)).collect::<Vec<_>>());
                        }
                        assert!(actual.glyphs.iter().zip(&b.glyphs).all(|(x,y)| x.is_color == y.is_color));
                    }
                    for i in 0..=job.text.chars().count() {
                        let c = CCursor::new(i);
                        let rect = base.pos_from_cursor(c);
                        assert_eq!(rect, full.pos_from_cursor(c));
                        assert_eq!(base.cursor_from_pos(rect.center().to_vec2()), full.cursor_from_pos(rect.center().to_vec2()));
                    }
                    for top in [0.0, 22.0, base.size().y / 2.0, (base.size().y - 95.0).max(0.0)] {
                        let bottom = top + 95.0;
                        let mut clipped = base.clone();
                        Galley::prepare_editor_meshes(&mut clipped, &mut view, top, bottom);
                        let clip = Rect::from_min_max(pos2(-2.0, top), pos2(1000.0, bottom));
                        let make = |galley: Arc<Galley>| ClippedShape::new(clip,
                            egui::epaint::TextShape::new(pos2(0.0,0.0),galley,Color32::RED)
                        );
                        let draw = |galley| Tessellator::new(dpi, Default::default(), [2048,2048], Vec::new())
                            .tessellate_shapes(vec![make(galley)]);
                        let a = draw(full.clone());
                        let b = draw(clipped.clone());
                        assert_eq!(a.len(), b.len());
                        for (a,b) in a.iter().zip(&b) {
                            assert_eq!(a.clip_rect, b.clip_rect);
                            match (&a.primitive, &b.primitive) {
                                (egui::epaint::Primitive::Mesh(a), egui::epaint::Primitive::Mesh(b)) => {
                                    assert_eq!(a, b, "viewport top={top} width={width} dpi={dpi}");
                                }
                                _ => panic!("text unexpectedly generated a non-mesh primitive"),
                            }
                        }
                        for range in [
                            CCursorRange::two(CCursor::new(0), CCursor::new(0)),
                            CCursorRange::two(CCursor::new(0), full.end()),
                            CCursorRange::two(CCursor::new(19), CCursor::new(4)),
                            CCursorRange::two(CCursor::new(33), CCursor::new(job.text.chars().count()-5)),
                        ] {
                            let mut reference = full.clone();
                            let visuals = egui::Visuals::dark();
                            paint_text_selection(&mut reference,&visuals,&range,None);
                            let [lo,hi] = range.sorted_cursors();
                            let selection = (!range.is_empty()).then(|| PaintedSelection::new((
                                [full.layout_from_cursor(lo),full.layout_from_cursor(hi)],
                                visuals.selection.stroke.color,visuals.selection.bg_fill
                            )));
                            for (i,p) in clipped.rows.iter().enumerate() {
                                let selected = selection.and_then(|s| s.columns(i,p.char_count_excluding_newline().0)
                                    .map(|cols| (cols,s)));
                                let mut direct_colors = p.rich_editor_sample_colors();
                                let direct_end = p.rich_editor_vertex_end();
                                let row = &p.row;
                                for ((ch, x, advance, v), (rch,rx,radvance,rv)) in row.cell_metrics().take(MINI_COLUMNS)
                                    .zip(reference.rows[i].cell_metrics().take(MINI_COLUMNS))
                                {
                                    let direct = direct_colors.as_mut().zip(direct_end).map(|(colors,end)| (colors.next().flatten(),end));
                                    assert_eq!((ch,x,advance),(rch,rx,radvance));
                                    if ch.is_whitespace() { continue; }
                                    let expected = reference.rows[i].visuals.mesh.vertices.get(rv as usize)
                                        .map_or(Color32::GRAY, |v| v.color);
                                    let actual = minimap_color(row,v as usize,selected.clone(),Color32::GRAY,direct);
                                    assert_eq!(actual,expected,
                                        "minimap row={i} ch={ch:?} width={width} top={top} dpi={dpi} range={range:?}");
                                }
                            }
                        }
                    }
                    // Relayout the same job after a different paint viewport:
                    // remains canonical and shares exact immutable row data.
                    assert!(Arc::ptr_eq(&view.layout_rich_editor_metrics(job), &base));
                    assert_eq!(base.num_vertices, 0);
                }
            }
        }
    }

    #[test]
    fn rich_deferred_long_invisible_run_has_exact_vertex_samples() {
        let ctx = egui::Context::default();
        ctx.run_ui(Default::default(), |ui| {
            let mut job = LayoutJob::default();
            job.wrap.max_width = f32::INFINITY;
            let mut fmt = TextFormat { font_id: FontId::monospace(14.0), color: Color32::WHITE, ..Default::default() };
            job.append("word",0.0,fmt.clone());
            fmt.color = Color32::RED;
            job.append(&" \t\u{200b}".repeat(4096),0.0,fmt.clone());
            fmt.color = Color32::LIGHT_BLUE;
            job.append("end",0.0,fmt.clone());
            fmt.color = Color32::GREEN;
            job.append(&"\u{200b} ".repeat(4096),0.0,fmt);
            let eager = ui.fonts_mut(|f| f.layout_job(job.clone()));
            let deferred = ui.fonts_mut(|f| f.layout_rich_editor_metrics(job));
            assert_eq!(deferred.num_vertices, 0);
            let a = &eager.rows[0];
            let b = &deferred.rows[0];
            assert_eq!(a.cell_metrics().collect::<Vec<_>>(), b.cell_metrics().collect::<Vec<_>>());
            assert_eq!(b.rich_editor_vertex_end(),Some(a.visuals.glyph_vertex_range.end));
            assert_eq!(b.rich_editor_sample_colors().unwrap().collect::<Vec<_>>(),
                       a.glyphs.iter().map(|g| a.visuals.mesh.vertices.get(g.first_vertex as usize).map(|v| v.color)).collect::<Vec<_>>());
            assert_eq!(ui.fonts_mut(|f| deferred.editor_row_for_sampling(0,f).unwrap()).visuals,a.visuals);
        }).textures_delta.clear();
    }

}


#[cfg(test)]
#[test]
fn evening_review_real_minimap_mesh_matches_eager_for_rich_rows() {
    use egui::epaint::text::{LayoutJob, TextFormat, cursor::CCursor};
    use egui::text_selection::{CCursorRange, visuals::paint_text_selection};
    // This test invokes minimap() itself, not a separate reimplementation of
    // its loop. Tabs, spaces, zero-width and combining marks cross color runs.
    let render = |job:&LayoutJob, theme:&Theme, selected:bool, offset:f32, deferred:bool| {
        let ctx=egui::Context::default();
        let rect=Rect::from_min_size(pos2(10.,10.),vec2(84.,176.));
        let raw=egui::RawInput {screen_rect:Some(Rect::from_min_size(Pos2::ZERO,vec2(700.,400.))),..Default::default()};
        let mut output=ctx.run_ui(raw,|ui|{
            let full=ui.fonts_mut(|f| f.layout_job(job.clone()));
            let range=CCursorRange::two(CCursor::new(0),full.end());
            let visuals=if theme.dark {egui::Visuals::dark()} else {egui::Visuals::light()};
            let mut galley=if deferred { ui.fonts_mut(|f|f.layout_rich_editor_metrics(job.clone())) } else { full.clone() };
            let painted=if deferred {
                assert!(galley.rows.iter().any(|r|r.needs_rich_editor_sampling()));
                // Keep offscreen rich rows deferred, like the editor, while
                // materializing visible text in the current viewport.
                ui.fonts_mut(|f| Galley::prepare_editor_meshes(&mut galley,f,offset,offset+80.));
                selected.then(|| {
                    let [lo,hi]=range.sorted_cursors();
                    PaintedSelection::new(([full.layout_from_cursor(lo),full.layout_from_cursor(hi)],
                        visuals.selection.stroke.color,visuals.selection.bg_fill))
                })
            } else {
                if selected { paint_text_selection(&mut galley,&visuals,&range,None); }
                None
            };
            let scroll=Scroll{offset,view:80.,content:galley.size().y,folded:false};
            minimap(ui,rect,theme,&galley,scroll,19.0,8.0,&mut None,&[],painted);
        });
        // The test compares mesh geometry without a renderer to apply font textures.
        output.textures_delta.clear();
        let mesh=output.shapes.into_iter().find_map(|s| {
            if s.clip_rect==rect && let egui::Shape::Mesh(mesh)=s.shape { Some(mesh) } else { None }
        }).expect("actual minimap ink mesh");
        assert!(!mesh.vertices.is_empty());
        mesh
    };
    for wrap in [f32::INFINITY,85.] {
        let mut job=LayoutJob::default();
        job.wrap.max_width=wrap;
        let mut fmt=TextFormat { font_id:FontId::monospace(14.0),line_height:Some(19.0),color:Color32::GREEN,..Default::default() };
        for _ in 0..320 {
            fmt.color=Color32::GREEN;job.append("a\t 日 e\u{301} ",0.0,fmt.clone());
            fmt.color=Color32::from_rgb(190,70,120);job.append("🦀\u{200b} xyz \u{200b}\n\n",0.0,fmt.clone());
        }
        assert!(job.text.len()>=8192);
        for theme in [Theme::dark(),Theme::light()] {
            for selected in [false,true] {
                for offset in [0.,700.,4000.] {
                    assert_eq!(render(&job,&theme,selected,offset,false),
                               render(&job,&theme,selected,offset,true),
                               "wrap={wrap} selected={selected} offset={offset}");
                }
            }
        }
    }
}
