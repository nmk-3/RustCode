//! 実行方式に依存しないホスト API(担当: host API)。
//!
//! プラグインの依頼はすべて `dispatch` を通る。権限の確認はここだけで行う。
//! 結果は、すぐ返す値か、`Tasks` の処理番号(非同期)。画面やエディターへの操作は、
//! `CallState` の effects としてアプリが順に適用する。
mod call;
mod commands;
mod editor;
mod files;
mod http;
mod process;
mod system;
pub(crate) use system::{read_clipboard_text, storage_path};
#[cfg(test)]
mod tests;
mod window;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::rc::Rc;

use serde_json::Value;

pub(crate) use call::HostCall;
pub(crate) use process::harden_environment;

use super::contrib::{
    CompletionItem, Decoration, PendingDialog, PluginDiagnostic, SettingSpec, StatusItem, ViewSpec, ViewState,
};
use super::guard::{PathGuard, Protected};
use super::log::LogSink;
use super::permission::Permission;
use super::settings::PluginSettings;
use super::state::CallState;
use super::tasks::{TaskId, Tasks};

/// 依頼の失敗。`code` は JSON-RPC のエラー番号にもなる。
#[derive(Clone, Debug, PartialEq)]
pub struct HostError {
    pub code: i64,
    pub message: String,
}

impl HostError {
    pub const INVALID: i64 = -32602;
    pub const UNKNOWN_METHOD: i64 = -32601;
    pub const DENIED: i64 = -32001;
    pub const FAILED: i64 = -32002;
    pub const IO: i64 = -32003;
    pub const LIMIT: i64 = -32004;
    pub const UNAVAILABLE: i64 = -32005;

    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self { code, message: message.into() }
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(Self::INVALID, message)
    }

    pub fn failed(message: impl Into<String>) -> Self {
        Self::new(Self::FAILED, message)
    }

    pub fn io(message: impl Into<String>) -> Self {
        Self::new(Self::IO, message)
    }

    pub fn limit(message: impl Into<String>) -> Self {
        Self::new(Self::LIMIT, message)
    }

    pub fn denied(permission: Permission) -> Self {
        let name = permission.name();
        Self::new(
            Self::DENIED,
            crate::tr!("This operation needs the {name} permission (add it to permissions in plugin.toml and approve it)", name = name),
        )
    }

    pub fn unavailable(method: &str) -> Self {
        Self::new(Self::UNAVAILABLE, crate::tr!("{method} is not available yet", method = method))
    }
}

impl From<&'static str> for HostError {
    fn from(message: &'static str) -> Self {
        Self::failed(crate::i18n::t_dyn(message))
    }
}

/// 依頼の結果。
#[derive(Debug, PartialEq)]
pub(crate) enum Outcome {
    Ready(Value),
    /// 結果はあとで 1 回だけ届く。
    Pending(TaskId),
    /// 結果が何度も届く。呼び出し元には先に task 番号を返す。
    Stream(TaskId),
}

impl Outcome {
    pub(crate) fn none() -> Self {
        Self::Ready(Value::Null)
    }
}

/// どういうきっかけの呼び出しか。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Origin {
    /// 利用者がコマンドや画面を操作した。
    #[default]
    Command,
    /// on_save などのイベント。
    Event,
    /// 非同期の結果や、外部プロセスからの依頼。
    Async,
}

/// 読み込んだプラグインの、変わらない情報。
#[derive(Clone, Debug, Default)]
pub(crate) struct PluginInfo {
    pub id: String,
    pub name: String,
    /// 読み込むたびに変わる番号。古い読み込みの非同期の結果を捨てるために使う。
    pub instance: u64,
    pub dir: PathBuf,
    /// 利用者が承認した権限。
    pub permissions: BTreeSet<Permission>,
    /// 自分のコマンドの短い ID。
    pub commands: Vec<String>,
    pub views: Vec<ViewSpec>,
    pub settings: Vec<SettingSpec>,
}

