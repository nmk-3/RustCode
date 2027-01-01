//! フォルダーとファイルを開く・保存する・読み直す(担当: editor エージェント)。
use crate::i18n::{t, tf};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui;

use super::{App, Dialog, TabContent};
use crate::document::{Document, SaveExpectation};
use crate::plugin::PluginEvent;
#[cfg(not(any(target_os = "macos", windows)))]
use crate::plugin::inside;
use crate::ui::View;

/// 入力が止まってから自動保存するまで。
const AUTO_SAVE_DELAY: Duration = Duration::from_millis(1000);
const MAX_CLOSED: usize = 30;

/// A confirmation is valid only for the document and the external version it described.
pub(crate) struct OverwriteReview {
    source: PathBuf,
    target: PathBuf,
    physical: PathBuf,
    digest: [u8; 32],
}

impl OverwriteReview {
    fn capture(source: &Path, target: &Path) -> std::io::Result<Self> {
        let physical = target.canonicalize()?;
        let digest = crate::document::disk_content_digest(&physical)?;
        Ok(Self { source: source.into(), target: target.into(), physical, digest })
    }

    pub(super) fn matches(&self, doc: &Document) -> bool {
        doc.path.as_deref() == Some(self.source.as_path())
            && self.target.canonicalize().is_ok_and(|p| p == self.physical)
            && (self.source == self.target || self.source.canonicalize().is_ok_and(|p| p == self.physical))
            && crate::document::disk_content_digest(&self.physical).is_ok_and(|d| d == self.digest)
    }

    pub(super) fn target(&self) -> &Path { &self.target }

    pub(super) fn expectation(&self) -> SaveExpectation {
        SaveExpectation::Existing { physical: self.physical.clone(), digest: self.digest }
    }
}

#[derive(Default)]
pub(crate) struct FileState {
    /// 閉じたファイル(新しいものが後ろ)。
    closed: Vec<PathBuf>,
    /// これから順に閉じるタブ(確認を 1 つずつ出すため)。
    close_queue: Vec<u64>,
    auto_save: HashMap<u64, AutoSave>,
    // Some = different on-disk spelling; None = deleted, refresh after an explicit re-save.
    // Ordinary paths use no map entry and do not need to be re-probed on each save.
    #[cfg(any(target_os = "macos", windows))]
    spellings: HashMap<u64, Option<PathBuf>>,
    // Image tabs do not have a Document id. Keep the observed directory
    // entry spelling separately from their actual read/display path.
    #[cfg(any(target_os = "macos", windows))]
    image_spellings: HashMap<PathBuf, PathBuf>,
}

impl FileState {
    /// A reviewed workspace edit changes buffers only, even with Auto Save on.
    pub(super) fn feature_edit_unsaved(&mut self, id: u64, revision: u64) {
        self.auto_save.insert(id, AutoSave { revision, since: Instant::now(), done: true, swallow: false });
    }

    pub(super) fn forget_auto_save(&mut self, id: u64) {
        self.auto_save.remove(&id);
        #[cfg(any(target_os = "macos", windows))]
        self.spellings.remove(&id);
    }

    #[cfg(any(target_os = "macos", windows))]
    fn remember_image_spelling(&mut self, path: &Path) {
        let spelling = disk_spelling(path);
        if spelling != path {
            self.image_spellings.insert(path.to_owned(), spelling);
        } else {
            self.image_spellings.remove(path);
        }
    }

    #[cfg(any(target_os = "macos", windows))]
    fn remember_spelling(&mut self, id: u64, path: &Path) {
        let spelling = disk_spelling(path);
        if spelling != path {
            self.spellings.insert(id, Some(spelling));
        } else {
            self.spellings.remove(&id);
        }
    }
}

// This key is for matching Explorer events only, never for opening or saving files.
// Keep symlink components as links and never merge different hard-linked entries.
// If the on-disk spelling is ambiguous leave that component as typed.
#[cfg(target_os = "macos")]
fn disk_spelling(path: &Path) -> PathBuf {
    if path.canonicalize().is_ok_and(|real| real == path) { return path.to_owned(); }
    let mut key = PathBuf::new();
    for c in path.components() {
        key.push(c.as_os_str());
        if matches!(c, std::path::Component::Normal(_))
            && let Ok(meta) = key.symlink_metadata()
            && let Some(name) = crate::paths::mac_entry_name(&key, &meta)
        {
            key.set_file_name(name);
        }
    }
    key
}

// The old entry itself may no longer exist. Its name was taken from read_dir;
// only its still-existing parent may need its spelling resolved.
#[cfg(windows)]
fn disk_spelling(path: &Path) -> PathBuf {
    crate::lsp::explorer_entry_spelling(path).unwrap_or_else(|| path.to_owned())
}

#[cfg(any(target_os = "macos", windows))]
fn explorer_key(path: &Path) -> PathBuf {
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => disk_spelling(parent).join(name),
        _ => path.to_path_buf(),
    }
}

struct AutoSave {
    revision: u64,
    since: Instant,
    /// この版の保存は試した。
    done: bool,
    /// 保存時のプラグイン処理による次の変化は、自動保存のきっかけにしない。
    swallow: bool,
}

/// 大文字と小文字の違いやリンクがあっても、同じファイルか。
pub(super) fn same_file(a: &Path, b: &Path) -> bool {
    a == b || a.canonicalize().is_ok_and(|a| b.canonicalize().is_ok_and(|b| a == b))
}

impl App {
    pub(crate) fn open_folder(&mut self, folder: PathBuf) {
        #[cfg(windows)]
        let folder = disk_spelling(&folder);
        self.plugins.workspace_changed();
        self.explorer.set_root(folder.clone());
        self.settings.remember_folder(&folder);
        self.sidebar = Some(View::Explorer);
        self.save_settings();
        self.git_root_changed();
        let root = self.explorer.root().map(Path::to_path_buf);
        self.emit_path(PluginEvent::Workspace, root.as_deref());
    }

    /// 最近使ったフォルダー。なくなっていれば一覧から外す。
    pub(crate) fn open_recent(&mut self, folder: PathBuf) {
        if folder.is_dir() {
            self.open_folder(folder);
        } else {
            self.settings.recent_folders.retain(|p| *p != folder);
            self.save_settings();
            self.notify(tf("Folder not found: {path}", &[("path", &folder.display())]));
        }
    }

    pub(crate) fn close_folder(&mut self) {
        self.plugins.workspace_changed();
        self.explorer.clear_root();
        self.settings.last_folder = None;
        self.save_settings();
        self.git_root_changed();
        self.emit_path(PluginEvent::Workspace, None);
    }

