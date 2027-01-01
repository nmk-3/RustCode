//! Git との連携(担当: git エージェント)。
//!
//! アプリとの約束:
//! - `App` が `GitState` を持ち、フォルダーを開いたら `set_root`、保存とウィンドウのフォーカスで `refresh`、
//!   毎フレーム `poll` を呼ぶ。git の実行はすべて別スレッドで行い、終わったら `ctx.request_repaint()` する。
//! - 画面側は `status_of`(エクスプローラーとタブの色)、`branch`(ステータスバー)、
//!   `change_count`(アクティビティバーのバッジ)、`line_markers`(行番号の横の印)を毎フレーム参照する。
//!   どれも手元の結果を返すだけにする。
//!
//! 中身: `exec`(git の実行)、`status`(状態の読み取り)、`ops`(書き換え)、`lines`(差分の計算)、
//! `panel`(サイドバー)、`dialogs`(確認とブランチの選択)、`diff_view`(差分タブ)、`watch`(変更の監視)。
mod dialogs;
mod diff_view;
mod exec;
mod icons;
mod ignored;
mod lines;
mod ops;
mod panel;
mod status;
#[cfg(test)]
mod tests;
mod watch;

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32};

use crate::commands::AppAction;
use crate::i18n::{t, tf};
use crate::trust::Trust;
use crate::theme::Theme;

pub use diff_view::{DiffView, Source};
use ops::{Failure, Op, Target};
use status::{CommitFile, Entry, Snapshot};

/// 読み込んだ、コミットで変わったファイル。
type CommitFiles = Result<Arc<[CommitFile]>, String>;

/// これより大きい本文には、行の印を付けない。
const MAX_MARKER_BYTES: usize = 2 * 1024 * 1024;
/// Keep only a small working set, even if a file is renamed repeatedly.
const MAX_MARKER_FILES: usize = 16;
/// 監視で気づいてから読み直すまでと、読み直しの最短の間隔。
const WATCH_DELAY: Duration = Duration::from_millis(400);
const WATCH_INTERVAL: Duration = Duration::from_millis(1500);
const WATCH_FALLBACK_INTERVAL: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FileStatus {
    Modified,
    Added,
    Deleted,
    Renamed,
    Untracked,
    Conflicted,
}

impl FileStatus {
    /// エクスプローラーやソース管理の一覧に出す 1 文字。
    pub fn letter(self) -> &'static str {
        match self {
            Self::Modified => "M",
            Self::Added => "A",
            Self::Deleted => "D",
            Self::Renamed => "R",
            Self::Untracked => "U",
            Self::Conflicted => "!",
        }
    }

    pub fn color(self, theme: &Theme) -> Color32 {
        match self {
            Self::Modified | Self::Renamed => theme.git_modified,
            Self::Added => theme.git_added,
            Self::Deleted => theme.git_deleted,
            Self::Untracked => theme.git_untracked,
            Self::Conflicted => theme.git_conflict,
        }
    }

    pub(crate) fn describe(self) -> Cow<'static, str> {
        match self {
            Self::Modified => t("Modified"),
            Self::Added => t("Added"),
            Self::Deleted => t("Deleted"),
            Self::Renamed => t("Renamed"),
            Self::Untracked => t("Untracked"),
            Self::Conflicted => t("Conflicted"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MarkerKind {
    Added,
    Modified,
    /// 行が削除された。`start` の行の直前(末尾で消えた場合は「最終行 + 1」)。
    Deleted,
}

/// 行番号の横に出す変更の印。行は 1 始まりで、`end` を含む。`Deleted` は `start == end`。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct LineMarker {
    pub start: usize,
    pub end: usize,
    pub kind: MarkerKind,
}

/// ソース管理の画面などから `AppAction::Git` で返す操作。`app/git_glue.rs` が `GitState::run` に渡す。
#[derive(Clone, Debug)]
pub enum GitAction {
    Refresh,
    Init,
    Stage(Vec<PathBuf>),
    Unstage(Vec<PathBuf>),
    StageAll,
    UnstageAll,
    /// 確認してから破棄する。
    Discard(Vec<PathBuf>),
    DiscardAll,
    /// コミット欄の文でコミットする。
    Commit,
    /// すべての変更をステージしてからコミットする。
    CommitAll,
    /// 確認してから、直前のコミットを取り消す。
    UndoCommit,
    Stash,
    StashPop,
    /// ブランチを選ぶ画面を開く。
    PickBranch,
    /// 指定のコミットから新しいブランチを作る画面を開く。
    BranchFrom(String),
    /// 差分の 1 か所だけをステージする(`stage` が false なら戻す)。
    Hunk { path: PathBuf, old: Range<usize>, new: Range<usize>, seen: ops::Seen, stage: bool },
    Fetch,
    Pull,
    Push,
    /// 実行中の操作を止める。
    Cancel,
}

#[derive(Default)]
enum Repo {
    #[default]
    Loading,
    Missing,
    Ready(Arc<Snapshot>),
    Failed(String),
}

enum Msg {
    Loaded(u64, Result<status::Load, String>),
    Watching(u64, Option<watch::Watch>),
    Ignored(u64, ignored::Ticket, Option<ignored::Answer>),
    CommitFiles(u64, String, Result<Vec<CommitFile>, String>),
    Done(u64, Op, Result<ops::Done, Failure>),
    Base { generation: u64, key: String, incarnation: u64, text: Option<Arc<str>> },
    Markers { generation: u64, key: String, incarnation: u64, version: (u64, u64), markers: Arc<[LineMarker]> },
}

/// ファイル 1 つ分の行の印。
#[derive(Default)]
struct Marker {
    /// Identifies this cache entry even after close/eviction and reopen.
    incarnation: u64,
    last_used: u64,
    /// 比べる元(インデックス)の本文。
    base: Option<Arc<str>>,
    /// `base` が変わるたびに増える。
    base_version: u64,
    /// `base` を読みに行ったときの `epoch`。
    asked: u64,
    loading: bool,
    /// `markers` を計算した (本文の版, `base_version`)。
    computed: (u64, u64),
    computing: bool,
    markers: Arc<[LineMarker]>,
}

fn marker_for_key<'a>(
    markers: &'a mut HashMap<String, Marker>,
    clock: &mut u64,
    key: &str,
) -> &'a mut Marker {
    *clock = clock.wrapping_add(1);
    if !markers.contains_key(key) {
        if markers.len() >= MAX_MARKER_FILES
            && let Some(oldest) = markers.iter().min_by_key(|(_, marker)| marker.last_used).map(|(key, _)| key.clone())
        {
            markers.remove(&oldest);
        }
        markers.insert(key.to_owned(), Marker { incarnation: *clock, ..Marker::default() });
    }
    let marker = markers.get_mut(key).expect("marker inserted");
    marker.last_used = *clock;
    marker
}

