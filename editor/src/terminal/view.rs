//! 端末画面の描画と、文字の選択。
use eframe::egui::{
    self, Align2, Color32, FontId, Pos2, Rect, Stroke, StrokeKind, TextFormat, pos2, text::LayoutJob, vec2,
};

use super::colors;
use crate::theme::Theme;

/// 1 文字分の大きさ。
pub struct Metrics {
    pub font: FontId,
    pub cell: egui::Vec2,
}

impl Metrics {
    pub fn new(ui: &egui::Ui, size: f32) -> Self {
        let font = FontId::monospace(size);
        // 連続した文字を 1 度に描くので、実際の並びの幅から求める。
        let width = ui.painter().layout_no_wrap("M".repeat(100), font.clone(), Color32::WHITE).size().x / 100.0;
        let height = ui.fonts_mut(|f| f.row_height(&font)).ceil() + 1.0;
        Self { font, cell: vec2(width.max(1.0), height.max(1.0)) }
    }
}

/// ロックを短くするための、表示中の画面の写し。
pub struct Snapshot {
    pub rows: u16,
    pub cols: u16,
    /// 行優先。幅を広げる前の古い行には、右側のセルがない(None)。
    cells: Vec<Option<vt100::Cell>>,
    /// (行, 列)。スクロールバック表示中は画面外になることがある。
    cursor: (usize, u16),
    cursor_hidden: bool,
    /// 表示の先頭行が、全体(スクロールバック込み)の何行目か。
    pub top_line: usize,
    pub history_origin: usize,
    pub selection_revision: u64,
    /// 何行さかのぼって表示しているか。
    pub offset: usize,
    pub history: usize,
}

impl Snapshot {
    fn cell(&self, row: u16, col: u16) -> Option<&vt100::Cell> {
        self.cells.get(usize::from(row) * usize::from(self.cols) + usize::from(col))?.as_ref()
    }

    /// カーソルのある位置(画面内の場合)。
    pub fn cursor_cell(&self) -> Option<(u16, u16)> {
        (self.cursor.0 < usize::from(self.rows)).then_some((self.cursor.0 as u16, self.cursor.1))
    }
}

/// スクロールバックの行数。
pub fn history_len(screen: &mut vt100::Screen) -> usize {
    let offset = screen.scrollback();
    screen.set_scrollback(usize::MAX);
    let len = screen.scrollback();
    screen.set_scrollback(offset);
    len
}

pub fn snapshot(screen: &mut vt100::Screen) -> Snapshot {
    let history = history_len(screen);
    let offset = screen.scrollback();
    let (rows, cols) = screen.size();
    let mut cells = Vec::with_capacity(usize::from(rows) * usize::from(cols));
    for row in 0..rows {
        for col in 0..cols {
            cells.push(screen.cell(row, col).cloned());
        }
    }
    let (cursor_row, cursor_col) = screen.cursor_position();
    Snapshot {
        rows,
        cols,
        cells,
        cursor: (usize::from(cursor_row) + offset, cursor_col.min(cols.saturating_sub(1))),
        cursor_hidden: screen.hide_cursor(),
        top_line: screen.history_origin() + history - offset,
        history_origin: screen.history_origin(),
        selection_revision: screen.selection_revision(),
        offset,
        history,
    }
}

/// 選択の端。`line` はスクロールバックの先頭からの行、`col` は文字の境目。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Point {
    pub line: usize,
    pub col: u16,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Selection {
    pub anchor: Point,
    pub head: Point,
    pub revision: u64,
}

