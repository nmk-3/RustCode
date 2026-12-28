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
        if i > 0 && rows.lines[i - 1] == rows.lines[i] {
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
fn minimap_color(row: &Row, vertex: usize, selected: Option<(Range<usize>, PaintedSelection)>, fallback: Color32) -> Color32 {
    if let Some((cols, selection)) = selected {
        let vertex_of = |i: usize| row.glyphs.get(i).map_or(row.visuals.glyph_vertex_range.end, |g| g.first_vertex as usize);
        if !row.glyphs.is_empty() && (vertex_of(cols.start)..vertex_of(cols.end)).contains(&vertex) {
            return selection.foreground;
        }
        // The eager paint appends a background quad even on empty rows.
        // On already-painted rows the quad is already in the mesh.
        if vertex == row.visuals.mesh.vertices.len() {
            return selection.background;
        }
    }
    row.visuals.mesh.vertices.get(vertex).map_or(fallback, |v| v.color)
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
    let content = galley.rows.len() as f32 * MINI_ROW;
    let overflow = (content - rect.height()).max(0.0);
    let ratio = if max_scroll > 0.0 { (scroll.offset / max_scroll).clamp(0.0, 1.0) } else { 0.0 };
    let shift = ratio * overflow;
    let slider_top = scroll.offset / line_height * MINI_ROW - shift;
    let slider_height = (scroll.view / line_height * MINI_ROW).min(rect.height());

    let painter = ui.painter_at(rect);
    let first = (shift / MINI_ROW) as usize;
    let last = (first + (rect.height() / MINI_ROW) as usize + 2).min(galley.rows.len());
    let scale = 1.0 / char_width.max(1.0);
    let mut mesh = Mesh::default();
    for (rows, color) in highlights {
        let from = rows.start.max(first);
        let to = rows.end.min(last);
        if from < to {
            let top = rect.top() + from as f32 * MINI_ROW - shift;
            let bottom = rect.top() + to as f32 * MINI_ROW - shift;
            mesh.add_colored_rect(Rect::from_x_y_ranges(rect.x_range(), top..=bottom.max(top + MINI_ROW)), *color);
        }
    }
    let mut fallback_galley = None;
    for (i, row) in galley.rows.iter().enumerate().take(last).skip(first) {
        let y = rect.top() + i as f32 * MINI_ROW - shift;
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
        // Only selected minimap rows with skipped mesh work need a temporary
        // real row. The visible editor mesh and all unselected rows stay as is.
        let sampled = (selected.is_some() && row.char_count_excluding_newline().0 > 0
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
            if ch.is_whitespace() {
                flush(run.take());
                continue;
            }
            let color = minimap_color(metrics, first_vertex as usize, selected.clone(), theme.text).gamma_multiply(0.7);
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
    let slider = Rect::from_min_size(pos2(rect.left(), rect.top() + slider_top), vec2(rect.width(), slider_height));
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
    let held = *grab.get_or_insert_with(|| {
        let inside = y - slider_top;
        // つまみの外を押したときは、そこが中央になるように移動する。
        if (0.0..=slider_height).contains(&inside) { inside } else { slider_height / 2.0 }
    });
    // スクロール量 1 あたりのつまみの移動量。
    let step = MINI_ROW / line_height - if max_scroll > 0.0 { overflow / max_scroll } else { 0.0 };
    (step > 1e-4).then(|| ((y - held) / step).clamp(0.0, max_scroll))
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::epaint::text::{LayoutJob, TextFormat, cursor::CCursor};
    use egui::text_selection::{CCursorRange, visuals::paint_text_selection};
    use std::sync::Arc;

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
                                    assert_eq!(minimap_color(row,v as usize,selected.clone(),ink),expected,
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
}
