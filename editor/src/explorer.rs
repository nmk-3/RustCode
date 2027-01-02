//! サイドバーのファイルツリー(担当: workbench エージェント)。
pub(crate) mod icons;
mod listing;

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}};
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Align2, FontId, Id, Key, Layout, Rect, Sense, pos2, vec2};
use notify::{EventKind, RecursiveMode, Watcher, event::{CreateKind, ModifyKind, RemoveKind, RenameMode}};

use crate::commands::AppAction;
use crate::git::GitState;
use crate::lsp::path_key;
use crate::plugin::contrib::{MenuContext, MenuItem, MenuLocation, Menus};
use crate::theme::Theme;
use icons::HeaderIcon;
use listing::Entry;

const ROW_HEIGHT: f32 = 22.0;
const IGNORE_OVERSCAN: usize = 32;
const INDENT: f32 = 12.0;

/// Keep a useful amount of room for names, edit fields and messages at any depth.
fn row_indent(depth: usize, width: f32) -> f32 {
    (depth as f32 * INDENT).min((width - LEFT - 112.0).max(0.0))
}
/// ツリーの左の余白。
const LEFT: f32 = 6.0;
/// 監視が使えないときに読み直す間隔。
const POLL_INTERVAL: Duration = Duration::from_secs(2);
// The native watcher may remain attached to an old directory after its
// original name is recreated. Check only the root's identity, off the UI
// thread, and retry at the existing polling cadence when registration fails.
const ROOT_PROBE_INTERVAL: Duration = Duration::from_secs(5);

type Listing = Result<Vec<Entry>, String>;
type WatchKeys = Arc<HashSet<String>>;

#[derive(Default)]
pub struct Explorer {
    /// プラグインの右クリックメニュー。
    pub(crate) plugin_menus: Menus,
    /// ファイルとフォルダー(`path_key`)ごとの (エラー数, 警告数)。フォルダーは中身の合計。
    pub(crate) diagnostics: HashMap<String, (usize, usize)>,
    /// ルートの区画を折りたたんでいる。
    collapsed: bool,
    root: Option<PathBuf>,
    expanded: HashSet<PathBuf>,
    /// 読み込み済みのフォルダー。描画はここだけを参照し、毎フレームはディスクを読まない。
    cache: HashMap<PathBuf, Listing>,
    loader: Loader,
    watch: Option<Watch>,
    watch_pending: Option<Receiver<Option<Watch>>>,
    watch_generation: Arc<()>,
    watch_retry_at: Option<Instant>,
    last_file_poll: Option<Instant>,
    /// ルートの一覧を頼んだ。
    listed: bool,
    /// 開いているファイルと、書き換わったのに気づいた時刻。
    touched: Arc<Mutex<Touched>>,
    /// `touched` に伝えてあるファイル。
    watched_files: Vec<PathBuf>,
    // Shared immutable keys, so rearming never probes the open files on the
    // UI thread or waits for an old callback's touched lock.
    watched_keys: WatchKeys,
    last_poll: Option<Instant>,
    selected: Option<(PathBuf, bool)>, // path, is_directory (known before a listing arrives)
    last_active: Option<PathBuf>,
    scroll_to: Option<PathBuf>,
    visible_rows: Range<usize>,
    input: Option<NameInput>,
    /// 削除の確認中のパスと、それがフォルダーかどうか。
    confirm_delete: Option<(PathBuf, bool)>,
    deletes: Deletes,
}

/// フォルダーの読み取りを別スレッドで行う。
struct Loader {
    tx: Sender<(PathBuf, Listing)>,
    rx: Receiver<(PathBuf, Listing)>,
    /// 読み込み中のフォルダー。値は「終わったらもう一度読む」。
    pending: HashMap<PathBuf, bool>,
}

impl Default for Loader {
    fn default() -> Self {
        let (tx, rx) = channel();
        Self { tx, rx, pending: HashMap::new() }
    }
}

impl Loader {
    fn request(&mut self, dir: &Path, ctx: &egui::Context) {
        if let Some(again) = self.pending.get_mut(dir) {
            *again = true;
            return;
        }
        self.pending.insert(dir.to_path_buf(), false);
        let (tx, ctx, dir) = (self.tx.clone(), ctx.clone(), dir.to_path_buf());
        std::thread::spawn(move || {
            let result = listing::read_entries(&dir);
            if tx.send((dir, result)).is_ok() {
                ctx.request_repaint();
            }
        });
    }
}

struct Deletes {
    tx: Sender<(PathBuf, Result<(), String>)>,
    rx: Receiver<(PathBuf, Result<(), String>)>,
}

impl Default for Deletes {
    fn default() -> Self {
        let (tx, rx) = channel();
        Self { tx, rx }
    }
}

#[derive(Default)]
struct Dirty {
    dirs: HashSet<PathBuf>,
    // Structural changes can replace an expanded subtree at the same path.
    replaced: HashSet<PathBuf>,
    all: bool,
}

/// 開いているファイルの外からの書き換え。
#[derive(Default)]
struct Touched {
    files: WatchKeys,
    at: Option<Instant>,
    /// 最後に読み直しを知らせた時刻。
    told: Option<Instant>,
}

/// 書き込みが落ち着くのを待つ時間。
const SETTLE: Duration = Duration::from_millis(200);
const RELOAD_INTERVAL: Duration = Duration::from_millis(700);

/// One bounded, root-owned queue for rx-lsp, separate from the Explorer's
/// structural listing dirtiness (which does not include content edits).
const LSP_WATCH_MAX_PATHS: usize = 128;
const LSP_WATCH_MAX_BYTES: usize = 64 * 1024;
const LSP_WATCH_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(crate) struct LspWatchBatch {
    pub(crate) changes: Vec<(PathBuf, u8)>,
    pub(crate) rescan: bool,
}

#[derive(Default)]
struct LspWatchQueue {
    changes: HashMap<PathBuf, u8>,
    bytes: usize,
    rescan: bool,
    at: Option<Instant>,
    told: Option<Instant>,
}

// Match rx-lsp's workspace index exclusions. These paths cannot contain
// indexed closed files, and build/dependency churn must not restart the server.
fn lsp_excluded_dir(name: &std::ffi::OsStr) -> bool {
    name.to_str().is_some_and(|n| n.starts_with('.') || matches!(n,
        "node_modules" | "target" | "dist" | "build" | "out" | "vendor" |
        "venv" | "__pycache__" | "bin" | "obj" | "coverage" | "Pods" |
        "bower_components" | "site-packages"))
}

impl LspWatchQueue {
    fn rescan(&mut self) {
        self.rescan = true;
        self.changes.clear();
        self.bytes = 0;
        self.at.get_or_insert_with(Instant::now);
    }