impl Selection {
    pub fn range(&self) -> (Point, Point) {
        (self.anchor.min(self.head), self.anchor.max(self.head))
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    fn valid_at(&self, revision: u64, origin: usize, lines: usize) -> bool {
        let (start, end) = self.range();
        self.revision == revision && start.line >= origin && end.line < origin.saturating_add(lines)
    }

    pub fn valid_for(&self, screen: &mut vt100::Screen) -> bool {
        let lines = history_len(screen) + usize::from(screen.size().0);
        self.valid_at(screen.selection_revision(), screen.history_origin(), lines)
    }

    pub fn valid_snapshot(&self, snapshot: &Snapshot) -> bool {
        self.valid_at(snapshot.selection_revision, snapshot.history_origin,
            snapshot.history + usize::from(snapshot.rows))
    }
}

/// 選択された文字列。折り返された行はつなげる。
pub fn selection_text(screen: &mut vt100::Screen, selection: Selection) -> String {
    if !selection.valid_for(screen) { return String::new(); }
    let (mut start, mut end) = selection.range();
    let origin = screen.history_origin();
    start.line -= origin;
    end.line -= origin;
    let history = history_len(screen);
    let original = screen.scrollback();
    let (rows, cols) = screen.size();
    let mut text = String::new();
    for line in start.line..=end.line {
        screen.set_scrollback(history.saturating_sub(line));
        let Some(row) = line.checked_sub(history - screen.scrollback()) else { break };
        if row >= usize::from(rows) {
            break;
        }
        let row = row as u16;
        let from = if line == start.line { start.col.min(cols) } else { 0 };
        let to = if line == end.line { end.col.min(cols) } else { cols };
        let wrapped = screen.row_wrapped(row);
        // Reflow leaves one unwritten default cell when the next wide glyph
        // cannot fit. Do not copy that packing gap as a space. A printed
        // space or styled blank is real content and must remain selectable.
        let default_gap = wrapped && to == cols && cols > 0
            && screen.cell(row, cols - 1).is_some_and(|cell| {
                !cell.has_contents() && !cell.is_wide() && !cell.is_wide_continuation()
                    && cell.fgcolor() == vt100::Color::Default && cell.bgcolor() == vt100::Color::Default
                    && !cell.bold() && !cell.dim() && !cell.italic() && !cell.underline() && !cell.inverse()
            });
        let packing_gap = default_gap && if row + 1 < rows {
            screen.cell(row + 1, 0).is_some_and(vt100::Cell::is_wide)
        } else if line < history {
            // A one-row history viewport has the next row just out of view.
            let offset = screen.scrollback();
            screen.set_scrollback(history - line - 1);
            let wide = screen.cell(0, 0).is_some_and(vt100::Cell::is_wide);
            screen.set_scrollback(offset);
            wide
        } else {
            false
        };
        let mut part = String::new();
        for col in from..to.saturating_sub(u16::from(packing_gap)) {
            let Some(cell) = screen.cell(row, col) else { continue };
            if cell.is_wide_continuation() {
                // 全角文字の右半分から選び始めた場合は、その文字を含める。
                if col == from
                    && let Some(left) = col.checked_sub(1).and_then(|c| screen.cell(row, c))
                {
                    part.push_str(left.contents());
                }
            } else if cell.has_contents() {
                part.push_str(cell.contents());
            } else {
                part.push(' ');
            }
        }
        if !wrapped && to == cols {
            part.truncate(part.trim_end_matches(' ').len());
        }
        text.push_str(&part);
        if line != end.line && !wrapped {
            text.push('\n');
        }
    }
    screen.set_scrollback(original);
    text
}

/// `col` を含む単語の範囲(ダブルクリック用)。
pub fn word_at(snap: &Snapshot, row: u16, col: u16) -> (u16, u16) {
    // 全角文字の右半分は、左半分の文字として調べる。
    let continuation = |c: u16| snap.cell(row, c).is_some_and(vt100::Cell::is_wide_continuation);
    let lead = |c: u16| if continuation(c) { c.saturating_sub(1) } else { c };
    let is_word = |c: u16| {
        snap.cell(row, lead(c)).is_some_and(|cell| {
            cell.contents().chars().next().is_some_and(|ch| {
                !ch.is_whitespace() && !"\"'`()[]{}<>,;|。、「」()".contains(ch)
            })
        })
    };
    if !is_word(col) {
        let start = lead(col);
        let width = if snap.cell(row, start).is_some_and(vt100::Cell::is_wide) { 2 } else { 1 };
        return (start, (start + width).min(snap.cols));
    }
    let start = (0..col).rev().find(|&c| !is_word(c)).map_or(0, |c| c + 1);
    let end = (col..snap.cols).find(|&c| !is_word(c)).unwrap_or(snap.cols);
    (start, end)
}

/// セルの前景色と背景色(背景が既定なら None)。
fn cell_colors(cell: &vt100::Cell, theme: &Theme) -> (Color32, Option<Color32>) {
    let fg = colors::resolve(cell.fgcolor(), cell.bold(), theme.text, theme.dark);
    let bg = match cell.bgcolor() {
        vt100::Color::Default => None,
        color => Some(colors::resolve(color, false, theme.panel_bg, theme.dark)),
    };
    let (mut fg, bg) =
        if cell.inverse() { (bg.unwrap_or(theme.panel_bg), Some(fg)) } else { (fg, bg) };
    if cell.dim() {
        fg = fg.gamma_multiply(0.65);
    }
    (fg, bg)
}

#[derive(Clone, Copy, PartialEq)]
struct Style {
    color: Color32,
    bold: bool,
    italic: bool,
    underline: bool,
}

fn draw_text(painter: &egui::Painter, at: Pos2, width: f32, centered: bool, text: &str, font: &FontId, style: Style) {
    let mut format = TextFormat { font_id: font.clone(), color: style.color, ..Default::default() };
    format.italics = style.italic;
    let galley = painter.layout_job(LayoutJob::single_section(text.to_owned(), format));
    let at = if centered { at + vec2((width - galley.size().x) / 2.0, 0.0) } else { at };
    if style.bold {
        // 太字フォントはないので、少しずらして重ねる。
        painter.galley(at + vec2(0.6, 0.0), galley.clone(), style.color);
    }
    painter.galley(at, galley, style.color);
}

pub struct PaintOptions<'a> {
    pub theme: &'a Theme,
    pub metrics: &'a Metrics,
    pub selection: Option<Selection>,
    pub focused: bool,
    /// IME で変換中の文字列。
    pub preedit: &'a str,
    pub active_range: Option<&'a std::ops::Range<usize>>,
}