    /// 開けた(または既に開いている)ら true。
    pub(crate) fn open_file(&mut self, path: &Path) -> bool {
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        if let Some(id) = self.doc_of_file(&path, None) {
            self.activate_doc(id);
            return true;
        }
        // Plugin open_file is a text API. A user-opened raster file must never
        // enter the editable document, autosave, plugin or LSP pipeline.
        if !self.plugin_opening && crate::image_preview::supported(&path) {
            let found = self.groups.iter().enumerate().find_map(|(g, group)|
                group.tabs.iter().position(|tab| matches!(&tab.content, TabContent::Image(p) if same_file(p, &path)))
                    .map(|i| (g, i)));
            if let Some((g, i)) = found {
                self.activate_tab(g, i);
            } else {
                #[cfg(any(target_os = "macos", windows))]
                self.files.remember_image_spelling(&path);
                self.add_tab(TabContent::Image(path));
            }
            return true;
        }
        match Document::open(self.next_id, &path) {
            Ok(mut doc) => {
                self.next_id += 1;
                // on_open が本文を変えても undo で戻せるように、変わる前を覚えておく。
                doc.begin_undo();
                let id = doc.id;
                #[cfg(any(target_os = "macos", windows))]
                self.files.remember_spelling(id, &path);
                if self.plugin_opening {
                    self.plugin_opened.insert(id);
                }
                self.push_document(doc);
                self.add_tab(TabContent::Text(id));
                self.emit(PluginEvent::Open);
                true
            }
            Err(e) => {
                self.notify(crate::tr!("Cannot open {path}: {error}", path = path.display(), error = e));
                false
            }
        }
    }

    /// `path` のファイルを開いているドキュメント(`except` を除く)。
    /// 大文字と小文字の違いやリンクがあっても、同じファイルなら同じとみなす。
    fn doc_of_file(&self, path: &Path, except: Option<u64>) -> Option<u64> {
        let others = self.docs.iter().filter(|d| Some(d.id) != except);
        // An old retained recovery buffer can share the name but no longer
        // represent the current file. Prefer the live document (also across
        // a spelling alias) without changing the normal exact-match fast path.
        let mut retained = None;
        for doc in others.clone().filter(|d| d.path.as_deref() == Some(path)) {
            if !doc.recovery_needed() { return Some(doc.id); }
            retained.get_or_insert(doc.id);
        }
        if let Ok(real) = path.canonicalize() {
            for doc in others.filter(|d| d.path.as_ref().is_some_and(|p| p.canonicalize().is_ok_and(|p| p == real))) {
                if !doc.recovery_needed() { return Some(doc.id); }
                retained.get_or_insert(doc.id);
            }
        }
        retained
    }

    /// Preflight every selected target before changing any buffer. The
    /// confirmed plan never writes files; normal explicit Save/Save All keeps
    /// the ordinary conflict detection, encoding, metadata and recovery rules.
    pub(super) fn apply_workspace_replace(&mut self, mut plan: crate::search::replace::Plan, ctx: &egui::Context) {
        use crate::search::replace::verify_file;
        if self.settings.auto_save {
            self.notify(t("Turn off Auto Save before applying replacements."));
            return;
        }
        if !self.can_save_text() { return; }
        if !plan.valid_root(self.explorer.root()) || !self.trust.trusted_now(&plan.root) {
            self.notify(t("Workspace changed or is not trusted. Create a new preview."));
            return;
        }
        // Capture/revalidate the actual opened Document bytes, not just a
        // timestamp, and never replace another tab's unapplied or dirty text.
        let mut staged = Vec::new();
        let mut next_id = self.next_id;
        for (file_index, file) in plan.files.iter().enumerate().filter(|(_, f)| f.selected) {
            let invalid = || crate::tr!("Cannot apply replacement to {path}. Create a new preview.", path = file.path.display());
            if !plan.file_unchanged(file) {
                self.notify(invalid());
                return;
            }
            let id = self.doc_of_file(&file.path, None);
            let (index, opened) = match id.and_then(|id| self.index_of(id)) {
                Some(i) => {
                    let doc = &self.docs[i];
                    if self.changed_after_save(i) {
                        self.notify(crate::tr!("Unsaved editor: {path}. Deselect it or save first.", path = file.path.display()));
                        return;
                    }
                    if !doc.matches_disk_digest(&file.digest) || doc.conflict_before_save()
                        || !doc.path.as_ref().is_some_and(|path| verify_file(&plan.root, &plan.real_root, path)
                            .is_ok_and(|(physical, identity)| physical == file.physical && identity == file.identity)) {
                        self.notify(invalid());
                        return;
                    }
                    (Some(i), None)
                }
                None => {
                    let Ok(doc) = Document::open(next_id, &file.path) else {
                        self.notify(invalid());
                        return;
                    };
                    if !doc.matches_disk_digest(&file.digest) || doc.lsp_source.as_deref() != Some(file.physical.as_path()) {
                        self.notify(invalid());
                        return;
                    }
                    next_id += 1;
                    (None, Some(doc))
                }
            };
            if !plan.file_unchanged(file) {
                self.notify(invalid());
                return;
            }
            staged.push((index, opened, file_index));
        }
        if staged.is_empty() { return; }
        // A long preflight must not allow a root move, revoked trust or an
        // earlier file to change before the first in-memory edit is applied.
        if !plan.valid_root(self.explorer.root()) || !self.trust.trusted_now(&plan.root)
            || staged.iter().any(|(_, _, i)| !plan.file_unchanged(&plan.files[*i])) {
            self.notify(t("Workspace changed. Create a new preview."));
            return;
        }
        let count = staged.len();
        let time = ctx.input(|i| i.time);
        self.next_id = next_id;
        for (index, opened, file_index) in staged {
            let file = &mut plan.files[file_index];
            let text = std::mem::take(&mut file.text);
            if let Some(index) = index {
                let doc = &mut self.docs[index];
                doc.apply_workspace_edit(text, time);
                self.files.feature_edit_unsaved(doc.id, doc.revision);
            } else if let Some(mut doc) = opened {
                // Batch opens are deliberately not plugin on_open callbacks:
                // those could change the reviewed text before it is applied.
                doc.apply_workspace_edit(text, time);
                let id = doc.id;
                self.files.feature_edit_unsaved(id, doc.revision);
                #[cfg(any(target_os = "macos", windows))]
                self.files.remember_spelling(id, &file.path);
                self.push_document(doc);
                self.add_tab(TabContent::Text(id));
            }
        }
        self.notify_as(crate::ui::icons::Icon::Info,
            crate::tr!("Applied replacements to {count} unsaved editors.", count = count));
        ctx.request_repaint();
    }

    /// 別名で保存した先を開いたままの(未編集の)ドキュメントは閉じる。
    /// 同じファイルを 2 つ開いていると、片方の保存がもう片方の内容を消してしまう。
    fn close_replaced(&mut self, id: u64) {
        let Some(path) = self.index_of(id).and_then(|i| self.docs[i].path.clone()) else { return };
        let other = self.doc_of_file(&path, Some(id));
        if let Some(other) = other.filter(|&o| self.index_of(o).is_some_and(|i| !self.docs[i].is_dirty())) {
            self.close_doc(other);
        }
    }

    pub(crate) fn new_file(&mut self) {
        self.untitled += 1;
        let id = self.next_id;
        self.next_id += 1;
        self.push_document(Document::untitled(id, self.untitled));
        self.add_tab(TabContent::Text(id));
    }