    fn record(&mut self, base: &WatchRoot, event: &notify::Result<notify::Event>) {
        let Ok(event) = event else { self.rescan(); return };
        if matches!(event.kind, EventKind::Access(_)) { return; }
        if event.need_rescan() || event.paths.is_empty() || event.paths.len() > LSP_WATCH_MAX_PATHS {
            self.rescan();
            return;
        }
        if self.rescan { return; }
        for (i, path) in event.paths.iter().enumerate() {
            let Some(path) = base.display_path(path) else { continue };
            let Ok(rel) = path.strip_prefix(&base.display) else { continue };
            if rel.as_os_str().is_empty() {
                self.rescan();
                break;
            }
            if rel.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
                continue;
            }
            if rel.parent().is_some_and(|p| p.components().any(|c| lsp_excluded_dir(c.as_os_str()))) {
                continue;
            }

            if path.as_os_str().len() > 16 * 1024 {
                self.rescan();
                break;
            }
            let directory = matches!(event.kind,
                EventKind::Create(CreateKind::Folder) | EventKind::Remove(RemoveKind::Folder))
                || matches!(event.kind, EventKind::Modify(ModifyKind::Name(_)) |
                    EventKind::Create(CreateKind::Any) | EventKind::Any | EventKind::Other)
                    && std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir());
            let ambiguous_removal = matches!(event.kind, EventKind::Remove(RemoveKind::Any) |
                EventKind::Modify(ModifyKind::Name(RenameMode::Any | RenameMode::From | RenameMode::Both)))
                && std::fs::symlink_metadata(&path).is_err();
            let proven_file_rename = matches!(event.kind, EventKind::Modify(ModifyKind::Name(RenameMode::Both)))
                && event.paths.get(1).is_some_and(|new| {
                    base.display_path(new).is_some_and(|new| {
                        new.starts_with(&base.display) && std::fs::symlink_metadata(new).is_ok_and(|m| m.is_file())
                    })
                });
            let supported = crate::lsp::language_id(&path).is_some();
            // A moved/deleted directory may contain many indexed files. Never
            // send a fictitious single file URI for it or scan it on the UI
            // thread. A coarse rescan is safer when the old path is gone.
            if directory || ambiguous_removal && !proven_file_rename {
                if path.file_name().is_some_and(lsp_excluded_dir) && !supported { continue; }
                self.rescan();
                break;
            }
            if !supported { continue; }
            let kind = match event.kind {
                EventKind::Create(_) | EventKind::Modify(ModifyKind::Name(RenameMode::To)) => 1,
                EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(RenameMode::From)) => 3,
                EventKind::Modify(ModifyKind::Name(RenameMode::Both)) if i == 0 => 3,
                EventKind::Modify(ModifyKind::Name(RenameMode::Both)) => 1,
                _ => 2,
            };
            if let Some(previous) = self.changes.get_mut(path.as_ref()) {
                // Preserve an outstanding create/delete across metadata and
                // content-only changes. Rx refreshes the current on-disk file.
                if kind != 2 { *previous = kind; }
            } else {
                let bytes = path.as_os_str().len();
                if self.changes.len() >= LSP_WATCH_MAX_PATHS ||
                    self.bytes.saturating_add(bytes) > LSP_WATCH_MAX_BYTES {
                    self.rescan();
                    break;
                }
                self.bytes += bytes;
                self.changes.insert(path.into_owned(), kind);
            }
            self.at.get_or_insert_with(Instant::now);
        }
    }

    fn take(&mut self, ctx: &egui::Context) -> Option<LspWatchBatch> {
        let at = self.at?;
        let mut wait = SETTLE.saturating_sub(at.elapsed());
        if let Some(told) = self.told {
            wait = wait.max(LSP_WATCH_INTERVAL.saturating_sub(told.elapsed()));
        }
        if !wait.is_zero() {
            ctx.request_repaint_after(wait);
            return None;
        }
        self.at = None;
        self.told = Some(Instant::now());
        self.bytes = 0;
        Some(LspWatchBatch {
            changes: self.changes.drain().collect(),
            rescan: std::mem::take(&mut self.rescan),
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
struct RootIdentity {
    physical: PathBuf,
    id: (u64, u128),
}

enum RootObservation {
    Present(RootIdentity),
    Absent,
    Unknown,
}

// This is a read-only observation for watcher liveness, not a workspace
// authorization decision. Do not weaken the existing subscription path or
// use the physical path to grant access to anything.
fn observe_watch_root(root: &Path) -> RootObservation {
    let unavailable = |error: std::io::Error| {
        if error.kind() == std::io::ErrorKind::NotFound { RootObservation::Absent }
        else { RootObservation::Unknown }
    };
    let physical = match root.canonicalize() {
        Ok(path) => path,
        Err(error) => return unavailable(error),
    };
    match physical.metadata() {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return RootObservation::Absent,
        Err(error) => return unavailable(error),
    }
    match crate::plugin::entry_id(&physical) {
        Ok(id) => RootObservation::Present(RootIdentity { physical, id }),
        Err(error) => unavailable(error),
    }
}

struct Watch {
    _watcher: notify::RecommendedWatcher,
    dirty: Arc<Mutex<Dirty>>,
    lsp_dirty: Arc<Mutex<LspWatchQueue>>,
    invalidated: Arc<AtomicBool>,
    refreshed_keys: Option<(WatchKeys, WatchKeys)>,
}

// One installer per process. A folder switch drops the old receiver/touched state;
// stale queued installs are skipped and a late result cannot replace the new root.
struct WatchRequest {
    root: PathBuf,
    ctx: egui::Context,
    touched: std::sync::Weak<Mutex<Touched>>,
    generation: std::sync::Weak<()>,
    result: Sender<Option<Watch>>,
    refresh_keys: Option<(WatchKeys, Vec<PathBuf>)>,
}

// A healthy native subscription needs no GUI repaint to check its identity.
// The existing single installer owns these deadlines; generations disappear
// with their Explorer, and only a real invalidation wakes the UI.
struct RootMonitor {
    root: PathBuf,
    ctx: egui::Context,
    generation: std::sync::Weak<()>,
    invalidated: std::sync::Weak<AtomicBool>,
    identity: Option<RootIdentity>,
    at: Instant,
}

impl RootMonitor {
    fn alive(&self) -> bool {
        self.generation.strong_count() != 0
            && self.invalidated.upgrade().is_some_and(|flag| !flag.load(Ordering::Relaxed))
    }

    fn probe(&mut self) -> bool {
        if !self.alive() { return false; }
        let observation = observe_watch_root(&self.root);
        // The root can change while native metadata is being read. No result
        // from an expired generation can affect a replacement subscription.
        if !self.alive() { return false; }
        let rearm = match observation {
            RootObservation::Absent => true,
            // Never adopt a newly available identity on a watcher whose
            // installation could not establish that identity.
            RootObservation::Present(identity) => self.identity.as_ref() != Some(&identity),
            RootObservation::Unknown => false,
        };
        if rearm {
            if let Some(flag) = self.invalidated.upgrade()
                && self.generation.strong_count() != 0
                && !flag.swap(true, Ordering::Relaxed)
            {
                self.ctx.request_repaint();
            }
            false
        } else {
            self.at = Instant::now() + ROOT_PROBE_INTERVAL;
            true
        }
    }
}

enum WatchWork {
    Install(WatchRequest),
    Retire(Watch),
}

fn watch_work(work: WatchWork) {
    static INSTALLER: std::sync::OnceLock<Sender<WatchWork>> = std::sync::OnceLock::new();
    let tx = INSTALLER.get_or_init(|| {
        let (tx, rx) = channel::<WatchWork>();
        std::thread::spawn(move || {
            let mut monitors = Vec::<RootMonitor>::new();
            loop {
                let now = Instant::now();
                monitors.retain_mut(|monitor| monitor.alive() && (now < monitor.at || monitor.probe()));
                let work = match monitors.iter().map(|monitor| monitor.at).min() {
                    Some(at) => match rx.recv_timeout(at.saturating_duration_since(Instant::now())) {
                        Ok(work) => work,
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                    },
                    None => match rx.recv() {
                        Ok(work) => work,
                        Err(_) => break,
                    },
                };
                match work {
                    WatchWork::Install(request) => {
                        if request.generation.strong_count() == 0 { continue; }
                        if let Some(touched) = request.touched.upgrade() {
                            let mut monitor = None;
                            let watch = Watch::start(&request.root, &request.ctx, touched).map(|(mut watch, identity)| {
                                // Windows resolved spellings can change across
                                // a root replacement. Compare the key snapshot
                                // on delivery; new tab lists must win.
                                watch.refreshed_keys = request.refresh_keys.map(|(prior, paths)| {
                                    (prior, Arc::new(watch_file_keys(&paths)))
                                });
                                monitor = Some(RootMonitor {
                                    root: request.root, ctx: request.ctx.clone(),
                                    generation: request.generation.clone(), invalidated: Arc::downgrade(&watch.invalidated),
                                    identity, at: Instant::now() + ROOT_PROBE_INTERVAL,
                                });
                                watch
                            });
                            if request.generation.strong_count() != 0 && request.result.send(watch).is_ok() {
                                if let Some(monitor) = monitor { monitors.push(monitor); }
                                request.ctx.request_repaint();
                            }
                        }
                    }
                    // Native watcher destruction may wait for its backend.
                    // Do not make the UI wait while rearming a subscription.
                    WatchWork::Retire(watch) => drop(watch),
                }
            }
        });
        tx
    });
    let _ = tx.send(work);
}

// FSEvents reports physical paths, while the Explorer and tabs can use a symlink
// spelling (for example /var vs /private/var). Resolve only the root, off the UI
// thread. Event children may already be gone, so never canonicalize them.
struct WatchRoot {
    display: PathBuf,
    #[cfg(target_os = "macos")]
    physical: Option<PathBuf>,
}

fn watch_file_keys(paths: &[PathBuf]) -> HashSet<String> {
    let mut keys = HashSet::with_capacity(paths.len());
    for path in paths {
        keys.insert(path_key(path));
        #[cfg(windows)]
        keys.insert(crate::lsp::resolved_path_key(path));
        #[cfg(target_os = "macos")]
        if let Some(alias) = crate::paths::mac_system_alias(path) { keys.insert(path_key(&alias)); }
    }
    keys
}

impl WatchRoot {
    fn native(&self) -> &Path {
        #[cfg(target_os = "macos")]
        if let Some(physical) = &self.physical { return physical; }
        &self.display
    }

    fn display_path<'a>(&self, event_path: &'a Path) -> Option<std::borrow::Cow<'a, Path>> {
        #[cfg(target_os = "macos")]
        {
            if let Some(root) = &self.physical
                && let Ok(relative) = event_path.strip_prefix(root)
            {
                return Some(std::borrow::Cow::Owned(self.display.join(relative)));
            }
            if !event_path.starts_with(&self.display) { return None; }
        }
        Some(std::borrow::Cow::Borrowed(event_path))
    }

    fn touches(&self, path: &Path, files: &HashSet<String>) -> bool {
        #[cfg(target_os = "macos")]
        if path == self.native() || path == self.display { return true; }
        if files.contains(&path_key(path)) { return true; }
        #[cfg(windows)]
        if files.contains(&crate::lsp::resolved_path_key(path)) { return true; }
        #[cfg(target_os = "macos")]
        match self.display_path(path) {
            Some(std::borrow::Cow::Owned(display)) => return files.contains(&path_key(&display)),
            None => return true, // Unknown/root-scoped hint: check open documents, not this path.
            Some(std::borrow::Cow::Borrowed(_)) => {}
        }
        false
    }
}

impl Watch {
    fn start(root: &Path, ctx: &egui::Context, touched: Arc<Mutex<Touched>>) -> Option<(Self, Option<RootIdentity>)> {
        let before = observe_watch_root(root);
        if matches!(before, RootObservation::Absent) { return None; }
        let invalidated = Arc::new(AtomicBool::new(false));
        let invalidation = invalidated.clone();
        let dirty = Arc::new(Mutex::new(Dirty::default()));
        // Registration may race the server's first workspace scan. Seed
        // a coarse refresh on the worker, before callbacks acquire the queue.
        let mut lsp_queue = LspWatchQueue::default();
        lsp_queue.rescan();
        let lsp_dirty = Arc::new(Mutex::new(lsp_queue));
        let lsp_events = lsp_dirty.clone();
        let base = WatchRoot {
            display: root.to_path_buf(),
            #[cfg(target_os = "macos")]
            physical: {
                let real = root.canonicalize().ok()?;
                (real != root).then_some(real)
            },
        };
        let watch_path = base.native().to_path_buf();
        let (shared, ctx) = (dirty.clone(), ctx.clone());
        let mut watcher = notify::RecommendedWatcher::new(move |event: notify::Result<notify::Event>| {
            // A root-specific removal/rename, or a backend error, may detach
            // this subscription even when the same directory later returns.
            // Other ordinary descendant events do not trigger re-registration.
            if invalidation.load(Ordering::Relaxed) { return; }
            if match &event {
                Err(_) => true,
                Ok(e) => matches!(e.kind, EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_)))
                    && e.paths.iter().any(|path| path.as_path() == base.native() || path == &base.display),
            } {
                invalidation.store(true, Ordering::Relaxed);
                ctx.request_repaint();
            }
            if let Ok(mut queue) = lsp_events.lock() {
                queue.record(&base, &event);
                if queue.at.is_some() { ctx.request_repaint_after(SETTLE); }
            }
            // 開いているファイルの中身の変化は、一覧とは別に覚える。
            if let Ok(mut touched) = touched.lock()
                && !touched.files.is_empty()
                && match &event {
                    Ok(e) => !matches!(e.kind, EventKind::Access(_))
                        && (e.need_rescan() || (cfg!(target_os = "macos") && e.paths.is_empty())
                            || e.paths.iter().any(|p| base.touches(p, &touched.files))),
                    Err(_) => cfg!(target_os = "macos"),
                }
            {
                touched.at.get_or_insert_with(Instant::now);
                ctx.request_repaint_after(SETTLE);
            }
            let Ok(mut dirty) = shared.lock() else { return };
            match event {
                Ok(event) if !(event.need_rescan() || (cfg!(target_os = "macos") && event.paths.is_empty())) => {
                    // 中身の変更では一覧は変わらないので、増減と改名だけを見る。
                    if !matches!(
                        event.kind,
                        EventKind::Create(_)
                            | EventKind::Remove(_)
                            | EventKind::Modify(ModifyKind::Name(_))
                            | EventKind::Any
                            | EventKind::Other
                    ) {
                        return;
                    }
                    for path in &event.paths {
                        let Some(path) = base.display_path(path) else {
                            dirty.all = true;
                            break;
                        };
                        if path.strip_prefix(&base.display).is_ok_and(listing::under_git) { continue; }
                        #[cfg(target_os = "macos")]
                        if path.as_ref() == base.display {
                            dirty.all = true;
                            break;
                        }
                        let Some(parent) = path.parent() else { continue };
                        if dirty.dirs.len() + dirty.replaced.len() >= 1024 {
                            dirty.all = true;
                            break;
                        }
                        if !dirty.dirs.contains(parent) {
                            dirty.dirs.insert(parent.to_path_buf());
                        }
                        // A swap by rename may leave the parent listing
                        // identical while all cached children are obsolete.
                        dirty.replaced.insert(path.into_owned());
                    }
                }
                _ => dirty.all = true,
            }
            if dirty.all || !dirty.dirs.is_empty() {
                ctx.request_repaint_after(Duration::from_millis(150));
            }
        }, notify::Config::default().with_follow_symlinks(false)).ok()?;
        watcher.watch(&watch_path, RecursiveMode::Recursive).ok()?;
        let after = observe_watch_root(root);
        let identity = match (before, after) {
            (RootObservation::Present(a), RootObservation::Present(b)) if a == b => Some(b),
            // Some filesystems do not implement native identity. Keep the
            // previous event-only subscription behavior when both probes
            // agree that identity is unknown.
            (RootObservation::Unknown, RootObservation::Unknown) => None,
            // A root that vanished, changed, or became observable only after
            // registration has not proved that the watcher attached to it.
            _ => return None,
        };
        Some((Self { _watcher: watcher, dirty, lsp_dirty, invalidated, refreshed_keys: None }, identity))
    }
}

#[derive(Clone, PartialEq, Eq)]
enum InputKind {
    NewFile,
    NewFolder,
    Rename(PathBuf),
}

/// ツリー内の名前入力欄。
struct NameInput {
    kind: InputKind,
    dir: PathBuf,
    text: String,
    /// 改名の対象がフォルダーか(アイコン用)。
    folder: bool,
    error: Option<String>,
    just_opened: bool,
}

/// ツリーの 1 行。
enum Row<'a> {
    Entry { entry: &'a Entry, depth: usize, open: bool },
    Input { depth: usize },
    Message { depth: usize, text: &'a str },
}

enum Op {
    Open(PathBuf),
    Toggle(PathBuf),
    NewFile(PathBuf),
    NewFolder(PathBuf),
    Rename(PathBuf),
    Delete(PathBuf),
    CopyText(String),
    Reveal(PathBuf),
    Refresh,
    CollapseAll,
    /// プラグインのメニュー項目。
    Plugin(MenuItem),
}

fn flatten<'a>(
    rows: &mut Vec<Row<'a>>,
    dir: &Path,
    depth: usize,
    cache: &'a HashMap<PathBuf, Listing>,
    expanded: &HashSet<PathBuf>,
    input: Option<&NameInput>,
) {
    if input.is_some_and(|i| !matches!(i.kind, InputKind::Rename(_)) && i.dir == dir) {
        rows.push(Row::Input { depth });
    }
    match cache.get(dir) {
        None => rows.push(Row::Message { depth, text: crate::i18n::mark("Loading…") }),
        Some(Err(e)) => rows.push(Row::Message { depth, text: e }),
        Some(Ok(entries)) => {
            for entry in entries {
                let open = entry.is_dir && expanded.contains(&entry.path);
                if input.is_some_and(|i| matches!(&i.kind, InputKind::Rename(p) if *p == entry.path)) {
                    rows.push(Row::Input { depth });
                } else {
                    rows.push(Row::Entry { entry, depth, open });
                }
                if open {
                    flatten(rows, &entry.path, depth + 1, cache, expanded, input);
                }
            }
        }
    }
}

/// コンテキストメニューの「新規作成」などの共通部分。
fn folder_menu(ui: &mut egui::Ui, dir: &Path, ops: &mut Vec<Op>) {
    if ui.button(crate::i18n::t("New File")).clicked() {
        ops.push(Op::NewFile(dir.to_path_buf()));
        ui.close();
    }
    if ui.button(crate::i18n::t("New Folder")).clicked() {
        ops.push(Op::NewFolder(dir.to_path_buf()));
        ui.close();
    }
}

pub(crate) fn reveal_label(is_directory: bool) -> std::borrow::Cow<'static, str> {
    if cfg!(target_os = "macos") {
        crate::i18n::t("Reveal in Finder")
    } else if cfg!(target_os = "linux") {
        // xdg-open opens directories; it does not select a file in the desktop file manager.
        if is_directory { crate::i18n::t("Open Folder in File Manager") } else { crate::i18n::t("Open Containing Folder") }
    } else {
        crate::i18n::t("Reveal in File Explorer")
    }
}

pub(crate) fn file_manager_error(error: &std::io::Error) -> String {
    if cfg!(target_os = "macos") {
        crate::i18n::tf("Cannot launch Finder: {error}", &[("error", &error)])
    } else if cfg!(target_os = "linux") {
        crate::i18n::tf("Cannot launch File Manager: {error}", &[("error", &error)])
    } else {
        crate::i18n::tf("Cannot launch File Explorer: {error}", &[("error", &error)])
    }
}

