use crate::term::BufWrite as _;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_SELECTION_REVISION: AtomicU64 = AtomicU64::new(1);

fn next_selection_revision() -> u64 {
    NEXT_SELECTION_REVISION.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Debug)]
pub struct Grid {
    size: Size,
    pos: Pos,
    saved_pos: Pos,
    rows: Vec<crate::row::Row>,
    scroll_top: u16,
    scroll_bottom: u16,
    origin_mode: bool,
    saved_origin_mode: bool,
    scrollback: std::collections::VecDeque<crate::row::Row>,
    scrollback_len: usize,
    scrollback_offset: usize,
    // Numbering is stable when full-screen output moves into history.
    // Coordinate-invalidating edits instead change the selection revision.
    history_origin: usize,
    selection_revision: u64,
}

// Bounded streaming reflow accumulator. Rows are numbered absolutely even
// after the oldest retained rows have been discarded.
struct ReflowRows {
    cols: u16,
    row: crate::row::Row,
    col: u16,
    rows: std::collections::VecDeque<crate::row::Row>,
    capacity: usize,
    next_row: usize,
    keep_until: usize,
}

impl ReflowRows {
    fn new(cols: u16, capacity: usize) -> Self {
        Self { cols, row: crate::row::Row::new(cols), col: 0,
            rows: std::collections::VecDeque::new(), capacity,
            next_row: 0, keep_until: usize::MAX }
    }

    fn finish(&mut self, wrapped: bool) {
        self.row.wrap(wrapped);
        let row = std::mem::replace(&mut self.row, crate::row::Row::new(self.cols));
        if self.next_row < self.keep_until {
            if self.rows.len() == self.capacity {
                self.rows.pop_front();
            }
            self.rows.push_back(row);
        }
        self.next_row += 1;
        self.col = 0;
    }
}

impl Grid {
    pub fn new(size: Size, scrollback_len: usize) -> Self {
        Self {
            size,
            pos: Pos::default(),
            saved_pos: Pos::default(),
            rows: vec![],
            scroll_top: 0,
            scroll_bottom: size.rows - 1,
            origin_mode: false,
            saved_origin_mode: false,
            scrollback: std::collections::VecDeque::new(),
            scrollback_len,
            scrollback_offset: 0,
            history_origin: 0,
            selection_revision: next_selection_revision(),
        }
    }

    pub fn allocate_rows(&mut self) {
        if self.rows.is_empty() {
            self.rows.extend(
                std::iter::repeat_with(|| {
                    crate::row::Row::new(self.size.cols)
                })
                .take(usize::from(self.size.rows)),
            );
        }
    }

    fn new_row(&self) -> crate::row::Row {
        crate::row::Row::new(self.size.cols)
    }

    pub fn clear(&mut self) {
        self.invalidate_selection();
        self.pos = Pos::default();
        self.saved_pos = Pos::default();
        for row in self.drawing_rows_mut() {
            row.clear(crate::attrs::Attrs::default());
        }
        self.scroll_top = 0;
        self.scroll_bottom = self.size.rows - 1;
        self.origin_mode = false;
        self.saved_origin_mode = false;
    }

    pub fn size(&self) -> Size {
        self.size
    }

