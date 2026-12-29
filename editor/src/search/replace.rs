//! Review-only workspace replacements. No filesystem writes are performed by
//! this module: selected edits become unsaved Documents through App.
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use super::engine::{self, Needle};
use crate::document::{self, Encoding};
use crate::i18n::{t, tf};

const MAX_FILES: usize = 32;
const MAX_PLAN_BYTES: usize = 16 * 1024 * 1024;
const MAX_REPLACEMENT_BYTES: usize = 4096;

#[derive(Clone, Debug)]
pub(crate) struct PreviewRow {
    pub line: usize,
    pub col: usize,
    pub old_span: std::ops::Range<usize>,
    pub new_span: std::ops::Range<usize>,
    pub before: String,
    pub after: String,
    pub selected: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct FileChange {
    pub path: PathBuf,
    pub physical: PathBuf,
    pub identity: (u64, u128),
    pub digest: [u8; 32],
    pub text: String,
    pub original: String,
    pub encoding: Encoding,
    pub crlf: bool,
    pub matches: Vec<PreviewRow>,
    pub selected: bool,
    pub collapsed: bool,
    /// A scope was submitted from this snapshot. Only an explicit new
    /// search/preview can make it eligible again, even if the editor is saved.
    pub stale: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct Plan {
    pub root: PathBuf,
    pub real_root: PathBuf,
    pub root_identity: (u64, u128),
    pub files: Vec<FileChange>,
    pub excluded: Vec<(PathBuf, String)>,
}

/// Explicit scope chosen by an action button. File and Match act on that
/// single visible result independently of the broader selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scope { Selected, File(usize), Match(usize, usize) }

impl FileChange {
    pub(super) fn select_all(&mut self, selected: bool) {
        self.selected = selected;
        self.matches.iter_mut().for_each(|m| m.selected = selected);
    }

    pub(super) fn selected_count(&self) -> usize {
        if self.selected && !self.stale { self.matches.iter().filter(|m| m.selected).count() } else { 0 }
    }

    fn in_scope(&self, scope: Scope, file_index: usize, match_index: usize) -> bool {
        if self.stale { return false; }
        match scope {
            Scope::Selected => self.selected && self.matches[match_index].selected,
            Scope::File(f) => file_index == f,
            Scope::Match(f, m) => file_index == f && match_index == m,
        }
    }
}

/// Retain selection intent across text edits and explicit refreshes, but
/// never inherit selected occurrences after a changed source identity/digest.
pub(super) struct SavedSelection {
    path: PathBuf,
    identity: (u64, u128),
    digest: [u8; 32],
    selected: bool,
    excluded: HashSet<(usize, usize)>,
}

/// Reject ambiguous path spellings and escape otherwise invisible preview
/// text instead of letting bidirectional controls disguise a reviewed edit.
pub(super) fn visible_text(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        if c.is_control() || crate::i18n::is_hidden(c) { out.extend(c.escape_unicode()); }
        else { out.push(c); }
    }
    out
}

/// Resolve only below the captured workspace, without following a symlink,
/// junction, special device or network path. Recheck native file identity
/// separately on both sides of each bounded read.
pub(crate) fn verify_file(root: &Path, real_root: &Path, path: &Path) -> std::io::Result<(PathBuf, (u64, u128))> {
    let relative = path.strip_prefix(root).map_err(|_| std::io::ErrorKind::PermissionDenied)?;
    if !relative.to_str().is_some_and(|s| !s.chars().any(|c| c.is_control() || crate::i18n::is_hidden(c))) {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    let (actual_root, physical) = crate::plugin::verified_under(root, path)?;
    if actual_root != real_root { return Err(std::io::ErrorKind::PermissionDenied.into()); }
    let meta = std::fs::symlink_metadata(&physical)?;
    if !meta.is_file() || meta.len() > document::MAX_FILE_BYTES {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 { return Err(std::io::ErrorKind::InvalidInput.into()); }
    }
    let identity = crate::plugin::entry_id(&physical)?;
    Ok((physical, identity))
}

impl Plan {
    pub(crate) fn valid_root(&self, root: Option<&Path>) -> bool {
        root == Some(self.root.as_path())
            && self.root.canonicalize().is_ok_and(|p| p == self.real_root)
            && crate::plugin::entry_id(&self.real_root).is_ok_and(|id| id == self.root_identity)
    }

    pub(crate) fn selected_counts(&self) -> (usize, usize) {
        self.scope_counts(Scope::Selected)
    }

    pub(super) fn save_selection(&self) -> Vec<SavedSelection> {
        self.files.iter().map(|f| SavedSelection {
            path: f.path.clone(), identity: f.identity, digest: f.digest,
            selected: f.selected && !f.stale,
            excluded: f.matches.iter().filter(|r| !r.selected)
                .map(|r| (r.old_span.start, r.old_span.end)).collect(),
        }).collect()
    }

    pub(super) fn restore_selection(&mut self, previous: &[SavedSelection]) {
        if previous.is_empty() { return; }
        for file in &mut self.files {
            let stored = previous.iter().find(|s| s.path == file.path);
            let Some(stored) = stored.filter(|s| s.identity == file.identity && s.digest == file.digest && s.selected)
            else { file.select_all(false); continue; };
            for row in &mut file.matches {
                row.selected = !stored.excluded.contains(&(row.old_span.start, row.old_span.end));
            }
            file.selected = file.matches.iter().any(|r| r.selected);
        }
    }

    pub(super) fn mark_submitted(&mut self, submitted: &Self) {
        for f in &mut self.files {
            if submitted.files.iter().any(|s| s.identity == f.identity && s.path == f.path && s.digest == f.digest) {
                f.stale = true;
                f.select_all(false);
            }
        }
    }

    pub(crate) fn scope_counts(&self, scope: Scope) -> (usize, usize) {
        let mut result = (0, 0);
        for (f, file) in self.files.iter().enumerate() {
            let hits = (0..file.matches.len()).filter(|&m| file.in_scope(scope, f, m)).count();
            if hits != 0 { result.0 += 1; result.1 += hits; }
        }
        result
    }

    /// Use only the exact byte ranges reviewed in the pending diff. A
    /// partially selected result is NOT the full replacement text; reconstruct
    /// it from the captured original and the chosen replacement slices.
    /// The packaged plan contains no extra edits and keeps the original
    /// file identity and raw digest for App's unchanged preflight.
    pub(crate) fn prepare_scope(&self, scope: Scope) -> Result<Self, String> {
        let mut files = Vec::new();
        let mut total = 0usize;
        for (f, file) in self.files.iter().enumerate() {
            let selected: Vec<_> = file.matches.iter().enumerate()
                .filter(|(m, _)| file.in_scope(scope, f, *m)).map(|(_, row)| row).collect();
            if selected.is_empty() { continue; }
            let invalid = || t("Replacement preview failed.").into_owned();
            let too_large = || t("Replacement would create an unsupported or oversized file.").into_owned();
            let mut text = String::with_capacity(file.original.len());
            let mut cursor = 0;
            let append = |text: &mut String, part: &str| -> Result<(), String> {
                if part.len() > document::MAX_FILE_BYTES as usize - text.len() { return Err(too_large()); }
                text.push_str(part);
                Ok(())
            };
            for row in &selected {
                append(&mut text, file.original.get(cursor..row.old_span.start).ok_or_else(invalid)?)?;
                append(&mut text, file.text.get(row.new_span.clone()).ok_or_else(invalid)?)?;
                cursor = row.old_span.end;
            }
            append(&mut text, file.original.get(cursor..).ok_or_else(invalid)?)?;
            let encoded = text.len().saturating_add(if file.crlf { text.matches('\n').count() } else { 0 })
                .saturating_add(if file.encoding == Encoding::Utf8Bom { 3 } else { 0 });
            if encoded > document::MAX_FILE_BYTES as usize { return Err(too_large()); }
            total = total.saturating_add(file.original.len()).saturating_add(text.len());
            if total > MAX_PLAN_BYTES { return Err(t("Replacement preview is too large. Refine your search.").into_owned()); }
            files.push(FileChange { path: file.path.clone(), physical: file.physical.clone(),
                identity: file.identity, digest: file.digest, text, original: String::new(),
                encoding: file.encoding, crlf: file.crlf, matches: selected.into_iter().cloned()
                    .map(|mut row| { row.selected = true; row }).collect(),
                selected: true, collapsed: false, stale: false });
        }
        Ok(Self { root: self.root.clone(), real_root: self.real_root.clone(), root_identity: self.root_identity,
            files, excluded: Vec::new() })
    }

    pub(crate) fn file_unchanged(&self, file: &FileChange) -> bool {
        verify_file(&self.root, &self.real_root, &file.path).is_ok_and(|(physical, id)| physical == file.physical && id == file.identity)
            && document::disk_content_digest(&file.physical).is_ok_and(|digest| digest == file.digest)
            && verify_file(&self.root, &self.real_root, &file.path).is_ok_and(|(physical, id)| physical == file.physical && id == file.identity)
    }
}

pub(super) fn build(
    root: PathBuf, paths: Vec<PathBuf>, needle: &Needle, replacement: &str, cancel: &AtomicBool,
) -> Result<Plan, String> {
    if replacement.len() > MAX_REPLACEMENT_BYTES {
        return Err(t("Replacement text exceeds 4096 bytes.").into_owned());
    }
    if paths.len() > MAX_FILES {
        return Err(t("Too many files to replace. Refine the search to 32 files or fewer.").into_owned());
    }
    if !crate::plugin::probe_is_safe(&root, None) {
        return Err(t("Workspace cannot be safely replaced.").into_owned());
    }
    let real_root = root.canonicalize().map_err(|e| e.to_string())?;
    let root_identity = crate::plugin::entry_id(&real_root).map_err(|e| e.to_string())?;
    let mut plan = Plan { root, real_root, root_identity, files: Vec::new(), excluded: Vec::new() };
    let mut seen = HashSet::new();
    let mut bytes_total = 0usize;
    let mut hits_total = 0usize;
    for path in paths {
        if cancel.load(Ordering::Relaxed) { return Err(t("Cancelled").into_owned()); }
        let candidate = (|| {
            let (physical, identity) = verify_file(&plan.root, &plan.real_root, &path)
                .map_err(|_| t("File cannot be safely replaced.").into_owned())?;
            if !seen.insert(identity) { return Err(t("Duplicate file identity.").into_owned()); }
            let bytes = document::read_regular(&physical, || cancel.load(Ordering::Relaxed))
                .map_err(|_| t("File cannot be safely replaced.").into_owned())?;
            let digest: [u8; 32] = ring::digest::digest(&ring::digest::SHA256, &bytes).as_ref().try_into().unwrap();
            let (raw, encoding) = document::decode(&bytes).ok_or_else(|| t("File cannot be safely replaced.").into_owned())?;
            // Do not silently normalize mixed EOL, unrecognized legacy encodings
            // or suspicious control bytes during a batch text operation.
            if encoding == Encoding::ShiftJis
                || raw.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
                || raw.matches('\r').count() != raw.matches("\r\n").count()
                || raw.contains("\r\n") && raw.matches('\n').count() != raw.matches("\r\n").count() {
                return Err(t("Unsupported encoding or mixed line endings.").into_owned());
            }
            let crlf = raw.contains("\r\n");
            let text = if crlf { raw.replace("\r\n", "\n") } else { raw.into_owned() };
            let (new, matches) = engine::replacement_text(&text, needle, replacement, engine::MAX_MATCHES + 1, cancel)?;
            if matches.is_empty() || new == text { return Err(t("No changed matches remain.").into_owned()); }
            if matches.len() > engine::MAX_MATCHES {
                return Err(t("Too many results. Refine your search.").into_owned());
            }
            let encoded = new.len().saturating_add(if crlf { new.matches('\n').count() } else { 0 })
                .saturating_add(if encoding == Encoding::Utf8Bom { 3 } else { 0 });
            if encoded > document::MAX_FILE_BYTES as usize || new.contains('\r') || new.contains('\0') {
                return Err(t("Replacement would create an unsupported or oversized file.").into_owned());
            }
            if verify_file(&plan.root, &plan.real_root, &path).ok() != Some((physical.clone(), identity))
                || document::disk_content_digest(&physical).ok() != Some(digest)
                || verify_file(&plan.root, &plan.real_root, &path).ok() != Some((physical.clone(), identity)) {
                return Err(t("File changed during preview.").into_owned());
            }
            Ok((FileChange { path: path.clone(), physical, identity, digest, text: new,
                original: text, encoding, crlf, matches, selected: true, collapsed: false, stale: false }, bytes.len()))
        })();
        match candidate {
            Ok((file, old_size)) => {
                bytes_total = bytes_total.saturating_add(old_size.max(file.original.len())).saturating_add(file.text.len());
                hits_total += file.matches.len();
                if bytes_total > MAX_PLAN_BYTES || hits_total > engine::MAX_MATCHES {
                    return Err(t("Replacement preview is too large. Refine your search.").into_owned());
                }
                plan.files.push(file);
            }
            Err(message) => plan.excluded.push((path, message)),
        }
    }
    if !plan.valid_root(Some(&plan.root)) { return Err(t("Workspace changed. Create a new preview.").into_owned()); }
    Ok(plan)
}

pub(super) fn summary(plan: &Plan, scope: Scope) -> String {
    let (files, matches) = plan.scope_counts(scope);
    tf("{count} replacements in {files} selected files", &[("count", &matches), ("files", &files)])
}

#[cfg(test)]
pub(crate) fn fixture_plan(root: PathBuf, paths: Vec<PathBuf>) -> Plan {
    build(root, paths, &Needle::new("foo", true), "bar", &AtomicBool::new(false)).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::TempDir;

    #[test]
    fn review_uses_original_digest_without_writing_files() {
        let dir = TempDir::new("workspace-replace-review");
        let a = dir.file("a.txt", "日本 Foo foo\r\nother\r\n");
        let b = dir.file("b.txt", "foo\nunchanged\r\n");
        let c = dir.file("c.txt", "foo foo");
        let plan = build(dir.0.clone(), vec![a.clone(), b.clone(), c.clone()], &Needle::new("foo", false), "bar",
            &AtomicBool::new(false)).unwrap();
        assert_eq!(plan.selected_counts(), (2, 4));
        assert_eq!(plan.excluded.len(), 1);
        assert_eq!(plan.files[0].text, "日本 bar bar\nother\n");
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "日本 Foo foo\r\nother\r\n");
        assert!(plan.file_unchanged(&plan.files[0]));
        std::fs::write(&a, "日本 Bar foo\r\nother\r\n").unwrap();
        assert!(!plan.file_unchanged(&plan.files[0]));
    }

    #[test]
    fn partial_scope_preserves_every_unselected_match_and_unicode_boundary() {
        let dir = TempDir::new("workspace-replace-partial");
        let a = dir.file("a.txt", "日本 a12 b345\r\nnext a7\r\n");
        let b = dir.file("b.txt", "b88");
        let needle = Needle::with_options(r"([a-z])(\d+)", true, false, true).unwrap();
        let mut plan = build(dir.0.clone(), vec![a.clone(), b.clone()], &needle, "$2-$1",
            &AtomicBool::new(false)).unwrap();
        assert_eq!(plan.selected_counts(), (2, 4));
        plan.files[0].matches[1].selected = false;
        plan.files[1].select_all(false);
        let selected = plan.prepare_scope(Scope::Selected).unwrap();
        assert_eq!(selected.selected_counts(), (1, 2));
        assert_eq!(selected.files[0].text, "日本 12-a b345\nnext 7-a\n");
        let single = plan.prepare_scope(Scope::Match(0, 1)).unwrap();
        assert_eq!(single.files[0].text, "日本 a12 345-b\nnext a7\n");
        let file = plan.prepare_scope(Scope::File(1)).unwrap();
        assert_eq!(file.files[0].text, "88-b");
        assert_eq!(std::fs::read_to_string(a).unwrap(), "日本 a12 b345\r\nnext a7\r\n");
        assert_eq!(std::fs::read_to_string(b).unwrap(), "b88");
    }

    #[test]
    fn submitted_scope_is_disabled_and_refresh_keeps_exclusions() {
        let dir = TempDir::new("workspace-replace-retain");
        let a = dir.file("a.txt", "foo foo");
        let b = dir.file("b.txt", "foo foo");
        let c = dir.file("c.txt", "foo");
        let mut plan = fixture_plan(dir.0.clone(), vec![a.clone(), b.clone(), c.clone()]);
        plan.files[0].matches[0].selected = false;
        plan.files[1].select_all(false);
        let submitted = plan.prepare_scope(Scope::Match(2, 0)).unwrap();
        plan.mark_submitted(&submitted);
        assert_eq!(plan.selected_counts(), (1, 1));
        assert!(plan.files[2].stale);
        assert!(plan.prepare_scope(Scope::File(2)).unwrap().files.is_empty());
        let saved = plan.save_selection();
        let mut refreshed = fixture_plan(dir.0.clone(), vec![a.clone(), b.clone(), c.clone()]);
        refreshed.restore_selection(&saved);
        assert_eq!(refreshed.selected_counts(), (1, 1));
        assert!(!refreshed.files[0].matches[0].selected && refreshed.files[0].matches[1].selected);
        assert!(!refreshed.files[1].selected && !refreshed.files[2].selected);
        assert!(!refreshed.files[2].stale);
        // Even a same-name source modified externally must not inherit selection.
        std::fs::write(&a, "foo foo changed").unwrap();
        let mut changed = fixture_plan(dir.0.clone(), vec![a, b, c]);
        changed.restore_selection(&saved);
        assert_eq!(changed.selected_counts(), (0, 0));
    }

    #[cfg(unix)]
    #[test]
    fn rejects_aliases_and_hardlinks() {
        let dir = TempDir::new("workspace-replace-links");
        let outside = TempDir::new("workspace-replace-outside");
        let original = outside.file("file", "foo");
        let alias = dir.0.join("alias");
        std::os::unix::fs::symlink(&original, &alias).unwrap();
        let hard = dir.0.join("hard");
        std::fs::hard_link(&original, &hard).unwrap();
        let plan = build(dir.0.clone(), vec![alias, hard], &Needle::new("foo", true), "bar",
            &AtomicBool::new(false)).unwrap();
        assert_eq!(plan.excluded.len(), 2);
        assert!(plan.files.is_empty());
        assert_eq!(std::fs::read_to_string(original).unwrap(), "foo");
    }
}