    /// Save actions, including menu Save As and previously approved Overwrite,
    /// must never persist an unresolved IME composition.
    fn can_save_text(&mut self) -> bool {
        if !self.is_composing() { return true; }
        self.notify(t("Finish or cancel text composition first."));
        false
    }

    /// 保存する。ユーザーがキャンセルした場合や失敗した場合は false。
    pub(crate) fn save(&mut self, index: usize, save_as: bool, force: bool) -> bool {
        if !self.can_save_text() { return false; }
        let Some(doc) = self.docs.get(index) else { return false };
        let path = match (&doc.path, save_as) {
            (Some(p), false) => p.clone(),
            _ => {
                let mut dialog = rfd::FileDialog::new().set_file_name(doc.name());
                if let Some(root) = self.explorer.root() {
                    dialog = dialog.set_directory(root);
                }
                match self.choose_path(dialog, rfd::FileDialog::save_file) {
                    Some(p) => p,
                    None => return false,
                }
            }
        };
        self.save_at(index, path, force, save_as)
    }

    pub(super) fn save_at(&mut self, index: usize, path: PathBuf, force: bool, export_if_oversize: bool) -> bool {
        self.save_at_expected(index, path, force, export_if_oversize, None)
    }

    pub(super) fn save_at_expected(&mut self, index: usize, path: PathBuf, force: bool, export_if_oversize: bool, expectation: Option<SaveExpectation>) -> bool {
        if !self.can_save_text() { return false; }
        let doc = &self.docs[index];
        let id = doc.id;
        // "Overwrite" only confirms an external edit. It cannot authorize replacing an
        // independently edited open tab, including a not-yet-applied edit in a split view.
        // Check every matching document, not merely the first path match.
        let current_live_save = !doc.recovery_needed()
            && doc.path.as_deref().is_some_and(|source| same_file(source, &path));
        let real = path.canonicalize().ok();
        let mut others = self.docs.iter().enumerate().filter(|(_, other)| other.id != id
            && other.path.as_deref().is_some_and(|other_path| other_path == path
                || real.as_ref().is_some_and(|real| other_path.canonicalize().is_ok_and(|p| &p == real))));
        // A recovery buffer from a deleted/unavailable entry is not the live
        // tab's contents. Even a clean live tab cannot be overwritten or
        // closed by a recovery Save/Overwrite/Save As, including a Save As
        // to another name that is already open. Recover to a new file instead.
        if doc.recovery_needed() && others.clone().any(|(_, other)| !other.recovery_needed()) {
            let reason = if path.is_file() {
                tf("The destination {path} already exists", &[("path", &path.display())])
            } else { path.display().to_string() };
            self.notify(format!("{} · {} ({})", tf("Cannot save: {error}", &[("error", &reason)]), t("Save As…"), t("New File")));
            return false;
        }
        if others.any(|(i, other)| self.changed_after_save(i)
            && !(current_live_save && other.recovery_needed()))
        {
            self.notify(crate::tr!("Cannot save over {path}: another open tab has unsaved changes", path = path.display()));
            return false;
        }
        if !force && let Some(source) = doc.path.as_deref()
            && same_file(source, &path) && doc.conflict_before_save()
        {
            match OverwriteReview::capture(source, &path) {
                Ok(review) => self.dialog = Some(Dialog::Overwrite { id, close: false, review }),
                Err(e) => self.notify(tf("Cannot save: {error}", &[("error", &e)])),
            }
            return false;
        }
        // Keep the approved disk version until the actual save transaction.
        // For an ordinary Save to the original path this is the opened
        // document's digest, for confirmed Overwrite it is the reviewed digest,
        // and for an explicitly missing file it is a no-clobber creation.
        let expectation = if expectation.is_none()
            && doc.path.as_deref().is_some_and(|source| same_file(source, &path))
            && (!force || doc.recovery_needed())
        {
            match doc.expected_save(&path) {
                Ok(expected) => Some(expected),
                Err(e) => {
                    self.notify(tf("Cannot save: {error}", &[("error", &e)]));
                    return false;
                }
            }
        } else { expectation };
        #[cfg(any(target_os = "macos", windows))]
        let refresh_spelling = doc.path.as_deref() != Some(path.as_path())
            || self.files.spellings.get(&id).is_some_and(Option::is_none);
        match self.docs[index].save_to_expected(&path, expectation.as_ref()) {
            Ok(()) => {
                #[cfg(any(target_os = "macos", windows))]
                if refresh_spelling { self.files.remember_spelling(id, &path); }
                self.close_replaced(id);
                if same_file(&path, &self.settings_file) {
                    self.settings_edited = true;
                }
                if !self.quiet_save && self.active_file_doc().is_some_and(|i| self.docs[i].id == id) {
                    self.emit(PluginEvent::Save);
                }
                self.git_after_save();
                self.lsp_after_save(id);
                true
            }
            Err(e) if export_if_oversize && e.kind() == std::io::ErrorKind::FileTooLarge => {
                match self.docs[index].export_copy(&path) {
                    Ok(()) => self.notify_as(crate::ui::icons::Icon::Info, tf("Exported {path}. The document remains open with unsaved changes.", &[("path", &path.display())])),
                    Err(e) => self.notify(tf("Cannot save: {error}", &[("error", &e)])),
                }
                // This was a recovery copy, not a successful save of the open document.
                false
            }
            Err(e) => {
                self.notify(tf("Cannot save: {error}", &[("error", &e)]));
                false
            }
        }
    }

    /// 1 つが失敗しても残りは保存する。すべて保存できたら true。
    pub(crate) fn save_all(&mut self) -> bool {
        if !self.can_save_text() { return false; }
        // 保存でドキュメントが閉じると番号がずれるので、id でたどる。
        let dirty: Vec<u64> = self.docs.iter().filter(|d| d.is_dirty()).map(|d| d.id).collect();
        let mut all = true;
        // 上書き確認は 1 つずつしか出せないので、最初のものを残す。
        let mut confirm = None;
        for id in dirty {
            let Some(i) = self.index_of(id) else { continue };
            all &= self.save(i, false, false);
            confirm = confirm.or(self.dialog.take());
        }
        self.dialog = confirm;
        all
    }

    /// A final close must not rely on an already delivered watcher event.
    pub(super) fn preserve_unavailable_docs(&mut self) {
        for doc in &mut self.docs { doc.protect_before_close(); }
    }

    /// 保存時のプラグイン処理(on_save)で、保存したあとに本文が変わったか。
    pub(crate) fn changed_after_save(&self, index: usize) -> bool {
        let doc = &self.docs[index];
        doc.is_dirty() || self.groups.iter().any(|g| g.editor.has_pending_edit(doc.id))
    }

    /// ほかのプログラムが変えたかもしれないので、読み直す。
    pub(crate) fn reload_from_disk(&mut self, ctx: &egui::Context) {
        self.image_previews.invalidate_all();
        self.reload_clean_docs(ctx);
        ctx.request_repaint();
        // 大量のファイル操作では監視の通知が落ちることがあるので、読み直す。
        self.explorer.refresh(ctx);
        self.git_after_save();
    }