    pub fn set_size(&mut self, size: Size) {
        if self.size == size {
            return;
        }
        self.invalidate_selection();
        // The primary grid holds shell output. Reflow its scrollback and
        // active rows together; never replay PTY bytes or synthesize escapes.
        // Full-screen alternate buffers are cursor-addressed and resize by
        // clipping, as a normal terminal does when the application redraws.
        let full_bottom = self.scroll_bottom == self.size.rows - 1;
        if self.scrollback_len > 0 && size.cols != self.size.cols && size.cols >= 2 {
            self.reflow(size);
        } else {
            if self.scrollback_len > 0 && size.rows < self.size.rows && self.pos.row >= size.rows {
                let shift = usize::from(self.pos.row + 1 - size.rows);
                for row in self.rows.drain(..shift) {
                    self.scrollback.push_back(row);
                }
                while self.scrollback.len() > self.scrollback_len {
                    self.scrollback.pop_front();
                    self.history_origin = self.history_origin.saturating_add(1);
                }
                self.pos.row -= u16::try_from(shift).unwrap();
                self.saved_pos.row = self.saved_pos.row.saturating_sub(u16::try_from(shift).unwrap());
                if self.scrollback_offset > 0 {
                    self.scrollback_offset = (self.scrollback_offset + shift).min(self.scrollback.len());
                }
            }
            if size.cols != self.size.cols {
                for row in &mut self.rows {
                    if size.cols < row.cols() {
                        // Do not leave half of a wide grapheme in the grid.
                        row.truncate(size.cols);
                    } else {
                        row.resize(size.cols, crate::Cell::new());
                    }
                }
            }
            self.rows.resize_with(usize::from(size.rows), || crate::row::Row::new(size.cols));
            // In a clipped cursor-addressed buffer, a width change clamps
            // cursor columns to the visible edge; a height-only change
            // preserves the separate, genuine pending-wrap position.
            let max_col = if size.cols != self.size.cols {
                size.cols.saturating_sub(1)
            } else {
                size.cols
            };
            self.size = size;
            self.row_clamp_top(false);
            self.row_clamp_bottom(false);
            self.pos.col = self.pos.col.min(max_col);
            self.saved_pos.row = self.saved_pos.row.min(size.rows - 1);
            self.saved_pos.col = self.saved_pos.col.min(max_col);
        }
        if full_bottom || self.scroll_bottom >= size.rows {
            self.scroll_bottom = size.rows - 1;
        }
        if self.scroll_bottom < self.scroll_top {
            self.scroll_top = 0;
        }
    }