struct Job {
    generation: u64,
    dir: PathBuf,
    identity: Option<(PathBuf, PathBuf, Vec<u8>)>,
    consent: Option<(PathBuf, Option<Vec<u8>>)>,
    op: Op,
    ctx: egui::Context,
}

#[derive(Default)]
pub struct GitState {
    root: Option<PathBuf>,
    /// フォルダーを切り替えるたびに増える。前のフォルダーの結果を捨てるため。
    generation: u64,
    channel: Option<(Sender<Msg>, Receiver<Msg>)>,
    repo: Repo,
    /// 状態を読み直すたびに増える。差分や行の印の更新に使う。
    epoch: u64,
    reading: bool,
    read_again: bool,
    last_read: Option<Instant>,
    worker: Option<Sender<Job>>,
    /// 実行待ちと実行中の操作の数。
    busy: usize,
    /// 操作が始まった時刻(すぐ終わる操作では、実行中の表示を出さない)。
    busy_since: Option<Instant>,
    watch: Option<watch::Watch>,
    watch_tried: bool,
    label: Option<String>,
    markers: HashMap<String, Marker>,
    marker_clock: u64,
    explorer_ignores: ignored::Cache,
    panel: panel::PanelState,
    dialog: Option<dialogs::Dialog>,
    /// ダイアログを出す前にフォーカスがあった欄。
    dialog_return: Option<egui::Id>,
    /// エディターで未保存のファイルの数(操作の確認に使う)。
    unsaved: usize,
    /// フックなどを実行してよいフォルダー。言語サーバーと共有する。
    trust: Trust,
    cancel: Arc<exec::Cancel>,
    /// 開いた履歴のコミットと、その中身(None は読み込み中)。
    expanded: Option<String>,
    commit_files: HashMap<String, Option<CommitFiles>>,
    /// テストで、ごみ箱の代わりを使う。
    trash: Option<ops::Trash>,
}

impl GitState {
    /// 開いているフォルダーが変わった。
    pub fn set_root(&mut self, root: Option<&Path>) {
        if self.root.as_deref() == root {
            return;
        }
        let mut explorer_ignores = std::mem::take(&mut self.explorer_ignores);
        explorer_ignores.invalidate();
        *self = Self {
            explorer_ignores,
            root: root.map(Path::to_path_buf),
            generation: self.generation + 1,
            channel: self.channel.take(),
            epoch: self.epoch + 1,
            trash: self.trash,
            trust: self.trust.clone(),
            ..Self::default()
        };
    }

    /// 信頼の一覧を、ほかの機能(言語サーバー)と共有する。
    pub fn set_trust(&mut self, trust: Trust) {
        self.explorer_ignores.invalidate();
        self.trust = trust;
    }

    fn sender(&mut self) -> Sender<Msg> {
        self.channel.get_or_insert_with(channel).0.clone()
    }

    /// 別スレッドで `work` を実行して、結果を受け取る。
    fn spawn(&mut self, ctx: &egui::Context, work: impl FnOnce() -> Msg + Send + 'static) {
        let (sender, ctx) = (self.sender(), ctx.clone());
        std::thread::spawn(move || {
            let _ = sender.send(work());
            ctx.request_repaint();
        });
    }

    /// 状態を別スレッドで読み直すよう依頼する。
    pub fn refresh(&mut self, ctx: &egui::Context) {
        self.refresh_status(ctx, true);
    }

    fn refresh_status(&mut self, ctx: &egui::Context, revalidate_ignores: bool) {
        let Some(root) = self.root.clone() else { return };
        if revalidate_ignores { self.explorer_ignores.revalidate(); }
        if self.reading {
            self.read_again = true;
            return;
        }
        self.reading = true;
        self.last_read = Some(Instant::now());
        let generation = self.generation;
        let trust = self.trust.clone();
        self.spawn(ctx, move || Msg::Loaded(generation, status::load(&root, &trust)));
    }