impl PluginInfo {
    /// 自分のコマンド(短い ID でも完全な ID でも)なら、完全な ID。
    pub(crate) fn own_command(&self, name: &str) -> Option<String> {
        let prefix = format!("plugin.{}.", self.id);
        let short = name.strip_prefix(&prefix).unwrap_or(name);
        self.commands.iter().any(|c| c == short).then(|| format!("{prefix}{short}"))
    }
}

/// Read-only access to the per-file lists. All mutations invalidate the plugin's count.
#[derive(Default)]
pub(crate) struct DiagnosticStore {
    files: BTreeMap<String, (PathBuf, Vec<PluginDiagnostic>)>,
    counts: std::cell::Cell<Option<(usize, usize)>>,
}

impl DiagnosticStore {
    pub(crate) fn files(&self) -> &BTreeMap<String, (PathBuf, Vec<PluginDiagnostic>)> {
        &self.files
    }

    fn remove(&mut self, key: &str) {
        if self.files.remove(key).is_some() {
            self.counts.set(None);
        }
    }

    fn insert(&mut self, key: String, value: (PathBuf, Vec<PluginDiagnostic>)) {
        self.files.insert(key, value);
        self.counts.set(None);
    }

    pub(crate) fn counts(&self) -> (usize, usize) {
        if let Some(counts) = self.counts.get() {
            return counts;
        }
        let mut counts = (0, 0);
        for (_, list) in self.files.values() {
            for item in list {
                match item.severity {
                    super::contrib::Severity::Error => counts.0 += 1,
                    super::contrib::Severity::Warning => counts.1 += 1,
                    super::contrib::Severity::Info | super::contrib::Severity::Hint => {}
                }
            }
        }
        self.counts.set(Some(counts));
        counts
    }
}

/// プラグインごとの、画面に出す内容と保持する値。
#[derive(Default)]
pub(crate) struct PluginState {
    /// id ごとのステータスバーの区画。
    pub status: BTreeMap<String, StatusItem>,
    /// 画面の id ごと。"" は拡張機能のカードのパネル。
    pub views: BTreeMap<String, ViewState>,
    /// ファイル(`lsp::path_key`)ごと。
    pub decorations: BTreeMap<String, Rc<Vec<Decoration>>>,
    pub diagnostics: DiagnosticStore,
    /// 拡張子(か "*")ごと。
    pub completions: BTreeMap<String, Vec<CompletionItem>>,
    /// Rhai の store_value / load_value。
    pub memory: HashMap<String, rhai::Dynamic>,
    /// 本文の飾り・指摘・入力候補が保持している大きさ(区画ごと)。合計に上限をかける。
    pub retained: BTreeMap<String, usize>,
}

/// 保護する場所と、データの保存先。
#[derive(Default)]
pub(crate) struct Env {
    /// プラグインから変更できないフォルダー。
    pub data_dir: PathBuf,
    pub config_dir: PathBuf,
    pub bundled_dirs: Vec<PathBuf>,
    /// 承認や設定を保存するフォルダー。None なら保存しない(テストなど)。
    pub storage_dir: Option<PathBuf>,
    pub plugins_dir: PathBuf,
    /// 読み込んだ各プラグインのフォルダー。
    pub plugin_folders: Vec<PathBuf>,
    /// 実際の場所に直した、守る場所。読み込むときに作る。None なら、そのつど調べる(テスト)。
    pub protected: Option<std::rc::Rc<super::guard::Protected>>,
    pub workspace_trust: Option<crate::trust::Trust>,
    pub workspace_epoch: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

/// すべてのプラグインが共有するもの。
#[derive(Default)]
pub(crate) struct Services {
    pub tasks: Tasks,
    pub dialogs: std::collections::VecDeque<PendingDialog>,
    pub env: Env,
    pub settings: PluginSettings,
    /// コマンドの完全な ID と、持ち主が宣言した権限。
    pub command_owners: HashMap<String, BTreeSet<Permission>>,
    pub log: LogSink,
    /// エディターが使う情報(候補など)が変わったら増やす。
    pub revision: u64,
    /// `storage.*` の内容(プラグイン ID ごと)。使うときに読み込む。
    pub storage: HashMap<String, serde_json::Map<String, Value>>,
    pub storage_stamps: HashMap<String, system::StorageStamp>,
    /// プラグイン ID ごとに、次に保存してよい時刻(大きな値を続けて書いてディスクを占領させない)。
    pub storage_next: HashMap<String, std::time::Instant>,
}

pub(crate) type SharedServices = Rc<RefCell<Services>>;
pub(crate) type SharedState = Rc<RefCell<PluginState>>;

/// 1 回の依頼の処理に使うもの。
pub(crate) struct CallCx<'a> {
    pub info: &'a PluginInfo,
    pub state: &'a mut PluginState,
    pub call: &'a mut CallState,
    pub services: &'a mut Services,
    pub origin: Origin,
}