    fn reflow(&mut self, size: Size) {
        let history = self.scrollback.len();
        let active_anchor = history;
        let scroll_anchor = history.saturating_sub(self.scrollback_offset);
        let cursor_row = history + usize::from(self.pos.row);
        let saved_row = history + usize::from(self.saved_pos.row);
        let old_cursor = self.pos.col;
        let old_saved = self.saved_pos.col;
        let old_offset = self.scrollback_offset;
        let blank = crate::Cell::new();

        // Two screens beyond retained history are enough to hold the cursor
        // and any surviving rows below it, even if the old window was wider.
        let mut output = ReflowRows::new(size.cols, self.scrollback_len + usize::from(size.rows) * 2 + 1);
        let mut active_start = 0;
        let mut view_start = 0;
        let mut cursor = None;
        let mut saved = None;
        let mut input = std::mem::take(&mut self.scrollback)
            .into_iter()
            .chain(std::mem::take(&mut self.rows))
            .enumerate().peekable();
        while let Some((source_index, row)) = input.next() {
            if output.col == size.cols {
                output.finish(true);
            }
            if source_index == active_anchor {
                active_start = output.next_row;
            }
            if source_index == scroll_anchor {
                view_start = output.next_row;
            }
            let source_cols = row.cols();
            let mut end = if row.wrapped() {
                source_cols
            } else {
                (0..source_cols).rev().find(|&i| row.get(i).is_some_and(|cell| *cell != blank))
                    .map_or(0, |i| i + 1)
            };
            // A spare blank cell before a wrapped wide glyph is a packing
            // artifact, not an additional logical space.
            if row.wrapped() && end > 0 && row.get(end - 1) == Some(&blank)
                && input.peek().is_some_and(|(_, next)| next.get(0).is_some_and(crate::Cell::is_wide))
            {
                end -= 1;
            }
            if source_index == cursor_row {
                end = end.max(old_cursor.min(source_cols));
            }
            if source_index == saved_row {
                end = end.max(old_saved.min(source_cols));
            }

            let mut i = 0;
            while i < end {
                let cell = row.get(i).unwrap();
                let wide = cell.is_wide() && i + 1 < source_cols
                    && row.get(i + 1).is_some_and(crate::Cell::is_wide_continuation);
                let width = if wide { 2 } else { 1 };
                if width > size.cols - output.col {
                    output.finish(true);
                }
                if source_index == cursor_row && old_cursor >= i && old_cursor < i + width {
                    cursor = Some((output.next_row, output.col + old_cursor - i));
                }
                if source_index == saved_row && old_saved >= i && old_saved < i + width {
                    saved = Some((output.next_row, output.col + old_saved - i));
                }
                // Copy already-rendered cells, including attributes and
                // combining characters. A malformed lone half is blanked.
                if !cell.is_wide_continuation() && (!cell.is_wide() || wide) {
                    *output.row.get_mut(output.col).unwrap() = cell.clone();
                    if wide {
                        *output.row.get_mut(output.col + 1).unwrap() = row.get(i + 1).unwrap().clone();
                    }
                }
                output.col += width;
                i += width;
            }
            if source_index == cursor_row && cursor.is_none() {
                cursor = Some((output.next_row, output.col));
            }
            if source_index == saved_row && saved.is_none() {
                saved = Some((output.next_row, output.col));
            }
            if let Some((cursor_line, _)) = cursor {
                // Cursor-addressed content beyond the resized screen is
                // clipped (never moved ahead of the cursor into history).
                output.keep_until = cursor_line + usize::from(size.rows) + 1;
            }
            if !row.wrapped() {
                output.finish(false);
            }
        }
        if output.col > 0 {
            output.finish(false);
        }
        let (cursor_line, cursor_col) = cursor.unwrap_or((active_start, 0));
        let start = active_start.max((cursor_line + 1).saturating_sub(usize::from(size.rows)));
        let history_start = start.saturating_sub(self.scrollback_len);
        let first = output.next_row.min(output.keep_until).saturating_sub(output.rows.len());
        for (index, row) in output.rows.into_iter().enumerate() {
            let absolute = first + index;
            if absolute >= history_start && absolute < start {
                self.scrollback.push_back(row);
            } else if absolute >= start && absolute < start + usize::from(size.rows) {
                self.rows.push(row);
            }
        }
        self.rows.resize_with(usize::from(size.rows), || crate::row::Row::new(size.cols));
        self.size = size;
        let to_pos = |(line, col): (usize, u16)| Pos {
            row: u16::try_from(line.saturating_sub(start).min(usize::from(size.rows - 1))).unwrap(),
            col: col.min(size.cols),
        };
        self.pos = to_pos((cursor_line, cursor_col));
        self.saved_pos = to_pos(saved.unwrap_or((start, 0)));
        self.scrollback_offset = if old_offset == 0 { 0 } else {
            start.saturating_sub(view_start).min(self.scrollback.len())
        };
    }

    pub fn pos(&self) -> Pos {
        self.pos
    }

    pub fn set_pos(&mut self, mut pos: Pos) {
        if self.origin_mode {
            pos.row = pos.row.saturating_add(self.scroll_top);
        }
        self.pos = pos;
        self.row_clamp_top(self.origin_mode);
        self.row_clamp_bottom(self.origin_mode);
        self.col_clamp();
    }

    pub fn save_cursor(&mut self) {
        self.saved_pos = self.pos;
        self.saved_origin_mode = self.origin_mode;
    }

    pub fn restore_cursor(&mut self) {
        self.pos = self.saved_pos;
        self.origin_mode = self.saved_origin_mode;
    }

    pub fn visible_rows(&self) -> impl Iterator<Item = &crate::row::Row> {
        let scrollback_len = self.scrollback.len();
        let rows_len = self.rows.len();
        self.scrollback
            .iter()
            .skip(scrollback_len - self.scrollback_offset)
            // when scrollback_offset > rows_len (e.g. rows = 3,
            // scrollback_len = 10, offset = 9) the skip(10 - 9)
            // will take 9 rows instead of 3. we need to set
            // the upper bound to rows_len (e.g. 3)
            .take(rows_len)
            // same for rows_len - scrollback_offset (e.g. 3 - 9).
            // it'll panic with overflow. we have to saturate the subtraction.
            .chain(
                self.rows
                    .iter()
                    .take(rows_len.saturating_sub(self.scrollback_offset)),
            )
    }