    /// 別スレッドの結果を取り込む。通知(`Notify`)や `FilesChangedOnDisk` を返せる。
    pub fn poll(&mut self, ctx: &egui::Context) -> Vec<AppAction> {
        let mut actions = Vec::new();
        let messages: Vec<Msg> = match &self.channel {
            Some((_, receiver)) => receiver.try_iter().collect(),
            None => Vec::new(),
        };
        for message in messages {
            self.receive(message, ctx, &mut actions);
        }
        self.poll_watch(ctx);
        actions
    }

    fn receive(&mut self, message: Msg, ctx: &egui::Context, actions: &mut Vec<AppAction>) {
        match message {
            Msg::Loaded(generation, result) if generation == self.generation => {
                self.reading = false;
                self.epoch += 1;
                let old = self.snapshot().cloned();
                let was_merging = old.as_ref().is_some_and(|s| s.merging.is_some());
                self.repo = match result {
                    Ok(Some(snapshot)) => Repo::Ready(Arc::from(snapshot)),
                    Ok(None) => Repo::Missing,
                    Err(e) => Repo::Failed(exec::describe(&e)),
                };
                if !old.as_ref().zip(self.snapshot()).is_some_and(|(a, b)| {
                    a.top == b.top && a.canonical_opened == b.canonical_opened && a.git_dir == b.git_dir
                }) {
                    self.explorer_ignores.invalidate();
                }
                self.label = self.snapshot().map(|s| branch_label(s));
                // ターミナルなど、エディターの外で HEAD が変わったときも修正を解除する。
                let head = self.snapshot().and_then(|s| s.amendable_head()).map(|c| c.id.as_str());
                if self.panel.amend_target().is_some_and(|target| Some(target) != head) {
                    self.panel.set_amend(None);
                }
                // マージが始まったら、用意されたメッセージを一度だけ入れる。
                if !was_merging
                    && self.panel.message.is_empty()
                    && let Some(message) = self.snapshot().and_then(|s| s.merging.clone())
                {
                    self.panel.message = message;
                }
                self.start_watch(ctx);
                if std::mem::take(&mut self.read_again) {
                    // The refresh request already invalidated ignore generations
                    // if relevant; a queued status retry need not do so again.
                    self.refresh_status(ctx, false);
                }
            }
            Msg::Ignored(generation, ticket, result) => {
                // Clear the old worker token even when a different workspace
                // is now open; never show an old-generation match.
                let result = if generation == self.generation { result } else { None };
                self.explorer_ignores.receive(ticket, result, Instant::now());
            }
            Msg::Watching(generation, watch) if generation == self.generation => {
                self.watch = watch;
                ctx.request_repaint();
            }
            Msg::CommitFiles(generation, id, files) if generation == self.generation => {
                self.commit_files.insert(id, Some(files.map(Arc::from).map_err(|e| exec::describe(&e))));
            }
            Msg::Done(generation, op, result) if generation == self.generation => {
                self.busy = self.busy.saturating_sub(1);
                self.finished(op, result, ctx, actions);
            }
            Msg::Base { generation, key, incarnation, text } if generation == self.generation => {
                if let Some(marker) = self.markers.get_mut(&key).filter(|m| m.incarnation == incarnation) {
                    marker.loading = false;
                    if marker.base != text || marker.base_version == 0 {
                        marker.base = text;
                        marker.base_version += 1;
                    }
                }
            }
            Msg::Markers { generation, key, incarnation, version, markers } if generation == self.generation => {
                if let Some(marker) = self.markers.get_mut(&key).filter(|m| m.incarnation == incarnation) {
                    marker.computing = false;
                    marker.computed = version;
                    marker.markers = markers;
                }
            }
            // 前のフォルダーの結果。
            _ => {}
        }
    }

    fn finished(
        &mut self,
        op: Op,
        result: Result<ops::Done, Failure>,
        ctx: &egui::Context,
        actions: &mut Vec<AppAction>,
    ) {
        // 作成者を設定してやり直した場合は、元の操作として扱う。
        let inner = match &op {
            Op::Identity { then, .. } => then.as_ref(),
            op => op,
        };
        match result {
            Ok(done) => {
                // 実行中に書き換えられていたら残す。
                if let Op::Commit { message, .. } = inner
                    && self.panel.message.trim() == message.trim()
                {
                    self.panel.message.clear();
                }
                // 状態の再読み込みが終わる前にも、古いコミットの修正を持ち越さない。
                if matches!(
                    inner,
                    Op::Commit { .. } | Op::UndoCommit(_) | Op::Switch { .. } | Op::StashAndSwitch { .. }
                        | Op::CreateBranch { .. } | Op::Pull { .. }
                ) {
                    self.panel.set_amend(None);
                }
                if let Some(message) = done.message
                    && self.panel.message.is_empty()
                {
                    self.panel.message = message;
                }
                if !done.toast.is_empty() {
                    actions.push(AppAction::Notify(done.toast));
                }
            }
            Err(Failure::Identity(binding)) => {
                // Commit has already completed its optional stage step. A
                // deleted path is now absent from both index/worktree; retry
                // only the commit, not add -A using the consumed path list.
                // Also avoid staging fresh edits made while the dialog is open.
                let then = match inner {
                    Op::Commit { message, amend, .. } => Op::Commit {
                        message: message.clone(), amend: amend.clone(), stage: Vec::new(),
                    },
                    _ => inner.clone(),
                };
                self.open_dialog(ctx, dialogs::Dialog::identity(then, binding));
            }
            Err(Failure::Blocked) => match inner {
                Op::Switch { name, remote } => {
                    let dialog = dialogs::Dialog::stash_and_switch(name.clone(), *remote);
                    self.open_dialog(ctx, dialog);
                }
                _ => actions.push(AppAction::Notify(
                    t("Cancelled because your uncommitted changes would be lost. Commit or stash them first.").into_owned(),
                )),
            },
            Err(Failure::UntrackedCollision(path)) => {
                let detail = path.as_ref().map_or_else(
                    || "An ignored or untracked path may be overwritten by Pull. Move or rename the obstructing files before retrying.".to_owned(),
                    |path| format!("Pull would overwrite an ignored or untracked path: {path:?}. Move or rename it before retrying."),
                );
                actions.push(AppAction::Notify(format!("{}: {}", t("Operation cancelled"), exec::describe(&detail))));
            }
            Err(Failure::Untrusted(top, git_dir, programs)) => {
                self.open_dialog(ctx, dialogs::Dialog::trust(top, git_dir, programs, op.clone()));
            }
            Err(Failure::Diverged) => self.open_dialog(ctx, dialogs::Dialog::diverged()),
            Err(Failure::Publish(target)) => {
                self.open_dialog(ctx, dialogs::Dialog::publish(target));
            }
            Err(Failure::Other(e)) => actions.push(AppAction::Notify(format!("Git: {e}"))),
        }
        if op.changes_disk() || matches!(inner, Op::Commit { .. }) {
            // 失敗しても途中まで書き換わっていることがある。
            actions.push(AppAction::FilesChangedOnDisk);
        }
        self.refresh(ctx);
    }