fn entry_menu(ui: &mut egui::Ui, root: &Path, entry: &Entry, menus: &Menus, ops: &mut Vec<Op>) {
    let context = MenuContext { path: Some(&entry.path), is_dir: entry.is_dir, has_selection: false };
    let items = menus.items(MenuLocation::ExplorerContext, &context);
    if !items.is_empty() {
        for item in items {
            if ui.button(&item.title).clicked() {
                ops.push(Op::Plugin(item));
                ui.close();
            }
        }
        ui.separator();
    }
    let dir = if entry.is_dir { entry.path.as_path() } else { entry.path.parent().unwrap_or(root) };
    folder_menu(ui, dir, ops);
    ui.separator();
    if ui.button(crate::i18n::t("Rename")).clicked() {
        ops.push(Op::Rename(entry.path.clone()));
        ui.close();
    }
    if ui.button(crate::i18n::t("Delete")).clicked() {
        ops.push(Op::Delete(entry.path.clone()));
        ui.close();
    }
    ui.separator();
    if ui.button(crate::i18n::t("Copy Path")).clicked() {
        ops.push(Op::CopyText(entry.path.display().to_string()));
        ui.close();
    }
    if ui.button(crate::i18n::t("Copy Relative Path")).clicked() {
        let relative = entry.path.strip_prefix(root).unwrap_or(&entry.path);
        ops.push(Op::CopyText(relative.display().to_string()));
        ui.close();
    }
    if ui.button(reveal_label(entry.is_dir)).clicked() {
        ops.push(Op::Reveal(entry.path.clone()));
        ui.close();
    }
}

/// Open the directory itself, rather than selecting it in its parent folder.
/// Create the user plugin directory on demand if it does not exist yet.
pub(crate) fn open_directory_in_file_manager(
    path: &Path,
    on_async_error: impl FnOnce(std::io::Error) + Send + 'static,
) -> std::io::Result<()> {
    let directory = prepare_directory(path)?;
    #[cfg(windows)]
    {
        let _ = on_async_error;
        open_with_explorer(&directory, false)
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    return launch_directory(&directory, false, None, on_async_error);
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        let _ = (directory, on_async_error);
        Err(std::io::ErrorKind::Unsupported.into())
    }
}

fn prepare_directory(path: &Path) -> std::io::Result<PathBuf> {
    let directory = std::path::absolute(path)?;
    std::fs::create_dir_all(&directory)?;
    if !directory.is_dir() {
        return Err(std::io::ErrorKind::NotADirectory.into());
    }
    Ok(directory)
}

#[cfg(windows)]
fn system_explorer() -> std::io::Result<PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemWindowsDirectoryW(buffer: *mut u16, size: u32) -> u32;
    }

    // Ask Windows itself rather than trusting the environment or executable search order.
    let mut buffer = vec![0u16; 260];
    loop {
        // SAFETY: the buffer holds size writable UTF-16 units and is live through the call.
        let len = unsafe { GetSystemWindowsDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) };
        if len == 0 {
            return Err(std::io::Error::last_os_error());
        }
        if (len as usize) < buffer.len() {
            let directory = PathBuf::from(OsString::from_wide(&buffer[..len as usize]));
            if !directory.is_absolute() {
                return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "Windows returned a relative directory"));
            }
            return Ok(directory.join("explorer.exe"));
        }
        // An insufficient buffer returns the required size including its terminator.
        buffer.resize(len as usize, 0);
    }
}

#[cfg(windows)]
fn explorer_argument(path: &Path, select: bool) -> std::ffi::OsString {
    let mut argument = std::ffi::OsString::from(if select { "/select,\"" } else { "\"" });
    argument.push(path);
    argument.push("\"");
    argument
}

#[cfg(windows)]
fn open_with_explorer(path: &Path, select: bool) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    std::process::Command::new(system_explorer()?)
        .raw_arg(explorer_argument(path, select))
        .spawn()
        .map(drop)
}

#[cfg(windows)]
pub(crate) fn reveal_in_file_manager(path: &Path) -> std::io::Result<()> {
    open_with_explorer(&std::path::absolute(path)?, true)
}

#[cfg(target_os = "linux")]
pub(crate) fn reveal_in_file_manager(path: &Path) -> std::io::Result<()> {
    // Keep reveal's existing synchronous spawn error contract without waiting for xdg-open to exit.
    let (started, result) = channel();
    launch_directory(&reveal_directory(path)?, false, Some(started), |_| {})?;
    result.recv().map_err(std::io::Error::other)?
}