    pub fn drawing_rows(&self) -> impl Iterator<Item = &crate::row::Row> {
        self.rows.iter()
    }

    pub fn drawing_rows_mut(
        &mut self,
    ) -> impl Iterator<Item = &mut crate::row::Row> {
        self.rows.iter_mut()
    }

    pub fn visible_row(&self, row: u16) -> Option<&crate::row::Row> {
        self.visible_rows().nth(usize::from(row))
    }

    pub fn drawing_row(&self, row: u16) -> Option<&crate::row::Row> {
        self.drawing_rows().nth(usize::from(row))
    }

    pub fn drawing_row_mut(
        &mut self,
        row: u16,
    ) -> Option<&mut crate::row::Row> {
        self.drawing_rows_mut().nth(usize::from(row))
    }

    pub fn current_row_mut(&mut self) -> &mut crate::row::Row {
        self.drawing_row_mut(self.pos.row)
            // we assume self.pos.row is always valid
            .unwrap()
    }

    pub fn visible_cell(&self, pos: Pos) -> Option<&crate::Cell> {
        self.visible_row(pos.row).and_then(|r| r.get(pos.col))
    }

    pub fn drawing_cell(&self, pos: Pos) -> Option<&crate::Cell> {
        self.drawing_row(pos.row).and_then(|r| r.get(pos.col))
    }

    pub fn drawing_cell_mut(&mut self, pos: Pos) -> Option<&mut crate::Cell> {
        self.drawing_row_mut(pos.row)
            .and_then(|r| r.get_mut(pos.col))
    }

    pub fn scrollback_len(&self) -> usize {
        self.scrollback_len
    }

    pub fn scrollback(&self) -> usize {
        self.scrollback_offset
    }

    pub fn set_scrollback(&mut self, rows: usize) {
        self.scrollback_offset = rows.min(self.scrollback.len());
    }

    pub fn history_origin(&self) -> usize {
        self.history_origin
    }

    pub fn selection_revision(&self) -> u64 {
        self.selection_revision
    }

    pub fn invalidate_selection(&mut self) {
        self.selection_revision = next_selection_revision();
    }

    pub fn clear_scrollback(&mut self) {
        self.history_origin = self.history_origin.saturating_add(self.scrollback.len());
        self.scrollback.clear();
        self.scrollback_offset = 0;
        self.invalidate_selection();
    }

    pub fn write_contents(&self, contents: &mut String) {
        let mut wrapping = false;
        for row in self.visible_rows() {
            row.write_contents(contents, 0, self.size.cols, wrapping);
            if !row.wrapped() {
                contents.push('\n');
            }
            wrapping = row.wrapped();
        }

        while contents.ends_with('\n') {
            contents.truncate(contents.len() - 1);
        }
    }

    pub fn write_contents_formatted(
        &self,
        contents: &mut Vec<u8>,
    ) -> crate::attrs::Attrs {
        crate::term::ClearAttrs.write_buf(contents);
        crate::term::ClearScreen.write_buf(contents);

        let mut prev_attrs = crate::attrs::Attrs::default();
        let mut prev_pos = Pos::default();
        let mut wrapping = false;
        for (i, row) in self.visible_rows().enumerate() {
            // we limit the number of cols to a u16 (see Size), so
            // visible_rows() can never return more rows than will fit
            let i = i.try_into().unwrap();
            let (new_pos, new_attrs) = row.write_contents_formatted(
                contents,
                0,
                self.size.cols,
                i,
                wrapping,
                Some(prev_pos),
                Some(prev_attrs),
            );
            prev_pos = new_pos;
            prev_attrs = new_attrs;
            wrapping = row.wrapped();
        }

        self.write_cursor_position_formatted(
            contents,
            Some(prev_pos),
            Some(prev_attrs),
        );

        prev_attrs
    }