    /// 書き換えの操作を順番に実行する。
    fn start(&mut self, op: Op, ctx: &egui::Context) {
        self.start_checked(op, ctx, None);
    }

    fn start_checked(&mut self, op: Op, ctx: &egui::Context, consent: Option<(PathBuf, Option<Vec<u8>>)>) {
        let dir = match (&op, self.snapshot()) {
            (Op::Init, _) => self.root.clone(),
            (_, Some(snapshot)) => Some(snapshot.top.clone()),
            (_, None) => None,
        };
        let Some(dir) = dir else { return };
        let identity = self.snapshot().map(|s| (s.opened.clone(), s.canonical_opened.clone(), s.git_dir.clone()));
        let results = self.sender();
        let trash = self.trash.unwrap_or(ops::system_trash);
        let (trust, cancel) = (self.trust.clone(), self.cancel.clone());
        let worker = self.worker.get_or_insert_with(|| {
            let (sender, jobs) = channel::<Job>();
            std::thread::spawn(move || {
                exec::cancellable(cancel.clone());
                for job in jobs {
                    cancel.reset();
                    let result = (|| {
                        let dir = if matches!(job.op, Op::Init) {
                            status::real_root(&job.dir)?
                        } else {
                            let (opened, real, git_dir) = job.identity.as_ref().ok_or_else(|| t("Operation cancelled").into_owned())?;
                            if status::real_root(opened)? != *real { return Err(Failure::Other(t("Operation cancelled").into_owned())); }
                            status::verify_top(&job.dir, git_dir)?;
                            job.dir.clone()
                        };
                        let actual = job.identity.as_ref().map(|(_, _, id)| id.as_slice());
                        if let Some((top, expected)) = &job.consent {
                            // The approved endpoint must still match the current snapshot AND the
                            // on-disk identity verified above, before the grant becomes persistent.
                            if top != &dir || expected.as_deref() != actual
                                || (matches!(job.op, Op::Init) && dir.join(".git").exists())
                            {
                                return Err(Failure::Other(t("Operation cancelled").into_owned()));
                            }
                            trust.grant(&dir)?;
                        }
                        ops::check_trust(&dir, &trust, actual)?;
                        ops::run(&dir, &job.op, trash)
                    })();
                    let _ = results.send(Msg::Done(job.generation, job.op, result));
                    job.ctx.request_repaint();
                }
            });
            sender
        });
        if worker.send(Job { generation: self.generation, dir, identity, consent, op, ctx: ctx.clone() }).is_ok() {
            if self.busy == 0 {
                self.busy_since = Some(Instant::now());
            }
            self.busy += 1;
        }
    }

    fn start_watch(&mut self, ctx: &egui::Context) {
        if self.watch_tried {
            return;
        }
        let Some(top) = self.snapshot().map(|s| s.top.clone()) else { return };
        self.watch_tried = true;
        let (generation, repaint) = (self.generation, ctx.clone());
        self.spawn(ctx, move || Msg::Watching(generation, watch::Watch::start(&top, repaint)));
    }

    /// ターミナルなど、アプリの外での操作を反映する。
    fn poll_watch(&mut self, ctx: &egui::Context) {
        // If any subscription failed, keep a slow refresh as a safety net.
        // Normal fully watched repositories pay no polling cost.
        if self.watch_tried && self.watch.as_ref().is_none_or(|watch| watch.degraded()) {
            let wait = self.last_read.map_or(Duration::ZERO, |last| WATCH_FALLBACK_INTERVAL.saturating_sub(last.elapsed()));
            if wait.is_zero() && !self.reading && self.busy == 0 {
                self.refresh(ctx);
                return;
            }
            if !wait.is_zero() { ctx.request_repaint_after(wait); }
        }
        let Some(watch) = &self.watch else { return };
        let Some(first) = watch.changed_at() else { return };
        // 読み込み中なら、終わったときにもう一度調べる。
        if self.reading {
            return;
        }
        let mut at = first + WATCH_DELAY;
        if let Some(last) = self.last_read {
            at = at.max(last + WATCH_INTERVAL);
        }
        let wait = at.saturating_duration_since(Instant::now());
        if wait.is_zero() {
            let revalidate_ignores = watch.clear();
            self.refresh_status(ctx, revalidate_ignores);
        } else {
            ctx.request_repaint_after(wait);
        }
    }

