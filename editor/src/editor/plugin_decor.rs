//! プラグインの飾り(`editor.setDecorations`)の描画(担当: UI)。
//!
//! `highlight` `underline` `line` は文字の下に、`gutter` は行番号の列に、`after` は行末に描く。
//! `hover` は、その場所にポインターを置くと吹き出しで出る。
use std::ops::Range;
use std::rc::Rc;

use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Shape, pos2, vec2};

use super::analysis::Analysis;
use super::decor::{Lane, Mark, Page};
use crate::plugin::contrib::{Decoration, DecorationKind};
use crate::theme::Theme;
use crate::ui::plugin_widgets::color;

/// 吹き出しに重ねて出す文章の数。
const MAX_HOVERS: usize = 5;

/// 飾り 1 つの、本文の中の場所。
pub(super) struct Placed<'a> {
    pub decoration: &'a Decoration,
    /// 論理行(0 始まり、両端を含む)。
    pub lines: (usize, usize),
    /// 文字の範囲。
    pub chars: Range<usize>,
}

/// 行と列(1 始まり)を、本文の中の場所にする。本文の外の行は None。
pub(super) fn place<'a>(analysis: &Analysis, text: &str, decoration: &'a Decoration) -> Option<Placed<'a>> {
    let count = analysis.line_count();
    let first = decoration.line.max(1) - 1;
    if first >= count {
        return None;
    }
    let last = match decoration.end_line {
        0 => first,
        end => (end - 1).clamp(first, count - 1),
    };
    let length = |line: usize| analysis.line(text, line).trim_end_matches(['\r', '\n']).chars().count();
    let start = analysis.line_start(first) + (decoration.col.max(1) - 1).min(length(first));
    let end = analysis.line_start(last)
        + match decoration.end_col {
            0 => length(last),
            col => (col - 1).min(length(last)),
        };
    Some(Placed { decoration, lines: (first, last), chars: start..end.max(start + 1) })
}

fn color_of(theme: &Theme, decoration: &Decoration) -> Color32 {
    color(theme, &decoration.color).unwrap_or(theme.accent)
}

/// 画面に見える飾り。
pub(super) fn visible<'a>(
    page: &Page,
    analysis: &Analysis,
    text: &str,
    lists: &'a [Rc<Vec<Decoration>>],
) -> Vec<Placed<'a>> {
    if lists.is_empty() || page.visible.is_empty() {
        return Vec::new();
    }
    let first = page.rows.lines.get(page.visible.start).copied().unwrap_or(0);
    let last = page.rows.lines.get(page.visible.end - 1).copied().unwrap_or(first);
    lists
        .iter()
        .flat_map(|list| list.iter())
        // 画面の外のものは、位置を調べる前に除く。
        .filter(|d| d.line.max(1) - 1 <= last && d.end_line.max(d.line).max(1) > first)
        .filter_map(|d| place(analysis, text, d))
        .collect()
}

/// 論理行の範囲にあたる、見えている表示行の矩形(横は本文の幅いっぱい)。
fn line_rects<'p, 'a>(page: &'p Page<'a>, lines: (usize, usize)) -> impl Iterator<Item = Rect> + use<'p, 'a> {
    page.visible
        .clone()
        .filter(move |&i| !page.galley.rows[i].folded && (lines.0..=lines.1).contains(&page.rows.lines[i]))
        .map(|i| {
            let row = page.galley.rows[i].rect().translate(page.origin.to_vec2());
            Rect::from_x_y_ranges(page.clip.x_range(), row.y_range())
        })
}

/// 本文の下に描くものを `shapes` に足す。
pub(super) fn background(shapes: &mut Vec<Shape>, page: &Page, theme: &Theme, placed: &[Placed]) {
    let mut rects = Vec::new();
    for item in placed {
        let color = color_of(theme, item.decoration);
        match item.decoration.kind {
            DecorationKind::Line => {
                let fill = color.gamma_multiply(0.16);
                shapes.extend(line_rects(page, item.lines).map(|r| Shape::rect_filled(r, 0.0, fill)));
            }
            DecorationKind::Highlight => {
                page.rects(item.chars.clone(), &mut rects);
                let fill = color.gamma_multiply(0.3);
                shapes.extend(rects.iter().map(|&r| Shape::rect_filled(r, 2.0, fill)));
            }
            DecorationKind::Underline => {
                page.rects(item.chars.clone(), &mut rects);
                shapes.extend(rects.iter().map(|r| {
                    let line = Rect::from_min_max(pos2(r.left(), r.bottom() - 2.0), r.max);
                    Shape::rect_filled(line, 0.0, color)
                }));
            }
            DecorationKind::Gutter | DecorationKind::After => {}
        }
    }
}

/// その論理行の、最初(`last` なら最後)の表示行の矩形。
fn row_of_line(page: &Page, line: usize, last: bool) -> Option<Rect> {
    let mut rows = page.visible.clone().filter(|&i| !page.galley.rows[i].folded && page.rows.lines[i] == line);
    let row = if last { rows.next_back() } else { rows.next() }?;
    // 折り返した行の途中が画面の端にある場合は、最初や最後の行ではない。
    let outer = if last { row + 1 } else { row.wrapping_sub(1) };
    if page.rows.lines.get(outer) == Some(&line) {
        return None;
    }
    Some(page.galley.rows[row].rect().translate(page.origin.to_vec2()))
}