    pub fn write_contents_diff(
        &self,
        contents: &mut Vec<u8>,
        prev: &Self,
        mut prev_attrs: crate::attrs::Attrs,
    ) -> crate::attrs::Attrs {
        let mut prev_pos = prev.pos;
        let mut wrapping = false;
        let mut prev_wrapping = false;
        for (i, (row, prev_row)) in
            self.visible_rows().zip(prev.visible_rows()).enumerate()
        {
            // we limit the number of cols to a u16 (see Size), so
            // visible_rows() can never return more rows than will fit
            let i = i.try_into().unwrap();
            let (new_pos, new_attrs) = row.write_contents_diff(
                contents,
                prev_row,
                0,
                self.size.cols,
                i,
                wrapping,
                prev_wrapping,
                prev_pos,
                prev_attrs,
            );
            prev_pos = new_pos;
            prev_attrs = new_attrs;
            wrapping = row.wrapped();
            prev_wrapping = prev_row.wrapped();
        }

        self.write_cursor_position_formatted(
            contents,
            Some(prev_pos),
            Some(prev_attrs),
        );

        prev_attrs
    }

    pub fn write_cursor_position_formatted(
        &self,
        contents: &mut Vec<u8>,
        prev_pos: Option<Pos>,
        prev_attrs: Option<crate::attrs::Attrs>,
    ) {
        let prev_attrs = prev_attrs.unwrap_or_default();
        // writing a character to the last column of a row doesn't wrap the
        // cursor immediately - it waits until the next character is actually
        // drawn. it is only possible for the cursor to have this kind of
        // position after drawing a character though, so if we end in this
        // position, we need to redraw the character at the end of the row.
        if prev_pos != Some(self.pos) && self.pos.col >= self.size.cols {
            let mut pos = Pos {
                row: self.pos.row,
                col: self.size.cols - 1,
            };
            if self
                .drawing_cell(pos)
                // we assume self.pos.row is always valid, and self.size.cols
                // - 1 is always a valid column
                .unwrap()
                .is_wide_continuation()
            {
                pos.col = self.size.cols - 2;
            }
            let cell =
                // we assume self.pos.row is always valid, and self.size.cols
                // - 2 must be a valid column because self.size.cols - 1 is
                // always valid and we just checked that the cell at
                // self.size.cols - 1 is a wide continuation character, which
                // means that the first half of the wide character must be
                // before it
                self.drawing_cell(pos).unwrap();
            if cell.has_contents() {
                if let Some(prev_pos) = prev_pos {
                    crate::term::MoveFromTo::new(prev_pos, pos)
                        .write_buf(contents);
                } else {
                    crate::term::MoveTo::new(pos).write_buf(contents);
                }
                cell.attrs().write_escape_code_diff(contents, &prev_attrs);
                contents.extend(cell.contents().as_bytes());
                prev_attrs.write_escape_code_diff(contents, cell.attrs());
            } else {
                // if the cell doesn't have contents, we can't have gotten
                // here by drawing a character in the last column. this means
                // that as far as i'm aware, we have to have reached here from
                // a newline when we were already after the end of an earlier
                // row. in the case where we are already after the end of an
                // earlier row, we can just write a few newlines, otherwise we
                // also need to do the same as above to get ourselves to after
                // the end of a row.
                let mut found = false;
                for i in (0..self.pos.row).rev() {
                    pos.row = i;
                    pos.col = self.size.cols - 1;
                    if self
                        .drawing_cell(pos)
                        // i is always less than self.pos.row, which we assume
                        // to be always valid, so it must also be valid.
                        // self.size.cols - 1 is always a valid col.
                        .unwrap()
                        .is_wide_continuation()
                    {
                        pos.col = self.size.cols - 2;
                    }
                    let cell = self
                        .drawing_cell(pos)
                        // i is always less than self.pos.row, which we assume
                        // to be always valid, so it must also be valid.
                        // self.size.cols - 2 is valid because self.size.cols
                        // - 1 is always valid, and col gets set to
                        // self.size.cols - 2 when the cell at self.size.cols
                        // - 1 is a wide continuation character, meaning that
                        // the first half of the wide character must be before
                        // it
                        .unwrap();
                    if cell.has_contents() {
                        if let Some(prev_pos) = prev_pos {
                            if prev_pos.row != i
                                || prev_pos.col < self.size.cols
                            {
                                crate::term::MoveFromTo::new(prev_pos, pos)
                                    .write_buf(contents);
                                cell.attrs().write_escape_code_diff(
                                    contents,
                                    &prev_attrs,
                                );
                                contents.extend(cell.contents().as_bytes());
                                prev_attrs.write_escape_code_diff(
                                    contents,
                                    cell.attrs(),
                                );
                            }
                        } else {
                            crate::term::MoveTo::new(pos).write_buf(contents);
                            cell.attrs().write_escape_code_diff(
                                contents,
                                &prev_attrs,
                            );
                            contents.extend(cell.contents().as_bytes());
                            prev_attrs.write_escape_code_diff(
                                contents,
                                cell.attrs(),
                            );
                        }
                        contents.extend(
                            "\n".repeat(usize::from(self.pos.row - i))
                                .as_bytes(),
                        );
                        found = true;
                        break;
                    }
                }

                // this can happen if you get the cursor off the end of a row,
                // and then do something to clear the end of the current row
                // without moving the cursor (IL, DL, ED, EL, etc). we know
                // there can't be something in the last column because we
                // would have caught that above, so it should be safe to
                // overwrite it.
                if !found {
                    pos = Pos {
                        row: self.pos.row,
                        col: self.size.cols - 1,
                    };
                    if let Some(prev_pos) = prev_pos {
                        crate::term::MoveFromTo::new(prev_pos, pos)
                            .write_buf(contents);
                    } else {
                        crate::term::MoveTo::new(pos).write_buf(contents);
                    }
                    contents.push(b' ');
                    // we know that the cell has no contents, but it still may
                    // have drawing attributes (background color, etc)
                    let end_cell = self
                        .drawing_cell(pos)
                        // we assume self.pos.row is always valid, and
                        // self.size.cols - 1 is always a valid column
                        .unwrap();
                    end_cell
                        .attrs()
                        .write_escape_code_diff(contents, &prev_attrs);
                    crate::term::SaveCursor.write_buf(contents);
                    crate::term::Backspace.write_buf(contents);
                    crate::term::EraseChar::new(1).write_buf(contents);
                    crate::term::RestoreCursor.write_buf(contents);
                    prev_attrs
                        .write_escape_code_diff(contents, end_cell.attrs());
                }
            }
        } else if let Some(prev_pos) = prev_pos {
            crate::term::MoveFromTo::new(prev_pos, self.pos)
                .write_buf(contents);
        } else {
            crate::term::MoveTo::new(self.pos).write_buf(contents);
        }
    }