#[cfg(target_os = "macos")]
pub(crate) fn reveal_in_file_manager(path: &Path) -> std::io::Result<()> {
    let (started, result) = channel();
    launch_directory(&std::path::absolute(path)?, true, Some(started), |_| {})?;
    result.recv().map_err(std::io::Error::other)?
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn launch_directory(
    path: &Path,
    select: bool,
    started: Option<Sender<std::io::Result<()>>>,
    on_async_error: impl FnOnce(std::io::Error) + Send + 'static,
) -> std::io::Result<()> {
    use std::process::{Command, Stdio};

    let path = path.to_owned();
    // The worker owns the child from start to finish. Failure to start a thread leaves no child.
    std::thread::Builder::new().spawn(move || {
        #[cfg(target_os = "linux")]
        let mut command = { let _ = select; Command::new("xdg-open") };
        #[cfg(target_os = "macos")]
        let mut command = {
            let mut command = Command::new("/usr/bin/open");
            if select { command.arg("-R"); }
            command
        };
        let child = command.arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        let mut child = match child {
            Ok(child) => child,
            Err(error) => {
                if let Some(started) = started {
                    let _ = started.send(Err(error));
                } else {
                    on_async_error(error);
                }
                return;
            }
        };
        if let Some(started) = started {
            let _ = started.send(Ok(()));
        }
        if let Err(error) = check_open_status(child.wait()) {
            on_async_error(error);
        }
    })?;
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn check_open_status(status: std::io::Result<std::process::ExitStatus>) -> std::io::Result<()> {
    let status = status?;
    if status.success() {
        Ok(())
    } else {
        let program = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
        Err(std::io::Error::other(format!("{program}: {status}")))
    }
}

#[cfg(target_os = "linux")]
fn reveal_directory(path: &Path) -> std::io::Result<PathBuf> {
    let absolute = std::path::absolute(path)?;
    if absolute.is_dir() {
        return Ok(absolute);
    }
    absolute.parent().map(Path::to_path_buf)
        .ok_or_else(|| std::io::ErrorKind::InvalidInput.into())
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub(crate) fn reveal_in_file_manager(_path: &Path) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

impl Explorer {
    pub fn set_root(&mut self, root: PathBuf) {
        if self.root.as_ref() == Some(&root) {
            return;
        }
        self.stop_watch();
        let deletes = std::mem::take(&mut self.deletes);
        *self = Self { root: Some(root), deletes, ..Self::default() };
    }

    pub(crate) fn clear_root(&mut self) {
        self.stop_watch();
        let deletes = std::mem::take(&mut self.deletes);
        *self = Self { deletes, ..Self::default() };
    }

    pub fn root(&self) -> Option<&Path> {
        self.root.as_deref()
    }

    #[cfg(windows)]
    pub(crate) fn diagnostic_aliases(&self) -> HashMap<String, Option<&Path>> {
        let mut aliases = HashMap::new();
        for path in self.cache.values().filter_map(|entries| entries.as_ref().ok())
            .flat_map(|entries| entries.iter().map(|entry| entry.path.as_path()))
            .chain(self.root())
        {
            aliases.entry(path_key(path).to_ascii_lowercase())
                .and_modify(|known| { if *known != Some(path) { *known = None; } })
                .or_insert(Some(path));
        }
        aliases
    }

    pub(crate) fn delete_dialog_open(&self) -> bool {
        self.confirm_delete.is_some()
    }

    /// 名前の入力欄(新規作成・名前の変更)が開いているか。
    #[cfg(test)]
    pub(crate) fn is_naming(&self) -> bool {
        self.input.is_some()
    }

    /// `path` をツリーで選び、見える位置まで開く。
    #[cfg(test)]
    pub fn reveal(&mut self, path: &Path) {
        self.reveal_while_editing(path, false, None);
    }

    pub(crate) fn reveal_while_editing(&mut self, path: &Path, is_dir: bool, active: Option<&Path>) {
        let Some(root) = self.root.clone() else { return };
        if !self.reveal_entry(&root, path, is_dir) { return; }
        self.collapsed = false;
        // An explicit reveal must survive the next frame, until the document actually changes.
        self.last_active = active.map(Path::to_path_buf);
    }

    /// 読み込み済みのフォルダーを読み直す。
    pub fn refresh(&mut self, ctx: &egui::Context) {
        let Some(root) = self.root.clone() else { return };
        let root_in_list = self.cache.contains_key(&root);
        let dirs: Vec<PathBuf> = self.cache.keys().cloned().collect();
        for dir in dirs {
            self.reload(&dir, &root, ctx);
        }
        // The cached root was requested in the loop. A separate watcher
        // event or subsequent external refresh must still mark it dirty.
        if !root_in_list { self.loader.request(&root, ctx); }
    }

    /// Git status and Explorer-only ignore decoration are independent.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        active: Option<&Path>,
        git: &mut GitState,
        colored_folders: bool,
    ) -> Vec<AppAction> {
        let mut actions = Vec::new();
        let Some(root) = self.root.clone() else {
            egui::Frame::new().inner_margin(egui::Margin::symmetric(16, 4)).show(ui, |ui| {
                ui.add(egui::Label::new(egui::RichText::new(crate::i18n::t("You have not opened a folder yet.")).color(theme.text_dim)).wrap());
                ui.add_space(8.0);
                if crate::ui::widgets::button(ui, theme, &crate::i18n::t("Open Folder"), true).clicked() {
                    actions.push(AppAction::RunCommand("file.openFolder".into()));
                }
                ui.add_space(4.0);
                if ui.link(crate::i18n::t("Open Recent Folder")).clicked() {
                    actions.push(AppAction::RunCommand("file.openRecent".into()));
                }
            });
            return actions;
        };
        let ctx = ui.ctx().clone();
        self.update(&root, &ctx);
        self.follow_active(&root, active);

        let mut ops = Vec::new();
        self.header(ui, theme, &root, &mut ops);
        if !self.collapsed || self.input.is_some() {
            self.tree(ui, theme, &root, active, git, &mut ops, &mut actions, colored_folders);
        }
        for op in ops {
            self.apply(op, &ctx, &mut actions);
        }
        self.delete_dialog(&ctx, theme, &root);
        actions
    }

    fn stop_watch(&mut self) {
        // Observations, queued registrations and callbacks are generation
        // owned. Drop the generation before retiring the backend.
        self.watch_generation = Arc::new(());
        if let Some(watch) = self.watch.take() {
            watch.invalidated.store(true, Ordering::Relaxed);
            watch_work(WatchWork::Retire(watch));
        }
        self.watch_pending = None;
    }

    fn retire_watch(&mut self, now: Instant) {
        self.stop_watch();
        // A fresh touched queue prevents delayed events from contaminating the
        // replacement subscription; the existing immutable keys are reused.
        self.touched = Arc::new(Mutex::new(Touched {
            files: self.watched_keys.clone(), at: Some(now), told: None,
        }));
        self.watch_retry_at = Some(now + POLL_INTERVAL);
        self.last_poll = None;
        self.last_file_poll = None;
    }

    fn start_watch(&mut self, root: &Path, ctx: &egui::Context) {
        let now = Instant::now();
        if let Some(rx) = &self.watch_pending {
            match rx.try_recv() {
                Ok(mut watch) => {
                    // Cover changes between the first listing and callback registration.
                    if let Some(watch) = &mut watch {
                        watch.dirty.lock().unwrap_or_else(|e| e.into_inner()).all = true;
                        let mut touched = self.touched.lock().unwrap_or_else(|e| e.into_inner());
                        if let Some((prior, fresh)) = watch.refreshed_keys.take()
                            && Arc::ptr_eq(&prior, &self.watched_keys)
                        {
                            self.watched_keys = fresh.clone();
                            touched.files = fresh;
                        }
                        touched.at = Some(now);
                        self.watch_retry_at = None;
                    } else {
                        self.watch_retry_at = Some(now + POLL_INTERVAL);
                    }
                    self.watch = watch;
                    self.watch_pending = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.watch_pending = None;
                    self.watch_retry_at = Some(now + POLL_INTERVAL);
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }

        if self.watch.as_ref().is_some_and(|watch| watch.invalidated.load(Ordering::Relaxed)) {
            self.retire_watch(now);
        }
        if self.watch.is_none() && self.watch_pending.is_none() {
            let at = self.watch_retry_at.unwrap_or(now);
            if now >= at {
                let (result, rx) = channel();
                self.watch_pending = Some(rx);
                let refresh_keys = (self.watch_retry_at.is_some() && !self.watched_files.is_empty())
                    .then(|| (self.watched_keys.clone(), self.watched_files.clone()));
                watch_work(WatchWork::Install(WatchRequest {
                    root: root.to_path_buf(), ctx: ctx.clone(), touched: Arc::downgrade(&self.touched),
                    generation: Arc::downgrade(&self.watch_generation), result, refresh_keys,
                }));
            } else {
                // Only an unavailable watcher needs the ordinary polling
                // wake. There is no healthy-subscription countdown on the UI.
                ctx.request_repaint_after(POLL_INTERVAL);
            }
        }
    }

    /// 開いているファイル。フォルダーの中のものは、外で書き換わったら `files_touched` で分かる。
    /// (フォルダーの監視を使うので、ファイルごとの監視は増やさない。)
    pub fn watch_files<'a>(&mut self, ctx: &egui::Context, files: impl Iterator<Item = &'a Path> + Clone) {
        let Some(root) = self.root.clone() else { return };
        self.start_watch(&root, ctx);
        if files.clone().eq(self.watched_files.iter().map(PathBuf::as_path)) {
            return;
        }
        self.watched_files = files.map(Path::to_path_buf).collect();
        let keys = Arc::new(watch_file_keys(&self.watched_files));
        self.watched_keys = keys.clone();
        if let Ok(mut touched) = self.touched.lock() {
            touched.files = keys;
        }
    }

    /// Drain independent of Explorer visibility. The app configures the
    /// current workspace trust and language server before forwarding this.
    /// Switching roots drops the old Watch and therefore all old queued paths.
    pub(crate) fn take_lsp_watch(&mut self, ctx: &egui::Context) -> Option<LspWatchBatch> {
        let watch = self.watch.as_ref()?;
        // This may be called before watch_files in the current frame. Never
        // forward queued paths from a subscription already known to be stale.
        if watch.invalidated.load(Ordering::Relaxed) {
            ctx.request_repaint();
            return None;
        }
        match watch.lsp_dirty.try_lock() {
            Ok(mut queue) => queue.take(ctx),
            Err(std::sync::TryLockError::WouldBlock) => {
                // Native metadata calls can stall on a slow or disconnected
                // volume. Never block the editor frame behind this queue.
                ctx.request_repaint_after(SETTLE);
                None
            }
            Err(std::sync::TryLockError::Poisoned(_)) => None,
        }
    }

    /// 開いているファイルが書き換わって、書き込みが落ち着いた。
    pub fn files_touched(&mut self, ctx: &egui::Context) -> bool {
        let Ok(mut touched) = self.touched.lock() else { return false };
        if self.watch.is_none() && !touched.files.is_empty() {
            ctx.request_repaint_after(POLL_INTERVAL);
            if self.last_file_poll.get_or_insert_with(Instant::now).elapsed() >= POLL_INTERVAL {
                self.last_file_poll = Some(Instant::now());
                return true;
            }
        }
        let Some(at) = touched.at else { return false };
        let mut wait = SETTLE.saturating_sub(at.elapsed());
        // 書き込まれ続けるファイル(ログなど)を、何度も読み直さない。
        if let Some(told) = touched.told {
            wait = wait.max(RELOAD_INTERVAL.saturating_sub(told.elapsed()));
        }
        if wait.is_zero() {
            touched.at = None;
            touched.told = Some(Instant::now());
            true
        } else {
            ctx.request_repaint_after(wait);
            false
        }
    }

    /// 監視結果と別スレッドの結果を取り込む。
    fn update(&mut self, root: &Path, ctx: &egui::Context) {
        self.start_watch(root, ctx);
        if !std::mem::replace(&mut self.listed, true) {
            self.loader.request(root, ctx);
        }

        while let Ok((dir, result)) = self.loader.rx.try_recv() {
            let again = self.loader.pending.remove(&dir);
            // 外で消された(改名された)フォルダーは忘れる。残すと読み直しのたびに失敗し続ける。
            if result.is_err()
                && dir != root
                && std::fs::metadata(&dir).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            {
                self.forget(&dir);
                continue;
            }
            if again == Some(true) {
                self.loader.request(&dir, ctx);
            }
            self.cache.insert(dir, result);
        }



        let dirty = match &self.watch {
            Some(watch) => watch.dirty.lock().map(|mut d| std::mem::take(&mut *d)).unwrap_or_default(),
            None => {
                ctx.request_repaint_after(POLL_INTERVAL);
                let due = self.last_poll.is_none_or(|t| t.elapsed() >= POLL_INTERVAL);
                if due {
                    self.last_poll = Some(Instant::now());
                }
                Dirty { all: due, ..Dirty::default() }
            }
        };
        let changed: Vec<PathBuf> = if dirty.all {
            // Include in-flight reads: a snapshot taken before registration or a
            // dropped-event rescan must not become the final cached listing.
            self.cache.keys().chain(self.loader.pending.keys().filter(|d| self.watch.is_some() && !self.cache.contains_key(*d))).cloned().collect()
        } else {
            // Reload a structural event's cached subtree as well as its
            // parent. Pending reads are flagged for another pass.
            if dirty.replaced.is_empty() {
                dirty.dirs.into_iter()
                    .filter(|d| self.cache.contains_key(d) || self.loader.pending.contains_key(d))
                    .collect()
            } else {
                self.cache.keys().chain(self.loader.pending.keys().filter(|d| !self.cache.contains_key(*d)))
                    .filter(|dir| dirty.dirs.contains(*dir) || dirty.replaced.iter().any(|path| dir.starts_with(path)))
                    .cloned().collect()
            }
        };
        for dir in changed {
            self.reload(&dir, root, ctx);
        }
    }

    /// Drain independently of whether the Explorer sidebar is displayed.
    pub(crate) fn delete_actions(&mut self, ctx: &egui::Context) -> Vec<AppAction> {
        let mut actions = Vec::new();
        while let Ok((path, result)) = self.deletes.rx.try_recv() {
            match result {
                Ok(()) => {
                    if self.root.as_ref().is_some_and(|root| path.starts_with(root)) {
                        self.forget(&path);
                        if let Some(parent) = path.parent() {
                            self.loader.request(parent, ctx);
                        }
                    }
                    actions.push(AppAction::FileDeleted(path));
                }
                Err(e) => actions.push(AppAction::Notify(crate::i18n::tf("Cannot delete {path}: {error}", &[("path", &path.display()), ("error", &e)]))),
            }
        }
        actions
    }

    /// 表示中なら読み直し、閉じているなら次に開くときまで捨てる。
    fn reload(&mut self, dir: &Path, root: &Path, ctx: &egui::Context) {
        if dir == root || self.expanded.contains(dir) {
            self.loader.request(dir, ctx);
        } else {
            self.cache.remove(dir);
        }
    }

    /// 削除・改名されたパス以下の状態を捨てる。
    fn forget(&mut self, path: &Path) {
        self.expanded.retain(|p| !p.starts_with(path));
        self.cache.retain(|p, _| !p.starts_with(path));
        if self.selected.as_ref().is_some_and(|(p, _)| p.starts_with(path)) {
            self.selected = None;
        }
    }

    /// アクティブなファイルが変わったら、ツリー上で見えるようにする。
    fn follow_active(&mut self, root: &Path, active: Option<&Path>) {
        if self.last_active.as_deref() == active {
            return;
        }
        self.last_active = active.map(Path::to_path_buf);
        let Some(active) = active else { return };
        self.reveal_entry(root, active, false);
    }

    fn reveal_entry(&mut self, root: &Path, path: &Path, is_dir: bool) -> bool {
        // Store the tree's spelling, rather than the native file picker's alias.
        // The Windows workspace root uses the stored spelling, while a tab or
        // file picker may retain an 8.3 name or alternate case. Resolve only
        // when revealing (not on every frame) and keep the exact root match.
        #[cfg(windows)]
        let stored = crate::lsp::explorer_entry_spelling(path);
        #[cfg(windows)]
        let path = stored.as_deref().filter(|p| p.starts_with(root)).unwrap_or(path);
        let Some(relative) = crate::paths::explorer_relative(path, root) else { return false };
        let mapped;
        let path = if path.starts_with(root) { path } else {
            mapped = root.join(relative);
            &mapped
        };
        for dir in path.ancestors().skip(1).take_while(|d| *d != root && d.starts_with(root)) {
            self.expanded.insert(dir.to_path_buf());
        }
        self.selected = Some((path.to_path_buf(), is_dir));
        self.scroll_to = Some(path.to_path_buf());
        true
    }

    /// 新規作成の対象フォルダー: 選択中のフォルダー、または選択中のファイルの親。
    fn target_dir(&self, root: &Path) -> PathBuf {
        match &self.selected {
            Some((path, true)) => path.as_path(),
            Some((path, false)) => path.parent().unwrap_or(root),
            None => root,
        }.to_path_buf()
    }

    fn header(&mut self, ui: &mut egui::Ui, theme: &Theme, root: &Path, ops: &mut Vec<Op>) {
        let name = root.file_name().unwrap_or(root.as_os_str()).to_string_lossy().to_uppercase();
        let count = self.cache.get(root).and_then(|l| l.as_ref().ok()).map(Vec::len);
        let mut open = !self.collapsed;
        let response = crate::ui::widgets::section_header(ui, theme, "explorer-root", &name, count, &mut open);
        self.collapsed = !open;
        let bar = response.rect;
        response.on_hover_text(root.display().to_string());
        // 操作ボタンは見出しの右端に重ねる(見出しはホバー中だけ出す)。
        let hovered = ui.rect_contains_pointer(bar);
        let reveal = crate::ui::widgets::ease(ui.ctx(), Id::unique("explorer-header-actions"), hovered);
        if reveal > 0.0 {
            let area = Rect::from_min_max(pos2(bar.right() - 92.0, bar.top()), pos2(bar.right() - 4.0, bar.bottom()));
            // 見出しの文字が、ボタンの後ろに透けないように、見出しと同じ色で隠す(左端は薄くつなぐ)。
            let cover = crate::theme::mix(theme.side_bar, theme.hover, 0.8 * reveal);
            let solid = Rect::from_min_max(pos2(area.left(), bar.top()), bar.right_bottom());
            let painter = ui.painter();
            painter.rect_filled(solid, 0.0, cover);
            let fade = Rect::from_min_max(pos2(area.left() - 14.0, bar.top()), pos2(area.left(), bar.bottom()));
            let clear = cover.gamma_multiply(0.0);
            let mut mesh = egui::Mesh::default();
            mesh.colored_vertex(fade.left_top(), clear);
            mesh.colored_vertex(fade.right_top(), cover);
            mesh.colored_vertex(fade.right_bottom(), cover);
            mesh.colored_vertex(fade.left_bottom(), clear);
            mesh.add_triangle(0, 1, 2);
            mesh.add_triangle(0, 2, 3);
            painter.add(egui::Shape::mesh(mesh));
            ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
                ui.set_opacity(reveal);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if icons::header_button(ui, theme, HeaderIcon::CollapseAll, &crate::i18n::t("Collapse All")).clicked() {
                        ops.push(Op::CollapseAll);
                    }
                    if icons::header_button(ui, theme, HeaderIcon::Refresh, &crate::i18n::t("Refresh")).clicked() {
                        ops.push(Op::Refresh);
                    }
                    if icons::header_button(ui, theme, HeaderIcon::NewFolder, &crate::i18n::t("New Folder")).clicked() {
                        ops.push(Op::NewFolder(self.target_dir(root)));
                    }
                    if icons::header_button(ui, theme, HeaderIcon::NewFile, &crate::i18n::t("New File")).clicked() {
                        ops.push(Op::NewFile(self.target_dir(root)));
                    }
                });
            });
        }
        ui.add_space(2.0);
    }

    #[allow(clippy::too_many_arguments)]
    fn tree(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        root: &Path,
        active: Option<&Path>,
        git: &mut GitState,
        ops: &mut Vec<Op>,
        actions: &mut Vec<AppAction>,
        colored_folders: bool,
    ) {
        let ctx = ui.ctx().clone();
        // 展開されていてまだ読んでいないフォルダーを読み込む。
        let missing: Vec<PathBuf> = self
            .expanded
            .iter()
            .filter(|d| !self.cache.contains_key(*d) && !self.loader.pending.contains_key(*d))
            .cloned()
            .collect();
        for dir in missing {
            self.loader.request(&dir, &ctx);
        }

        let mut rows = Vec::new();
        flatten(&mut rows, root, 0, &self.cache, &self.expanded, self.input.as_ref());

        ui.spacing_mut().item_spacing.y = 0.0;
        let viewport = ui.available_height();
        let mut area = egui::ScrollArea::vertical().id_salt("explorer_tree").auto_shrink(false);

        // 対象の行が画面外なら、そこまでスクロールする。
        let input_row = self
            .input
            .as_ref()
            .filter(|i| i.just_opened)
            .and_then(|_| rows.iter().position(|r| matches!(r, Row::Input { .. })));
        let target_row = input_row.or_else(|| {
            let target = self.scroll_to.as_ref()?;
            rows.iter().position(|r| matches!(r, Row::Entry { entry, .. } if entry.path == *target))
        });
        if let Some(index) = target_row {
            let inner = self.visible_rows.start + 1..self.visible_rows.end.saturating_sub(1);
            if !inner.contains(&index) {
                let offset = index as f32 * ROW_HEIGHT - viewport / 2.0;
                area = area.vertical_scroll_offset(offset.max(0.0));
            }
            self.scroll_to = None;
        } else if self.loader.pending.is_empty() {
            self.scroll_to = None;
        }

        let selected = self.selected.as_ref().map(|(path, _)| path.as_path());
        let menus = &self.plugin_menus;
        let input = &mut self.input;
        let visible_rows = &mut self.visible_rows;
        let diagnostics = &self.diagnostics;
        let mut finish = None;
        area.show_rows(ui, ROW_HEIGHT, rows.len() + 1, |ui, range| {
            *visible_rows = range.clone();
            // Prioritize real visible rows, then a few on either side for
            // scrolling. Never walk the whole expanded tree for Git ignore.
            let before = range.start.saturating_sub(IGNORE_OVERSCAN)..range.start;
            let after = range.end..range.end.saturating_add(IGNORE_OVERSCAN).min(rows.len());
            let visible = range.clone().chain(before.rev()).chain(after).filter_map(|index| match rows.get(index) {
                Some(Row::Entry { entry, .. }) => Some(entry.path.as_path()),
                _ => None,
            });
            let show_ignored = git.prepare_explorer_ignores(visible, &ctx);
            for index in range {
                let width = ui.available_width();
                match rows.get(index) {
                    // 末尾の余白。右クリックするとルートに作成できる。
                    None => {
                        let height = ui.available_height().max(ROW_HEIGHT * 2.0);
                        let (_, rect) = ui.allocate_space(vec2(width, height));
                        let resp = ui.interact(rect, Id::unique("explorer_blank"), Sense::click());
                        resp.context_menu(|ui| {
                            folder_menu(ui, root, ops);
                            if ui.button(crate::i18n::t("Refresh")).clicked() {
                                ops.push(Op::Refresh);
                                ui.close();
                            }
                        });
                    }
                    Some(Row::Message { depth, text }) => {
                        let (rect, _) = ui.allocate_exact_size(vec2(width, ROW_HEIGHT), Sense::hover());
                        ui.painter().text(
                            pos2(rect.left() + LEFT + row_indent(*depth, rect.width()) + 18.0, rect.center().y),
                            Align2::LEFT_CENTER,
                            crate::i18n::t_dyn(text),
                            FontId::proportional(12.0),
                            theme.text_dim,
                        );
                    }
                    Some(Row::Input { depth }) => {
                        let (rect, _) = ui.allocate_exact_size(vec2(width, ROW_HEIGHT), Sense::hover());
                        if let Some(input) = input.as_mut() {
                            finish = name_input_row(ui, theme, rect, *depth, input);
                        }
                    }
                    Some(Row::Entry { entry, depth, open }) => {
                        let (_, rect) = ui.allocate_space(vec2(width, ROW_HEIGHT));
                        // 行番号ではなくパスで識別する。一覧が変わっても、開いているメニューや
                        // クリックが別の項目に移らないように。
                        let resp = ui.interact(rect, Id::unique(("explorer_row", &entry.path)), Sense::click());
                        let is_active = active == Some(entry.path.as_path());
                        let is_selected = selected == Some(entry.path.as_path());
                        let hovered = resp.hovered() || resp.context_menu_opened();
                        let hover_t = crate::ui::widgets::ease(ui.ctx(), resp.id.with("hover"), hovered);
                        // 角丸の行。左右に少し余白を取って、サイドバーの端から浮かせる。
                        let pill = rect.shrink2(vec2(4.0, 1.0));
                        let painter = ui.painter();
                        if hover_t > 0.0 {
                            painter.rect_filled(pill, crate::theme::tokens::radius::SM, theme.hover.gamma_multiply(hover_t));
                        }
                        if is_selected && !is_active {
                            painter.rect_filled(pill, crate::theme::tokens::radius::SM, theme.raised(theme.side_bar, 0.08));
                        }
                        if is_active {
                            painter.rect_filled(pill, crate::theme::tokens::radius::SM, theme.selected_row());
                            let bar = Rect::from_center_size(pos2(pill.left() + 1.0, rect.center().y), vec2(3.0, 14.0));
                            painter.rect_filled(bar, 1.5, theme.accent);
                        }
                        let indent = row_indent(*depth, rect.width());
                        let x = rect.left() + LEFT + indent;
                        let y = rect.center().y;
                        // 階層の縦線。
                        for level in 0..*depth {
                            if level as f32 * INDENT >= indent { break; }
                            let guide = rect.left() + LEFT + level as f32 * INDENT + 6.0;
                            painter.vline(guide, rect.y_range(), egui::Stroke::new(1.0, theme.indent_guide));
                        }
                        // 絵の色は、いまの行の背景(選択・ホバーで変わる)の上で見えるように決める。
                        let row_bg = if is_active {
                            theme.selected_row()
                        } else {
                            crate::ui::widgets::blend(theme.side_bar, theme.hover, hover_t)
                        };
                        // 深い階層でも、絵が右端の印に重ならないようにする。
                        let file_status = git.status_of(&entry.path);
                        let ignored = file_status.is_none() && show_ignored && git.explorer_ignored(&entry.path);
                        let muted = ignored && !is_active && !is_selected && !hovered;
                        let marker = if file_status.is_some() || ignored { 18.0 } else { 4.0 };
                        let icon_clip = rect.with_max_x(rect.right() - marker).intersect(painter.clip_rect());
                        let mut icon_painter = painter.with_clip_rect(icon_clip);
                        if muted { icon_painter.multiply_opacity(0.55); }
                        if entry.is_dir {
                            icons::chevron(&icon_painter, pos2(x + 6.0, y), *open, theme.text_dim);
                            icons::folder_named_on(&icon_painter, pos2(x + 23.0, y), *open, &entry.name, row_bg, colored_folders);
                        } else {
                            icons::file_on(&icon_painter, pos2(x + 23.0, y), &entry.name, row_bg);
                        }
                        let color = file_status.map_or(if muted { theme.text_dim } else { theme.text }, |s| s.color(theme));
                        let diag = diagnostics.get(&path_key(&entry.path)).copied().filter(|d| d.0 + d.1 > 0);
                        let marker_width = 4.0 + if file_status.is_some() || ignored { 14.0 } else { 0.0 } + if diag.is_some() { 18.0 } else { 0.0 };
                        let clip = rect.with_max_x(rect.right() - marker_width).intersect(painter.clip_rect());
                        let name = crate::ui::widgets::fit(painter, &entry.name, FontId::proportional(13.0), color, clip.right() - (x + 36.0));
                        let resp = match (ignored, name.elided) {
                            // Fixed technical tooltip until the next coordinated
                            // core/language-pack release. Do not invalidate the
                            // currently published official pack fingerprints.
                            (true, true) => resp.on_hover_text(format!("Ignored by Git\n{}", entry.path.display())),
                            (true, false) => resp.on_hover_text("Ignored by Git"),
                            (false, true) => resp.on_hover_text(entry.path.display().to_string()),
                            (false, false) => resp,
                        };
                        painter.with_clip_rect(clip).galley(pos2(x + 36.0, y - name.size().y / 2.0), name, color);
                        if let Some((errors, warnings)) = diag {
                            let right = rect.right() - 10.0 - if file_status.is_some() || ignored { 14.0 } else { 0.0 };
                            let (count, tint) = if errors > 0 { (errors, theme.error) } else { (warnings, theme.warning) };
                            if entry.is_dir {
                                painter.circle_filled(pos2(right - 3.0, y), 3.0, tint.gamma_multiply(0.85));
                            } else {
                                let label = if count > 9 { "9+".to_owned() } else { count.to_string() };
                                let font = FontId::proportional(10.5);
                                painter.text(pos2(right, y), Align2::RIGHT_CENTER, label, font, tint);
                            }
                        }
                        if let Some(status) = file_status {
                            let at = pos2(rect.right() - 8.0, y);
                            if entry.is_dir {
                                painter.circle_filled(at - vec2(3.0, 0.0), 3.0, color.gamma_multiply(0.8));
                            } else {
                                let font = FontId::proportional(11.5);
                                painter.text(at, Align2::RIGHT_CENTER, status.letter(), font, color);
                            }
                        } else if ignored {
                            painter.text(pos2(rect.right() - 8.0, y), Align2::RIGHT_CENTER, "I", FontId::proportional(11.5), theme.text_dim);
                        }
                        if resp.clicked() {
                            ops.push(if entry.is_dir {
                                Op::Toggle(entry.path.clone())
                            } else {
                                Op::Open(entry.path.clone())
                            });
                        }
                        resp.context_menu(|ui| entry_menu(ui, root, entry, menus, ops));
                    }
                }
            }
        });
        drop(rows);

        match finish {
            Some(true) => self.commit_input(&ctx, actions),
            Some(false) => self.input = None,
            None => {}
        }
    }

    fn apply(&mut self, op: Op, ctx: &egui::Context, actions: &mut Vec<AppAction>) {
        ctx.request_repaint();
        match op {
            Op::Plugin(item) => actions.push(AppAction::PluginCommand { id: item.command, arg: item.arg }),
            Op::Open(path) => {
                self.selected = Some((path.clone(), false));
                // クリックで開いたときはツリーを動かさない。
                self.last_active = Some(path.clone());
                actions.push(AppAction::OpenFile(path));
            }
            Op::Toggle(path) => {
                self.selected = Some((path.clone(), true));
                if !self.expanded.remove(&path) {
                    self.loader.request(&path, ctx);
                    self.expanded.insert(path);
                }
            }
            Op::NewFile(dir) => self.open_input(InputKind::NewFile, dir, String::new(), ctx),
            Op::NewFolder(dir) => self.open_input(InputKind::NewFolder, dir, String::new(), ctx),
            Op::Rename(path) => {
                if let (Some(dir), Some(name)) = (path.parent(), path.file_name()) {
                    let (dir, name) = (dir.to_path_buf(), name.to_string_lossy().into_owned());
                    self.open_input(InputKind::Rename(path), dir, name, ctx);
                }
            }
            // 削除すると、末尾のピリオドや空白を除いた名前の別の項目が消える。
            Op::Delete(path) if listing::windows_would_trim(&path) => actions.push(AppAction::Notify(
                crate::i18n::t("Items ending in a period or space cannot be deleted here").into_owned(),
            )),
            Op::Delete(path) => {
                let is_dir = path.is_dir();
                self.confirm_delete = Some((path, is_dir));
            }
            Op::CopyText(text) => ctx.copy_text(text),
            Op::Reveal(path) => {
                if let Err(e) = reveal_in_file_manager(&path) {
                    actions.push(AppAction::Notify(file_manager_error(&e)));
                }
            }
            Op::Refresh => self.refresh(ctx),
            Op::CollapseAll => self.expanded.clear(),
        }
    }

    fn open_input(&mut self, kind: InputKind, dir: PathBuf, text: String, ctx: &egui::Context) {
        if self.root.as_deref() != Some(dir.as_path()) && !matches!(kind, InputKind::Rename(_)) {
            // 折りたたまれた親の中に作るときも入力欄が見えるように、ルートの手前まで開く。
            let root = self.root.as_deref();
            let folders = dir.ancestors().take_while(|d| Some(*d) != root);
            self.expanded.extend(folders.map(Path::to_path_buf));
            self.loader.request(&dir, ctx);
        }
        let folder = matches!(&kind, InputKind::Rename(p) if p.is_dir());
        self.input = Some(NameInput { kind, dir, text, folder, error: None, just_opened: true });
    }

    /// 入力欄の名前で作成・改名する。失敗したら入力欄にエラーを出して残す。
    fn commit_input(&mut self, ctx: &egui::Context, actions: &mut Vec<AppAction>) {
        ctx.request_repaint();
        let Some(mut input) = self.input.take() else { return };
        match self.perform(&input, actions) {
            Ok(()) => self.loader.request(&input.dir, ctx),
            Err(e) => {
                input.error = Some(e);
                input.just_opened = true;
                self.input = Some(input);
            }
        }
    }

    fn perform(&mut self, input: &NameInput, actions: &mut Vec<AppAction>) -> Result<(), String> {
        let renaming = match &input.kind {
            InputKind::Rename(from) => Some(from.as_path()),
            _ => None,
        };
        // Accepting the default label must never rewrite an unrepresentable filename.
        if renaming.and_then(Path::file_name).is_some_and(|n| n.to_string_lossy() == input.text) {
            return Ok(());
        }
        let target = listing::target_path(&input.dir, &input.text, renaming)?;
        match &input.kind {
            InputKind::NewFile => {
                std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&target)
                    .map_err(|e| crate::i18n::tf("Cannot create: {error}", &[("error", &e)]))?;
                self.selected = Some((target.clone(), false));
                actions.push(AppAction::OpenFile(target));
            }
            InputKind::NewFolder => {
                std::fs::create_dir(&target).map_err(|e| crate::i18n::tf("Cannot create: {error}", &[("error", &e)]))?;
                self.selected = Some((target, true));
            }
            InputKind::Rename(from) if *from != target => {
                listing::rename_entry(from, &target).map_err(|e| crate::i18n::tf("Cannot rename: {error}", &[("error", &e)]))?;
                self.expanded =
                    self.expanded.drain().map(|p| listing::remap(&p, from, &target).unwrap_or(p)).collect();
                self.cache.retain(|p, _| !p.starts_with(from));
                self.selected = Some((target.clone(), input.folder));
                actions.push(AppAction::FileRenamed { from: from.clone(), to: target });
            }
            InputKind::Rename(_) => {}
        }
        Ok(())
    }

    fn delete_dialog(&mut self, ctx: &egui::Context, theme: &Theme, root: &Path) {
        let Some((path, is_dir)) = &self.confirm_delete else { return };
        let answer = delete_confirmation(ctx, theme, path, root, *is_dir);
        let Some(confirmed) = answer else { return };
        let Some((path, _)) = self.confirm_delete.take() else { return };
        if confirmed {
            let (tx, ctx) = (self.deletes.tx.clone(), ctx.clone());
            std::thread::spawn(move || {
                let result = trash::delete(&path).map_err(|e| e.to_string());
                if tx.send((path, result)).is_ok() {
                    ctx.request_repaint();
                }
            });
        }
    }
}