    fn reload_clean_docs(&mut self, ctx: &egui::Context) {
        let mut reloaded = false;
        for doc in &mut self.docs {
            reloaded |= doc.reload_if_clean();
        }
        reloaded |= self.image_previews.invalidate_changed();
        // 版の更新と表示は次の描画になる。
        if reloaded {
            ctx.request_repaint();
        }
    }

    pub(crate) fn file_renamed(&mut self, from: &Path, to: &Path) {
        #[cfg(any(target_os = "macos", windows))]
        let from = explorer_key(from);
        #[cfg(any(target_os = "macos", windows))]
        let from = from.as_path();
        for doc in &mut self.docs {
            let Some(path) = doc.path.as_deref() else { continue };
            if doc.recovery_needed() { continue; } // never follow a later entry at the retained path
            #[cfg(any(target_os = "macos", windows))]
            let path = match self.files.spellings.get(&doc.id) {
                Some(Some(spelling)) => spelling.as_path(),
                Some(None) => continue, // a different, later entry must not reclaim a deleted tab
                None => path,
            };
            #[cfg(target_os = "macos")]
            let Some(rest) = crate::paths::explorer_relative(path, from) else { continue };
            #[cfg(windows)]
            let Ok(rest) = path.strip_prefix(from).map(Path::to_path_buf) else { continue };
            #[cfg(not(any(target_os = "macos", windows)))]
            let rest: PathBuf = if inside(path, from) {
                path.components().skip(from.components().count()).collect()
            } else { continue };
            let new = if rest.as_os_str().is_empty() { to.to_path_buf() } else { to.join(rest) };
            #[cfg(any(target_os = "macos", windows))]
            self.files.remember_spelling(doc.id, &new);
            doc.renamed_path(new);
        }
        let mut renamed = false;
        #[cfg(any(target_os = "macos", windows))]
        let mut renamed_images = Vec::new();
        for tab in self.groups.iter_mut().flat_map(|g| &mut g.tabs) {
            let TabContent::Image(path) = &mut tab.content else { continue };
            #[cfg(any(target_os = "macos", windows))]
            let observed = self.files.image_spellings.get(path).map_or(path.as_path(), PathBuf::as_path);
            #[cfg(not(any(target_os = "macos", windows)))]
            let observed = path.as_path();
            #[cfg(target_os = "macos")]
            let rest = crate::paths::explorer_relative(observed, from);
            #[cfg(not(target_os = "macos"))]
            let rest = observed.strip_prefix(from).ok();
            if let Some(rest) = rest {
                *path = if rest.as_os_str().is_empty() { to.to_path_buf() } else { to.join(rest) };
                #[cfg(any(target_os = "macos", windows))]
                renamed_images.push(path.clone());
                renamed = true;
            }
        }
        if renamed {
            // Update lookup only after every split tab has followed the same
            // old spelling; the old entry is no longer present to reprobe.
            #[cfg(any(target_os = "macos", windows))]
            for path in renamed_images { self.files.remember_image_spelling(&path); }
            self.image_previews.invalidate_all();
            self.retain_visible_images();
        }
    }

    pub(crate) fn file_deleted(&mut self, deleted: &Path) {
        #[cfg(any(target_os = "macos", windows))]
        let deleted = explorer_key(deleted);
        #[cfg(any(target_os = "macos", windows))]
        let deleted = deleted.as_path();
        for doc in &mut self.docs {
            let Some(path) = doc.path.as_deref() else { continue };
            #[cfg(any(target_os = "macos", windows))]
            let path = match self.files.spellings.get(&doc.id) {
                Some(Some(spelling)) => spelling.as_path(),
                Some(None) => continue, // a different, later entry must not reclaim a deleted tab
                None => path,
            };
            #[cfg(target_os = "macos")]
            let affected = crate::paths::explorer_relative(path, deleted).is_some();
            #[cfg(windows)]
            let affected = path.starts_with(deleted);
            #[cfg(not(any(target_os = "macos", windows)))]
            let affected = inside(path, deleted);
            if affected {
                // A delayed worker result may arrive after a new regular file was
                // created and opened at the same path. Retain old dirty/conflicting
                // buffers, but never mark a document already matching current disk.
                if doc.path.as_deref().is_some_and(Path::is_file)
                    && !doc.conflict_before_save()
                    && doc.path.as_deref().is_some_and(Path::is_file)
                { continue; }
                #[cfg(any(target_os = "macos", windows))]
                self.files.spellings.insert(doc.id, None);
                doc.mark_unsaved();
            }
        }
        self.image_previews.invalidate_changed();
    }

    pub(crate) fn remember_closed(&mut self, path: PathBuf) {
        let closed = &mut self.files.closed;
        closed.retain(|p| *p != path);
        closed.push(path);
        if closed.len() > MAX_CLOSED {
            closed.remove(0);
        }
    }

    pub(crate) fn reopen_closed(&mut self) {
        while let Some(path) = self.files.closed.pop() {
            if path.is_file() {
                self.open_file(&path);
                return;
            }
        }
    }

    /// タブを順に閉じる。未保存のものは 1 つずつ確認する。
    pub(crate) fn queue_close(&mut self, tabs: Vec<u64>) {
        self.files.close_queue = tabs;
        self.run_close_queue();
    }

    /// 確認で「キャンセル」されたら、残りも閉じない。
    pub(crate) fn cancel_close_queue(&mut self) {
        self.files.close_queue.clear();
    }

    fn run_close_queue(&mut self) {
        while self.dialog.is_none() && !self.files.close_queue.is_empty() {
            let key = self.files.close_queue.remove(0);
            if let Some((group, index)) = self.find_tab(key) {
                self.request_close_tab(group, index);
            }
        }
    }

    /// 毎フレームの後処理: 順番待ちのタブを閉じる、自動保存。
    pub(crate) fn files_frame(&mut self, ctx: &egui::Context) {
        // フォルダーの中で開いているファイルは、外で書き換わったらすぐ読み直す(未保存のものは残す)。
        let image_paths = self.groups.iter().flat_map(|g| &g.tabs).filter_map(|tab|
            match &tab.content { TabContent::Image(path) => Some(path.as_path()), _ => None });
        self.explorer.watch_files(ctx, self.docs.iter().filter_map(|d| d.path.as_deref()).chain(image_paths));
        self.retain_visible_images();
        if self.explorer.files_touched(ctx) {
            self.reload_clean_docs(ctx);
        }
        // Confirm only pending NotFound observations after the atomic-replace
        // settling interval, without polling healthy open files every frame.
        let now = Instant::now();
        for doc in &mut self.docs {
            if let Some(wait) = doc.missing_recheck_after(now) {
                if wait.is_zero() {
                    if doc.reload_if_clean() { ctx.request_repaint(); }
                } else {
                    ctx.request_repaint_after(wait);
                }
            }
        }
        self.run_close_queue();
        self.auto_save(ctx);
    }