    pub fn erase_all(&mut self, attrs: crate::attrs::Attrs) {
        self.invalidate_selection();
        for row in self.drawing_rows_mut() {
            row.clear(attrs);
        }
    }

    pub fn erase_all_forward(&mut self, attrs: crate::attrs::Attrs) {
        let pos = self.pos;
        for row in self.drawing_rows_mut().skip(usize::from(pos.row) + 1) {
            row.clear(attrs);
        }

        self.erase_row_forward(attrs);
    }

    pub fn erase_all_backward(&mut self, attrs: crate::attrs::Attrs) {
        let pos = self.pos;
        for row in self.drawing_rows_mut().take(usize::from(pos.row)) {
            row.clear(attrs);
        }

        self.erase_row_backward(attrs);
    }

    pub fn erase_row(&mut self, attrs: crate::attrs::Attrs) {
        self.current_row_mut().clear(attrs);
    }

    pub fn erase_row_forward(&mut self, attrs: crate::attrs::Attrs) {
        let size = self.size;
        let pos = self.pos;
        let row = self.current_row_mut();
        for col in pos.col..size.cols {
            row.erase(col, attrs);
        }
    }

    pub fn erase_row_backward(&mut self, attrs: crate::attrs::Attrs) {
        let size = self.size;
        let pos = self.pos;
        let row = self.current_row_mut();
        for col in 0..=pos.col.min(size.cols - 1) {
            row.erase(col, attrs);
        }
    }