/// 削除確認だけを描き、実際の削除処理は呼び出し側で行う。
fn delete_confirmation(ctx: &egui::Context, theme: &Theme, path: &Path, root: &Path, is_dir: bool) -> Option<bool> {
    let mut answer = None;
    let frame = theme.popup_frame().inner_margin(16.0);
    let modal = egui::Modal::new(Id::unique("explorer_delete")).frame(frame).backdrop_color(theme.modal_backdrop()).show(ctx, |ui| {

        ui.set_width((ctx.content_rect().width() - 64.0).clamp(240.0, 340.0));
        let shown = path.strip_prefix(root).unwrap_or(path).display().to_string();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let (rect, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
            let c = rect.center();
            let red = crate::theme::ensure_contrast(theme.error, theme.popup_bg, 3.0);
            ui.painter().add(egui::Shape::convex_polygon(vec![
                c + vec2(0.0, -9.0), c + vec2(-10.0, 8.0), c + vec2(10.0, 8.0)
            ], red, egui::Stroke::NONE));
            let ink = crate::theme::ensure_contrast(egui::Color32::BLACK, red, 4.5);
            ui.painter().line_segment([c + vec2(0.0, -3.0), c + vec2(0.0, 2.0)], egui::Stroke::new(1.8, ink));
            ui.painter().circle_filled(c + vec2(0.0, 5.0), 1.0, ink);
            ui.add(egui::Label::new(egui::RichText::new(if is_dir { crate::i18n::t("Delete folder?") } else { crate::i18n::t("Delete file?") })
                .size(crate::theme::tokens::text_size::TITLE).strong().color(theme.text)).wrap());
        });
        ui.add_space(4.0);
        egui::Frame::new().inner_margin(egui::Margin { left: 32, right: 0, top: 0, bottom: 0 }).show(ui, |ui| {
            egui::ScrollArea::vertical().max_height((ctx.content_rect().height() - 168.0).max(80.0)).show(ui, |ui| {
                egui::Frame::new().fill(theme.widget_bg)
                    .stroke(egui::Stroke::new(1.0, theme.border_soft()))
                    .corner_radius(crate::theme::tokens::radius::SM)
                    .inner_margin(crate::theme::tokens::space::MD)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(egui::Label::new(egui::RichText::new(shown).monospace().color(theme.text)).wrap());
                    });
                if is_dir {
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(egui::RichText::new(crate::i18n::t("All files in the folder will be moved too.")).color(theme.text_dim)).wrap());
                }
            });
        });
        ui.add_space(12.0);
        ui.with_layout(Layout::right_to_left(Align::Center).with_main_wrap(true), |ui| {
            if crate::ui::widgets::button_variant(ui, theme, &crate::i18n::t("Cancel"), crate::ui::widgets::Variant::Secondary).clicked() {
                answer = Some(false);
            }
            if crate::ui::widgets::button_variant(ui, theme, &crate::i18n::t("Move to Recycle Bin"), crate::ui::widgets::Variant::Danger).clicked() {
                answer = Some(true);
            }
        });
    });
    if answer.is_none() && modal.should_close() {
        answer = Some(false);
    }
    answer
}

