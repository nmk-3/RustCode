//! 本文に重ねる飾り: インデントガイド、空白の印、同じ語の強調、固定表示の見出し、右端の目印。
use std::ops::Range;

use eframe::egui::epaint::text::LayoutJob;
use eframe::egui::{
    self, Align2, Color32, FontId, Galley, Id, Mesh, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, pos2, vec2,
};

use super::analysis::{Analysis, indent_width};
use super::line_ops;
use super::ops::Sel;
use super::paint::Rows;
use crate::theme::Theme;

/// 描いたばかりの本文のうち、見えている範囲。
pub struct Page<'a> {
    pub galley: &'a Galley,
    pub rows: &'a Rows,
    pub origin: Pos2,
    pub clip: Rect,
    /// 見えている表示行。
    pub visible: Range<usize>,
}

impl Page<'_> {
    /// 見えている論理行(0 始まり、両端を含む)。
    fn lines(&self) -> Option<(usize, usize)> {
        let first = *self.rows.lines.get(self.visible.start)?;
        let last = *self.rows.lines.get(self.visible.end.checked_sub(1)?)?;
        Some((first, last))
    }

    /// 見えている文字の範囲。
    fn chars(&self) -> Range<usize> {
        let start = self.rows.start_of(self.visible.start);
        let end = self.visible.end.checked_sub(1).map_or(start, |last| {
            self.rows.start_of(last) + self.galley.rows[last].char_count_excluding_newline().0
        });
        start..end
    }

    pub fn rects(&self, range: Range<usize>, out: &mut Vec<Rect>) {
        out.clear();
        self.rows.range_rects(self.galley, self.origin, &self.visible, range, out);
    }
}

/// 字下げの深さを返す。空行は前後の行に合わせる。
fn depth(analysis: &Analysis, text: &str, line: usize, tab_size: usize, offside: bool) -> usize {
    let width = |l: usize| {
        let content = analysis.line(text, l);
        (!content.trim().is_empty()).then(|| indent_width(content, tab_size))
    };
    if let Some(w) = width(line) {
        return w;
    }
    let above = (0..line).rev().take(200).find_map(width).unwrap_or(0);
    let below = (line + 1..analysis.line_count()).take(200).find_map(width).unwrap_or(0);
    // 字下げで区切る言語では、ブロックの終わりの空行に線を伸ばさない。
    if offside || above < below { above.max(below).min(below) } else { above.max(below) }
}

/// カーソルのあるブロックの線: (桁, 行の範囲)。
fn active_guide(
    analysis: &Analysis,
    text: &str,
    caret_line: usize,
    tab_size: usize,
    offside: bool,
) -> Option<(usize, Range<usize>)> {
    let at = |l: usize| depth(analysis, text, l, tab_size, offside);
    let here = at(caret_line);
    let count = analysis.line_count();
    let opens = caret_line + 1 < count && at(caret_line + 1) > here;
    let (column, seed) = if opens {
        (here, caret_line + 1)
    } else if here > 0 {
        ((here - 1) / tab_size * tab_size, caret_line)
    } else {
        return None;
    };
    let mut start = seed;
    while start > 0 && seed - start < 2000 && at(start - 1) > column {
        start -= 1;
    }
    let mut end = seed + 1;
    while end < count && end - seed < 2000 && at(end) > column {
        end += 1;
    }
    Some((column, start..end))
}

#[allow(clippy::too_many_arguments)]
pub fn indent_guides(
    shapes: &mut Vec<Shape>,
    page: &Page,
    analysis: &Analysis,
    text: &str,
    tab_size: usize,
    offside: bool,
    caret_line: usize,
    char_width: f32,
    theme: &Theme,
) {
    if page.lines().is_none() { return; }
    let active = active_guide(analysis, text, caret_line, tab_size, offside);
    // Hidden rows may span thousands of logical lines in one small viewport.
    // Compute indentation only for the visible rows, reusing wrapped lines.
    let mut previous = None;
    for i in page.visible.clone() {
        if page.galley.rows[i].folded { continue; }
        let line = page.rows.lines[i];
        let width = if let Some((_,w)) = previous.filter(|(l,_)| *l == line) {
            w
        } else {
            let w = depth(analysis, text, line, tab_size, offside);
            previous = Some((line,w));
            w
        };
        let row = page.galley.rows[i].rect().translate(page.origin.to_vec2());
        for column in (0..width).step_by(tab_size.max(1)) {
            let x = (page.origin.x + page.galley.rows[i].pos.x + column as f32 * char_width).round() + 0.5;
            let current = active.as_ref().is_some_and(|(c, lines)| *c == column && lines.contains(&line));
            let color = if current { theme.indent_guide_active } else { theme.indent_guide };
            shapes.push(Shape::line_segment(
                [pos2(x, row.top()), pos2(x, row.bottom())],
                Stroke::new(1.0, color),
            ));
        }
    }
}