    pub fn insert_cells(&mut self, count: u16) {
        let pos = self.pos;
        // Rotate within the existing row instead of inserting unbounded cells.
        let count = count.min(self.size.cols.saturating_sub(pos.col));
        if count != 0 {
            self.invalidate_selection();
            self.current_row_mut().insert_blank_cells(pos.col, count);
        }
    }

    pub fn delete_cells(&mut self, count: u16) {
        let size = self.size;
        let pos = self.pos;
        let count = count.min(size.cols.saturating_sub(pos.col));
        if count == 0 { return; }
        self.invalidate_selection();
        let row = self.current_row_mut();
        for _ in 0..count {
            row.remove(pos.col);
        }
        row.resize(size.cols, crate::Cell::new());
    }

    pub fn erase_cells(&mut self, count: u16, attrs: crate::attrs::Attrs) {
        let size = self.size;
        let pos = self.pos;
        let row = self.current_row_mut();
        for col in pos.col..((pos.col.saturating_add(count)).min(size.cols)) {
            row.erase(col, attrs);
        }
    }

    pub fn insert_lines(&mut self, count: u16) {
        if !self.in_scroll_region() { return; }
        let count = count.min(self.scroll_bottom - self.pos.row + 1);
        if count != 0 { self.invalidate_selection(); }
        for _ in 0..count {
            self.rows.remove(usize::from(self.scroll_bottom));
            self.rows.insert(usize::from(self.pos.row), self.new_row());
            // self.scroll_bottom is maintained to always be a valid row
            self.rows[usize::from(self.scroll_bottom)].wrap(false);
        }
    }

    pub fn delete_lines(&mut self, count: u16) {
        if !self.in_scroll_region() { return; }
        let count = count.min(self.scroll_bottom - self.pos.row + 1);
        if count != 0 { self.invalidate_selection(); }
        for _ in 0..count {
            self.rows
                .insert(usize::from(self.scroll_bottom) + 1, self.new_row());
            self.rows.remove(usize::from(self.pos.row));
        }
    }

    pub fn scroll_up(&mut self, count: u16) {
        let count = count.min(self.scroll_bottom - self.scroll_top + 1);
        if count != 0 && (self.scrollback_len == 0 || self.scroll_region_active()) {
            self.invalidate_selection();
        }
        for _ in 0..count {
            self.rows
                .insert(usize::from(self.scroll_bottom) + 1, self.new_row());
            let removed = self.rows.remove(usize::from(self.scroll_top));
            if self.scrollback_len > 0 && !self.scroll_region_active() {
                self.scrollback.push_back(removed);
                while self.scrollback.len() > self.scrollback_len {
                    self.scrollback.pop_front();
                    self.history_origin = self.history_origin.saturating_add(1);
                }
                if self.scrollback_offset > 0 {
                    self.scrollback_offset =
                        self.scrollback.len().min(self.scrollback_offset + 1);
                }
            }
        }
    }

    pub fn scroll_down(&mut self, count: u16) {
        let count = count.min(self.scroll_bottom - self.scroll_top + 1);
        if count != 0 { self.invalidate_selection(); }
        for _ in 0..count {
            self.rows.remove(usize::from(self.scroll_bottom));
            self.rows
                .insert(usize::from(self.scroll_top), self.new_row());
            // self.scroll_bottom is maintained to always be a valid row
            self.rows[usize::from(self.scroll_bottom)].wrap(false);
        }
    }

    pub fn set_scroll_region(&mut self, top: u16, bottom: u16) {
        let bottom = bottom.min(self.size().rows - 1);
        if top < bottom {
            self.scroll_top = top;
            self.scroll_bottom = bottom;
        } else {
            self.scroll_top = 0;
            self.scroll_bottom = self.size().rows - 1;
        }
        self.pos.row = self.scroll_top;
        self.pos.col = 0;
    }

    fn in_scroll_region(&self) -> bool {
        self.pos.row >= self.scroll_top && self.pos.row <= self.scroll_bottom
    }

    fn scroll_region_active(&self) -> bool {
        self.scroll_top != 0 || self.scroll_bottom != self.size.rows - 1
    }

    pub fn set_origin_mode(&mut self, mode: bool) {
        self.origin_mode = mode;
        self.set_pos(Pos { row: 0, col: 0 });
    }

