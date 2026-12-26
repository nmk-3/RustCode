//! A render budget, not a file-size or save policy. Epaint culls text by whole
//! visual rows, so even horizontally clipped text can produce an enormous mesh.
//! Wrapping cannot safely bound a row of zero-width/combining glyphs.
use std::any::TypeId;
use std::ops::Range;

use eframe::egui::{TextBuffer, epaint::text::CharIndex};

use super::ops::byte_of;

// At the audited ~80 bytes per visible ASCII glyph, 256 KiB is ~20 MiB
// of vertex data per editor, with ample room for two panes and decoration.
// This conservative input bound is not a device-specific GPU memory guarantee.
const MAX_VISIBLE_BYTES: usize = 256 * 1024;
// A normal loaded file (8 MiB) can expand under UTF-8 decoding.
const MAX_TEXT_BYTES: usize = crate::document::MAX_FILE_BYTES as usize * 3;

pub(super) fn visible_rows(height: f32, line_height: f32) -> usize {
    if !height.is_finite() || !line_height.is_finite() || line_height <= 0.0 {
        return usize::MAX;
    }
    // Allow extra partly visible rows and egui's clip margin.
    ((height.max(0.0) / line_height).ceil() as usize).saturating_add(4)
}

fn safe_window(text: &str, rows: usize) -> bool {
    if text.len() <= MAX_VISIBLE_BYTES {
        return true;
    }
    let mut trailing = text.split_inclusive('\n');
    let mut bytes = 0;
    for (i, line) in text.split_inclusive('\n').enumerate() {
        bytes += line.len();
        if i >= rows {
            bytes -= trailing.next().expect("same line iterator").len();
        }
        if bytes > MAX_VISIBLE_BYTES {
            return false;
        }
    }
    true
}

fn safe(text: &str, rows: usize) -> bool {
    text.len() <= MAX_TEXT_BYTES && safe_window(text, rows.max(1))
}

// Only windows touching changed logical lines can become oversized after
// editing a previously safe buffer. Scan their neighbors without allocating.
fn affected_safe(text: &str, rows: usize, start: usize, end: usize) -> bool {
    if text.len() > MAX_TEXT_BYTES { return false; }
    if text.len() <= MAX_VISIBLE_BYTES { return true; }
    let rows = rows.max(1);
    let before = text[..start].rmatch_indices('\n').nth(rows - 1)
        .map_or(0, |(i, _)| i + 1);
    let after = text[end..].match_indices('\n').nth(rows - 1)
        .map_or(text.len(), |(i, _)| end + i + 1);
    safe_window(&text[before..after], rows)
}

#[derive(Default)]
pub(super) struct Cache {
    checked: Option<((u64, u64), usize, bool)>,
}

impl Cache {
    pub(super) fn check(&mut self, text: &str, rows: usize, revision: Option<(u64, u64)>) -> bool {
        if let Some((version, old_rows, result)) = self.checked
            && revision == Some(version) && rows == old_rows
        {
            return result;
        }
        let result = safe(text, rows);
        self.checked = revision.map(|version| (version, rows, result));
        result
    }

    pub(super) fn verified(&mut self, rows: usize, revision: (u64, u64)) {
        self.checked = Some((revision, rows, true));
    }
}

// A paste first deletes a selection and then inserts its replacement; egui
// may relayout during the same frame. Guard each primitive before it returns
// and roll back all primitives in a rejected frame, not just the insertion.
// Ordinary typing records only a small inverse edit, not a clone of the file.
enum Inverse {
    Remove(Range<usize>),
    Insert { at: usize, text: String },
}

pub(super) struct GuardedBuffer<'a> {
    text: &'a mut String,
    rows: usize,
    journal: Vec<Inverse>,
    rejected: bool,
}

impl<'a> GuardedBuffer<'a> {
    // The caller has checked the initial text for this exact row budget.
    pub(super) fn new(text: &'a mut String, rows: usize) -> Self {
        Self { text, rows, journal: Vec::new(), rejected: false }
    }

    pub(super) fn rejected(&self) -> bool { self.rejected }

    fn reject(&mut self) {
        for undo in self.journal.drain(..).rev() {
            match undo {
                Inverse::Remove(range) => self.text.replace_range(range, ""),
                Inverse::Insert { at, text } => self.text.insert_str(at, &text),
            }
        }
        self.rejected = true;
    }
}

