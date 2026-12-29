//! Code folding is a view-only projection. Source text, character positions,
//! dirty state, undo, and saved bytes are never replaced with an ellipsis.
use std::{ops::Range, sync::{Arc, Weak}};

use eframe::egui::{self, Galley, Id, Pos2, Rect, Sense, Stroke, pos2, vec2};

use super::{analysis::{Analysis, Scope}, ops::Sel, paint::Rows};
use crate::i18n::t;
use crate::theme::Theme;

#[derive(Default)]
pub(super) struct Folds {
    version: Option<u64>,
    collapsed: Vec<Scope>,
    source: Option<Arc<String>>,
    cache: Option<(Weak<Galley>, Arc<Galley>)>,
}

impl Folds {
    pub fn reset(&mut self) {
        self.collapsed.clear();
        self.cache = None;
        self.source = None;
    }

    pub fn is_current(&self, version: u64) -> bool { self.version == Some(version) }

    pub fn remember_source(&mut self, baseline: Option<&Arc<String>>) {
        self.source = if self.is_empty() { None } else { baseline.cloned() };
    }

    /// Keep only regions whose complete source bytes are unchanged, and whose
    /// shifted logical scope is independently rediscovered in the new text.
    /// An ambiguous, edited or structurally invalidated region unfolds; no
    /// persisted line range is ever applied to an unrelated revision.
    pub fn sync(&mut self, version: u64, baseline: Option<&Arc<String>>, analysis: Option<&Analysis>) {
        if self.is_current(version) { return; }
        if !self.is_empty() {
            if let (Some(old), Some(new), Some(analysis)) = (&self.source, baseline, analysis) {
                let prefix = old.bytes().zip(new.bytes()).take_while(|(a,b)| a==b).count();
                let limit = old.len().min(new.len()).saturating_sub(prefix);
                let suffix = old.bytes().rev().zip(new.bytes().rev()).take(limit)
                    .take_while(|(a,b)| a==b).count();
                let lines = |text: &str| std::iter::once(0).chain(text.match_indices('\n').map(|(b,_)| b+1))
                    .collect::<Vec<_>>();
                let before = lines(old);
                let after = lines(new);
                self.collapsed.retain_mut(|scope| {
                    let Some(&start) = before.get(scope.header) else { return false };
                    let end = before.get(scope.end+1).copied().unwrap_or(old.len());
                    let mapped = if end <= prefix {
                        start
                    } else if start >= old.len()-suffix {
                        new.len()-suffix+(start-(old.len()-suffix))
                    } else { return false; };
                    let Ok(header) = after.binary_search(&mapped) else { return false };
                    let end = header + scope.end - scope.header;
                    let next = Scope { header, end };
                    let found = analysis.scopes.binary_search_by_key(&header,|s|s.header).ok()
                        .is_some_and(|i| analysis.scopes[i]==next);
                    if found { *scope=next; }
                    found
                });
            } else {
                self.reset();
            }
        }
        self.version = Some(version);
        self.remember_source(baseline);
        self.cache = None;
    }

    pub fn release_layout(&mut self) { self.cache = None; }
    pub fn is_empty(&self) -> bool { self.collapsed.is_empty() }

    pub fn is_collapsed(&self, header: usize) -> bool {
        self.collapsed.binary_search_by_key(&header, |s| s.header).is_ok()
    }

    pub fn toggle(&mut self, scope: Scope) {
        match self.collapsed.binary_search_by_key(&scope.header, |s| s.header) {
            Ok(i) => { self.collapsed.remove(i); }
            Err(i) => self.collapsed.insert(i, scope),
        }
        self.cache = None;
    }

    pub fn set_at(&mut self, line: usize, scopes: &[Scope], collapse: bool) -> Option<Scope> {
        // Prefer the directly pointed header; otherwise use the innermost
        // containing scope. Nested state is independent of the parent.
        let scope = scopes.iter().rev().find(|s| s.header <= line && line < s.end).copied()?;
        if self.is_collapsed(scope.header) != collapse { self.toggle(scope); }
        Some(scope)
    }

    pub fn reveal(&mut self, selection: Sel, analysis: &Analysis) -> bool {
        if self.is_empty() { return false; }
        let first = analysis.line_of(selection.min());
        let last = analysis.line_of(selection.max());
        let before = self.collapsed.len();
        self.collapsed.retain(|s| last <= s.header || first >= s.end);
        if self.collapsed.len() != before {
            self.cache = None;
            if self.collapsed.is_empty() { self.source = None; }
            true
        } else {
            false
        }
    }

    pub fn hide_contains(scope: Scope, selection: Sel, analysis: &Analysis) -> bool {
        let first = analysis.line_of(selection.min());
        let last = analysis.line_of(selection.max());
        last > scope.header && first < scope.end
    }

    fn hidden(&self) -> Vec<Range<usize>> {
        let mut union: Vec<Range<usize>> = Vec::new();
        for s in &self.collapsed {
            let start = s.header + 1;
            if let Some(last) = union.last_mut().filter(|last| last.end >= start) {
                last.end = last.end.max(s.end);
            } else {
                union.push(start..s.end);
            }
        }
        union
    }

    pub fn layout(&mut self, full: Arc<Galley>) -> Arc<Galley> {
        if self.is_empty() { return full; }
        if let Some((old, folded)) = &self.cache
            && old.upgrade().is_some_and(|old| Arc::ptr_eq(&old, &full))
        {
            return folded.clone();
        }
        let folded = Arc::new(full.fold_editor_lines(&self.hidden()));
        self.cache = Some((Arc::downgrade(&full), folded.clone()));
        folded
    }
}

/// Reserve an independent fold-control lane, without shifting the existing
/// line numbers or changing the editor line height.
pub(super) const GUTTER_EXTRA: f32 = 9.0;
pub(super) const CONTROL_LANE: f32 = 20.0;