    pub fn row_inc_clamp(&mut self, count: u16) {
        let in_scroll_region = self.in_scroll_region();
        self.pos.row = self.pos.row.saturating_add(count);
        self.row_clamp_bottom(in_scroll_region);
    }

    pub fn row_inc_scroll(&mut self, count: u16) -> u16 {
        let in_scroll_region = self.in_scroll_region();
        self.pos.row = self.pos.row.saturating_add(count);
        let lines = self.row_clamp_bottom(in_scroll_region);
        if in_scroll_region {
            self.scroll_up(lines);
            lines
        } else {
            0
        }
    }

    pub fn row_dec_clamp(&mut self, count: u16) {
        let in_scroll_region = self.in_scroll_region();
        self.pos.row = self.pos.row.saturating_sub(count);
        self.row_clamp_top(in_scroll_region);
    }

    pub fn row_dec_scroll(&mut self, count: u16) {
        let in_scroll_region = self.in_scroll_region();
        // need to account for clamping by both row_clamp_top and by
        // saturating_sub
        let extra_lines = count.saturating_sub(self.pos.row);
        self.pos.row = self.pos.row.saturating_sub(count);
        let lines = self.row_clamp_top(in_scroll_region);
        if in_scroll_region {
            self.scroll_down(lines.saturating_add(extra_lines));
        }
    }

    pub fn row_set(&mut self, i: u16) {
        self.pos.row = i;
        self.row_clamp();
    }

    pub fn col_inc(&mut self, count: u16) {
        self.pos.col = self.pos.col.saturating_add(count);
    }

    pub fn col_inc_clamp(&mut self, count: u16) {
        self.pos.col = self.pos.col.saturating_add(count);
        self.col_clamp();
    }

    pub fn col_dec(&mut self, count: u16) {
        self.pos.col = self.pos.col.saturating_sub(count);
    }

    pub fn col_tab(&mut self) {
        self.pos.col -= self.pos.col % 8;
        self.pos.col += 8;
        self.col_clamp();
    }

    pub fn col_set(&mut self, i: u16) {
        self.pos.col = i;
        self.col_clamp();
    }

    pub fn col_wrap(&mut self, width: u16, wrap: bool) {
        if self.pos.col > self.size.cols - width {
            let prev_pos = self.pos;
            self.pos.col = 0;
            let scrolled = self.row_inc_scroll(1);
            let new_pos = self.pos;
            if let Some(row) = prev_pos.row.checked_sub(scrolled) {
                self.drawing_row_mut(row)
                    .unwrap()
                    .wrap(wrap && row + 1 == new_pos.row);
            } else if scrolled != 0 && self.scrollback_len > 0 && !self.scroll_region_active() {
                // The old row in a one-row primary viewport has moved into history.
                if let Some(row) = self.scrollback.back_mut() { row.wrap(wrap); }
            }
        }
    }

    fn row_clamp_top(&mut self, limit_to_scroll_region: bool) -> u16 {
        if limit_to_scroll_region && self.pos.row < self.scroll_top {
            let rows = self.scroll_top - self.pos.row;
            self.pos.row = self.scroll_top;
            rows
        } else {
            0
        }
    }

    fn row_clamp_bottom(&mut self, limit_to_scroll_region: bool) -> u16 {
        let bottom = if limit_to_scroll_region {
            self.scroll_bottom
        } else {
            self.size.rows - 1
        };
        if self.pos.row > bottom {
            let rows = self.pos.row - bottom;
            self.pos.row = bottom;
            rows
        } else {
            0
        }
    }

    fn row_clamp(&mut self) {
        if self.pos.row > self.size.rows - 1 {
            self.pos.row = self.size.rows - 1;
        }
    }

    fn col_clamp(&mut self) {
        if self.pos.col > self.size.cols - 1 {
            self.pos.col = self.size.cols - 1;
        }
    }
}

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct Size {
    pub rows: u16,
    pub cols: u16,
}

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct Pos {
    pub row: u16,
    pub col: u16,
}