    pub(crate) fn retain_visible_images(&mut self) {
        let groups = &self.groups;
        #[cfg(any(target_os = "macos", windows))]
        self.files.image_spellings.retain(|path, _| groups.iter().flat_map(|g| &g.tabs)
            .any(|tab| matches!(&tab.content, TabContent::Image(p) if p == path)));
        self.image_previews.retain(|path| groups.iter().any(|g|
            g.active_tab().is_some_and(|tab| matches!(&tab.content, TabContent::Image(p) if p == path))));
    }

    fn auto_save(&mut self, ctx: &egui::Context) {
        if !self.settings.auto_save || self.dialog.is_some() || self.is_composing() {
            return;
        }
        let now = Instant::now();
        let mut due = Vec::new();
        for doc in &self.docs {
            if doc.path.is_none() || !doc.is_dirty() {
                continue;
            }
            let entry = self.files.auto_save.entry(doc.id).or_insert(AutoSave {
                revision: doc.revision,
                since: now,
                done: false,
                swallow: false,
            });
            if entry.revision != doc.revision {
                entry.revision = doc.revision;
                entry.since = now;
                entry.done = std::mem::take(&mut entry.swallow);
            }
            if entry.done {
                continue;
            }
            let wait = AUTO_SAVE_DELAY.saturating_sub(now - entry.since);
            if wait.is_zero() {
                entry.done = true;
                due.push(doc.id);
            } else {
                ctx.request_repaint_after(wait);
            }
        }
        for id in due {
            let Some(i) = self.index_of(id) else { continue };
            // 削除や外での変更があったファイルは、自動では書かない(手で保存するときに確認する)。
            let doc = &self.docs[i];
            let Some(path) = doc.path.clone() else { continue };
            let deleted = path.metadata().is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound);
            if deleted || doc.recovery_needed() || doc.conflict_before_save() {
                let name = self.docs[i].name();
                self.notify(if deleted {
                    tf("Did not auto save {name} because it was deleted", &[("name", &name)])
                } else {
                    tf("Did not auto save {name} because it was changed outside the editor", &[("name", &name)])
                });
                continue;
            }
            // Auto Save cannot authorize creation of a missing file, even if
            // it disappeared since the check immediately above.
            let Ok(expected) = doc.expected_existing_save(&path) else { continue };
            if self.save_at_expected(i, path, true, false, Some(expected))
                && self.index_of(id).is_some_and(|i| self.changed_after_save(i))
                && let Some(entry) = self.files.auto_save.get_mut(&id)
            {
                entry.swallow = true;
            }
        }
    }
}

#[cfg(test)]
mod case_tests {
    use super::super::{TabContent, tests::Harness};

    #[test]
    fn auto_save_timer_lives_until_the_last_split_tab_closes() {
        let dir = crate::paths::TempDir::new("auto-save-timer");
        let file = dir.file("source.txt", "saved");
        let mut h = Harness::new();
        h.app.settings.auto_save = true;
        assert!(h.app.open_file(&file));
        let index = h.app.active_text_doc().unwrap();
        let id = h.app.docs[index].id;
        h.app.docs[index].text.push('!');
        h.app.auto_save(&h.ctx);
        assert!(h.app.files.auto_save.contains_key(&id));

        h.app.split_editor();
        h.app.request_close_tab(h.app.focused, h.app.group().active);
        assert!(h.app.files.auto_save.contains_key(&id));
        assert!(h.app.index_of(id).is_some());

        h.app.close_doc(id);
        assert!(!h.app.files.auto_save.contains_key(&id));
        assert!(h.app.index_of(id).is_none());
    }

    #[test]
    fn document_lookup_preserves_indices_across_open_close_and_id_wrap() {
        let dir = crate::paths::TempDir::new("doc-index");
        let path = dir.file("file.txt", "content");
        let mut h = Harness::new();
        assert!(h.app.open_file(&path));
        let middle = h.app.docs[h.app.active_text_doc().unwrap()].id;
        h.app.new_file();
        let last = h.app.docs[h.app.active_text_doc().unwrap()].id;
        h.app.close_doc(middle);
        assert_eq!(h.app.index_of(middle), None);
        assert_eq!(h.app.index_of(last), Some(1));
        h.app.split_editor();
        assert_eq!(h.app.index_of(last), Some(1));
        assert!(h.app.doc_ids_sorted);

        // A wrapped or duplicate ID must retain the old first-match behavior.
        h.app.push_document(crate::document::Document::untitled(0, 100));
        h.app.push_document(crate::document::Document::untitled(last, 101));
        assert!(!h.app.doc_ids_sorted);
        assert_eq!(h.app.index_of(0), Some(2));
        assert_eq!(h.app.index_of(last), Some(1));
    }

    #[test]
    fn externally_deleted_clean_document_prompts_on_last_tab_and_cancel_retains_it() {
        let dir = crate::paths::TempDir::new("external-delete-close");
        let path = dir.file("note.txt", "original");
        let mut h = Harness::new();
        assert!(h.app.open_file(&path));
        let i = h.app.active_text_doc().unwrap();
        let id = h.app.docs[i].id;
        assert!(!h.app.docs[i].is_dirty());
        h.app.split_editor();
        std::fs::remove_file(&path).unwrap();
        h.app.request_close_tab(h.app.focused, h.app.group().active);
        assert!(h.app.dialog.is_none(), "one display remains");
        assert!(h.app.index_of(id).is_some());
        h.app.request_close_tab(h.app.focused, h.app.group().active);
        assert!(matches!(h.app.dialog, Some(super::super::Dialog::CloseDirty(d)) if d == id));
        h.idle();
        h.press(eframe::egui::Key::Escape, eframe::egui::Modifiers::NONE);
        h.idle();
        assert!(h.app.dialog.is_none());
        assert_eq!(h.app.docs[h.app.index_of(id).unwrap()].text, "original");
        assert!(!path.exists(), "Cancel must not recreate the file");
    }

    #[test]
    fn externally_deleted_clean_document_protects_window_close() {
        let dir = crate::paths::TempDir::new("external-delete-quit");
        let path = dir.file("note.txt", "original");
        let mut h = Harness::new();
        assert!(h.app.open_file(&path));
        let i = h.app.active_text_doc().unwrap();
        assert!(!h.app.docs[i].is_dirty());
        std::fs::remove_file(&path).unwrap();
        h.run(Vec::new(), true, false);
        h.idle();
        assert!(matches!(h.app.dialog, Some(super::super::Dialog::Quit)));
        assert!(!h.app.quit_confirmed);
        assert_eq!(h.app.docs[i].text, "original");
    }