    fn snapshot(&self) -> Option<&Arc<Snapshot>> {
        match &self.repo {
            Repo::Ready(snapshot) => Some(snapshot),
            _ => None,
        }
    }

    /// 確認やブランチ選択の画面を出している。
    pub fn dialog_open(&self) -> bool {
        self.dialog.is_some()
    }

    /// ステータスバーに出すブランチ名。リポジトリでなければ None。
    pub fn branch(&self) -> Option<&str> {
        self.label.as_deref()
    }

    /// アクティビティバーのバッジに出す、変更のあるファイルの数。
    pub fn change_count(&self) -> usize {
        self.snapshot().map_or(0, |s| s.entries.len())
    }

    /// ファイル(またはフォルダー)の状態。`path` は絶対パス。
    pub fn status_of(&self, path: &Path) -> Option<FileStatus> {
        let snapshot = self.snapshot()?;
        if snapshot.marks.is_empty() {
            return None;
        }
        snapshot.marks.get(&status::key(&snapshot.mapped(path))).copied()
    }

    /// Called once by the drawn Explorer for visible rows and bounded overscan.
    /// The worker performs authoritative trust/root checks. Old display
    /// values survive status refreshes for this same trusted root only.
    pub(crate) fn prepare_explorer_ignores<'a, I>(
        &mut self, paths: I, ctx: &egui::Context,
    ) -> bool
    where I: IntoIterator<Item = &'a Path>, I::IntoIter: Clone {
        let Some(snapshot) = self.snapshot().cloned() else {
            self.explorer_ignores.suppress();
            return false;
        };
        match self.trust.cached_canonical_trusted(&snapshot.top) {
            Some(true) => {}
            Some(false) => {
                self.explorer_ignores.suppress();
                return false;
            }
            None => {
                // Do not block on trust-store I/O happening in another
                // thread, or show old results while revocation is in flight.
                ctx.request_repaint_after(Duration::from_millis(100));
                return false;
            }
        }
        // Status refreshes or build writes do not clear same-repo display
        // values. Defer only new ignore reads during active Git operations.
        if self.reading || self.busy > 0 { return true; }
        if let Some((ticket, paths)) = self.explorer_ignores.request(paths, Instant::now()) {
            let (generation, trust) = (self.generation, self.trust.clone());
            self.spawn(ctx, move || Msg::Ignored(generation, ticket, ignored::load(&snapshot, &trust, paths)));
        }
        true
    }

    /// Explorer decoration only, after prepare_explorer_ignores in this frame.
    pub(crate) fn explorer_ignored(&self, path: &Path) -> bool {
        self.explorer_ignores.contains(path)
    }

    /// Release the last closed document's cached base and marker arrays.
    pub(crate) fn forget_line_markers(&mut self, path: &Path) {
        if !self.markers.is_empty() {
            self.markers.remove(&status::key(path));
        }
    }

    /// 編集中の本文と HEAD(またはインデックス)の違い。`revision` が同じなら同じ本文。
    /// 計算は別スレッドで行い、できるまでは前の結果を返す。
    pub fn line_markers(
        &mut self,
        path: &Path,
        revision: u64,
        text: &str,
        ctx: &egui::Context,
    ) -> Arc<[LineMarker]> {
        let none = || Arc::from([]);
        let Repo::Ready(snapshot) = &self.repo else { return none() };
        if text.len() > MAX_MARKER_BYTES {
            return none();
        }
        let Some(rel) = snapshot.relative(path) else { return none() };
        let (epoch, generation) = (self.epoch, self.generation);
        let key = status::key(path);
        let marker = marker_for_key(&mut self.markers, &mut self.marker_clock, &key);
        let incarnation = marker.incarnation;
        let mut load = None;
        if marker.asked != epoch && !marker.loading {
            (marker.asked, marker.loading) = (epoch, true);
            // 競合中はインデックスに 1 つの版がないので、HEAD と比べる。
            let conflicted = entry_of(snapshot, &rel).is_some_and(|e| e.work == Some(FileStatus::Conflicted));
            let spec = if conflicted { format!("HEAD:{rel}") } else { format!(":{rel}") };
            load = Some((snapshot.top.clone(), spec));
        }
        let version = (revision, marker.base_version);
        let mut compare = None;
        if marker.base_version > 0 && marker.computed != version && !marker.computing {
            match &marker.base {
                Some(base) => {
                    marker.computing = true;
                    compare = Some(base.clone());
                }
                // 追跡していないファイルには、印を付けない。
                None => (marker.computed, marker.markers) = (version, none()),
            }
        }
        let result = marker.markers.clone();
        if let Some((top, spec)) = load {
            let key = key.clone();
            self.spawn(ctx, move || {
                let text = exec::bounded_blobs(&top, &[spec], MAX_MARKER_BYTES)
                    .ok()
                    .and_then(|batch| match batch {
                        exec::BlobBatch::Ready(blobs) => blobs.into_iter().next().flatten(),
                        exec::BlobBatch::TooLarge => None,
                    })
                    .and_then(|bytes| crate::document::decode_lf(&bytes))
                    .map(Arc::from);
                Msg::Base { generation, key, incarnation, text }
            });
        }
        if let Some(base) = compare {
            let text = text.to_owned();
            self.spawn(ctx, move || {
                let markers = lines::markers(&base, &text).into();
                Msg::Markers { generation, key, incarnation, version, markers }
            });
        }
        result
    }

    /// ステージした変更だけがある(差分はそちらを開く)。
    pub(crate) fn only_staged(&self, path: &Path) -> bool {
        self.snapshot()
            .and_then(|s| entry_of(s, &s.relative(path)?))
            .is_some_and(|e| e.index.is_some() && e.work.is_none())
    }

    #[cfg(test)]
    pub(crate) fn set_message(&mut self, message: &str) {
        self.panel.message = message.to_owned();
    }

    /// 実行中の操作(フックや通信で終わらないもの)を止める。
    pub fn cancel(&mut self) {
        if self.busy > 0 {
            self.cancel.cancel();
        }
    }

    /// 履歴のコミットを開く(閉じる)。中身は別スレッドで読む。
    fn toggle_commit(&mut self, ctx: &egui::Context, id: &str) {
        if self.expanded.as_deref() == Some(id) {
            self.expanded = None;
            return;
        }
        self.expanded = Some(id.to_owned());
        if self.commit_files.contains_key(id) {
            return;
        }
        let Some(top) = self.snapshot().map(|s| s.top.clone()) else { return };
        self.commit_files.insert(id.to_owned(), None);
        let (generation, id) = (self.generation, id.to_owned());
        self.spawn(ctx, move || {
            let files = status::commit_files(&top, &id);
            Msg::CommitFiles(generation, id, files)
        });
    }

    /// 差分タブの中身を作る。
    pub fn diff_view(&self, path: &Path, source: Source) -> DiffView {
        DiffView::new(path.to_path_buf(), source)
    }

    /// 操作の確認に使う、エディターで未保存のファイルの数を受け取る。
    pub(crate) fn set_unsaved(&mut self, count: usize) {
        self.unsaved = count;
    }

    /// `AppAction::Git` の操作を実行する。
    pub fn run(&mut self, action: GitAction, ctx: &egui::Context) {
        if matches!(action, GitAction::Refresh) {
            if matches!(self.repo, Repo::Failed(_)) {
                self.repo = Repo::Loading;
            }
            self.refresh(ctx);
            return;
        }
        if matches!(action, GitAction::Init) {
            if matches!(self.repo, Repo::Missing) {
                // 二度押しできないように。
                self.repo = Repo::Loading;
                self.start(Op::Init, ctx);
            }
            return;
        }
        let Some(snapshot) = self.snapshot().cloned() else { return };
        let unborn = snapshot.head.unborn;
        // 対象の変更。`None` は「すべて」。
        let chosen = |paths: Option<&[PathBuf]>, pick: fn(&Entry) -> bool| -> Vec<&Entry> {
            let Some(paths) = paths else { return snapshot.entries.iter().filter(|e| pick(e)).collect() };
            let wanted = paths.iter().filter_map(|p| snapshot.relative(p)).collect();
            chosen_entries(&snapshot.top, &snapshot.entries, &wanted, pick)
        };
        let conflicted = |e: &Entry| e.work == Some(FileStatus::Conflicted);
        match action {
            GitAction::Stage(paths) => {
                let entries = chosen(Some(&paths), |e| e.work.is_some());
                let resolving = entries.iter().any(|e| conflicted(e));
                let paths = stage_paths(&entries);
                if resolving {
                    self.open_dialog(ctx, dialogs::Dialog::mark_resolved(paths));
                } else if !paths.is_empty() {
                    self.start(Op::Stage(paths), ctx);
                }
            }
            GitAction::StageAll => {
                // 競合は、1 つずつ確認して解決済みにする。
                let paths = stage_paths(&chosen(None, |e| {
                    e.work.is_some_and(|w| w != FileStatus::Conflicted)
                }));
                if !paths.is_empty() {
                    self.start(Op::Stage(paths), ctx);
                }
            }
            GitAction::Unstage(paths) => {
                let entries = chosen(Some(&paths), |e| e.index.is_some());
                let paths = with_originals(&entries);
                self.start(Op::Unstage { paths, unborn }, ctx);
            }
            GitAction::UnstageAll => {
                let paths = with_originals(&chosen(None, |e| e.index.is_some()));
                if !paths.is_empty() {
                    self.start(Op::Unstage { paths, unborn }, ctx);
                }
            }
            GitAction::Discard(_) | GitAction::DiscardAll => {
                let paths = match &action {
                    GitAction::Discard(paths) => Some(paths.as_slice()),
                    _ => None,
                };
                let entries = chosen(paths, |e| e.work.is_some());
                let targets: Vec<Target> = entries
                    .iter()
                    .filter(|e| !conflicted(e) && !e.submodule)
                    // 中にある別のリポジトリは、「すべて破棄」では消さない(1 つずつなら消せる)。
                    .filter(|e| paths.is_some() || !e.rel.ends_with('/'))
                    .flat_map(|e| targets_of(e))
                    .collect();
                if !targets.is_empty() {
                    let dialog = dialogs::Dialog::discard(targets, self.unsaved);
                    self.open_dialog(ctx, dialog);
                }
            }
            GitAction::Commit => self.commit(&snapshot, false, ctx),
            GitAction::CommitAll => self.commit(&snapshot, true, ctx),
            GitAction::UndoCommit => {
                if !unborn {
                    let pushed = snapshot.head.upstream.is_some() && snapshot.head.ahead == 0;
                    if let Some(commit) = snapshot.history.first() {
                        let (id, subject) = (commit.id.clone(), commit.subject.clone());
                        self.open_dialog(ctx, dialogs::Dialog::undo_commit(id, subject, pushed));
                    }
                }
            }
            GitAction::Stash => self.start(Op::Stash, ctx),
            GitAction::StashPop => self.start(Op::StashPop, ctx),
            GitAction::PickBranch => self.open_dialog(ctx, dialogs::Dialog::branches(None)),
            GitAction::BranchFrom(commit) => self.open_dialog(ctx, dialogs::Dialog::branches(Some(commit))),
            GitAction::Fetch => self.start(Op::Fetch, ctx),
            GitAction::Pull => self.start(Op::Pull { merge: false }, ctx),
            GitAction::Push => self.start(Op::Push, ctx),
            GitAction::Cancel => self.cancel(),
            GitAction::Hunk { path, old, new, seen, stage } => {
                if let Some(rel) = snapshot.relative(&path) {
                    let entry = entry_of(&snapshot, &rel);
                    let rel = entry.map_or(rel, |e| e.rel.clone());
                    let orig = entry.and_then(|e| e.orig.clone());
                    self.start(Op::Hunk { rel, orig, old, new, seen, stage }, ctx);
                }
            }
            GitAction::Refresh | GitAction::Init => {}
        }
    }

    /// コミット欄の内容でコミットする。`everything` は、先にすべての変更をステージする。
    fn commit(&mut self, snapshot: &Snapshot, everything: bool, ctx: &egui::Context) {
        if self.busy > 0 {
            return;
        }
        let message = self.panel.message.trim().to_owned();
        let amend = self.panel.amend_target().map(str::to_owned);
        if message.is_empty() {
            self.panel.focus_commit = true;
            self.panel.hint_message = true;
            return;
        }
        if snapshot.entries.iter().any(|e| e.work == Some(FileStatus::Conflicted)) {
            self.open_dialog(ctx, dialogs::Dialog::resolve_first());
            return;
        }
        let staged = snapshot.entries.iter().any(|e| e.index.is_some());
        let all = stage_paths(&snapshot.entries.iter().filter(|e| e.work.is_some()).collect::<Vec<_>>());
        if everything {
            self.start(Op::Commit { message, amend, stage: all }, ctx);
        } else if staged || amend.is_some() || snapshot.merging.is_some() {
            self.start(Op::Commit { message, amend, stage: Vec::new() }, ctx);
        } else if all.is_empty() {
            self.open_dialog(ctx, dialogs::Dialog::nothing_to_commit());
        } else {
            self.open_dialog(ctx, dialogs::Dialog::commit_all(Op::Commit { message, amend, stage: all }));
        }
    }

    /// `git.*` コマンド(`git.openChanges` と変更箇所の移動はアプリ側で処理する)。
    /// `active` は表示中のファイル。
    pub fn command(&mut self, id: &str, active: Option<&Path>, ctx: &egui::Context) -> Vec<AppAction> {
        let notify = |text: &str| vec![AppAction::Notify(text.into())];
        match &self.repo {
            _ if self.root.is_none() => return notify(&t("No folder is open")),
            Repo::Missing if id == "git.init" => {
                self.run(GitAction::Init, ctx);
                return Vec::new();
            }
            Repo::Missing => return notify(&t("This folder is not a Git repository")),
            Repo::Loading => return notify(&t("Loading Git status")),
            Repo::Failed(e) => return notify(&tf("Git: {error}", &[("error", &e)])),
            Repo::Ready(_) => {}
        }
        let file = || active.map(|p| vec![p.to_path_buf()]);
        let action = match id {
            "git.refresh" => Some(GitAction::Refresh),
            "git.stageFile" => file().map(GitAction::Stage),
            "git.unstageFile" => file().map(GitAction::Unstage),
            "git.discardFile" => file().map(GitAction::Discard),
            "git.stageAll" => Some(GitAction::StageAll),
            "git.unstageAll" => Some(GitAction::UnstageAll),
            "git.checkout" => Some(GitAction::PickBranch),
            "git.fetch" => Some(GitAction::Fetch),
            "git.pull" => Some(GitAction::Pull),
            "git.push" => Some(GitAction::Push),
            "git.cancel" if self.busy == 0 => return notify(&t("No Git operation is running")),
            "git.cancel" => Some(GitAction::Cancel),
            "git.commit" => Some(GitAction::Commit),
            "git.init" => return notify(&t("This is already a Git repository")),
            _ => return notify(&tf("Unknown command: {id}", &[("id", &id)])),
        };
        let Some(action) = action else { return notify(&t("Open a file first")) };
        // 対象にならないファイルを指定されたら、何もしない理由を知らせる。
        if let GitAction::Stage(paths) | GitAction::Unstage(paths) | GitAction::Discard(paths) = &action {
            let entry = self
                .snapshot()
                .and_then(|s| entry_of(s, &s.relative(paths.first()?)?));
            let applies = entry.is_some_and(|e| match action {
                GitAction::Unstage(_) => e.index.is_some(),
                GitAction::Discard(_) => e.work.is_some() && !e.submodule && !conflicted_entry(e),
                _ => e.work.is_some(),
            });
            if !applies {
                return notify(&t("This file has no applicable changes"));
            }
        }
        // コミット欄が空なら、入力できるようにソース管理を開く。
        let show = matches!(action, GitAction::Commit) && self.panel.message.trim().is_empty();
        self.run(action, ctx);
        if show { vec![AppAction::RunCommand("view.scm".into())] } else { Vec::new() }
    }

    /// 読み込みや操作が終わって、結果を取り込める状態。
    #[cfg(test)]
    fn is_idle(&self) -> bool {
        !self.reading
            && self.busy == 0
            && self.markers.values().all(|m| !m.loading && !m.computing)
            && self.commit_files.values().all(Option::is_some)
    }
}