/// 名前入力欄を描く。Some(true) で確定、Some(false) で取り消し。
fn name_input_row(
    ui: &mut egui::Ui,
    theme: &Theme,
    rect: Rect,
    depth: usize,
    input: &mut NameInput,
) -> Option<bool> {
    let x = rect.left() + LEFT + row_indent(depth, rect.width());
    let center = pos2(x + 23.0, rect.center().y);
    match &input.kind {
        InputKind::NewFolder => icons::folder(ui.painter(), center, false),
        InputKind::Rename(_) if input.folder => icons::folder(ui.painter(), center, false),
        _ => icons::file(ui.painter(), center, &input.text),
    }
    let field = Rect::from_min_max(pos2((x + 33.0).min(rect.right() - 46.0), rect.top() + 1.0), pos2(rect.right() - 6.0, rect.bottom() - 1.0));
    let id = Id::unique("explorer_name_input");
    let builder = egui::UiBuilder::new().max_rect(field).layout(Layout::left_to_right(Align::Center));
    let mut output = ui
        .scope_builder(builder, |ui| {
            egui::TextEdit::singleline(&mut input.text)
                .id(id)
                .desired_width(f32::INFINITY)
                .margin(vec2(4.0, 1.0))
                .show(ui)
        })
        .inner;

    if input.just_opened {
        input.just_opened = false;
        output.response.response.request_focus();
        // 改名では拡張子を除いた部分を選択しておく。
        let stem = input.text.rfind('.').filter(|&i| i > 0).unwrap_or(input.text.len());
        let chars = input.text[..stem].chars().count();
        use egui::text::{CCursor, CCursorRange};
        output.state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(chars))));
        output.state.store(ui.ctx(), id);
    }

    if output.response.response.changed() {
        input.error = None;
    }
    if let Some(error) = &input.error {
        // 行の高さを変えないように、ツールチップとして手前に出す。
        egui::Area::new(Id::unique("explorer_name_error"))
            .order(egui::Order::Foreground)
            .fixed_pos(field.left_bottom())
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).fill(theme.side_bar).show(ui, |ui| {
                    ui.set_max_width(260.0);
                    ui.colored_label(ui.visuals().error_fg_color, error);
                });
            });
    }

    if !output.response.response.lost_focus() {
        return None;
    }
    let enter = ui.input(|i| i.key_pressed(Key::Enter));
    Some(enter)
}

#[cfg(test)]
mod tests {
    use super::*;


    #[cfg(windows)]
    #[test]
    fn explorer_uses_an_absolute_system_path_and_native_quoted_arguments() {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        let executable = system_explorer().unwrap();
        assert!(executable.is_absolute());
        assert_eq!(executable.file_name().unwrap(), "explorer.exe");
        assert!(executable.is_file(), "expected Windows desktop Explorer at {executable:?}");
        // Include a comma, a space and an unpaired UTF-16 surrogate; no lossy conversion.
        let mut units: Vec<u16> = r"C:\space, folder\".encode_utf16().collect();
        units.push(0xd800);
        let path = PathBuf::from(std::ffi::OsString::from_wide(&units));
        for (select, prefix) in [(false, "\""), (true, "/select,\"")] {
            let expected: Vec<_> = prefix.encode_utf16().chain(units.iter().copied()).chain([34]).collect();
            assert_eq!(explorer_argument(&path, select).encode_wide().collect::<Vec<_>>(), expected);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn opener_reports_exit_and_wait_errors() {
        use std::{os::unix::process::ExitStatusExt, process::ExitStatus};
        assert!(check_open_status(Ok(ExitStatus::from_raw(0))).is_ok());
        let err = check_open_status(Ok(ExitStatus::from_raw(3 << 8))).unwrap_err();
        assert!(err.to_string().contains("xdg-open"));
        let err = check_open_status(Err(std::io::ErrorKind::PermissionDenied.into())).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn workspace_refresh_requests_cached_root_once_and_preserves_later_rescan() {
        let temp = crate::paths::TempDir::new("perf3-refresh");
        let mut explorer = Explorer::default();
        let root = temp.0.clone();
        explorer.set_root(root.clone());
        explorer.cache.insert(root.clone(), Ok(Vec::new()));
        let ctx = egui::Context::default();
        explorer.refresh(&ctx);
        // Receivers are not drained here; a single fresh request has again=false.
        assert_eq!(explorer.loader.pending.get(&root), Some(&false));
        explorer.refresh(&ctx);
        assert_eq!(explorer.loader.pending.get(&root), Some(&true));
    }

    #[test]
    fn plugin_folder_preparation_creates_only_the_requested_directory() {
        let temp = crate::paths::TempDir::new("open-plugin-folder");
        let folder = temp.0.join("portable, 日本語").join("plugins");
        assert_eq!(prepare_directory(&folder).unwrap(), folder);
        assert!(folder.is_dir());
        assert_eq!(prepare_directory(&folder).unwrap(), folder);
        let file = temp.file("not-a-directory", "keep");
        assert!(prepare_directory(&file).is_err());
        assert_eq!(std::fs::read_to_string(file).unwrap(), "keep");
    }

    #[test]
    fn deletion_results_survive_workspace_reset_without_explorer_ui() {
        let mut explorer = super::Explorer::default();
        explorer.set_root(PathBuf::from("first"));
        let tx = explorer.deletes.tx.clone();
        let removed = PathBuf::from("first/removed.txt");
        explorer.clear_root();
        explorer.set_root(PathBuf::from("second"));
        tx.send((removed.clone(), Ok(()))).unwrap();
        let actions = explorer.delete_actions(&egui::Context::default());
        assert!(matches!(actions.as_slice(), [crate::commands::AppAction::FileDeleted(path)] if *path == removed));
        assert!(explorer.delete_actions(&egui::Context::default()).is_empty());
    }

    #[test]
    fn delete_confirmation_shows_the_target_and_keeps_cancel_on_the_right() {
        let root = PathBuf::from("workspace");
        for is_dir in [false, true] {
            for (label, expected) in [("Cancel", false), ("Move to Recycle Bin", true)] {
                let ctx = egui::Context::default();
                let theme = Theme::dark_modern();
                theme.apply(&ctx);
                let path = root.join("src").join(if is_dir { "generated" } else { "generated.rs" });
                let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(640.0, 400.0));
                let mut clock = 0.0;
                let mut draw = |events: Vec<egui::Event>| {
                    clock += 0.2;
                    let mut answer = None;
                    let mut output = ctx.run_ui(egui::RawInput {
                        screen_rect: Some(screen), time: Some(clock), focused: true, events, ..Default::default()
                    }, |ui| { answer = delete_confirmation(ui.ctx(), &theme, &path, &root, is_dir); });
                    let mut texts = Vec::new();
                    fn collect(shape: &egui::Shape, out: &mut Vec<(String, egui::Pos2)>) {
                        match shape {
                            egui::Shape::Text(t) => out.push((t.galley.text().to_owned(), t.visual_bounding_rect().center())),
                            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, out)),
                            _ => {}
                        }
                    }
                    for shape in &output.shapes { collect(&shape.shape, &mut texts); }
                    output.textures_delta.clear();
                    (answer, texts)
                };
                for _ in 0..4 { assert!(draw(Vec::new()).0.is_none()); }
                let (_, texts) = draw(Vec::new());
                assert!(texts.iter().any(|(text, _)| text == if is_dir { "Delete folder?" } else { "Delete file?" }));
                assert!(texts.iter().any(|(text, _)| text == &path.strip_prefix(&root).unwrap().display().to_string()));
                assert_eq!(texts.iter().any(|(text, _)| text == "All files in the folder will be moved too."), is_dir);
                let delete = position(&texts, "Move to Recycle Bin");
                let cancel = position(&texts, "Cancel");
                assert!(screen.contains(delete) && screen.contains(cancel) && delete.x < cancel.x);
                let at = position(&texts, label);
                let pointer = |pressed| egui::Event::PointerButton {
                    pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
                };
                assert!(draw(vec![egui::Event::PointerMoved(at)]).0.is_none());
                assert!(draw(vec![pointer(true)]).0.is_none());
                assert_eq!(draw(vec![pointer(false)]).0, Some(expected));
            }
        }
    }

    fn entry(path: PathBuf, is_dir: bool) -> Entry {
        Entry { name: path.file_name().unwrap().to_string_lossy().into_owned(), path, is_dir }
    }