/// Snap only the paint marker, not the text cell. Mesh rectangles are
/// rasterized directly: a 1.8-point unsnapped square sometimes covers only
/// one device-pixel column, depending on its fractional center.
fn whitespace_dot(center: Pos2, pixels_per_point: f32) -> Rect {
    let size_px = (1.8 * pixels_per_point).round().max(1.0);
    let half_px = size_px * 0.5;
    let x = (center.x * pixels_per_point - half_px).round();
    let y = (center.y * pixels_per_point - half_px).round();
    Rect::from_min_max(
        pos2(x / pixels_per_point, y / pixels_per_point),
        pos2((x + size_px) / pixels_per_point, (y + size_px) / pixels_per_point),
    )
}

/// 空白の印。`all` でなければ選択範囲の中だけに付ける。全角空白は `wide` なら常に囲む。
pub fn whitespace(
    painter: &egui::Painter,
    page: &Page,
    theme: &Theme,
    selection: Range<usize>,
    all: bool,
    wide: bool,
) {
    let painter = painter.with_clip_rect(page.clip.intersect(painter.clip_rect()));
    let mut dots = Mesh::default();
    let pixels_per_point = painter.pixels_per_point();
    let stroke = Stroke::new(1.0, theme.whitespace);
    for i in page.visible.clone() {
        let row = &page.galley.rows[i];
        if row.folded { continue; }
        let start = page.rows.start_of(i);
        let origin = page.origin + vec2(row.pos.x, row.pos.y);
        let y = origin.y + row.size.y / 2.0;
        for (column, (ch, gx, _, _)) in row.cell_metrics().enumerate() {
            if !matches!(ch, ' ' | '\t' | '\u{3000}') {
                continue;
            }
            let x = origin.x + gx;
            let right = origin.x + row.x_offset(egui::epaint::text::CharIndex(column+1));
            if right < page.clip.left() {
                continue;
            }
            if x > page.clip.right() {
                break;
            }
            let marked = all || selection.contains(&(start + column));
            match ch {
                ' ' if marked => {
                    let center = pos2((x + right) / 2.0, y);
                    dots.add_colored_rect(whitespace_dot(center, pixels_per_point), theme.whitespace);
                }
                '\t' if marked => {
                    let (from, to) = (x + 2.0, (right - 2.0).max(x + 3.0));
                    painter.line_segment([pos2(from, y), pos2(to, y)], stroke);
                    painter.line(vec![pos2(to - 3.0, y - 3.0), pos2(to, y), pos2(to - 3.0, y + 3.0)], stroke);
                }
                '\u{3000}' if marked || wide => {
                    let rect = Rect::from_min_max(pos2(x + 1.5, y - 5.0), pos2(right - 1.5, y + 5.0));
                    painter.rect_stroke(rect, 2.0, stroke, StrokeKind::Inside);
                }
                _ => {}
            }
        }
    }
    painter.add(dots);
}

/// 選択した語、またはカーソルの下の語と同じ場所(文字の範囲)。
pub fn occurrences(page: &Page, analysis: &Analysis, text: &str, sel: Sel, focused: bool) -> Vec<Range<usize>> {
    let selected = !sel.is_empty();
    let (a, b) = if selected {
        (sel.min(), sel.max())
    } else if let Some(word) = focused.then(|| line_ops::word_at(text, sel.head)).flatten() {
        word
    } else {
        return Vec::new();
    };
    if b - a > 200 {
        return Vec::new();
    }
    let needle = &text[analysis.byte_of(text, a)..analysis.byte_of(text, b)];
    if needle.trim().is_empty() || needle.contains('\n') {
        return Vec::new();
    }
    let visible = page.chars();
    let (from, to) = (analysis.byte_of(text, visible.start), analysis.byte_of(text, visible.end));
    let length = b - a;
    let (mut byte, mut chars) = (from, visible.start);
    text[from..to]
        .match_indices(needle)
        .filter_map(|(at, _)| {
            let at = from + at;
            chars += text[byte..at].chars().count();
            byte = at;
            // カーソルの語は、ほかの語の一部なら数えない。
            let whole = selected
                || (!line_ops::continues_word(text[..at].chars().next_back(), needle.chars().next())
                    && !line_ops::continues_word(needle.chars().next_back(), text[at + needle.len()..].chars().next()));
            (whole && !(selected && chars == a)).then(|| chars..chars + length)
        })
        .collect()
}

/// 画面の上に固定する見出し行。押された行を返す。
pub struct Sticky<'a> {
    pub theme: &'a Theme,
    pub font: &'a FontId,
    pub line_height: f32,
    pub gutter: Rect,
    pub text: Rect,
    /// 本文の左端(横スクロールを反映した位置)。
    pub text_x: f32,
    pub salt: u64,
}