/// ステータスバーの表示: "main*  ↓1 ↑2"。
fn branch_label(snapshot: &Snapshot) -> String {
    let head = &snapshot.head;
    let mut label = if head.detached { format!("({})", head.name) } else { head.name.clone() };
    if !snapshot.entries.is_empty() {
        label.push('*');
    }
    if head.ahead > 0 || head.behind > 0 {
        label.push_str(&format!("  ↓{} ↑{}", head.behind, head.ahead));
    }
    label
}

/// Slash-separated path relative to the repository, checking the complete prefix.
fn relative(top: &Path, path: &Path) -> Option<String> {
    let mut parts = path.components();
    let mut prefix = PathBuf::new();
    for _ in top.components() { prefix.push(parts.next()?); }
    if status::key(&prefix) != status::key(top) { return None; }
    let rest: Vec<&str> = parts.map(|p| match p {
        std::path::Component::Normal(name) => name.to_str(),
        _ => None,
    }).collect::<Option<_>>()?;
    (!rest.is_empty()).then(|| rest.join("/"))
}

#[cfg(windows)]
fn windows_entry_alias(top: &Path, rel: &str, key: &str, candidate: &str) -> bool {
    let path = top.join(candidate);
    // The exact stored spelling handles short-name aliases without touching each
    // entry on disk. The fold is only a cheap hint, never proof of identity.
    if crate::lsp::path_key(&path) == key { return true; }
    let possible = rel.eq_ignore_ascii_case(candidate)
        || (!rel.is_ascii() || !candidate.is_ascii()) && rel.to_lowercase() == candidate.to_lowercase();
    possible && status::key(&path) == key
}