    fn names(rows: &[Row<'_>]) -> Vec<String> {
        rows.iter()
            .map(|r| match r {
                Row::Entry { entry, depth, .. } => format!("{depth}:{}", entry.name),
                Row::Input { depth } => format!("{depth}:<input>"),
                Row::Message { depth, .. } => format!("{depth}:<msg>"),
            })
            .collect()
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn reveal_and_follow_system_alias_tabs_use_the_workspace_spelling() {
        for (root, alias) in [
            ("/tmp/work", "/private/tmp/work"),
            ("/private/tmp/work", "/tmp/work"),
        ] {
            let root = PathBuf::from(root);
            let alias = Path::new(alias);
            let document = alias.join("docs/sub/Note.txt");
            let shown = root.join("docs/sub/Note.txt");
            let mut tree = Explorer::default();
            tree.set_root(root.clone());
            tree.follow_active(&root, Some(&document));
            assert_eq!(tree.selected, Some((shown.clone(), false)));
            assert_eq!(tree.scroll_to.as_ref(), Some(&shown));
            assert!(tree.expanded.contains(&root.join("docs/sub")));
            tree.collapsed = true;
            tree.reveal_while_editing(&alias.join("docs"), true, Some(&document));
            tree.follow_active(&root, Some(&document));
            assert!(!tree.collapsed);
            assert_eq!(tree.selected, Some((root.join("docs"), true)));
            assert_eq!(tree.target_dir(&root), root.join("docs"));
        }
    }

    #[cfg(windows)]
    #[test]
    fn reveal_uses_the_stored_windows_spelling_without_merging_siblings() {
        let fixture = crate::paths::TempDir::new("explorer-spelling");
        let workspace = fixture.0.join("WorkspaceCase");
        let shown = workspace.join("Nested/Note.txt");
        std::fs::create_dir_all(shown.parent().unwrap()).unwrap();
        std::fs::write(&shown, "").unwrap();
        let Some(root) = crate::lsp::explorer_entry_spelling(&workspace) else { return };
        let shown = root.join("Nested/Note.txt");
        let alias = root.with_file_name("workspacecase").join("nested/NOTE.TXT");
        if !alias.is_file() { return; } // A case-sensitive fixture is not an alias.
        assert!(!alias.starts_with(&root));
        let mut tree = Explorer::default();
        tree.set_root(root.clone());
        tree.follow_active(&root, Some(&alias));
        assert_eq!(tree.selected, Some((shown.clone(), false)));
        assert_eq!(tree.scroll_to.as_ref(), Some(&shown));
        assert!(tree.expanded.contains(&root.join("Nested")));
        tree.reveal_while_editing(alias.parent().unwrap(), true, Some(&alias));
        tree.follow_active(&root, Some(&alias));
        assert_eq!(tree.selected, Some((root.join("Nested"), true)));
        let outside = fixture.file("WorkspaceCase-other/Note.txt", "");
        tree.reveal_while_editing(&outside, false, Some(&alias));
        assert_eq!(tree.selected, Some((root.join("Nested"), true)));
    }

    #[test]
    fn explicit_reveal_survives_following_the_same_document() {
        let root = PathBuf::from("project");
        let parent = root.join("docs");
        let doc = parent.join("sub/file.txt");
        let other = root.join("other.txt");
        let mut tree = Explorer::default();
        tree.set_root(root.clone());
        tree.collapsed = true;
        tree.reveal_while_editing(&parent, true, Some(&doc));
        tree.follow_active(&root, Some(&doc));
        assert!(!tree.collapsed);
        assert_eq!(tree.target_dir(&root), parent); // parent listing is not loaded
        tree.reveal_while_editing(&doc, false, Some(&other));
        tree.follow_active(&root, Some(&other));
        assert_eq!(tree.target_dir(&root), parent.join("sub"));
        tree.follow_active(&root, Some(&doc));
        tree.follow_active(&root, Some(&other));
        assert_eq!(tree.selected, Some((other, false)));
        assert_eq!(tree.target_dir(&root), root);
        tree.reveal_while_editing(&root, true, None);
        assert!(!tree.expanded.iter().any(|p| !p.starts_with(&root)));
    }

    #[test]
    fn flatten_shows_only_expanded_folders_and_places_inputs() {
        let root = Path::new("workspace");
        let src = root.join("src");
        let mut cache: HashMap<PathBuf, Listing> = HashMap::new();
        cache.insert(root.into(), Ok(vec![entry(src.clone(), true), entry(root.join("a.txt"), false)]));
        cache.insert(src.clone(), Ok(vec![entry(src.join("main.rs"), false)]));
        let mut expanded = HashSet::new();

        let mut rows = Vec::new();
        flatten(&mut rows, root, 0, &cache, &expanded, None);
        assert_eq!(names(&rows), ["0:src", "0:a.txt"]);

        expanded.insert(src.clone());
        let input = NameInput {
            kind: InputKind::NewFile,
            dir: src,
            text: String::new(),
            folder: false,
            error: None,
            just_opened: false,
        };
        rows.clear();
        flatten(&mut rows, root, 0, &cache, &expanded, Some(&input));
        assert_eq!(names(&rows), ["0:src", "1:<input>", "1:main.rs", "0:a.txt"]);
    }

    /// 1 フレーム描いて、表示された文字列とその位置を返す。
    fn frame(ctx: &egui::Context, explorer: &mut Explorer, events: Vec<egui::Event>) -> Vec<(String, egui::Pos2)> {
        fn texts(shape: &egui::Shape, out: &mut Vec<(String, egui::Pos2)>) {
            match shape {
                egui::Shape::Text(t) => out.push((t.galley.text().to_owned(), t.visual_bounding_rect().center())),
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| texts(s, out)),
                _ => {}
            }
        }
        let screen_rect = Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(300.0, 600.0)));
        let input = egui::RawInput { screen_rect, events, ..Default::default() };
        let mut output = ctx.run_ui(input, |ui| {
            explorer.ui(ui, &Theme::dark(), None, &mut GitState::default(), false);
        });
        let mut out = Vec::new();
        output.shapes.iter().for_each(|s| texts(&s.shape, &mut out));
        output.textures_delta.clear();
        out
    }

    fn click(ctx: &egui::Context, explorer: &mut Explorer, pos: egui::Pos2, button: egui::PointerButton) {
        let event = |pressed| egui::Event::PointerButton { pos, button, pressed, modifiers: egui::Modifiers::NONE };
        for events in [vec![egui::Event::PointerMoved(pos)], vec![event(true)], vec![event(false)], Vec::new()] {
            frame(ctx, explorer, events);
        }
    }

    fn position(texts: &[(String, egui::Pos2)], text: &str) -> egui::Pos2 {
        texts.iter().find(|(t, _)| t == text).map(|(_, p)| *p).unwrap_or_else(|| panic!("{text} not found: {texts:?}"))
    }

    #[test]
    fn context_menu_stays_on_its_entry_when_the_list_changes() {
        let root = PathBuf::from("rustcode-menu-test");
        let ctx = egui::Context::default();
        let mut explorer = Explorer::default();
        explorer.set_root(root.clone());
        // 実際のフォルダーは読まず、一覧だけを差し替える。
        explorer.watch_retry_at = Some(Instant::now() + Duration::from_secs(3600));
        explorer.listed = true;
        explorer.last_poll = Some(Instant::now());
        let target = entry(root.join("b.txt"), false);
        explorer.cache.insert(root.clone(), Ok(vec![target.clone()]));

        frame(&ctx, &mut explorer, Vec::new());
        let row = position(&frame(&ctx, &mut explorer, Vec::new()), "b.txt");
        click(&ctx, &mut explorer, row, egui::PointerButton::Secondary);

        // メニューを開いている間に、外部で作られたファイルが上に増える。
        let added = entry(root.join("a.txt"), false);
        explorer.cache.insert(root.clone(), Ok(vec![added, target.clone()]));
        frame(&ctx, &mut explorer, Vec::new());
        let delete = position(&frame(&ctx, &mut explorer, Vec::new()), "Delete");
        click(&ctx, &mut explorer, delete, egui::PointerButton::Primary);
        assert_eq!(explorer.confirm_delete, Some((target.path, false)));
    }

    #[test]
    fn new_file_input_is_visible_inside_collapsed_folders() {
        let root = PathBuf::from("rustcode-collapsed-test");
        let ctx = egui::Context::default();
        let mut explorer = Explorer::default();
        explorer.set_root(root.clone());
        let sub = root.join("src").join("sub");
        explorer.open_input(InputKind::NewFile, sub.clone(), String::new(), &ctx);
        assert!(explorer.expanded.contains(&sub));
        assert!(explorer.expanded.contains(&root.join("src")));
        assert!(!explorer.expanded.contains(&root));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn reveal_uses_folder_or_file_parent_without_opening_the_file() {
        let dir = crate::paths::TempDir::new("reveal");
        let file = dir.file("folder with spaces/-example.txt", "");
        let folder = file.parent().unwrap();
        assert_eq!(reveal_directory(&file).unwrap(), folder);
        assert_eq!(reveal_directory(folder).unwrap(), folder);
    }

    #[test]
    fn create_and_rename_through_the_input() {
        let dir = std::env::temp_dir().join(format!("rustcode-explorer-input-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut explorer = Explorer::default();
        explorer.set_root(dir.clone());
        let mut actions = Vec::new();
        let mut input = NameInput {
            kind: InputKind::NewFolder,
            dir: dir.clone(),
            text: "古い".into(),
            folder: true,
            error: None,
            just_opened: false,
        };
        explorer.perform(&input, &mut actions).unwrap();
        assert!(dir.join("古い").is_dir());
        // 同じ名前はもう作れない。
        assert!(explorer.perform(&input, &mut actions).is_err());

        explorer.expanded.insert(dir.join("古い").join("sub"));
        input.kind = InputKind::Rename(dir.join("古い"));
        input.text = "新しい".into();
        explorer.perform(&input, &mut actions).unwrap();
        assert!(dir.join("新しい").is_dir());
        assert!(explorer.expanded.contains(&dir.join("新しい").join("sub")));
        assert!(matches!(&actions[..], [AppAction::FileRenamed { .. }]));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn confirming_lossy_rename_label_without_edit_keeps_native_name() {
        use std::os::unix::ffi::OsStringExt;
        let dir = crate::paths::TempDir::new("keep-native-name");
        let name = std::ffi::OsString::from_vec(vec![b'n', 0xff]);
        let from = dir.0.join(&name);
        let supported = crate::paths::write_non_utf8_fixture(&from, "value");
        let input = NameInput { kind: InputKind::Rename(from.clone()), dir: dir.0.clone(),
            text: name.to_string_lossy().into_owned(), folder: false, error: None, just_opened: false };
        let mut actions = Vec::new();
        Explorer::default().perform(&input, &mut actions).unwrap();
        assert!(actions.is_empty());
        // No-op recognition also runs on APFS, without requiring an impossible native file.
        if supported { assert_eq!(std::fs::read(&from).unwrap(), b"value"); }
        assert!(!dir.0.join(input.text).exists());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn physical_watch_events_map_to_workspace_keys_even_after_removal() {
        let display = PathBuf::from("/tmp/work");
        let native = PathBuf::from("/private/tmp/actual");
        let root = super::WatchRoot { display: display.clone(), physical: Some(native.clone()) };
        let removed = native.join("sub/gone");
        assert_eq!(root.display_path(&removed).unwrap().as_ref(), display.join("sub/gone"));
        for path in [removed.clone(), display.join("sub/gone")] {
            assert!(root.touches(&removed, &std::collections::HashSet::from([crate::lsp::path_key(&path)])));
        }
        let neighbour = Path::new("/private/tmp/actual-other/sub/gone");
        assert!(root.display_path(neighbour).is_none());
        assert!(super::listing::under_git(root.display_path(&native.join(".git/index")).unwrap().strip_prefix(&display).unwrap()));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn watch_matches_system_aliases_with_a_physical_workspace() {
        // Directly feed the path FSEvents supplies: a root-scoped initial scan
        // or focus-triggered poll must not accidentally satisfy this assertion.
        let display = Path::new("/tmp/rustcode-watch-alias");
        let native = Path::new("/private/tmp/rustcode-watch-alias");
        let root = super::WatchRoot { display: native.into(), physical: None };
        let document = display.join("dir/ReadMe.txt");
        let keys = super::watch_file_keys(std::slice::from_ref(&document));
        assert!(root.touches(&native.join("dir/ReadMe.txt"), &keys));
        assert!(!root.touches(&native.join("dir/readme.txt"), &keys));
        assert!(!root.touches(&native.join("other/ReadMe.txt"), &keys));
        assert!(crate::paths::mac_system_alias(Path::new("/private/tmp-other/f")).is_none());

        // The chosen workspace may itself be reached through an ordinary symlink.
        // In that case display_path already maps the root; registration must still
        // cope with the tab using the other system spelling of this displayed root.
        let root = super::WatchRoot { display: display.into(), physical: Some("/Volumes/actual".into()) };
        let keys = super::watch_file_keys(&[native.join("dir/name")]);
        assert!(root.touches(Path::new("/Volumes/actual/dir/name"), &keys));
        assert!(!root.touches(Path::new("/Volumes/actual/dir/another-link"), &keys));
    }

    #[test]
    fn lsp_watch_batches_only_workspace_sources_and_bounds_memory() {
        let root = crate::paths::TempDir::new("lsp-watch-queue");
        let base = super::WatchRoot {
            display: root.0.clone(),
            #[cfg(target_os = "macos")]
            physical: None,
        };
        let mut queue = super::LspWatchQueue::default();
        let create = |path| Ok(notify::Event::new(EventKind::Create(CreateKind::File)).add_path(path));
        for file in ["src/one.rs", "src/two.py", "target/build.rs", ".git/tmp.rs", "notes.txt"] {
            queue.record(&base, &create(root.0.join(file)));
        }
        queue.record(&base, &create(root.0.with_extension("rs")));
        assert_eq!(queue.changes.len(), 2);
        assert_eq!(queue.changes.get(&root.0.join("src/one.rs")), Some(&1));
        // A write after create preserves the created state.
        let write = Ok(notify::Event::new(EventKind::Modify(ModifyKind::Any)).add_path(root.0.join("src/one.rs")));
        queue.record(&base, &write);
        assert_eq!(queue.changes.get(&root.0.join("src/one.rs")), Some(&1));
        queue.record(&base, &Ok(notify::Event::new(EventKind::Remove(RemoveKind::File)).add_path(root.0.join("src/two.py"))));
        assert_eq!(queue.changes.get(&root.0.join("src/two.py")), Some(&3));
        let ctx = egui::Context::default();
        queue.at = Some(Instant::now() - SETTLE);
        let batch = queue.take(&ctx).unwrap();
        assert!(!batch.rescan);
        assert_eq!(batch.changes.len(), 2);
        assert!(queue.take(&ctx).is_none());
        for i in 0..=super::LSP_WATCH_MAX_PATHS {
            queue.record(&base, &create(root.0.join(format!("src/{i}.rs"))));
        }
        assert!(queue.rescan);
        assert!(queue.changes.is_empty());
        assert_eq!(queue.bytes, 0);
        queue.at = Some(Instant::now() - super::LSP_WATCH_INTERVAL);
        queue.told = Some(Instant::now() - super::LSP_WATCH_INTERVAL);
        assert!(queue.take(&ctx).unwrap().rescan);
        queue.record(&base, &Ok(notify::Event::new(EventKind::Remove(RemoveKind::Folder)).add_path(root.0.join("src"))));
        assert!(queue.rescan);
    }

    #[test]
    fn native_watcher_reports_closed_source_changes_without_explorer_rendering() {
        let temp = crate::paths::TempDir::new("lsp-native-watch");
        let root = temp.0.clone();
        let mut explorer = Explorer::default();
        let ctx = egui::Context::default();
        explorer.set_root(root.clone());
        let start = Instant::now();
        while explorer.watch.is_none() {
            explorer.start_watch(&root, &ctx);
            assert!(start.elapsed() < Duration::from_secs(10), "watch registration");
            std::thread::sleep(Duration::from_millis(20));
        }
        let first = Instant::now();
        while explorer.take_lsp_watch(&ctx).is_none() {
            assert!(first.elapsed() < Duration::from_secs(10), "initial watch registration batch");
            std::thread::sleep(Duration::from_millis(20));
        }
        let path = root.join("closed.rs");
        std::fs::write(&path, "fn first() {}").unwrap();
        let wait = |explorer: &mut Explorer| {
            let started = Instant::now();
            loop {
                if let Some(batch) = explorer.take_lsp_watch(&ctx)
                    && (batch.rescan || batch.changes.iter().any(|(p, _)| *p == path))
                {
                    break;
                }
                assert!(started.elapsed() < Duration::from_secs(10), "closed-file watcher event");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        wait(&mut explorer);
        std::fs::write(&path, "fn second() {}").unwrap();
        wait(&mut explorer);
        std::fs::remove_file(&path).unwrap();
        wait(&mut explorer);
        explorer.clear_root();
        assert!(explorer.take_lsp_watch(&ctx).is_none());
    }

    #[test]
    fn initial_missing_root_retries_with_backoff_and_rejects_retired_probe() {
        let temp = crate::paths::TempDir::new("watch-root-retry");
        let root = temp.0.join("later");
        let ctx = egui::Context::default();
        let mut explorer = Explorer::default();
        explorer.set_root(root.clone());
        explorer.start_watch(&root, &ctx);
        let started = Instant::now();
        while explorer.watch_pending.is_some() {
            explorer.start_watch(&root, &ctx);
            assert!(started.elapsed() < Duration::from_secs(10), "missing-root registration result");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(explorer.watch.is_none());
        let retry = explorer.watch_retry_at.unwrap();
        assert!(retry > Instant::now());
        for _ in 0..5 {
            explorer.start_watch(&root, &ctx);
            assert!(explorer.watch_pending.is_none(), "no registration retry before deadline");
        }
        std::fs::create_dir(&root).unwrap();
        explorer.watch_retry_at = Some(Instant::now());
        let started = Instant::now();
        while explorer.watch.is_none() {
            explorer.start_watch(&root, &ctx);
            assert!(started.elapsed() < Duration::from_secs(10), "recreated root registration");
            std::thread::sleep(Duration::from_millis(10));
        }
        // A background monitor for this subscription cannot remain live or
        // wake a replacement generation after retirement.
        let opened = root.join("ordinary.txt");
        std::fs::write(&opened, "ordinary").unwrap();
        explorer.watch_files(&ctx, std::iter::once(opened.as_path()));
        let old_touched = explorer.touched.clone();
        let old_keys = explorer.watched_keys.clone();
        let old_generation = Arc::downgrade(&explorer.watch_generation);
        let old_flag = Arc::downgrade(&explorer.watch.as_ref().unwrap().invalidated);
        explorer.retire_watch(Instant::now());
        assert!(!Arc::ptr_eq(&old_touched, &explorer.touched));
        assert!(Arc::ptr_eq(&old_keys, &explorer.touched.lock().unwrap().files));
        assert!(old_generation.upgrade().is_none());
        let mut retired = RootMonitor {
            root: root.clone(), ctx: ctx.clone(), generation: old_generation, invalidated: old_flag,
            identity: None, at: Instant::now(),
        };
        assert!(!retired.alive() && !retired.probe());
        assert!(explorer.watch.is_none() && explorer.watch_pending.is_none());
        assert!(explorer.watch_retry_at.unwrap() > Instant::now());
    }

    #[test]
    fn healthy_root_monitor_is_silent_and_root_disappearance_wakes_the_ui() {
        let temp = crate::paths::TempDir::new("watch-monitor-idle");
        let root = temp.0.join("workspace");
        let moved = temp.0.join("moved");
        std::fs::create_dir(&root).unwrap();
        let identity = match observe_watch_root(&root) {
            RootObservation::Present(id) => Some(id),
            RootObservation::Unknown => None,
            RootObservation::Absent => panic!("created root was not observed"),
        };
        let ctx = egui::Context::default();
        let notices = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = notices.clone();
        // Count every request, including a request that would not alter an
        // already scheduled repaint; this is not merely an animation timer.
        ctx.set_repaint_observer(move |_| { count.fetch_add(1, Ordering::Relaxed); });
        let generation = Arc::new(());
        let invalidated = Arc::new(AtomicBool::new(false));
        let mut monitor = RootMonitor {
            root: root.clone(), ctx, generation: Arc::downgrade(&generation), invalidated: Arc::downgrade(&invalidated),
            identity, at: Instant::now(),
        };
        for _ in 0..3 {
            let now = Instant::now();
            assert!(monitor.probe(), "healthy root stays subscribed");
            assert!(monitor.at >= now + ROOT_PROBE_INTERVAL);
            assert!(!invalidated.load(Ordering::Relaxed));
        }
        assert_eq!(notices.load(Ordering::Relaxed), 0, "healthy maintenance must not schedule a GUI repaint");
        std::fs::rename(root, moved).unwrap();
        assert!(!monitor.probe());
        assert!(invalidated.load(Ordering::Relaxed));
        assert_eq!(notices.load(Ordering::Relaxed), 1, "root loss requests one actual wake");
        assert!(!monitor.probe(), "retired generation is not probed again");
        assert_eq!(notices.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn watcher_rearms_after_the_original_root_moves_and_is_recreated() {
        let temp = crate::paths::TempDir::new("watch-root-replacement");
        let root = temp.0.join("workspace");
        let previous = temp.0.join("previous");
        std::fs::create_dir(&root).unwrap();
        let opened = root.join("opened.txt");
        std::fs::write(&opened, "first").unwrap();
        std::fs::write(root.join("old.txt"), "old").unwrap();
        let ctx = egui::Context::default();
        let mut explorer = Explorer::default();
        explorer.set_root(root.clone());
        let pump = |explorer: &mut Explorer| {
            explorer.watch_files(&ctx, std::iter::once(opened.as_path()));
            explorer.update(&root, &ctx);
        };
        let started = Instant::now();
        while explorer.watch.is_none() || !explorer.cache.get(&root).and_then(|r| r.as_ref().ok())
            .is_some_and(|entries| entries.iter().any(|e| e.name == "old.txt"))
        {
            pump(&mut explorer);
            assert!(started.elapsed() < Duration::from_secs(10), "initial watcher and listing");
            std::thread::sleep(Duration::from_millis(20));
        }
        let before = explorer.touched.clone();
        let started = Instant::now();
        while explorer.take_lsp_watch(&ctx).is_none() {
            pump(&mut explorer);
            assert!(started.elapsed() < Duration::from_secs(10), "initial watcher batch");
            std::thread::sleep(Duration::from_millis(20));
        }

        // Ordinary local directory replacement, not a special watcher path.
        std::fs::rename(&root, &previous).unwrap();
        std::fs::create_dir(&root).unwrap();
        std::fs::write(&opened, "after recreation").unwrap();
        std::fs::write(root.join("new.txt"), "new").unwrap();
        let started = Instant::now();
        let mut new_rescan = false;
        loop {
            pump(&mut explorer);
            let rearmed = explorer.watch.is_some() && !Arc::ptr_eq(&before, &explorer.touched);
            if rearmed {
                new_rescan |= explorer.take_lsp_watch(&ctx).is_some_and(|batch| batch.rescan);
            }
            let listing_new = explorer.cache.get(&root).and_then(|r| r.as_ref().ok()).is_some_and(|entries|
                entries.iter().any(|e| e.name == "new.txt") && !entries.iter().any(|e| e.name == "old.txt"));
            if rearmed && new_rescan && listing_new { break; }
            assert!(started.elapsed() < Duration::from_secs(20), "root replacement re-registration/listing/rescan");
            std::thread::sleep(Duration::from_millis(20));
        }
        // Drain the subscription's initial catch-up. It must then report
        // later ordinary modifications from the new root, not the old one.
        let started = Instant::now();
        loop {
            pump(&mut explorer);
            explorer.files_touched(&ctx);
            if explorer.touched.lock().unwrap().at.is_none() { break; }
            assert!(started.elapsed() < Duration::from_secs(10), "initial file touch settled");
            std::thread::sleep(Duration::from_millis(20));
        }
        let fresh = root.join("fresh.txt");
        std::fs::write(&opened, "next edit").unwrap();
        std::fs::write(&fresh, "new entry").unwrap();
        let started = Instant::now();
        let mut file_touched = false;
        loop {
            pump(&mut explorer);
            file_touched |= explorer.files_touched(&ctx);
            let listed = explorer.cache.get(&root).and_then(|r| r.as_ref().ok())
                .is_some_and(|entries| entries.iter().any(|e| e.name == "fresh.txt"));
            if file_touched && listed { break; }
            assert!(started.elapsed() < Duration::from_secs(10), "new watcher reports subsequent edits");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn watcher_refreshes_listing_and_keeps_folders_renamable() {
        let temp = crate::paths::TempDir::new("explorer-watch");
        let actual = temp.0.join("project");
        std::fs::create_dir_all(actual.join("sub")).unwrap();
        std::fs::write(actual.join("sub/baseline.txt"), "").unwrap();
        #[cfg(target_os = "macos")]
        let dir = {
            let alias = temp.0.join("display-name");
            std::os::unix::fs::symlink(&actual, &alias).unwrap();
            alias
        };
        #[cfg(not(target_os = "macos"))]
        let dir = actual.clone();
        let ctx = egui::Context::default();
        let mut explorer = Explorer::default();
        explorer.set_root(dir.clone());
        explorer.expanded.insert(dir.join("sub"));
        explorer.loader.request(&dir.join("sub"), &ctx);

        let wait = |explorer: &mut Explorer, folder: &Path, name: &str| {
            let start = Instant::now();
            loop {
                explorer.update(&dir, &ctx);
                if let Some(Ok(entries)) = explorer.cache.get(folder)
                    && entries.iter().any(|e| e.name == name)
                {
                    break;
                }
                assert!(start.elapsed() < Duration::from_secs(10), "{name} did not appear in the listing");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        wait(&mut explorer, &dir, "sub");
        wait(&mut explorer, &dir.join("sub"), "baseline.txt");
        let start = Instant::now();
        while explorer.watch.is_none() || !explorer.loader.pending.is_empty() {
            explorer.update(&dir, &ctx);
            assert!(start.elapsed() < Duration::from_secs(10), "watcher did not start");
            std::thread::sleep(Duration::from_millis(10));
        }

        let generation = explorer.touched.clone();
        std::fs::write(actual.join("sub").join("外部で作成.txt"), "").unwrap();
        wait(&mut explorer, &dir.join("sub"), "外部で作成.txt");

        // A new deployment can atomically replace an expanded same-name
        // folder; both the folder and any cached descendants must refresh.
        std::fs::create_dir(actual.join("replacement")).unwrap();
        std::fs::write(actual.join("replacement/new.txt"), "").unwrap();
        std::fs::rename(actual.join("sub"), actual.join("sub.old")).unwrap();
        std::fs::rename(actual.join("replacement"), actual.join("sub")).unwrap();
        wait(&mut explorer, &dir.join("sub"), "new.txt");
        assert!(explorer.cache.get(&dir.join("sub")).and_then(|listing| listing.as_ref().ok())
            .is_some_and(|entries| !entries.iter().any(|e| e.name == "baseline.txt")));

        // 監視中でもサブフォルダーは改名できる。
        std::fs::rename(actual.join("sub"), actual.join("renamed")).unwrap();
        wait(&mut explorer, &dir, "renamed");
        assert!(Arc::ptr_eq(&generation, &explorer.touched), "ordinary descendant events must not rearm the root");
        assert!(explorer.watch.is_some());
    }
}
