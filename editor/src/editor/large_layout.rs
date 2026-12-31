//! Cache only a plain, large editor layout. No revision,
//! pointer-to-String or partial comparison is accepted as proof of content.
use std::ops::Deref;
use std::sync::{Arc, Weak};

use super::{Color32, FontId, LayoutJob, Style, build_job, egui, highlight, paint};

#[derive(PartialEq)]
struct PlainStyle {
    font: FontId,
    color: Color32,
    line_height: u32,
    whitespace: Option<[u32; 2]>,
    width: u32,
    deferred: bool,
}

pub(super) struct PlainLayout {
    style: PlainStyle,
    key: u64,
    galley: Weak<egui::Galley>,
    lines: usize,
}

impl PlainLayout {
    pub(super) fn layout(
        slot: &mut Option<Self>, ui: &egui::Ui, text: &str, style: &Style<'_>,
        width: f32, deferred: bool,
    ) -> Arc<egui::Galley> {
        let requested = PlainStyle {
            font: style.font.clone(), color: style.color,
            line_height: style.line_height.to_bits(), whitespace: style.whitespace.map(|w| w.map(f32::to_bits)),
            width: width.to_bits(), deferred,
        };
        if let Some(previous) = slot.as_ref()
            && previous.style == requested
            && let Some(previous_galley) = previous.galley.upgrade()
            && previous_galley.job.text == text
            && let Some(current) = ui.fonts_mut(|f| f.reuse_editor_key(previous.key, &previous_galley))
        {
            return current;
        }
        let mut job = build_job(text, None, style, 0..0);
        job.wrap.max_width = width;
        let (key, galley) = ui.fonts_mut(|f| f.layout_editor_keyed(job, deferred));
        *slot = Some(Self { style: requested, key, galley: Arc::downgrade(&galley), lines: count_lines(text) });
        galley
    }

    // Same-length edits, including composition, may precede undo.version updates.
    pub(super) fn checked_lines(&self, text: &str) -> Option<usize> {
        self.galley.upgrade().filter(|g| g.job.text == text).map(|_| self.lines)
    }
}

pub(super) fn count_lines(text: &str) -> usize {
    text.bytes().filter(|&b| b == b'\n').count() + 1
}

// Only one row index per pane, not one per document in an unbounded tab set.
#[derive(Default)]
pub(super) struct RowCache(Option<(Weak<LayoutJob>, paint::Rows)>);

pub(super) enum RowMap<'a> {
    Shared(&'a paint::Rows),
    Transient(paint::Rows),
}

impl Deref for RowMap<'_> {
    type Target = paint::Rows;
    fn deref(&self) -> &Self::Target {
        match self { Self::Shared(rows) => rows, Self::Transient(rows) => rows }
    }
}