    #[test]
    fn confirmed_missing_buffer_is_not_saved_over_recreated_file() {
        let dir = crate::paths::TempDir::new("external-recreate-autosave");
        let path = dir.file("note.txt", "original");
        let mut h = Harness::new();
        h.app.settings.auto_save = true;
        assert!(h.app.open_file(&path));
        let i = h.app.active_text_doc().unwrap();
        std::fs::remove_file(&path).unwrap();
        h.app.docs[i].protect_before_close();
        assert!(h.app.docs[i].recovery_needed());
        std::fs::write(&path, "new external version").unwrap();
        h.app.auto_save(&h.ctx);
        let id = h.app.docs[i].id;
        h.app.files.auto_save.get_mut(&id).unwrap().since = std::time::Instant::now() - super::AUTO_SAVE_DELAY;
        h.app.auto_save(&h.ctx);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new external version");
        assert_eq!(h.app.docs[i].text, "original");
        // Explicit save asks for a fresh overwrite review, not silent recreation.
        assert!(!h.app.save(i, false, false));
        assert!(matches!(h.app.dialog, Some(super::super::Dialog::Overwrite { .. })));
    }

    #[test]
    fn explicit_save_can_recreate_a_deleted_document() {
        let dir = crate::paths::TempDir::new("explicit-recreate");
        let path = dir.file("note.txt", "original");
        let mut h = Harness::new();
        assert!(h.app.open_file(&path));
        let i = h.app.active_text_doc().unwrap();
        h.app.docs[i].text = "recovered".into();
        std::fs::remove_file(&path).unwrap();
        assert!(h.app.save(i, false, false));
        assert!(h.app.dialog.is_none());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "recovered");
    }

    #[test]
    fn recovery_tab_cannot_overwrite_the_live_tab_renamed_to_its_path() {
        let dir = crate::paths::TempDir::new("recovery-live-tab");
        let target = dir.file("note.txt", "old recovery content");
        let source = dir.file("new-note.txt", "current disk content");
        let rescue = dir.0.join("recovered.txt");
        let mut h = Harness::new();
        assert!(h.app.open_file(&target));
        let old = h.app.docs[h.app.active_text_doc().unwrap()].id;
        assert!(h.app.open_file(&source));
        let live = h.app.docs[h.app.active_text_doc().unwrap()].id;
        std::fs::remove_file(&target).unwrap();
        h.app.file_deleted(&target);
        std::fs::rename(&source, &target).unwrap();
        h.app.file_renamed(&source, &target);
        let old_i = h.app.index_of(old).unwrap();
        let live_i = h.app.index_of(live).unwrap();
        assert!(h.app.docs[old_i].recovery_needed());
        assert!(!h.app.docs[live_i].is_dirty());
        assert_eq!(h.app.docs[old_i].path.as_deref(), Some(target.as_path()));
        assert_eq!(h.app.docs[live_i].path.as_deref(), Some(target.as_path()));

        // Opening the current path returns the live tab, not the retained copy.
        h.app.activate_doc(old);
        assert!(h.app.open_file(&target));
        assert_eq!(h.app.active_text_doc(), Some(live_i));

        for dirty in [false, true] {
            if dirty { h.app.docs[live_i].text = "new unsaved edit".into(); }
            let live_text = h.app.docs[live_i].text.clone();
            for force in [false, true] {
                assert!(!h.app.save_at(old_i, target.clone(), force, false));
                // A direct Save As to the live path is refused even if its
                // native file picker already confirmed replacing the file.
                assert!(!h.app.save_at(old_i, target.clone(), force, true));
            }
            // Cover a previously displayed Overwrite review: its digest can
            // still be valid when another tab now owns the current entry.
            let review = super::OverwriteReview::capture(&target, &target).unwrap();
            assert!(!h.app.save_at_expected(old_i, target.clone(), true, false, Some(review.expectation())));
            assert!(h.app.dialog.is_none());
            assert_eq!(h.app.docs[old_i].text, "old recovery content");
            assert_eq!(h.app.docs[live_i].text, live_text);
            assert_eq!(std::fs::read_to_string(&target).unwrap(), "current disk content");
            assert_eq!(h.app.index_of(old), Some(old_i));
            assert_eq!(h.app.index_of(live), Some(live_i));
        }

        // Cancel closing the recovery tab, keeping both buffers.
        h.app.activate_doc(old);
        h.app.request_close_tab(h.app.focused, h.app.group().active);
        assert!(matches!(h.app.dialog, Some(super::super::Dialog::CloseDirty(id)) if id == old));
        h.idle();
        h.press(eframe::egui::Key::Escape, eframe::egui::Modifiers::NONE);
        h.idle();
        assert!(h.app.dialog.is_none());
        assert!(h.app.index_of(old).is_some() && h.app.index_of(live).is_some());

        // The live tab can save its own version without losing the recovery.
        h.app.activate_doc(live);
        assert!(h.app.save(live_i, false, false));
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "new unsaved edit");
        assert!(h.app.docs[old_i].recovery_needed());
        assert_eq!(h.app.docs[old_i].text, "old recovery content");
        assert!(h.app.save_at(old_i, rescue.clone(), false, true));
        assert_eq!(std::fs::read_to_string(rescue).unwrap(), "old recovery content");
        assert_eq!(std::fs::read_to_string(target).unwrap(), "new unsaved edit");
        assert!(!h.app.docs[old_i].is_dirty());
        assert!(!h.app.docs[live_i].is_dirty());
    }

    #[test]
    fn recovery_save_as_refuses_another_name_owned_by_a_clean_live_tab() {
        let dir = crate::paths::TempDir::new("recovery-save-as-distinct");
        let original = dir.file("original.txt", "retained copy");
        let target = dir.file("different.txt", "clean live copy");
        let rescue = dir.0.join("recovered.txt");
        let mut h = Harness::new();
        assert!(h.app.open_file(&original));
        let old = h.app.docs[h.app.active_text_doc().unwrap()].id;
        assert!(h.app.open_file(&target));
        let live = h.app.docs[h.app.active_text_doc().unwrap()].id;
        std::fs::remove_file(&original).unwrap();
        h.app.file_deleted(&original);
        let old_i = h.app.index_of(old).unwrap();
        let live_i = h.app.index_of(live).unwrap();
        assert!(h.app.docs[old_i].recovery_needed());
        assert!(!h.app.docs[live_i].is_dirty());
        assert!(!h.app.save_at(old_i, target.clone(), true, true));
        assert_eq!(h.app.docs[old_i].path.as_deref(), Some(original.as_path()));
        assert_eq!(h.app.docs[old_i].text, "retained copy");
        assert_eq!(h.app.docs[live_i].text, "clean live copy");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "clean live copy");
        assert!(!original.exists());
        assert!(h.app.save_at(old_i, rescue.clone(), false, true));
        assert_eq!(std::fs::read_to_string(rescue).unwrap(), "retained copy");
        assert_eq!(std::fs::read_to_string(target).unwrap(), "clean live copy");
        assert!(h.app.index_of(old).is_some() && h.app.index_of(live).is_some());
    }

    #[test]
    fn ordinary_explicit_save_as_can_replace_a_clean_open_destination() {
        let dir = crate::paths::TempDir::new("ordinary-clean-save-as");
        let target = dir.file("destination.txt", "existing clean content");
        let mut h = Harness::new();
        assert!(h.app.open_file(&target));
        let replaced = h.app.docs[h.app.active_text_doc().unwrap()].id;
        h.app.new_file();
        let i = h.app.active_text_doc().unwrap();
        let saved = h.app.docs[i].id;
        h.app.docs[i].text = "explicit replacement".into();
        assert!(h.app.save_at(i, target.clone(), true, true));
        assert!(h.app.index_of(replaced).is_none());
        assert!(h.app.index_of(saved).is_some());
        assert_eq!(std::fs::read_to_string(target).unwrap(), "explicit replacement");
    }

    #[test]
    fn save_as_refuses_another_open_dirty_tab_even_if_forced() {
        let dir = crate::paths::TempDir::new("dirty-save-as");
        let original = dir.file("source.txt", "source");
        let target = dir.file("destination.txt", "disk");
        let mut h = Harness::new();
        assert!(h.app.open_file(&target));
        let destination = h.app.active_text_doc().unwrap();
        h.app.docs[destination].text = "other unsaved changes".to_owned();
        assert!(h.app.open_file(&original));
        let source = h.app.active_text_doc().unwrap();
        h.app.docs[source].text = "my unsaved changes".to_owned();

        assert!(!h.app.save_at(source, target.clone(), true, true));
        assert_eq!(h.app.docs[source].path.as_deref(), Some(original.as_path()));
        assert_eq!(h.app.docs[source].text, "my unsaved changes");
        assert_eq!(h.app.docs[destination].text, "other unsaved changes");
        assert!(h.app.docs[destination].is_dirty() && h.app.docs[source].is_dirty());
        assert_eq!(std::fs::read(&original).unwrap(), b"source");
        assert_eq!(std::fs::read(&target).unwrap(), b"disk");
        assert!(h.app.toasts.iter().any(|(notice, _)| notice.message.contains("destination.txt")));
    }

    #[test]
    fn delayed_delete_does_not_mark_a_newly_opened_replacement_dirty() {
        let dir = crate::paths::TempDir::new("late-delete");
        let path = dir.file("a.txt", "recreated");
        let mut h = Harness::new();
        assert!(h.app.open_file(&path));
        let i = h.app.active_text_doc().unwrap();
        h.app.file_deleted(&path);
        assert!(!h.app.docs[i].is_dirty());
        std::fs::remove_file(&path).unwrap();
        h.app.file_deleted(&path);
        assert!(h.app.docs[i].is_dirty());
    }

    #[test]
    fn image_tabs_follow_normal_rename_in_both_split_panes() {
        let dir = crate::paths::TempDir::new("image-rename");
        let folder = dir.0.join("Photos");
        std::fs::create_dir(&folder).unwrap();
        let source = folder.join("one.bmp");
        image::RgbImage::from_pixel(4, 4, image::Rgb([10, 20, 30])).save(&source).unwrap();
        let mut h = Harness::new();
        let docs = h.app.docs.len();
        assert!(h.app.open_file(&source));
        h.app.split_editor();
        let moved = dir.0.join("Summer");
        std::fs::rename(&folder, &moved).unwrap();
        h.app.file_renamed(&folder, &moved);
        let after = moved.join("one.bmp");
        let renamed = moved.join("two.bmp");
        std::fs::rename(&after, &renamed).unwrap();
        h.app.file_renamed(&after, &renamed);
        assert_eq!(h.app.groups.len(), 2);
        assert_eq!(h.app.docs.len(), docs);
        for g in &h.app.groups {
            assert!(matches!(&g.active_tab().unwrap().content, TabContent::Image(p) if p == &renamed));
        }
        assert_eq!(h.app.active_path(), Some(renamed.as_path()));
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn image_tabs_follow_only_the_actual_case_spelling_after_rename() {
        let dir = crate::paths::TempDir::new("image-rename-case");
        let original = dir.0.join("Note.bmp");
        let alias = dir.0.join("note.bmp");
        let target = dir.0.join("Moved.bmp");
        image::RgbImage::from_pixel(4, 4, image::Rgb([20, 30, 40])).save(&original).unwrap();
        let same = alias.try_exists().unwrap();
        if !same {
            image::RgbImage::from_pixel(4, 4, image::Rgb([40, 30, 20])).save(&alias).unwrap();
        }
        let mut h = Harness::new();
        assert!(h.app.open_file(&alias));
        assert_eq!(h.app.active_path(), Some(alias.as_path()), "preserve the opened read/display path");
        h.app.split_editor();
        std::fs::rename(&original, &target).unwrap();
        h.app.file_renamed(&original, &target);
        let expected = if same { &target } else { &alias };
        for g in &h.app.groups {
            assert!(matches!(&g.active_tab().unwrap().content, TabContent::Image(p) if p == expected));
        }
        assert_eq!(h.app.active_path(), Some(expected.as_path()));
        // Closing both panes must not retain the alias map.
        for _ in 0..2 {
            assert!(h.app.active_path().is_some());
            h.app.request_close_tab(h.app.focused, h.app.group().active);
        }
        assert!(h.app.active_path().is_none());
        assert!(h.app.files.image_spellings.is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn renaming_and_deleting_follow_the_stored_case_of_paths() {
        let dir = crate::paths::TempDir::new("win-case");
        let original = dir.0.join("Sub");
        std::fs::create_dir(&original).unwrap();
        let file = original.join("a.txt");
        std::fs::write(&file, "a").unwrap();
        // Real Explorer notifications use the actual directory-entry spelling.
        let alias = dir.0.join("SUB").join("a.txt");
        let mut h = Harness::new();
        assert!(h.app.open_file(if alias.exists() { &alias } else { &file }));
        let i = h.app.active_text_doc().unwrap();
        let new = dir.0.join("new");
        std::fs::rename(&original, &new).unwrap();
        h.app.file_renamed(&original, &new);
        assert_eq!(h.app.docs[i].path, Some(new.join("a.txt")));
        std::fs::remove_dir_all(&new).unwrap();
        h.app.file_deleted(&new);
        assert!(h.app.docs[i].is_dirty());
    }

    #[cfg(windows)]
    #[test]
    fn an_event_for_a_differently_cased_entry_cannot_retarget_a_tab() {
        let dir = crate::paths::TempDir::new("win-distinct-entry");
        let original = dir.file("A.txt", "first");
        let mut h = Harness::new();
        assert!(h.app.open_file(&original));
        let i = h.app.active_text_doc().unwrap();
        // Model a native event for another exact entry on a case-sensitive volume.
        // It must not matter whether this test volume itself is case-sensitive.
        let different = dir.0.join("a.txt");
        h.app.file_renamed(&different, &dir.0.join("b.txt"));
        h.app.file_deleted(&different);
        assert_eq!(h.app.docs[i].path.as_deref(), Some(original.as_path()));
        assert!(!h.app.docs[i].is_dirty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn explorer_events_follow_the_actual_directory_entry_after_it_is_gone() {
        let dir = crate::paths::TempDir::new("mac-tab-path");
        let source = dir.file("Note.txt", "first");
        let alias = dir.0.join("note.txt");
        let same = alias.try_exists().unwrap();
        if !same { std::fs::write(&alias, "second").unwrap(); }
        let mut h = Harness::new();
        assert!(h.app.open_file(&alias));
        let i = h.app.active_text_doc().unwrap();
        let target = dir.0.join("renamed.txt");
        std::fs::rename(&source, &target).unwrap();
        h.app.file_renamed(&source, &target);
        assert_eq!(h.app.docs[i].path.as_deref(), Some(if same { target.as_path() } else { alias.as_path() }));
        std::fs::remove_file(&target).unwrap();
        h.app.file_deleted(&target);
        assert_eq!(h.app.docs[i].is_dirty(), same);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn recreating_a_deleted_tab_refreshes_its_stored_spelling() {
        let dir = crate::paths::TempDir::new("mac-recreated-tab");
        let original = dir.file("Original.txt", "original");
        let alias = dir.0.join("original.txt");
        let path = if alias.try_exists().unwrap() { &alias } else { &original };
        let mut h = Harness::new();
        assert!(h.app.open_file(path));
        let i = h.app.active_text_doc().unwrap();
        std::fs::remove_file(&original).unwrap();
        h.app.file_deleted(&original);
        assert!(h.app.docs[i].is_dirty());
        assert!(h.app.save_at(i, path.clone(), true, false));
        let on_disk = std::fs::read_dir(&dir.0).unwrap().next().unwrap().unwrap().path();
        let target = dir.0.join("after.txt");
        std::fs::rename(&on_disk, &target).unwrap();
        h.app.file_renamed(&on_disk, &target);
        assert_eq!(h.app.docs[i].path.as_deref(), Some(target.as_path()));
        std::fs::remove_file(&target).unwrap();
        h.app.file_deleted(&target);
        assert!(h.app.docs[i].is_dirty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn save_as_and_explorer_moves_follow_both_system_spellings() {
        let temp = tempfile::Builder::new().prefix("rustcode-tab-alias-").tempdir_in("/tmp").unwrap();
        let physical = temp.path().canonicalize().unwrap();
        let short = crate::paths::mac_system_alias(&physical).unwrap();
        assert_eq!(short.canonicalize().unwrap(), physical);
        for (n, (root, alias)) in [(&physical, &short), (&short, &physical)].into_iter().enumerate() {
            let folder_name = format!("folder-{n}");
            let renamed_name = format!("renamed-{n}");
            let from = root.join(&folder_name);
            let moved = root.join(&renamed_name);
            std::fs::create_dir(&from).unwrap();
            let source = alias.join(&folder_name).join("old.txt");
            let mut h = Harness::new();
            h.app.explorer.set_root(root.clone());
            h.app.new_file();
            let i = h.app.active_text_doc().unwrap();
            h.app.docs[i].text = "saved".into();
            assert!(h.app.save_at(i, source.clone(), false, true));
            assert_eq!(h.app.docs[i].path.as_deref(), Some(source.as_path()));

            // The selected folder is spelled differently from the saved tab,
            // and the old folder no longer exists when the rename event is sent.
            std::fs::rename(&from, &moved).unwrap();
            h.app.file_renamed(&from, &moved);
            assert_eq!(h.app.docs[i].path.as_deref(), Some(moved.join("old.txt").as_path()));

            // Exercise a file rename through the other spelling as well.
            let old = alias.join(&renamed_name).join("old.txt");
            let new = alias.join(&renamed_name).join("new.txt");
            std::fs::rename(&old, &new).unwrap();
            h.app.file_renamed(&old, &new);
            assert_eq!(h.app.docs[i].path.as_deref(), Some(new.as_path()));
            h.app.docs[i].text = "updated".into();
            assert!(h.app.save_at(i, new.clone(), false, false));
            assert_eq!(std::fs::read(&new).unwrap(), b"updated");
            assert!(!old.exists() && !source.exists(), "saving must not recreate the old name");

            let deleted = moved.join("new.txt");
            std::fs::remove_file(&deleted).unwrap();
            h.app.file_deleted(&deleted);
            assert!(h.app.docs[i].is_dirty());
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn system_spellings_keep_unrelated_symlink_and_hardlink_entries_distinct() {
        let temp = tempfile::Builder::new().prefix("rustcode-tab-alias-links-").tempdir_in("/tmp").unwrap();
        let physical = temp.path().canonicalize().unwrap();
        let short = crate::paths::mac_system_alias(&physical).unwrap();
        let folder = physical.join("folder");
        std::fs::create_dir(&folder).unwrap();
        let original = folder.join("Note.txt");
        std::fs::write(&original, "content").unwrap();
        let hard = short.join("Other.txt");
        std::fs::hard_link(&original, &hard).unwrap();
        let link = short.join("Alias");
        std::os::unix::fs::symlink(&folder, &link).unwrap();
        let linked_file = link.join("Note.txt");
        let mut h = Harness::new();
        assert!(h.app.open_file(&hard));
        let hard_index = h.app.active_text_doc().unwrap();
        assert!(h.app.open_file(&linked_file));
        let link_index = h.app.active_text_doc().unwrap();
        let target = physical.join("moved");
        std::fs::rename(&folder, &target).unwrap();
        h.app.file_renamed(&folder, &target);
        assert_eq!(h.app.docs[hard_index].path.as_deref(), Some(hard.as_path()));
        assert_eq!(h.app.docs[link_index].path.as_deref(), Some(linked_file.as_path()));
        assert_eq!(std::fs::read(&hard).unwrap(), b"content");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn tracking_a_link_never_selects_another_entry() {
        use super::disk_spelling;
        let dir = crate::paths::TempDir::new("mac-tab-links");
        let original = dir.file("Original", "first");
        let hard = dir.0.join("Other");
        std::fs::hard_link(&original, &hard).unwrap();
        let link = dir.0.join("Symbolic");
        std::os::unix::fs::symlink(&original, &link).unwrap();
        assert_eq!(disk_spelling(&original), original);
        assert_eq!(disk_spelling(&hard), hard);
        assert_eq!(disk_spelling(&link), link);
        let alias = dir.0.join("symbolic");
        if alias.try_exists().unwrap() { assert_eq!(disk_spelling(&alias), link); }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn renaming_and_deleting_distinguish_case_of_paths() {
        let dir = crate::paths::TempDir::new("distinct-case");
        let original = dir.file("Sub/a.txt", "a");
        let other = dir.file("SUB/a.txt", "b");
        let mut h = Harness::new();
        assert!(h.app.open_file(&original));
        let i = h.app.active_text_doc().unwrap();
        assert!(h.app.open_file(&other));
        assert_ne!(h.app.active_text_doc(), Some(i));
        h.app.file_renamed(&other, &dir.0.join("replacement.txt"));
        h.app.file_deleted(&dir.0.join("SUB"));
        assert_eq!(h.app.docs[i].path.as_deref(), Some(original.as_path()));
        assert!(!h.app.docs[i].is_dirty());
    }
}