/// 行番号の横の印と、行末の文字を描き、吹き出しを出す場所と行末の文字の範囲を返す。
pub(super) fn overlay(
    painter: &egui::Painter,
    gutter: Rect,
    page: &Page,
    theme: &Theme,
    font_size: f32,
    placed: &[Placed],
) -> (Vec<(Rect, String)>, Vec<Rect>) {
    let mut hovers = Vec::new();
    let mut after = Vec::new();
    let mut rects = Vec::new();
    let marks = painter.with_clip_rect(gutter.intersect(painter.clip_rect()));
    let text = painter.with_clip_rect(page.clip.intersect(painter.clip_rect()));
    // 同じ行の行末の文字は、横に並べる。
    let mut ends = std::collections::HashMap::new();
    for item in placed {
        let decoration = item.decoration;
        let hover = |rect: Rect, out: &mut Vec<(Rect, String)>| {
            if !decoration.hover.is_empty() {
                out.push((rect, decoration.hover.clone()));
            }
        };
        match decoration.kind {
            DecorationKind::Gutter => {
                let Some(row) = row_of_line(page, item.lines.0, false) else { continue };
                let center = pos2(gutter.left() + 9.0, row.center().y);
                marks.circle_filled(center, 3.5, color_of(theme, decoration));
                hover(Rect::from_center_size(center, vec2(14.0, row.height())), &mut hovers);
            }
            DecorationKind::After => {
                let Some(row) = row_of_line(page, item.lines.0, true) else { continue };
                let x = ends.entry(item.lines.0).or_insert(row.right() + 16.0);
                let line: String = decoration.text.lines().next().unwrap_or("").chars().take(200).collect();
                let color = color(theme, &decoration.color).unwrap_or(theme.text_dim);
                let font = FontId::proportional(font_size * 0.9);
                let drawn = text.text(pos2(*x, row.center().y), Align2::LEFT_CENTER, line, font, color);
                *x = drawn.right() + 12.0;
                after.push(drawn);
                hover(drawn, &mut hovers);
            }
            DecorationKind::Line => {
                line_rects(page, item.lines).for_each(|r| hover(r, &mut hovers));
            }
            DecorationKind::Highlight | DecorationKind::Underline => {
                page.rects(item.chars.clone(), &mut rects);
                rects.iter().for_each(|&r| hover(r, &mut hovers));
            }
        }
    }
    (hovers, after)
}

/// ポインターの下の吹き出しを出す。
pub(super) fn tooltip(ui: &egui::Ui, id: egui::Id, pointer: Option<Pos2>, hovers: &[(Rect, String)]) {
    let Some(pointer) = pointer else { return };
    let mut texts: Vec<&str> = Vec::new();
    for (rect, text) in hovers {
        if rect.contains(pointer) && !texts.contains(&text.as_str()) && texts.len() < MAX_HOVERS {
            texts.push(text);
        }
    }
    if texts.is_empty() {
        return;
    }
    egui::Tooltip::always_open(ui.ctx().clone(), ui.layer_id(), id, egui::PopupAnchor::Pointer).show(|ui| {
        for text in texts {
            ui.label(text.chars().take(2_000).collect::<String>());
        }
    });
}

/// 右端の目印(行の飾りと行番号の印)。
pub(super) fn ruler_marks(
    analysis: &Analysis,
    text: &str,
    theme: &Theme,
    lists: &[Rc<Vec<Decoration>>],
    row_of: impl Fn(usize) -> usize,
    out: &mut Vec<Mark>,
) {
    let marked = lists
        .iter()
        .flat_map(|list| list.iter())
        .filter(|d| matches!(d.kind, DecorationKind::Line | DecorationKind::Gutter));
    for decoration in marked.take(2_000) {
        if let Some(item) = place(analysis, text, decoration) {
            let first = row_of(analysis.line_start(item.lines.0));
            let last = row_of(analysis.line_start(item.lines.1));
            out.push(Mark { rows: first..last + 1, lane: Lane::Left, color: color_of(theme, decoration) });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::analysis::Lang;

    #[test]
    fn lines_and_columns_are_counted_in_characters() {
        let text = "あいう\nabc\n";
        let analysis = Analysis::new(text, Lang::for_key("txt"));
        let at = |line, col, end_line, end_col| {
            let decoration = Decoration { line, col, end_line, end_col, ..Default::default() };
            place(&analysis, text, &decoration).map(|p| (p.lines, p.chars))
        };
        assert_eq!(at(1, 2, 0, 3), Some(((0, 0), 1..2)));
        // 列を省くと行全体、本文の外の列は行末に丸める。
        assert_eq!(at(2, 0, 0, 0), Some(((1, 1), 4..7)));
        assert_eq!(at(1, 99, 2, 99), Some(((0, 1), 3..7)));
        assert_eq!(at(99, 1, 0, 0), None);
    }
}