impl RowCache {
    pub(super) fn get(&mut self, galley: &egui::Galley) -> RowMap<'_> {
        if galley.job.text.len() <= highlight::MAX_HIGHLIGHT_BYTES {
            self.0 = None;
            return RowMap::Transient(paint::Rows::new(galley));
        }
        RowMap::Shared(self.get_cached(galley))
    }

    fn get_cached(&mut self, galley: &egui::Galley) -> &paint::Rows {
        // Each canonical (text, wrap, DPI, font cache epoch) layout owns its
        // own job Arc. Painting clones (selection, deferred meshes) can share
        // that Arc, but cannot change row endpoints. Weak prevents address reuse.
        let key = Arc::downgrade(&galley.job);
        if !self.0.as_ref().is_some_and(|(k,rows)| k.ptr_eq(&key) && rows.lines.len() == galley.rows.len()) {
            self.0 = Some((key, paint::Rows::new(galley)));
        }
        &self.0.as_ref().expect("row index was populated").1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::builtin_syntax_set;

    fn style() -> Style<'static> {
        Style {
            syntax: builtin_syntax_set().find_syntax_plain_text(), theme_name: "test",
            color: Color32::WHITE, font: FontId::monospace(14.0), line_height: 20.0, whitespace: None,
        }
    }

    #[test]
    fn cache_same_frame_equal_length_edit_wrap_and_row_parity() {
        let ctx = egui::Context::default();
        ctx.run_ui(Default::default(), |ui| {
            let mut slot = None;
            let mut rows = RowCache::default();
            let style = style();
            let a = "ABC\t日\nxx\n";
            let b = "ABC\t月\nx\nx";
            assert_eq!(a.len(), b.len());
            let initial = PlainLayout::layout(&mut slot, ui, a, &style, 240.0, true);
            let reused = PlainLayout::layout(&mut slot, ui, a, &style, 240.0, true);
            assert!(Arc::ptr_eq(&initial, &reused));
            assert_eq!(slot.as_ref().unwrap().checked_lines(a), Some(3));
            assert_eq!(slot.as_ref().unwrap().checked_lines(b), None);
            let changed = PlainLayout::layout(&mut slot, ui, b, &style, 240.0, true);
            assert!(!Arc::ptr_eq(&initial, &changed));
            assert_eq!(changed.job.text, b);
            let narrow = PlainLayout::layout(&mut slot, ui, b, &style, 16.0, true);
            assert!(!Arc::ptr_eq(&narrow, &changed));
            for galley in [initial, reused, changed, narrow] {
                let expected = paint::Rows::new(&galley);
                let cached = rows.get_cached(&galley);
                assert_eq!(cached.lines, expected.lines);
                for i in 0..=galley.rows.len() { assert_eq!(cached.start_of(i), expected.start_of(i)); }
                for i in 0..=b.chars().count() { assert_eq!(cached.row_of(i), expected.row_of(i)); }
            }
        }).textures_delta.clear();
    }

    #[test]
    fn cache_respects_font_context_membership_and_unowned_galleys() {
        let a = egui::Context::default();
        let b = egui::Context::default();
        let mut slot = None;
        let mut first = None;
        a.run_ui(Default::default(), |ui| {
            first = Some(PlainLayout::layout(&mut slot, ui, "text\n", &style(), 200.0, false));
        }).textures_delta.clear();
        let old = first.unwrap();
        b.run_ui(Default::default(), |ui| {
            let stale = slot.as_ref().unwrap();
            assert!(ui.fonts_mut(|f| f.reuse_editor_key(stale.key, &old)).is_none());
            let fresh = PlainLayout::layout(&mut slot, ui, "text\n", &style(), 200.0, false);
            assert!(!Arc::ptr_eq(&fresh, &old));
            let mut altered = style();
            altered.line_height += 3.0;
            let height = PlainLayout::layout(&mut slot, ui, "text\n", &altered, 200.0, false);
            assert!(!Arc::ptr_eq(&fresh, &height));
        }).textures_delta.clear();
        // A dead context cannot be kept alive by an inactive document's layout token.
        drop(b);
        assert!(slot.unwrap().galley.upgrade().is_none());
    }

    #[test]
    fn cache_stamp_preserves_paragraphs_and_rejects_dpi_or_atlas_reset() {
        use egui::epaint::text::{FontDefinitions, Fonts, TextOptions, ViewportKey};

        let options = TextOptions::default();
        let vp = ViewportKey::default();
        let mut fonts = Fonts::new(options, FontDefinitions::default());
        fonts.begin_pass(options, vp);
        let make = |s: &str| build_job(s, None, &style(), 0..0);
        let (key, old) = fonts.with_pixels_per_point(1.0)
            .layout_editor_keyed(make("first\nsecond\nthird"), true);
        let entries = fonts.with_pixels_per_point(1.0).num_galleys_in_cache();
        assert!(entries >= 4); // Parent plus independently cached paragraphs.
        for _ in 0..3 {
            fonts.begin_pass(options, vp);
            assert!(!fonts.used_since_begin_pass(vp));
            let mut view = fonts.with_pixels_per_point(1.0);
            assert_eq!(view.num_galleys_in_cache(), entries);
            assert!(Arc::ptr_eq(&view.reuse_editor_key(key, &old).unwrap(), &old));
            assert!(fonts.used_since_begin_pass(vp));
        }
        let (_, edit) = fonts.with_pixels_per_point(1.0)
            .layout_editor_keyed(make("first\nchange\nthird"), true);
        assert_ne!(old.job.text, edit.job.text);
        assert!(!Arc::ptr_eq(&old, &edit));
        // Only the changed paragraph and its parent are additional cache entries.
        assert_eq!(fonts.with_pixels_per_point(1.0).num_galleys_in_cache(), entries + 2);
        assert!(fonts.with_pixels_per_point(2.0).reuse_editor_key(key, &old).is_none());
        // begin_pass with altered TextOptions clears all cached galleys, even
        // though this is the identical Fonts instance, viewport and DPI.
        fonts.begin_pass(TextOptions { font_hinting: !options.font_hinting, ..options }, vp);
        assert!(fonts.with_pixels_per_point(1.0).reuse_editor_key(key, &old).is_none());
        assert!(!fonts.used_since_begin_pass(vp));
        let (_, refreshed) = fonts.with_pixels_per_point(1.0)
            .layout_editor_keyed(make("first\nsecond\nthird"), true);
        assert!(!Arc::ptr_eq(&refreshed, &old));
    }
}