/// Only actual region headers get a chevron; line numbers stay in source
/// coordinates, with a separate, generous hit area for the fold control.
#[allow(clippy::too_many_arguments)]
pub(super) fn gutter(
    ui: &mut egui::Ui, id: Id, gutter: Rect, clip: Rect, galley: &Galley, rows: &Rows,
    origin: Pos2, scopes: &[Scope], folds: &Folds, theme: &Theme, enabled: bool,
) -> Option<Scope> {
    let paint = ui.painter_at(clip);
    let mut changed = None;
    for i in Rows::visible(galley, origin, clip) {
        let row = &galley.rows[i];
        let line = rows.lines[i];
        if row.folded || (i > 0 && rows.lines[i-1] == line) { continue; }
        let Ok(index) = scopes.binary_search_by_key(&line, |s| s.header) else { continue; };
        let scope = scopes[index];
        let rect = Rect::from_center_size(
            pos2(gutter.right() - CONTROL_LANE / 2.0, origin.y + row.rect().center().y), vec2(CONTROL_LANE - 2.0,row.rect().height())
        ).intersect(clip);
        if !rect.is_positive() { continue; }
        let collapsed = folds.is_collapsed(line);
        let response = ui.interact(rect, id.with(("fold", line)), if enabled { Sense::click() } else { Sense::hover() });
        let response = response.on_hover_text(if collapsed { t("Expand code block") } else { t("Collapse code block") });
        if response.clicked() && enabled { changed = Some(scope); }
        let center = rect.center();
        let color = if response.hovered() || collapsed { theme.text } else { theme.line_number };
        if collapsed {
            paint.line(vec![center + vec2(-2.5,-4.5), center+vec2(2.5,0.0), center+vec2(-2.5,4.5)], Stroke::new(1.4,color));
        } else {
            paint.line(vec![center + vec2(-4.5,-2.5), center+vec2(0.0,2.5), center+vec2(4.5,-2.5)], Stroke::new(1.4,color));
        }
    }
    changed
}

pub(super) fn markers(painter: &egui::Painter, page: &super::decor::Page<'_>, folds: &Folds, theme: &Theme) {
    let painter = painter.with_clip_rect(page.clip.intersect(painter.clip_rect()));
    for i in page.visible.clone() {
        let row = &page.galley.rows[i];
        let line = page.rows.lines[i];
        if row.folded || !folds.is_collapsed(line) || page.rows.lines.get(i+1) == Some(&line) { continue; }
        // Keep the marker independent from source text and editor hit testing.
        let center = page.origin + vec2(row.rect().right()+21.0, row.rect().center().y);
        let rect = Rect::from_center_size(center, vec2(24.0, row.rect().height().min(16.0)));
        if rect.right() > page.clip.right() { continue; }
        painter.rect_filled(rect, 3.0, theme.hover);
        for dx in [-5.0,0.0,5.0] {
            painter.circle_filled(center+vec2(dx,0.0), 1.15, theme.text_dim);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::analysis::Lang;

    #[test]
    fn nested_folds_are_independent_and_reveal_only_ancestors() {
        let text = "fn a() {\n if true {\n  日本語();\n }\n}\nfn b() {\n x();\n}\n";
        let a = Analysis::new(text, Lang::for_key("rs"));
        let mut f = Folds::default();
        for scope in &a.scopes { f.toggle(*scope); }
        assert_eq!(f.hidden(), vec![1..4,6..7]);
        f.toggle(a.scopes[0]);
        assert_eq!(f.hidden(), vec![2..3,6..7]);
        assert!(f.reveal(Sel::caret(a.line_start(2)), &a));
        assert_eq!(f.hidden(), vec![6..7]);
        f.sync(5,None,None);
        assert!(f.is_empty());
    }

    #[test]
    fn folded_galley_keeps_unicode_and_wrapped_character_mapping() {
        let ctx = egui::Context::default();
        ctx.run_ui(Default::default(), |ui| {
            let text = "a {\n 日本語 🦀 long wrapped words repeated repeated\n}\nx\n";
            let full = ui.fonts_mut(|f| f.layout(text.to_owned(), egui::FontId::monospace(14.0), egui::Color32::WHITE, 55.0));
            let mut f = Folds::default();
            assert!(Arc::ptr_eq(&full, &f.layout(full.clone())));
            #[allow(dead_code)]
            struct UnfoldedPlacedRow {
                pos: egui::Pos2,
                row: Arc<egui::epaint::text::Row>,
                ends_with_newline: bool,
            }
            assert_eq!(std::mem::size_of::<UnfoldedPlacedRow>(),std::mem::size_of::<egui::epaint::text::PlacedRow>());
            let folded = full.fold_editor_lines(std::slice::from_ref(&(1..2)));
            for (a,b) in full.rows.iter().zip(&folded.rows) {
                assert!(Arc::ptr_eq(&a.row,&b.row), "no glyph or mesh duplication");
            }
            assert_eq!(folded.text(), text);
            assert_eq!(folded.end(), full.end());
            assert!(folded.size().y < full.size().y);
            let rows = Rows::new(&folded);
            let mut source_line = 0;
            for (i,row) in folded.rows.iter().enumerate() {
                assert_eq!(rows.lines[i],source_line);
                assert_eq!(row.folded, source_line==1);
                if row.folded { assert_eq!(row.rect().height(),0.0); }
                source_line += usize::from(row.ends_with_newline);
            }
            let line = folded.rows.iter().position(|r| r.text()=="}").unwrap();
            let at = folded.cursor_from_pos(folded.rows[line].rect().center().to_vec2()).index.0;
            assert!(at >= rows.start_of(line));
        }).textures_delta.clear();
    }
}