impl TextBuffer for GuardedBuffer<'_> {
    fn is_mutable(&self) -> bool { true }
    fn as_str(&self) -> &str { self.text }

    fn insert_text(&mut self, text: &str, index: CharIndex) -> usize {
        if self.rejected || text.is_empty() { return 0; }
        if self.text.len().checked_add(text.len()).is_none_or(|n| n > MAX_TEXT_BYTES) {
            self.reject();
            return 0;
        }
        let start = byte_of(self.text, index.0);
        self.text.insert_str(start, text);
        self.journal.push(Inverse::Remove(start..start + text.len()));
        if !affected_safe(self.text, self.rows, start, start + text.len()) {
            self.reject();
            return 0;
        }
        text.chars().count()
    }

    fn delete_char_range(&mut self, range: Range<CharIndex>) {
        if self.rejected { return; }
        let start = byte_of(self.text, range.start.0);
        let end = byte_of(self.text, range.end.0);
        if start >= end { return; }
        let removed = self.text[start..end].to_owned();
        self.text.replace_range(start..end, "");
        self.journal.push(Inverse::Insert { at: start, text: removed });
        if !affected_safe(self.text, self.rows, start, start) {
            self.reject();
        }
    }

    fn type_id(&self) -> TypeId { TypeId::of::<GuardedBuffer<'static>>() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visible_budget_counts_utf8_and_multiple_rows_not_document_total() {
        let many = format!("{}\n", "x".repeat(100)).repeat(20_000);
        assert!(safe(&many, 80));
        assert!(!safe(&"x".repeat(4 * 1024 * 1024), 80));
        assert!(!safe(&"\u{0301}".repeat(MAX_VISIBLE_BYTES / 2 + 1), 80));
        let two_rows = format!("{}\n{}", "x".repeat(MAX_VISIBLE_BYTES / 2), "x".repeat(MAX_VISIBLE_BYTES / 2));
        assert!(safe(&two_rows, 1));
        assert!(!safe(&two_rows, 2));
        assert!(!safe(&many, usize::MAX));
    }

    #[test]
    fn rejected_paste_restores_selection_and_prior_edits() {
        let original = "日本語\nsmall".to_owned();
        let mut text = original.clone();
        let mut buffer = GuardedBuffer::new(&mut text, 30);
        assert_eq!(buffer.insert_text("!", CharIndex(3)), 1);
        buffer.delete_char_range(CharIndex(0)..CharIndex(3));
        assert_eq!(buffer.insert_text(&"x".repeat(MAX_VISIBLE_BYTES + 1), CharIndex(0)), 0);
        assert!(buffer.rejected());
        assert_eq!(buffer.as_str(), original);
        buffer.delete_char_range(CharIndex(0)..CharIndex(1));
        assert_eq!(buffer.as_str(), original);
    }

    #[test]
    fn deleting_newline_between_large_lines_is_checked() {
        let original = format!("{}\n{}", "x".repeat(MAX_VISIBLE_BYTES - 1), "xx");
        assert!(safe(&original, 1));
        let mut text = original.clone();
        let mut buffer = GuardedBuffer::new(&mut text, 1);
        buffer.delete_char_range(CharIndex(MAX_VISIBLE_BYTES - 1)..CharIndex(MAX_VISIBLE_BYTES));
        assert!(buffer.rejected());
        assert_eq!(buffer.as_str(), original);
    }

    #[test]
    fn cache_tracks_viewport_and_revision_and_does_not_reuse_preedit() {
        let mut cache = Cache::default();
        assert!(cache.check("text", 1, Some((1, 0))));
        let large = "x".repeat(MAX_VISIBLE_BYTES + 1);
        assert!(!cache.check(&large, 1, None));
        assert!(!cache.check(&large, 1, Some((1, 1))));
        let rows = format!("{}\n{}", "x".repeat(MAX_VISIBLE_BYTES - 1), "xx");
        assert!(cache.check(&rows, 1, Some((2, 0))));
        assert!(!cache.check(&rows, 2, Some((2, 0))));
    }

    #[test]
    fn unicode_input_and_multi_line_edits_keep_exact_text() {
        let mut text = "日本\nabc".to_owned();
        let mut buffer = GuardedBuffer::new(&mut text, 30);
        assert_eq!(buffer.insert_text("語\n", CharIndex(2)), 2);
        buffer.delete_char_range(CharIndex(3)..CharIndex(4));
        assert!(!buffer.rejected());
        assert_eq!(buffer.as_str(), "日本語\nabc");
    }
}