/// 画面を描いて、カーソル位置の矩形(IME の候補ウィンドウ用)を返す。
pub fn paint(painter: &egui::Painter, area: Rect, snap: &Snapshot, options: &PaintOptions<'_>) -> Rect {
    let PaintOptions { theme, metrics, selection, focused, preedit, active_range } = *options;
    let cell = metrics.cell;
    let at = |row: u16, col: u16| area.min + vec2(f32::from(col) * cell.x, f32::from(row) * cell.y);

    // The final flush clears the row but retains its capacity for the next row.
    let mut text = String::new();
    for row in 0..snap.rows {
        // 背景は同じ色をまとめて塗る(すき間ができないように)。
        let mut run: Option<(u16, Color32)> = None;
        for col in 0..=snap.cols {
            let bg = snap.cell(row, col).filter(|_| col < snap.cols).and_then(|c| {
                if c.is_wide_continuation() {
                    run.map(|r| r.1)
                } else {
                    cell_colors(c, theme).1
                }
            });
            if run.map(|r| r.1) != bg {
                if let Some((start, color)) = run {
                    let end = at(row, col) + vec2(0.0, cell.y);
                    painter.rect_filled(Rect::from_min_max(at(row, start), end), 0.0, color);
                }
                run = bg.map(|color| (col, color));
            }
        }

        if let Some(selection) = selection.filter(|s| !s.is_empty() && s.valid_snapshot(snap)) {
            let (start, end) = selection.range();
            let line = snap.top_line + usize::from(row);
            if (start.line..=end.line).contains(&line) {
                let from = if line == start.line { start.col.min(snap.cols) } else { 0 };
                let to = if line == end.line { end.col.min(snap.cols) } else { snap.cols };
                if to > from {
                    let rect = Rect::from_min_max(at(row, from), at(row, to) + vec2(0.0, cell.y));
                    painter.rect_filled(rect, 0.0, theme.selection);
                }
            }
        }

        // 半角英数は同じ書式をまとめ、それ以外は 1 文字ずつ升目に合わせて描く。
        let mut text_start = 0;
        let mut text_style = None;
        let flush = |text: &mut String, start: u16, style: Option<Style>| {
            if let Some(style) = style {
                let width = cell.x * text.len() as f32;
                let visible = text.trim_end();
                if !visible.is_empty() {
                    draw_text(painter, at(row, start), width, false, visible, &metrics.font, style);
                }
                if style.underline {
                    let y = at(row, start).y + cell.y - 1.5;
                    let x = at(row, start).x;
                    painter.line_segment([pos2(x, y), pos2(x + width, y)], Stroke::new(1.0, style.color));
                }
            }
            text.clear();
        };
        for col in 0..snap.cols {
            let Some(c) = snap.cell(row, col) else { continue };
            if c.is_wide_continuation() {
                continue;
            }
            let style = Style {
                color: cell_colors(c, theme).0,
                bold: c.bold(),
                italic: c.italic(),
                underline: c.underline(),
            };
            let contents = c.contents();
            let simple = match contents.as_bytes() {
                [] => Some(' '),
                [b] if b.is_ascii_graphic() || *b == b' ' => Some(char::from(*b)),
                _ => None,
            };
            match simple {
                Some(ch) => {
                    if text_style != Some(style) {
                        flush(&mut text, text_start, text_style);
                        text_start = col;
                        text_style = Some(style);
                    }
                    text.push(ch);
                }
                None => {
                    flush(&mut text, text_start, text_style.take());
                    let width = cell.x * if c.is_wide() { 2.0 } else { 1.0 };
                    draw_text(painter, at(row, col), width, true, contents, &metrics.font, style);
                    if style.underline {
                        let (x, y) = (at(row, col).x, at(row, col).y + cell.y - 1.5);
                        painter.line_segment([pos2(x, y), pos2(x + width, y)], Stroke::new(1.0, style.color));
                    }
                }
            }
        }
        flush(&mut text, text_start, text_style);
    }

    // 変換中はシェルがカーソルを隠していても位置を使う。
    let (row, col) = snap.cursor_cell().unwrap_or((snap.rows.saturating_sub(1), 0));
    let under = snap.cell(row, col);
    let width = cell.x * if under.is_some_and(vt100::Cell::is_wide) { 2.0 } else { 1.0 };
    let mut cursor = Rect::from_min_size(at(row, col), vec2(width, cell.y));

    if !preedit.is_empty() {
        let galley = painter.layout_no_wrap(preedit.to_owned(), metrics.font.clone(), theme.text);
        let x = cursor.left().min(area.right() - galley.size().x).max(area.left());
        let rect = Rect::from_min_size(pos2(x, cursor.top()), vec2(galley.size().x, cell.y));
        painter.rect_filled(rect, 0.0, theme.line_highlight);
        painter.line_segment([rect.left_bottom(), rect.right_bottom()], Stroke::new(1.0, theme.text));
        let mut anchor = rect.right();
        if let Some(range) = active_range {
            let count = preedit.chars().count();
            let width_at = |index: usize| {
                let cursor = egui::text::CCursor::new(egui::epaint::text::CharIndex(index.min(count)));
                galley.pos_from_cursor(cursor).left()
            };
            let left = x + width_at(range.start);
            let right = x + width_at(range.end).max(width_at(range.start));
            painter.line_segment([pos2(left, rect.bottom()), pos2(right, rect.bottom())], Stroke::new(2.0, theme.accent));
            anchor = left;
        }
        painter.galley(rect.min, galley, theme.text);
        cursor = Rect::from_min_size(pos2(anchor.clamp(area.left(), area.right()), rect.top()), vec2(cell.x, cell.y));
    } else if !snap.cursor_hidden && snap.cursor_cell().is_some() {
        if focused {
            painter.rect_filled(cursor, 0.0, theme.text);
            if let Some(c) = under.filter(|c| c.has_contents()) {
                let style = Style { color: theme.panel_bg, bold: false, italic: false, underline: false };
                draw_text(painter, cursor.min, width, true, c.contents(), &metrics.font, style);
            }
        } else {
            painter.rect_stroke(cursor, 0.0, Stroke::new(1.0, theme.text_dim), StrokeKind::Inside);
        }
    }

    // 右端にスクロール位置を表示する。
    if snap.offset > 0 {
        let total = (snap.history + usize::from(snap.rows)) as f32;
        let height = (area.height() * f32::from(snap.rows) / total).max(12.0);
        let top = area.top() + (area.height() - height) * ((snap.top_line - snap.history_origin) as f32 / snap.history.max(1) as f32);
        let thumb = Rect::from_min_size(pos2(area.right() - 4.0, top), vec2(4.0, height));
        painter.rect_filled(thumb, 2.0, theme.text_dim.gamma_multiply(0.7));
        painter.text(
            pos2(area.right() - 8.0, area.top()),
            Align2::RIGHT_TOP,
            format!("↑{}", snap.offset),
            FontId::monospace(11.0),
            theme.text_dim,
        );
    }
    cursor
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(line: usize, col: u16) -> Point {
        Point { line, col }
    }

    #[test]
    fn selection_spans_history_wrapped_lines_and_wide_chars() {
        let mut parser = vt100::Parser::new(3, 10, 100);
        parser.process("日本語abc\r\n0123456789WRAP\r\nlast\r\n".as_bytes());
        let screen = parser.screen_mut();
        assert_eq!(history_len(screen), 2);
        let all = Selection { anchor: point(4, 10), head: point(0, 0), revision: screen.selection_revision() };
        assert_eq!(selection_text(screen, all), "日本語abc\n0123456789WRAP\nlast\n");
        // 全角の右半分(列 1)から選んでも文字は欠けない。
        let wide = Selection { anchor: point(0, 1), head: point(0, 4), revision: screen.selection_revision() };
        assert_eq!(selection_text(screen, wide), "日本");
        assert_eq!(screen.scrollback(), 0, "表示位置は変えない");
    }

    #[test]
    fn reflowed_history_rows_keep_snapshot_columns_and_selection() {
        let mut parser = vt100::Parser::new(2, 3, 10);
        parser.process(b"ab\r\ncd\r\nef");
        parser.screen_mut().set_size(2, 6);
        parser.screen_mut().set_scrollback(1);
        let snap = snapshot(parser.screen_mut());
        assert_eq!((snap.rows, snap.cols, snap.top_line, snap.offset), (2, 6, 0, 1));
        assert_eq!(snap.cells.len(), 12);
        for (row, expected) in [(0, ["a", "b"]), (1, ["c", "d"])] {
            for (col, ch) in expected.into_iter().enumerate() {
                assert_eq!(snap.cell(row, col as u16).map(vt100::Cell::contents), Some(ch));
            }
            for col in 2..6 {
                let cell = snap.cell(row, col).unwrap();
                assert!(!cell.has_contents());
                assert_eq!(cell.bgcolor(), vt100::Color::Default);
            }
        }
        let screen = parser.screen_mut();
        let all = Selection { anchor: point(0, 0), head: point(2, 2), revision: screen.selection_revision() };
        assert_eq!(selection_text(screen, all), "ab\ncd\nef");
        assert_eq!(screen.scrollback(), 1);
    }

    #[test]
    fn reflow_selection_omits_only_wide_packing_gap() {
        for (input, expected) in [
            ("abcd日本", "abcd日本"),
            ("abcd 日本", "abcd 日本"),
        ] {
            let mut parser = vt100::Parser::new(4, 10, 100);
            parser.process(input.as_bytes());
            parser.screen_mut().set_size(4, 5);
            let screen = parser.screen_mut();
            assert!(screen.row_wrapped(0));
            let all = Selection { anchor: point(0, 0), head: point(1, 4), revision: screen.selection_revision() };
            assert_eq!(selection_text(screen, all), expected);
            // A real printed space is kept; only the artificial gap vanishes.
            let suffix = Selection { anchor: point(0, 4), head: point(1, 4), revision: screen.selection_revision() };
            assert_eq!(selection_text(screen, suffix), &expected[4..]);
        }
    }

    #[test]
    fn selects_original_rows_after_history_eviction_and_expires_when_removed() {
        let mut parser = vt100::Parser::new(2, 10, 2);
        parser.process(b"a\r\nb\r\nc\r\nd");
        let screen = parser.screen_mut();
        assert_eq!(history_len(screen), 2);
        let selected = Selection {
            anchor: point(1, 0), head: point(1, 1), revision: screen.selection_revision(),
        };
        assert_eq!(selection_text(screen, selected), "b");
        parser.process(b"\r\ne");
        assert_eq!(parser.screen().history_origin(), 1);
        assert_eq!(selection_text(parser.screen_mut(), selected), "b");
        parser.process(b"\r\nf");
        assert!(!selected.valid_for(parser.screen_mut()));
        assert_eq!(selection_text(parser.screen_mut(), selected), "");
    }

    #[test]
    fn cell_insert_and_delete_invalidate_selection_coordinates() {
        for operation in [b"\x1b[1@".as_slice(), b"\x1b[1P"] {
            let mut parser = vt100::Parser::new(2, 10, 10);
            parser.process(b"abcdefgh\x1b[1;2H");
            let screen = parser.screen_mut();
            let selection = Selection { anchor: point(0, 2), head: point(0, 4), revision: screen.selection_revision() };
            assert_eq!(selection_text(screen, selection), "cd");
            parser.process(operation);
            assert!(!selection.valid_for(parser.screen_mut()));
            assert_eq!(selection_text(parser.screen_mut(), selection), "");
        }
    }

    #[test]
    fn natural_wide_wrap_is_one_logical_line() {
        let mut parser = vt100::Parser::new(4, 5, 10);
        parser.process("abcd日本".as_bytes());
        let screen = parser.screen_mut();
        let selected = Selection { anchor: point(0, 0), head: point(1, 4), revision: screen.selection_revision() };
        assert!(screen.row_wrapped(0));
        assert_eq!(selection_text(screen, selected), "abcd日本");
        screen.set_size(4, 10);
        assert_eq!(screen.contents(), "abcd日本");
    }

    #[test]
    fn snapshot_follows_scrollback_and_words() {
        let mut parser = vt100::Parser::new(3, 20, 100);
        parser.process("a\r\nb\r\nc\r\ncd src/main.rs".as_bytes());
        let snap = snapshot(parser.screen_mut());
        assert_eq!((snap.history, snap.top_line, snap.cursor_cell()), (1, 1, Some((2, 14))));
        assert_eq!(word_at(&snap, 2, 5), (3, 14));
        assert_eq!(word_at(&snap, 2, 2), (2, 3));
        parser.screen_mut().set_scrollback(1);
        let snap = snapshot(parser.screen_mut());
        assert_eq!((snap.top_line, snap.offset, snap.cursor_cell()), (0, 1, None));
    }
}
