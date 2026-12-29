//! 本文に重ねる印: 診断の波線と行末のメッセージ。および、画面の位置と文字の対応。
use eframe::egui::epaint::text::CharIndex;
use eframe::egui::text::CCursor;
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Shape, Stroke, pos2, vec2};

use super::super::paint::Rows;
use super::IntelFrame;
use crate::lsp::{Diagnostic, Pos, Severity, severity_color};

/// 各行の先頭の文字位置。多くの診断の位置を一度に直すために使う。
pub(super) struct Lines {
    starts: Vec<usize>,
    length: usize,
}

impl Lines {
    pub fn new(text: &str) -> Self {
        let mut starts = vec![0];
        let mut length = 0;
        for c in text.chars() {
            length += 1;
            if c == '\n' {
                starts.push(length);
            }
        }
        Self { starts, length }
    }

    /// 1 始まりの行の末尾(改行の手前)。
    pub fn end(&self, line: usize) -> usize {
        let line = line.clamp(1, self.starts.len());
        self.starts.get(line).map_or(self.length, |next| next - 1)
    }

    pub fn index(&self, pos: Pos) -> usize {
        let line = pos.line.clamp(1, self.starts.len());
        // プラグインの指摘は、どんな列番号もあり得る。
        self.starts[line - 1].saturating_add(pos.col.saturating_sub(1)).min(self.end(line))
    }

    /// Exact character index for an edit, never clamp an invalid position.
    pub fn exact_index(&self, pos: Pos) -> Option<usize> {
        let start = *self.starts.get(pos.line.checked_sub(1)?)?;
        let index = start.checked_add(pos.col.checked_sub(1)?)?;
        (index <= self.end(pos.line)).then_some(index)
    }

    /// 診断の文字範囲。空なら 1 文字分に広げる。
    pub fn range(&self, diagnostic: &Diagnostic) -> (usize, usize) {
        let start = self.index(diagnostic.span.start);
        let end = self.index(diagnostic.span.end);
        (start, end.max(start + 1))
    }
}

/// 文字位置のキャレットの矩形(画面座標)。
pub(super) fn cursor_rect(frame: &IntelFrame, index: usize) -> Rect {
    frame.galley.pos_from_cursor(CCursor::new(index)).translate(frame.origin.to_vec2())
}

/// ポインターの下にある文字。行末より右などは None。
pub(super) fn char_at(frame: &IntelFrame, pointer: Pos2) -> Option<usize> {
    if !frame.clip.contains(pointer) {
        return None;
    }
    let local = pointer - frame.origin;
    let index = frame.galley.rows.partition_point(|r| r.max_y() <= local.y);
    let row = frame.galley.rows.get(index)?;
    if row.folded || local.y < row.min_y() {
        return None;
    }
    let x = local.x - row.pos.x;
    let column = row.cell_metrics().position(|(_, gx, w, _)| x >= gx && x < gx + w).or_else(|| {
        // 行末の診断の波線(幅 7)の上。
        let end = row.cell_metrics().last().map_or(0.0, |(_, gx, w, _)| gx + w);
        let line_end = row.ends_with_newline || index + 1 == frame.galley.rows.len();
        (line_end && x >= end && x < end + 7.0).then_some(row.char_count_excluding_newline().0)
    })?;
    Some(frame.rows.start_of(index) + column)
}

fn wave(painter: &egui::Painter, left: f32, right: f32, y: f32, color: Color32) {
    let mut points = Vec::new();
    let mut x = left;
    let mut up = false;
    while x < right {
        points.push(pos2(x, if up { y - 1.5 } else { y + 1.0 }));
        up = !up;
        x += 2.5;
    }
    points.push(pos2(right, if up { y - 1.5 } else { y + 1.0 }));
    painter.add(Shape::line(points, Stroke::new(1.0, color)));
}

fn dots(painter: &egui::Painter, left: f32, y: f32, color: Color32) {
    for i in 0..3 {
        painter.circle_filled(pos2(left + 2.0 + i as f32 * 3.5, y), 1.0, color);
    }
}