impl Sticky<'_> {
    pub fn show(&self, ui: &mut egui::Ui, lines: &[usize], job: impl Fn(usize) -> LayoutJob) -> Option<usize> {
        if lines.is_empty() {
            return None;
        }
        let height = lines.len() as f32 * self.line_height;
        let area = Rect::from_min_max(
            self.gutter.min,
            pos2(self.text.right(), self.gutter.top() + height),
        );
        let painter = ui.painter().with_clip_rect(area.expand2(vec2(0.0, 6.0)).intersect(ui.clip_rect()));
        painter.rect_filled(area, 0.0, self.theme.editor_bg);
        let mut clicked = None;
        for (i, &line) in lines.iter().enumerate() {
            let top = area.top() + i as f32 * self.line_height;
            let row = Rect::from_min_size(pos2(area.left(), top), vec2(area.width(), self.line_height));
            let response = ui.interact(row, Id::unique(("rustcode-sticky", self.salt, i)), Sense::click());
            if response.hovered() {
                painter.rect_filled(row, 0.0, self.theme.hover);
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if response.clicked() {
                clicked = Some(line);
            }
            painter.text(
                pos2(self.gutter.right() - 12.0, row.center().y),
                Align2::RIGHT_CENTER,
                line + 1,
                self.font.clone(),
                self.theme.line_number,
            );
            let galley = ui.fonts_mut(|f| f.layout_job(job(line)));
            let y = top + (self.line_height - galley.size().y) / 2.0;
            painter.with_clip_rect(self.text.intersect(painter.clip_rect())).galley(
                pos2(self.text_x, y),
                galley,
                self.theme.text,
            );
        }
        // 下の本文との境目と影。
        let bottom = area.bottom();
        painter.hline(area.x_range(), bottom, Stroke::new(1.0, self.theme.border));
        for step in 0..4 {
            let alpha = if self.theme.dark { 50 - step * 12 } else { 20 - step * 5 };
            let y = bottom + 1.5 + f32::from(step);
            painter.hline(area.x_range(), y, Stroke::new(1.0, Color32::from_black_alpha(alpha)));
        }
        clicked
    }
}

/// 右端の目印の列。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Lane {
    Left,
    Center,
    Right,
    Full,
}

pub struct Mark {
    /// 表示行の範囲。
    pub rows: Range<usize>,
    pub lane: Lane,
    pub color: Color32,
}

/// ファイル全体の目印を右端に描く。押した位置の表示行を返す。
pub fn overview_ruler(
    ui: &mut egui::Ui,
    rect: Rect,
    theme: &Theme,
    total_rows: usize,
    marks: &[Mark],
    salt: u64,
) -> Option<usize> {
    let response = ui.interact(rect, Id::unique(("rustcode-ruler", salt)), Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.vline(rect.left() + 0.5, rect.y_range(), Stroke::new(1.0, theme.border.gamma_multiply(0.6)));
    // 短いファイルで、目印が間延びしないようにする。
    let scale = (rect.height() / total_rows.max(1) as f32).min(4.0);
    let third = (rect.width() - 2.0) / 3.0;
    let mut mesh = Mesh::default();
    for mark in marks {
        let top = rect.top() + mark.rows.start as f32 * scale;
        let height = ((mark.rows.end - mark.rows.start) as f32 * scale).max(2.0);
        let (left, width) = match mark.lane {
            Lane::Left => (1.0, third),
            Lane::Center => (1.0 + third, third),
            Lane::Right => (1.0 + third * 2.0, third),
            Lane::Full => (1.0, third * 3.0),
        };
        let height = if mark.lane == Lane::Full { 2.0 } else { height };
        mesh.add_colored_rect(Rect::from_min_size(pos2(rect.left() + left, top), vec2(width, height)), mark.color);
    }
    painter.add(mesh);
    let pointer = response.interact_pointer_pos().filter(|_| response.is_pointer_button_down_on())?;
    let row = ((pointer.y - rect.top()) / scale).max(0.0) as usize;
    Some(row.min(total_rows.saturating_sub(1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whitespace_dots_have_equal_device_pixel_sizes() {
        for scale in [1.0, 1.25, 1.5, 2.0, 2.5] {
            let size = (1.8_f32 * scale).round().max(1.0);
            for x in [0.0, 0.1, 0.49, 0.5, 5.5, 17.25, 29.9, 41.75, -0.5] {
                for y in [0.0, 0.25, 0.5, 4.9, 14.1, -0.25] {
                    let center = pos2(x, y);
                    let rect = whitespace_dot(center, scale);
                    for edge in [rect.min.x, rect.min.y, rect.max.x, rect.max.y] {
                        let px = edge * scale;
                        assert!((px - px.round()).abs() < 0.0001);
                    }
                    assert!((rect.width() * scale - size).abs() < 0.0001);
                    assert!((rect.height() * scale - size).abs() < 0.0001);
                    assert!((rect.center().x - center.x).abs() * scale <= 0.5001);
                    assert!((rect.center().y - center.y).abs() * scale <= 0.5001);
                }
            }
        }
    }
}