impl CallCx<'_> {
    pub(crate) fn require(&self, permission: Permission) -> Result<(), HostError> {
        if self.info.permissions.contains(&permission) { Ok(()) } else { Err(HostError::denied(permission)) }
    }

    /// 書き込み先を確かめるもの。ファイルを変える処理は必ず使う。
    pub(crate) fn guard(&self) -> PathGuard {
        let env = &self.services.env;
        let protected = env.protected.clone().unwrap_or_else(|| {
            std::rc::Rc::new(Protected::resolve(&[&env.data_dir, &env.config_dir], &env.plugins_dir, &env.plugin_folders, &env.bundled_dirs))
        });
        PathGuard::with(protected, &self.info.dir)
    }
}

/// 依頼を実行する。権限の確認はここで行う。
pub(crate) fn dispatch(cx: &mut CallCx, request: HostCall) -> Result<Outcome, HostError> {
    if let Some(needed) = request.permission() {
        cx.require(needed)?;
    }
    use HostCall as C;
    match request {
        C::EditorGet {}
        | C::EditorGetText {}
        | C::EditorGetSelection {}
        | C::EditorSetText { .. }
        | C::EditorReplaceSelection { .. }
        | C::EditorGoto { .. }
        | C::EditorOpen { .. }
        | C::EditorNewDocument { .. }
        | C::WorkspaceRoot {} => editor::handle(cx, request),
        C::CommandRun { .. } => commands::handle(cx, request),
        C::EditorSetDecorations { .. }
        | C::EditorSetDiagnostics { .. }
        | C::SetCompletions { .. }
        | C::Notify { .. }
        | C::Log { .. }
        | C::SetStatus { .. }
        | C::SetPanel { .. }
        | C::SetView { .. }
        | C::ViewValues { .. }
        | C::ShowView { .. }
        | C::QuickPick { .. }
        | C::InputBox { .. }
        | C::Confirm { .. } => window::handle(cx, request),
        C::ConfigGet { .. }
        | C::StorageGet { .. }
        | C::StorageSet { .. }
        | C::StorageKeys {}
        | C::TimerStart { .. }
        | C::TaskCancel { .. }
        | C::ClipboardRead {}
        | C::ClipboardWrite { .. } => system::handle(cx, request),
        C::WorkspaceList { .. }
        | C::WorkspaceStat { .. }
        | C::WorkspaceFindFiles { .. }
        | C::WorkspaceSearch { .. }
        | C::WorkspaceReadFile { .. }
        | C::WorkspaceWriteFile { .. }
        | C::WorkspaceCreateDir { .. }
        | C::WorkspaceRename { .. }
        | C::WorkspaceDelete { .. }
        | C::FsReadFile { .. }
        | C::FsWriteFile { .. }
        | C::FsList { .. }
        | C::FsStat { .. }
        | C::FsCreateDir { .. }
        | C::FsRename { .. }
        | C::FsDelete { .. } => files::handle(cx, request),
        C::ProcessExec { .. } | C::ProcessSpawn { .. } | C::ProcessWrite { .. } => process::handle(cx, request),
        C::HttpRequest { .. } => http::handle(cx, request),
    }
}