fn entry_of<'a>(snapshot: &'a Snapshot, rel: &str) -> Option<&'a Entry> {
    if let Some(exact) = snapshot.entries.iter().find(|e| e.rel.trim_end_matches('/') == rel) {
        return Some(exact);
    }
    #[cfg(windows)]
    {
        let key = status::key(&snapshot.top.join(rel));
        let mut candidates = snapshot.entries.iter().filter(|e| {
            // Only paths that resolve to the same stored entry spelling are aliases.
            windows_entry_alias(&snapshot.top, rel, &key, e.rel.trim_end_matches('/'))
        });
        let entry = candidates.next()?;
        if candidates.next().is_none() { return Some(entry); }
    }
    None
}

/// An exact spelling in the snapshot wins even if its entry is not eligible for this operation.
fn chosen_entries<'a>(_top: &Path, entries: &'a [Entry], wanted: &HashSet<String>, pick: fn(&Entry) -> bool) -> Vec<&'a Entry> {
    if wanted.is_empty() { return Vec::new(); }
    #[cfg(windows)]
    let mut selected = wanted.clone();
    #[cfg(not(windows))]
    let selected = wanted;
    #[cfg(windows)]
    {
        let available: HashSet<&str> = entries.iter().map(|e| e.rel.trim_end_matches('/')).collect();
        let unmatched = wanted.iter().filter(|rel| !available.contains(rel.as_str()));
        for rel in unmatched {
            let key = status::key(&_top.join(rel));
            let mut candidates = entries.iter().filter(|e| windows_entry_alias(_top, rel, &key, e.rel.trim_end_matches('/')));
            if let Some(entry) = candidates.next() && candidates.next().is_none() {
                selected.insert(entry.rel.trim_end_matches('/').to_owned());
            }
        }
    }
    entries.iter().filter(|e| pick(e) && selected.contains(e.rel.trim_end_matches('/'))).collect()
}