pub(super) fn squiggles(painter: &egui::Painter, frame: &IntelFrame, lines: &Lines) {
    let painter = painter.with_clip_rect(frame.clip.intersect(painter.clip_rect()));
    let visible = Rows::visible(frame.galley, frame.origin, frame.clip);
    let first = frame.rows.start_of(visible.start);
    let last = if visible.end < frame.galley.rows.len() {
        frame.rows.start_of(visible.end)
    } else {
        usize::MAX
    };
    let mut rects = Vec::new();
    // 重要なものを後から描いて、上に重ねる。
    let mut ordered: Vec<&Diagnostic> = frame.diagnostics.iter().collect();
    ordered.sort_by_key(|d| std::cmp::Reverse(d.severity));
    for diagnostic in ordered {
        let (start, end) = lines.range(diagnostic);
        if end < first || start > last {
            continue;
        }
        let color = severity_color(diagnostic.severity, frame.theme);
        rects.clear();
        frame.rows.range_rects(frame.galley, frame.origin, &visible, start..end, &mut rects);
        if rects.is_empty() && !frame.galley.rows.get(frame.rows.row_of(start)).is_some_and(|r| r.folded) {
            // 行末(改行やファイルの終わり)の診断。
            let caret = cursor_rect(frame, start);
            rects.push(Rect::from_min_size(caret.min, vec2(7.0, caret.height())));
        }
        for rect in &rects {
            match diagnostic.severity {
                Severity::Hint => {
                    // 使われていないコードは、薄い下線にする。
                    if diagnostic.unnecessary {
                        let y = rect.bottom() - 1.0;
                        let stroke = Stroke::new(1.0, color.gamma_multiply(0.7));
                        painter.add(Shape::dashed_line(
                            &[pos2(rect.left(), y), pos2(rect.right(), y)],
                            stroke,
                            3.0,
                            2.0,
                        ));
                    } else {
                        dots(&painter, rect.left(), rect.bottom() - 2.0, frame.theme.text_dim);
                    }
                }
                _ => wave(&painter, rect.left(), rect.right(), rect.bottom() - 1.5, color),
            }
        }
    }
}

/// カーソルのある行の末尾に、その行の診断を薄く出す。
pub(super) fn inline_message(
    painter: &egui::Painter,
    frame: &IntelFrame,
    lines: &Lines,
    line: usize,
) {
    let Some(diagnostic) = frame
        .diagnostics
        .iter()
        .filter(|d| d.span.start.line == line && d.severity <= Severity::Warning)
        .min_by_key(|d| d.severity)
    else {
        return;
    };
    let painter = painter.with_clip_rect(frame.clip.intersect(painter.clip_rect()));
    let end = lines.end(line);
    // 改行を含まない行の末尾。
    let caret = frame
        .galley
        .pos_from_cursor(CCursor { index: CharIndex(end), prefer_next_row: false })
        .translate(frame.origin.to_vec2());
    let color = severity_color(diagnostic.severity, frame.theme).gamma_multiply(0.75);
    let message = diagnostic.message.lines().next().unwrap_or("");
    let font = FontId::proportional((caret.height() / 1.4 - 2.0).max(9.0));
    // プラグインの行末の文字があれば、その後ろに出す。
    let x = frame
        .after
        .iter()
        .filter(|r| r.y_range().contains(caret.center().y))
        .fold(caret.right() + 28.0, |x, r| x.max(r.right() + 12.0));
    painter.text(pos2(x, caret.center().y), Align2::LEFT_CENTER, message, font, color);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_huge_column_stops_at_the_end_of_the_line() {
        let lines = Lines::new("ab\ncd\nef");
        assert_eq!(lines.index(Pos { line: 2, col: usize::MAX }), 5);
        assert_eq!(lines.index(Pos { line: usize::MAX, col: usize::MAX }), 8);
    }
}