/// ステージの解除は、名前を変えた場合は元の名前も必要。
fn conflicted_entry(entry: &Entry) -> bool {
    entry.work == Some(FileStatus::Conflicted)
}

/// Work-tree renames such as git add -N require both source and destination.
/// A rename already staged with new unstaged edits is different: its old
/// index name may not exist and must not be sent back to git add.
fn stage_paths(entries: &[&Entry]) -> Vec<String> {
    let mut paths: Vec<String> = Vec::new();
    let mut seen = HashSet::new();
    for entry in entries {
        if seen.insert(entry.rel.as_str()) { paths.push(entry.rel.clone()); }
        if entry.work == Some(FileStatus::Renamed)
            && let Some(orig) = &entry.orig
            && seen.insert(orig.as_str())
        {
            paths.push(orig.clone());
        }
    }
    paths
}

fn with_originals(entries: &[&Entry]) -> Vec<String> {
    entries.iter().flat_map(|e| std::iter::once(e.rel.clone()).chain(e.orig.clone())).collect()
}

fn targets_of(entry: &Entry) -> Vec<Target> {
    // 作業ツリー側の名前の変更は、新しい名前(名前だけの登録)を消して、元の名前を戻す。
    let renamed = entry.work == Some(FileStatus::Renamed);
    let intent = renamed || entry.work == Some(FileStatus::Added);
    let untracked = intent || entry.work == Some(FileStatus::Untracked);
    let mut found = vec![Target { rel: entry.rel.clone(), untracked, intent }];
    if renamed && let Some(orig) = &entry.orig {
        found.push(Target { rel: orig.clone(), untracked: false, intent: false });
    }
    found
}
