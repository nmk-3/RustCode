//! Bundled rx-lsp client, one lazy worker for the current trusted workspace.
//!
//! アプリとの約束:
//! - `App` が `LanguageService` を持ち、毎フレーム `configure` と `poll` を呼ぶ。
//! - `handles` が true のファイルは、開く・変更・保存・閉じるを `did_*` で通知する(`app/lsp_glue.rs`)。
//!   `version` は変更のたびに大きくなる。本文の改行は "\n"。
//! - 位置はすべて `Pos`(行も列も 1 始まり、列は文字数)。LSP の UTF-16 との変換はこのモジュールの中で行う。
//! - 通信もプロセスの起動も別スレッドで行い、結果が来たら `ctx.request_repaint()` する。
//!
//! サーバーは、扱うファイルを最初に開いたときに起動する。フォルダーを開いていなければ起動しない。
//! サーバーはプロジェクトのプログラムを実行するので、信頼されていないフォルダーでも起動しない(`trust`)。
mod discover;
pub(crate) mod external;
mod features;
pub(crate) use features::{FeatureKind, FeatureRow, FeatureEdit, parse_rows, parse_edit, parse_actions, checked_ranges, checked_position, strict_local_uri};
mod kotlin;
mod problems;
mod process;
mod protocol;
mod scope;
#[cfg(test)]
mod tests;
mod text;
mod types;

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::{Duration, Instant};

use eframe::egui;
use serde_json::{Value, json};

use self::discover::ServerKind;
use self::discover::{ServerSpec, language_of};
use self::process::{Incoming, Link};
use self::text::{LineIndex, LineShift};

pub use problems::{problems_ui, severity_color, severity_icon};
pub use types::*;

/// エディターの LSP 専用入力候補でも、実際のサーバーと同じ languageId を使う。
pub(crate) fn language_id(path: &Path) -> Option<&'static str> {
    language_of(path).map(|(_, id)| id)
}
#[cfg(not(windows))]
pub(crate) use text::key as path_key;
// Cross-module UI/plugin path keys must be pure: plugins may name unopened,
// inaccessible, or remote paths without requesting filesystem access.
#[cfg(windows)]
pub(crate) use text::lexical_key as path_key;
#[cfg(windows)]
pub(crate) use text::key as resolved_path_key;
#[cfg(windows)]
pub(crate) use text::{current_document_alias, diagnostic_alias, explorer_entry_spelling};
pub(crate) use text::normalize as normalize_path;

use crate::trust::{self, Trust};

/// 入力が止まってから本文を送るまでの時間と、入力が続くときに待つ上限。
const DEBOUNCE: Duration = Duration::from_millis(200);
const MAX_DEBOUNCE: Duration = Duration::from_millis(800);
/// この時間内に何度も終了したら、自動の再起動をやめる。
const CRASH_WINDOW: Duration = Duration::from_secs(180);
const MAX_CRASHES: usize = 4;
const START_TIMEOUT: Duration = Duration::from_secs(60);
/// 本文が変わったと言われた依頼を送り直す回数。
const MAX_RETRIES: u8 = 3;
const PULL_DELAY: Duration = Duration::from_millis(350);
const PULL_TIMEOUT: Duration = Duration::from_secs(30);

/// Only change negotiation for servers whose real implementation requires pull diagnostics.
fn pull_kind(kind: ServerKind) -> bool {
    matches!(kind, ServerKind::Ruby | ServerKind::Kotlin)
}

/// 言語サーバーの実行ファイル探し。
#[derive(Default)]
struct Specs {
    found: HashMap<ServerKind, ServerSpec>,
    searching: Option<Receiver<Vec<ServerSpec>>>,
    /// 次の `configure` で探し始める。
    wanted: bool,
}

struct Doc {
    path: PathBuf,
    kind: ServerKind,
    language: &'static str,
    text: Arc<String>,
    /// サーバーに送った本文。
    sent: Arc<String>,
    /// その 1 つ前に送った本文(古い版に対する診断が届くことがある)。
    previous: Arc<String>,
    version: i32,
    // Keep the watermark even when an empty publish removes the visible diagnostics.
    latest_diagnostic_version: Option<i64>,
    /// didOpen を送ったサーバーの世代。
    opened: Option<u64>,
    /// まだ送っていない変更の (最初, 最後) の時刻。
    changed: Option<(Instant, Instant)>,
    pull_due: Option<Instant>,
    pull_retried: bool,
    // A timeout retry has its own budget; ordinary server-cancel retries are unchanged.
    pull_timeout_retried: bool,
    // Keep reporting unavailable diagnostics until a valid current report arrives.
    pull_failed: bool,
}

/// The exact synchronized document known to the provider. Application
/// revisions are independent of the LSP wire version. A weak reference to
/// the sent text distinguishes close/reopen and edit/revert without retaining
/// old document contents or relying on a version that can restart at one.
#[derive(Clone, Debug)]
pub(crate) struct FeatureVersion {
    kind: ServerKind,
    generation: u64,
    version: i32,
    sent: Weak<String>,
}

impl PartialEq for FeatureVersion {
    fn eq(&self, other: &Self) -> bool {
        self.kind == other.kind && self.generation == other.generation
            && self.version == other.version && self.sent.ptr_eq(&other.sent)
    }
}
impl Eq for FeatureVersion {}

impl FeatureVersion {
    /// A version is meaningful only for documents synchronized with the
    /// provider which returned the edit, and at the exact captured state.
    pub(crate) fn matches_edit(&self, origin: &Self, current: &Self, version: i32) -> bool {
        self.kind == origin.kind && self.generation == origin.generation
            && self.version == version && self == current
    }
}

struct PullDiagnostic {
    id: RequestId,
    key: String,
    generation: u64,
    version: i32,
    text: Arc<String>,
    deadline: Instant,
    retried: bool,
    cancelled: bool,
}

/// A timed-out request still occupies the server's single pull slot until its
/// matching response or retirement. Keep only identity, never the old text alive.
struct TimedOutPull {
    id: RequestId,
    key: String,
    generation: u64,
    version: i32,
    text: Weak<String>,
}

impl From<PullDiagnostic> for TimedOutPull {
    fn from(pending: PullDiagnostic) -> Self {
        Self {
            id: pending.id,
            key: pending.key,
            generation: pending.generation,
            version: pending.version,
            text: Arc::downgrade(&pending.text),
        }
    }
}

impl TimedOutPull {
    fn matches_version(&self, doc: &Doc, kind: ServerKind, generation: u64) -> bool {
        generation == self.generation && doc.kind == kind
            && doc.opened == Some(generation) && doc.version == self.version
            && self.text.ptr_eq(&Arc::downgrade(&doc.sent))
    }
}

struct PullOptions {
    identifier: Option<String>,
}

impl PullOptions {
    fn read(value: &Value) -> Option<Self> {
        value.as_object()?;
        value["interFileDependencies"].as_bool()?;
        value["workspaceDiagnostics"].as_bool()?;
        let identifier = match value.get("identifier") {
            None => None,
            Some(value) => {
                let name = value.as_str()?;
                if name.len() > 1024 { return None; }
                Some(name.to_owned())
            }
        };
        Some(Self { identifier })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Request {
    Completion,
    Resolve,
    Hover,
    Definition,
    SignatureHelp,
    Formatting,
    Feature(FeatureKind),
}

impl Request {
    fn method(self) -> &'static str {
        match self {
            Self::Completion => "textDocument/completion",
            Self::Resolve => "completionItem/resolve",
            Self::Hover => "textDocument/hover",
            Self::Definition => "textDocument/definition",
            Self::SignatureHelp => "textDocument/signatureHelp",
            Self::Formatting => "textDocument/formatting",
            Self::Feature(kind) => kind.method(),
        }
    }

    /// 失敗したときに返す空の返事。
    fn empty(self, id: RequestId) -> LspEvent {
        match self {
            Self::Completion => LspEvent::Completion { id, items: Vec::new(), incomplete: false, source: None },
            Self::Resolve => LspEvent::Resolved { id, item: None, source: None },
            Self::Hover => LspEvent::Hover { id, hover: None },
            Self::Definition => LspEvent::Definition { id, locations: Vec::new() },
            Self::SignatureHelp => LspEvent::SignatureHelp { id, help: None },
            Self::Formatting => LspEvent::Formatting { id, edits: Vec::new(), success: false },
            Self::Feature(kind) => LspEvent::Feature { id, kind, result: None },
        }
    }
}

struct Pending {
    request: Request,
    document: String,
    params: Value,
    cancelled: bool,
    /// 依頼した時点の本文(返事の位置の変換に使う)。
    text: Arc<String>,
    retries: u8,
    kotlin_version: Option<i32>,
}

#[derive(Default)]
struct Capabilities {
    sync: protocol::DocumentSync,
    completion: bool,
    resolve: bool,
    triggers: Vec<String>,
    hover: bool,
    definition: bool,
    signature: bool,
    formatting: bool,
    features: features::FeatureCapabilities,
    pull: Option<PullOptions>,
    kotlin_apply: bool,
}

impl Capabilities {
    fn read(value: &Value) -> Self {
        let provides = |name: &str| !matches!(value[name], Value::Null | Value::Bool(false));
        Self {
            sync: protocol::DocumentSync::read(&value["textDocumentSync"]),
            completion: provides("completionProvider"),
            resolve: value["completionProvider"]["resolveProvider"] == true,
            triggers: value["completionProvider"]["triggerCharacters"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|c| c.as_str().map(str::to_owned))
                .collect(),
            hover: provides("hoverProvider"),
            definition: provides("definitionProvider"),
            signature: provides("signatureHelpProvider"),
            formatting: provides("documentFormattingProvider"),
            features: features::FeatureCapabilities::read(value),
            pull: PullOptions::read(&value["diagnosticProvider"]),
            kotlin_apply: value["executeCommandProvider"]["commands"].as_array()
                .is_some_and(|commands| commands.iter().any(|command| command == kotlin::COMMAND)),
        }
    }
}

struct Progress {
    title: String,
    message: String,
    percentage: Option<u64>,
}

struct Server {
    name: &'static str,
    generation: u64,
    link: Link,
    ready: bool,
    started: Instant,
    capabilities: Capabilities,
    pending: HashMap<RequestId, Pending>,
    pull: Option<PullDiagnostic>,
    pull_timeout: Option<TimedOutPull>,
    kotlin: kotlin::State,
    progress: BTreeMap<String, Progress>,
    /// serverStatus: (準備が終わった, 問題がある)。
    quiescent: bool,
    unhealthy: bool,
}

/// 再起動の管理。
#[derive(Default)]
struct Slot {
    name: &'static str,
    crashes: Vec<Instant>,
    restart_at: Option<Instant>,
    failed: bool,
}

struct FileDiagnostics {
    path: PathBuf,
    kind: ServerKind,
    list: Vec<Diagnostic>,
}

struct Retirement {
    done: Receiver<()>,
    stop: process::StopHandle,
}

pub struct LanguageService {
    enabled: bool,
    root: Option<PathBuf>,
    scope: scope::DocumentScope,
    ctx: Option<egui::Context>,
    specs: Specs,
    external: external::ExternalServers,
    switch_retiring: BTreeSet<ServerKind>,
    servers: BTreeMap<ServerKind, Server>,
    /// 前の同種サーバーの停止が済むまでは、次を起動しない。
    retiring: BTreeMap<ServerKind, Retirement>,
    slots: BTreeMap<ServerKind, Slot>,
    /// 鍵は `text::key`。
    docs: BTreeMap<String, Doc>,
    diagnostics: BTreeMap<String, FileDiagnostics>,
    counts: (usize, usize),
    events: Vec<LspEvent>,
    sender: Sender<(u64, Incoming)>,
    inbox: Receiver<(u64, Incoming)>,
    generation: u64,
    next_id: RequestId,
    status: Option<String>,
    /// 同じ通知を繰り返さないための記録。
    told: BTreeSet<String>,
    trust: Trust,
    /// 「今はしない」が選ばれた。
    trust_dismissed: bool,
    /// 信頼されていないために扱わなかったファイルがある(次の `poll` で確認を出す)。
    asked: Cell<Option<ServerKind>>,
    /// 直前の `poll` で、確認を待っていたサーバー。
    blocked: Option<ServerKind>,
    trust_review: Option<trust::FolderReview>,
    watch_pending: Vec<Value>,
    watch_pending_bytes: usize,
    watch_rescan_on_ready: bool,
}

impl Default for LanguageService {
    fn default() -> Self {
        let (sender, inbox) = channel();
        Self {
            enabled: false,
            root: None,
            scope: scope::DocumentScope::default(),
            ctx: None,
            // テストでは、明示しない限りサーバーを探さない(起動もしない)。
            specs: Specs { wanted: !cfg!(test), ..Specs::default() },
            external: Default::default(),
            switch_retiring: BTreeSet::new(),
            servers: BTreeMap::new(),
            retiring: BTreeMap::new(),
            slots: BTreeMap::new(),
            docs: BTreeMap::new(),
            diagnostics: BTreeMap::new(),
            counts: (0, 0),
            events: Vec::new(),
            sender,
            inbox,
            generation: 0,
            next_id: 1,
            status: None,
            told: BTreeSet::new(),
            trust: Trust::default(),
            trust_dismissed: false,
            asked: Cell::new(None),
            blocked: None,
            trust_review: None,
            watch_pending: Vec::new(),
            watch_pending_bytes: 0,
            watch_rescan_on_ready: false,
        }
    }
}

impl LanguageService {
    /// 有効かどうかとワークスペースを反映する。毎フレーム呼ばれるので、変化がなければ何もしない。
    pub fn configure(&mut self, enabled: bool, root: Option<&Path>, ctx: &egui::Context) {
        if self.ctx.is_none() {
            self.ctx = Some(ctx.clone());
        }
        if self.enabled != enabled || self.root.as_deref() != root {
            if self.root.as_deref() != root {
                self.trust_dismissed = false;
                self.asked.set(None);
                self.blocked = None;
                self.trust_review = None;
                self.scope.reset(root);
                self.docs.retain(|_, doc| self.scope.contains_now(&doc.path));
            }
            self.enabled = enabled;
            self.root = root.map(Path::to_path_buf);
            self.stop_all();
        }
        if self.specs.wanted && self.enabled && self.root.is_some() {
            self.specs.wanted = false;
            let (tx, rx) = channel();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(discover::discover());
                ctx.request_repaint();
            });
            self.specs.searching = Some(rx);
        }
        self.receive_specs();
    }

    fn route(&self, path: &Path) -> Option<(ServerKind, &'static str)> {
        let (family, language) = language_of(path)?;
        let kind = if external::key(family).is_some_and(|key| self.external.contains_key(key)) {
            family
        } else { ServerKind::Rx };
        Some((kind, language))
    }

    /// Apply only the global settings supplied by App, never project files.
    /// A changed external provider is retired before replacement. The shared
    /// rx-lsp worker remains active for other bundled documents.
    pub(crate) fn configure_external(&mut self, choices: &external::ExternalServers) -> bool {
        if self.external == *choices { return false; }
        let changed: BTreeSet<_> = external::PROVIDERS.iter().filter_map(|(key, _, kind)| {
            (self.external.get(*key) != choices.get(*key)).then_some(*kind)
        }).collect();
        if changed.is_empty() { return false; }
        let moved: Vec<_> = self.docs.iter().filter_map(|(key, doc)| {
            let (family, _) = language_of(&doc.path)?;
            changed.contains(&family).then_some((key.clone(), doc.path.clone()))
        }).collect();
        // Pending bundled work can refer to a moved document even when its
        // completion resolve has no document URI. Cancel it conservatively;
        // no other bundled documents or worker are closed.
        if moved.iter().any(|(key, _)| self.docs[key].kind == ServerKind::Rx)
            && let Some(server) = self.servers.get_mut(&ServerKind::Rx) {
            for (id, pending) in std::mem::take(&mut server.pending) {
                server.link.notify("$/cancelRequest", json!({"id":id}));
                self.events.push(pending.request.empty(id));
            }
        }
        let moved_bundled = moved.iter().any(|(key, _)| self.docs[key].kind == ServerKind::Rx);
        for (_, path) in &moved {
            // App resynchronizes current buffers; didClose cancels any current pull.
            self.did_close(path);
        }
        if moved_bundled && !self.docs.values().any(|doc| doc.kind == ServerKind::Rx) {
            if let Some(server) = self.servers.remove(&ServerKind::Rx) {
                self.retire_server(ServerKind::Rx, server);
            }
            if self.retiring.contains_key(&ServerKind::Rx) { self.switch_retiring.insert(ServerKind::Rx); }
        }
        for &kind in &changed {
            if let Some(server) = self.servers.remove(&kind) {
                self.retire_server(kind, server);
            }
            if self.retiring.contains_key(&kind) { self.switch_retiring.insert(kind); }
            self.slots.remove(&kind);
            self.specs.found.remove(&kind);
        }
        self.external = choices.iter().filter(|(key, _)| external::PROVIDERS.iter().any(|(id, _, _)| key.as_str() == *id))
            .map(|(key, value)| (key.clone(), value.clone())).collect();
        for &kind in &changed {
            if let Some(choice) = external::key(kind).and_then(|key| self.external.get(key)) {
                self.specs.found.insert(kind, ServerSpec { kind, managed:false, name:external::name(kind),
                    program:process::Program { program:PathBuf::from(&choice.path), args:choice.args.clone(), env:Vec::new() } });
            }
        }
        // Closed diagnostics must also follow the new ownership policy.
        let external = &self.external;
        self.diagnostics.retain(|_, file| language_of(&file.path).is_none_or(|(family, _)| {
            !changed.contains(&family) && !changed.contains(&file.kind)
                && (!external::key(family).is_some_and(|key| external.contains_key(key)) || file.kind == family)
        }));
        self.recount();
        self.events.push(LspEvent::Diagnostics);
        self.status = None;
        self.asked.set(None);
        self.blocked = None;
        self.trust_review = None;
        if let Some(ctx) = &self.ctx { ctx.request_repaint(); }
        true
    }

    fn receive_specs(&mut self) {
        if let Some(rx) = &self.specs.searching
            && let Ok(found) = rx.try_recv()
        {
            self.specs.found.remove(&ServerKind::Rx);
            self.specs.found.extend(found.into_iter().map(|s| (s.kind, s)));
            self.specs.searching = None;
        }
    }

    /// 信頼の一覧を、ほかの機能(git)と共有する。
    pub fn set_trust(&mut self, trust: Trust) {
        self.trust = trust;
    }

    /// このファイルを言語サーバーで扱うか。
    pub fn handles(&self, path: &Path) -> bool {
        if !self.enabled || self.root.is_none() {
            return false;
        }
        let Some((kind, _)) = self.route(path) else { return false; };
        if !discover::rx_path(path) { return false; }
        if !self.specs.found.contains_key(&kind) || !self.scope.contains_cached(path) {
            return false;
        }
        let trusted = self.trusted();
        if !trusted {
            self.asked.set(Some(kind));
        }
        trusted
    }

    /// The source was resolved when read or saved. Never resolve it again as a new alias.
    pub(crate) fn owns_buffer_source(&self, source: Option<&Path>) -> bool {
        source.is_some_and(|path| self.scope.contains_recorded(path))
    }

    fn trusted(&self) -> bool {
        self.root.as_deref().is_some_and(|root| self.trust.trusted(root))
    }

    /// 扱うファイルが開かれていて、フォルダーがまだ信頼されていなければ、確認を出す。
    fn ask_for_trust(&mut self, prompt_theme: Option<&crate::theme::Theme>) {
        self.blocked = self.asked.take().filter(|_| !self.trusted());
        let (Some(kind), Some(root), Some(ctx)) = (self.blocked, &self.root, &self.ctx) else {
            self.trust_review = None;
            return;
        };
        let Some(spec) = self.specs.found.get(&kind).filter(|_| !self.trust_dismissed) else { return };
        let Some(theme) = prompt_theme else { return };
        if self.trust_review.is_none() {
            match trust::FolderReview::capture(root) {
                Ok(review) => self.trust_review = Some(review),
                Err(e) => {
                    self.events.push(LspEvent::Message(e));
                    self.trust_dismissed = true;
                    return;
                }
            }
        }
        match trust::prompt(ctx, spec.name, root, theme) {
            Some(trust::Answer::Trust) => {
                if let Some(review) = self.trust_review.take()
                    && let Err(e) = self.trust.grant_reviewed(&review, self.root.as_deref())
                {
                    self.events.push(LspEvent::Message(e));
                    self.trust_dismissed = true;
                }
                self.blocked = None;
                ctx.request_repaint();
            }
            Some(trust::Answer::NotNow) => {
                self.trust_review = None;
                self.trust_dismissed = true;
                self.events.push(LspEvent::Message(
                    crate::i18n::t("The language server will not start. Use \"Language Server: Restart\" to ask again.").into_owned(),
                ));
                ctx.request_repaint();
            }
            None => {}
        }
    }

    pub fn did_open(&mut self, path: &Path, version: i32, text: &str) -> bool {
        let Some((kind, language)) = self.route(path) else { return false };
        if !discover::rx_path(path) { return false; }
        if !self.scope.contains_now(path) { return false; }
        let key = text::key(path);
        if self.docs.contains_key(&key) {
            if !self.did_change(path, version, text) { return false; }
        } else {
            let text = Arc::new(text.to_owned());
            let doc = Doc {
                path: path.to_path_buf(),
                kind,
                language,
                sent: text.clone(),
                previous: text.clone(),
                text,
                version: 0,
                latest_diagnostic_version: None,
                opened: None,
                changed: None,
                pull_due: None,
                pull_retried: false,
                pull_timeout_retried: false,
                pull_failed: false,
            };
            self.docs.insert(key.clone(), doc);
            // 閉じたファイルについて別のサーバーが出した診断は、開いた文書の版を持たない。
            if self.diagnostics.get(&key).is_some_and(|file| file.kind != kind) {
                self.diagnostics.remove(&key);
                self.recount();
                self.events.push(LspEvent::Diagnostics);
            }
        }
        self.send_open(&key);
        true
    }

    fn send_open(&mut self, key: &str) {
        if !self.trusted() || !self.switch_retiring.is_empty() { return; }
        let Some(doc) = self.docs.get_mut(key) else { return };
        let Some(server) = self.servers.get(&doc.kind).filter(|s| s.ready) else { return };
        if doc.opened == Some(server.generation) || !self.scope.contains_now(&doc.path) {
            return;
        }
        doc.opened = Some(server.generation);
        doc.latest_diagnostic_version = None;
        doc.changed = None;
        doc.pull_due = None;
        doc.pull_retried = false;
        doc.pull_timeout_retried = false;
        doc.pull_failed = false;
        doc.sent = doc.text.clone();
        doc.previous = doc.text.clone();
        if !server.capabilities.sync.open_close {
            return;
        }
        doc.version += 1;
        server.link.notify(
            "textDocument/didOpen",
            json!({"textDocument": {
                "uri": text::path_to_uri(&doc.path),
                "languageId": doc.language,
                "version": doc.version,
                "text": doc.sent.as_str(),
            }}),
        );
        if server.capabilities.pull.is_some() {
            doc.pull_due = Some(Instant::now() + PULL_DELAY);
        }
    }

    // Use the identity recorded when this document was opened. On Windows a
    // case-only rename changes the filesystem-resolved spelling even for the
    // former path, which is still the URI that must receive didClose.
    fn opened_document_key(&self, path: &Path) -> String {
        #[cfg(windows)]
        {
            let lexical = text::lexical_key(path);
            if self.docs.get(&lexical).is_some_and(|doc| doc.path.as_os_str() == path.as_os_str()) {
                return lexical;
            }
            if let Some((key, _)) = self.docs.iter().find(|(_, doc)| doc.path.as_os_str() == path.as_os_str()) {
                return key.clone();
            }
        }
        text::key(path)
    }

    pub fn did_change(&mut self, path: &Path, _version: i32, text: &str) -> bool {
        let key = self.opened_document_key(path);
        let Some(doc) = self.docs.get_mut(&key) else { return false };
        if !self.scope.contains_now(path) { return false; }
        if doc.text.as_str() == text { return true; }
        // 新しい診断が届くまで、行の増減に合わせて位置をずらす。
        if let Some(file) = self.diagnostics.get_mut(&key) {
            let shift = LineShift::between(&doc.text, text);
            for diagnostic in &mut file.list {
                diagnostic.span.start = shift.apply(diagnostic.span.start);
                diagnostic.span.end = shift.apply(diagnostic.span.end).max(diagnostic.span.start);
            }
        }
        doc.text = Arc::new(text.to_owned());
        let now = Instant::now();
        doc.changed = Some((doc.changed.map_or(now, |c| c.0), now));
        true
    }

    /// 待たせている変更を今すぐ送る。
    fn flush(&mut self, key: &str) {
        if !self.trusted() { return; }
        let Some(doc) = self.docs.get_mut(key) else { return };
        if doc.changed.take().is_none() {
            return;
        }
        let Some(server) = self.servers.get_mut(&doc.kind).filter(|s| s.ready) else { return };
        if doc.opened != Some(server.generation) || doc.sent == doc.text || !self.scope.contains_now(&doc.path) {
            return;
        }
        let Some(change) = server.capabilities.sync.change_event(&doc.sent, &doc.text) else { return };
        doc.previous = std::mem::replace(&mut doc.sent, doc.text.clone());
        doc.version += 1;
        server.link.notify(
            "textDocument/didChange",
            json!({
                "textDocument": {"uri": text::path_to_uri(&doc.path), "version": doc.version},
                "contentChanges": [change],
            }),
        );
        if server.capabilities.pull.is_some() {
            doc.pull_due = Some(Instant::now() + PULL_DELAY);
            doc.pull_retried = false;
            doc.pull_timeout_retried = false;
            if let Some(pull) = server.pull.as_mut().filter(|p| p.key == key && !p.cancelled) {
                server.link.notify("$/cancelRequest", json!({"id": pull.id}));
                pull.cancelled = true;
            }
        }
    }

    fn flush_due(&mut self) {
        let now = Instant::now();
        let mut due = Vec::new();
        let mut wait: Option<Duration> = None;
        for (key, doc) in &self.docs {
            let Some((first, last)) = doc.changed else { continue };
            let at = (last + DEBOUNCE).min(first + MAX_DEBOUNCE);
            if at <= now {
                due.push(key.clone());
            } else {
                wait = Some(wait.map_or(at - now, |w| w.min(at - now)));
            }
        }
        for key in due {
            self.flush(&key);
        }
        if let Some(wait) = wait {
            self.repaint_after(wait);
        }
    }

    fn repaint_after(&self, wait: Duration) {
        if let Some(ctx) = &self.ctx {
            // egui は少し早めに起こすので、余裕を足して空回りを防ぐ。
            ctx.request_repaint_after(wait + Duration::from_millis(30));
        }
    }

    pub fn did_save(&mut self, path: &Path, text: &str) {
        if !self.did_change(path, 0, text) { return; }
        let key = self.opened_document_key(path);
        self.flush(&key);
        let Some(doc) = self.docs.get(&key) else { return };
        let Some(server) = self.servers.get(&doc.kind).filter(|s| s.ready) else { return };
        if doc.opened == Some(server.generation) && self.scope.contains_now(&doc.path)
            && let Some(params) = server.capabilities.sync.save_event(text::path_to_uri(&doc.path), &doc.text)
        {
            server.link.notify("textDocument/didSave", params);
        }
    }

    pub fn did_close(&mut self, path: &Path) {
        let key = self.opened_document_key(path);
        let Some(doc) = self.docs.remove(&key) else { return };
        let Some(server) = self.servers.get_mut(&doc.kind).filter(|s| s.ready) else { return };
        if doc.opened == Some(server.generation) && server.capabilities.sync.open_close {
            server.link.notify(
                "textDocument/didClose",
                json!({"textDocument": {"uri": text::path_to_uri(&doc.path)}}),
            );
        }
        // Keep only requests belonging to documents which are still open.
        // Kotlin's serialized completion/resolve slot must remain fenced until
        // its response, but the cancelled request no longer needs its snapshot.
        let link = &server.link;
        let latest = &mut server.kotlin.latest;
        let events = &mut self.events;
        server.pending.retain(|id, pending| {
            if pending.document != key || pending.cancelled { return true; }
            link.notify("$/cancelRequest", json!({"id": id}));
            events.push(pending.request.empty(*id));
            if *latest == Some(*id) { *latest = None; }
            if doc.kind == ServerKind::Kotlin && matches!(pending.request, Request::Completion | Request::Resolve) {
                pending.cancelled = true;
                pending.params = Value::Null;
                pending.text = Arc::new(String::new());
                true
            } else {
                false
            }
        });
        if server.capabilities.pull.is_some() {
            if let Some(pull) = server.pull.as_mut().filter(|p| p.key == key && !p.cancelled) {
                server.link.notify("$/cancelRequest", json!({"id": pull.id}));
                pull.cancelled = true;
            }
            if self.diagnostics.get(&key).is_some_and(|f| f.kind == doc.kind) {
                self.diagnostics.remove(&key);
                self.recount();
                self.events.push(LspEvent::Diagnostics);
            }
        }
    }

    /// 開いているファイルに対応するサーバーを、まだなければ起動する。
    fn ensure_servers(&mut self) {
        if !self.enabled || !self.trusted() || !self.switch_retiring.is_empty() {
            return;
        }
        let kinds: BTreeSet<ServerKind> = self.docs.values().map(|d| d.kind).collect();
        for kind in kinds {
            if self.servers.contains_key(&kind) || self.retiring.contains_key(&kind) || !self.specs.found.contains_key(&kind) {
                continue;
            }
            let slot = self.slots.entry(kind).or_default();
            if slot.failed {
                continue;
            }
            if let Some(at) = slot.restart_at {
                let now = Instant::now();
                if now < at {
                    self.repaint_after(at - now);
                    continue;
                }
                slot.restart_at = None;
            }
            self.start(kind);
        }
    }

    fn start(&mut self, kind: ServerKind) {
        let (Some(spec), Some(root), Some(ctx)) =
            (self.specs.found.get(&kind), self.root.clone(), self.ctx.clone())
        else {
            return;
        };
        let Ok(canonical_root) = root.canonicalize() else { return };
        if !self.trust.trusted_now(&root) || !self.scope.same_root(&canonical_root) { return; }
        if !discover::rx_identity(&root) || !self.docs.values().any(|d| d.kind == kind && self.scope.contains_now(&d.path)) { return; }
        let name = spec.name;
        let program = spec.program.clone();
        let options = Value::Null;
        let settings = json!({});
        self.generation += 1;
        let mut initialize = protocol::initialize_params(&root, options, pull_kind(kind), kind == ServerKind::Rx);
        if kind != ServerKind::Rx {
            // Only the bundled worker receives RustCode's bounded index watcher.
            initialize["capabilities"]["workspace"]["didChangeWatchedFiles"]["dynamicRegistration"] = false.into();
        }
        let request = process::LaunchRequest {
            kind, program, managed: spec.managed, external_approval: external::key(kind).and_then(|key| self.external.get(key)).cloned(), cwd: root, canonical_root, trust: self.trust.clone(), initialize, settings,
        };
        let link = process::launch(request, self.generation, self.sender.clone(), ctx);
        self.slots.entry(kind).or_default().name = name;
        let server = Server {
            name,
            generation: self.generation,
            link,
            ready: false,
            started: Instant::now(),
            capabilities: Capabilities::default(),
            pending: HashMap::new(),
            pull: None,
            pull_timeout: None,
            kotlin: kotlin::State::default(),
            progress: BTreeMap::new(),
            quiescent: true,
            unhealthy: false,
        };
        self.servers.insert(kind, server);
        self.repaint_after(START_TIMEOUT);
    }

    /// サーバーを取り外した後、終了を別スレッドで待つ。起動途中の競合にも対応する。
    fn retire_server(&mut self, kind: ServerKind, mut server: Server) {
        if kind == ServerKind::Rx { self.clear_pending_watch(); }
        self.events.extend(server.kotlin.finish(&server.link));
        for (id, pending) in server.pending {
            if !pending.cancelled {
                self.events.push(pending.request.empty(id));
            }
        }
        if server.ready {
            let id = self.next_id;
            self.next_id += 1;
            server.link.send_shutdown(id);
        } else {
            server.link.cancel_start();
        }
        let (tx, rx) = channel();
        let ctx = self.ctx.clone();
        self.retiring.insert(kind, Retirement { done: rx, stop: server.link.stop_handle() });
        std::thread::spawn(move || {
            server.link.retire(server.ready, Instant::now() + Duration::from_secs(3));
            let _ = tx.send(());
            if let Some(ctx) = ctx { ctx.request_repaint(); }
        });
    }

    /// その種類の文書をすべて閉じたら、他の種類は動かしたまま終了する。
    /// 1 フレームの close/open をまとめて調べるので、同種の文書を開き直すだけでは終了しない。
    fn retire_unused(&mut self) {
        let mut disconnected = Vec::new();
        self.retiring.retain(|kind, retirement| match retirement.done.try_recv() {
            Ok(()) => false,
            Err(TryRecvError::Empty) => true,
            Err(TryRecvError::Disconnected) => {
                // 停止が確認できない場合は、新しい世代を起動せず停止を再指示する。
                retirement.stop.force_stop();
                disconnected.push(*kind);
                true
            }
        });
        let switching = !self.switch_retiring.is_empty();
        self.switch_retiring.retain(|kind| self.retiring.contains_key(kind));
        if switching && self.switch_retiring.is_empty() {
            let keys: Vec<_> = self.docs.keys().cloned().collect();
            for key in keys { self.send_open(&key); }
        }
        for kind in disconnected {
            if let Some(spec) = self.specs.found.get(&kind) {
                let slot = self.slots.entry(kind).or_default();
                slot.name = spec.name;
                slot.failed = true;
            }
        }
        let idle: Vec<_> = self.servers.keys().copied()
            .filter(|kind| !self.docs.values().any(|doc| doc.kind == *kind)).collect();
        if idle.is_empty() { return; }
        for kind in idle {
            if let Some(server) = self.servers.remove(&kind) {
                self.retire_server(kind, server);
                self.diagnostics.retain(|_, file| file.kind != kind);
            }
        }
        self.recount();
        self.events.push(LspEvent::Diagnostics);
    }

    /// すべてのサーバーを止める。待つのは別スレッドで行う。
    fn stop_all(&mut self) {
        for (kind, server) in std::mem::take(&mut self.servers) {
            self.retire_server(kind, server);
        }
        if !self.external.is_empty() { self.switch_retiring.extend(self.retiring.keys().copied()); }
        self.slots.clear();
        self.diagnostics.clear();
        self.counts = (0, 0);
        self.status = None;
        self.told.clear();
    }

    pub fn restart(&mut self) {
        self.stop_all();
        // 信頼が取り消されると、呼び出し側は閉じたことを伝えてこないので、ここで忘れる。
        // (信頼されていれば、開いているファイルは伝え直される。)
        if !self.trusted() {
            self.docs.clear();
        }
        self.trust_dismissed = false;
        self.trust_review = None;
        // 後から入れたサーバーも見つかるように、探し直す。
        if !cfg!(test) {
            self.specs.wanted = true;
        }
        if let Some(ctx) = &self.ctx {
            ctx.request_repaint();
        }
    }

    fn clear_pending_watch(&mut self) {
        self.watch_pending.clear();
        self.watch_pending_bytes = 0;
        self.watch_rescan_on_ready = false;
    }

    /// Forward actual watcher events, never read or execute outside scope.
    pub(crate) fn did_change_watched_files(&mut self, changes: &[(PathBuf, u8)]) {
        if !self.enabled || !self.trusted() { return; }
        let Some(ready) = self.servers.get(&ServerKind::Rx).map(|s| s.ready) else { return };
        if self.watch_rescan_on_ready { return; }
        if changes.len() > 512 { self.invalidate_watched_files(); return; }
        let mut batch = Vec::new();
        let mut bytes = 0usize;
        for (path, kind) in changes {
            if !matches!(kind, 1..=3) || language_of(path).is_none() { continue; }
            if !discover::rx_path(path) || !self.scope.contains_now(path) {
                // A removed directory/alias may conceal missed closed files.
                self.invalidate_watched_files(); return;
            }
            let uri = text::path_to_uri(path);
            bytes = bytes.saturating_add(uri.len());
            if bytes > 64 * 1024 { self.invalidate_watched_files(); return; }
            batch.push(json!({"uri": uri, "type": kind}));
        }
        if batch.is_empty() { return; }
        if ready {
            self.servers[&ServerKind::Rx].link.notify("workspace/didChangeWatchedFiles", json!({"changes":batch}));
        } else if self.watch_pending.len().saturating_add(batch.len()) <= 512
            && self.watch_pending_bytes.saturating_add(bytes) <= 64 * 1024
        {
            // initialize begins the root scan before Ready. A closed-file change
            // in that interval must be replayed after initialized, not dropped.
            self.watch_pending.extend(batch);
            self.watch_pending_bytes += bytes;
        } else {
            self.invalidate_watched_files();
        }
    }

    /// A lossy watcher notification must not leave the old closed-file index authoritative.
    pub(crate) fn invalidate_watched_files(&mut self) {
        if !self.enabled || !self.trusted() { return; }
        let Some(server) = self.servers.get(&ServerKind::Rx) else { return };
        if !server.ready {
            // Coalesce all startup overflow/rescan events into a single restart
            // once initialized. Avoid repeatedly cancelling an in-flight start.
            self.clear_pending_watch();
            self.watch_rescan_on_ready = true;
            return;
        }
        self.stop_all();
        if let Some(ctx) = &self.ctx { ctx.request_repaint(); }
    }

    /// 届いた結果を取り出す。
    pub fn poll(&mut self, prompt_theme: Option<&crate::theme::Theme>) -> Vec<LspEvent> {
        if !self.servers.is_empty() {
            if !self.trusted() {
                self.stop_all();
                self.docs.clear();
            } else {
                self.repaint_after(Duration::from_secs(1));
            }
        }
        self.receive_specs();
        self.retire_unused();
        self.poll_kotlin_completion();
        while let Ok((generation, incoming)) = self.inbox.try_recv() {
            // 止めたサーバーからの遅れた知らせは捨てる。
            let Some(kind) =
                self.servers.iter().find(|(_, s)| s.generation == generation).map(|(k, _)| *k)
            else {
                continue;
            };
            self.receive(kind, incoming);
        }
        let timed_out: Vec<_> = self.servers.iter().filter_map(|(&kind, server)|
            (!server.ready && server.started.elapsed() > START_TIMEOUT).then_some(kind)).collect();
        for kind in timed_out {
                // 読み取り側が終了を知らせてくる。
            // Do not rely on EOF from a possibly inherited stdout pipe. Fail
            // initialization once and keep the normal retirement barrier until
            // launch and the managed child have stopped. Restart is manual.
            let reason = crate::i18n::tf("Initialization failed: {error}", &[("error", &"timeout (60 s)")]);
            self.exited(kind, &reason, false);
        }
        self.ask_for_trust(prompt_theme);
        self.ensure_servers();
        self.flush_due();
        self.poll_pull_diagnostics();
        self.update_status();
        std::mem::take(&mut self.events)
    }

    fn receive(&mut self, kind: ServerKind, incoming: Incoming) {
        match incoming {
            Incoming::Ready(capabilities) => {
                if let Some(server) = self.servers.get_mut(&kind) {
                    server.ready = true;
                    server.capabilities = Capabilities::read(&capabilities);
                    if !pull_kind(kind) { server.capabilities.pull = None; }
                }
                if kind == ServerKind::Rx {
                    if self.watch_rescan_on_ready {
                        self.invalidate_watched_files();
                        return;
                    }
                    let batch = std::mem::take(&mut self.watch_pending);
                    self.watch_pending_bytes = 0;
                    if !batch.is_empty() && self.trusted() && let Some(server) = self.servers.get(&kind) {
                        server.link.notify("workspace/didChangeWatchedFiles", json!({"changes":batch}));
                    }
                }
                let keys: Vec<String> =
                    self.docs.iter().filter(|(_, d)| d.kind == kind).map(|(k, _)| k.clone()).collect();
                for key in keys {
                    self.send_open(&key);
                }
            }
            Incoming::Message(message) => match message["method"].as_str() {
                Some(method) => self.notification(kind, method, &message["params"]),
                None => self.response(kind, message),
            },
            Incoming::Diagnostics { params, disk } => self.publish(kind, &params, disk),
            Incoming::KotlinEdit { id, edit } => self.receive_kotlin_edit(kind, id, edit),
            Incoming::Exited { reason, started } => self.exited(kind, &reason, started),
        }
    }

    fn tell(&mut self, message: String) {
        let message: String = message.chars().take(240).collect();
        if self.told.insert(message.clone()) {
            self.events.push(LspEvent::Message(message));
        }
    }

    fn notification(&mut self, kind: ServerKind, method: &str, params: &Value) {
        let Some(server) = self.servers.get_mut(&kind) else { return };
        let name = server.name;
        let line = |v: &Value| v.as_str().unwrap_or("").lines().next().unwrap_or("").to_owned();
        match method {
            "$/progress" => {
                let token = params["token"].to_string();
                let value = &params["value"];
                match value["kind"].as_str() {
                    Some("begin") => {
                        let progress = Progress {
                            title: line(&value["title"]),
                            message: line(&value["message"]),
                            percentage: value["percentage"].as_u64(),
                        };
                        server.progress.insert(token, progress);
                    }
                    Some("report") => {
                        if let Some(progress) = server.progress.get_mut(&token) {
                            if value["message"].is_string() {
                                progress.message = line(&value["message"]);
                            }
                            progress.percentage = value["percentage"].as_u64().or(progress.percentage);
                        }
                    }
                    _ => {
                        server.progress.remove(&token);
                    }
                }
            }
            "experimental/serverStatus" => {
                server.quiescent = params["quiescent"] != false;
                server.unhealthy = params["health"] == "error";
                if server.unhealthy {
                    let detail = line(&params["message"]);
                    if !detail.is_empty() {
                        self.tell(format!("{name}: {detail}"));
                    }
                }
            }
            "window/showMessage" if params["type"].as_u64().is_some_and(|t| t <= 1) => {
                let detail = line(&params["message"]);
                self.tell(format!("{name}: {detail}"));
            }
            _ => {}
        }
    }

    /// Issue at most one current-document pull per server. A timeout cancels once
    /// and fences the slot until that exact request responds. An unresponsive
    /// server must be restarted; even edits cannot create an unbounded queue.
    fn poll_pull_diagnostics(&mut self) {
        let now = Instant::now();
        let mut wake = None::<Instant>;
        let mut next_wake = |at| wake = Some(wake.map_or(at, |old| old.min(at)));
        for (&kind, server) in &mut self.servers {
            let Some(options) = server.capabilities.pull.as_ref().filter(|_| server.ready && server.pull_timeout.is_none()) else { continue };
            if let Some(pending) = &server.pull {
                if now < pending.deadline {
                    next_wake(pending.deadline);
                } else {
                    let pending = server.pull.take().expect("pending pull");
                    if !pending.cancelled {
                        server.link.notify("$/cancelRequest", json!({"id": pending.id}));
                    }
                    let timed_out = TimedOutPull::from(pending);
                    if let Some(doc) = self.docs.get_mut(&timed_out.key)
                        && timed_out.matches_version(doc, kind, server.generation)
                    {
                        doc.pull_failed = true;
                    }
                    server.pull_timeout = Some(timed_out);
                }
                continue;
            }
            // The normal poll has already rechecked workspace trust.
            for (key, doc) in &mut self.docs {
                if doc.kind != kind { continue; }
                let Some(due) = doc.pull_due else { continue };
                if now < due { next_wake(due); continue; }
                if doc.opened != Some(server.generation) || !server.capabilities.sync.open_close
                    || !self.scope.contains_now(&doc.path)
                {
                    doc.pull_due = None;
                    continue;
                }
                if doc.text != doc.sent {
                    // Debounced edits may still revert to exactly the sent text.
                    // Keep their due request until flush; never request stale text.
                    if doc.changed.is_none() {
                        doc.pull_due = None;
                        doc.pull_failed = true;
                    }
                    continue;
                }
                doc.pull_due = None;
                let id = self.next_id;
                self.next_id += 1;
                let mut params = json!({"textDocument":{"uri":text::path_to_uri(&doc.path)}});
                if let Some(identifier) = &options.identifier { params["identifier"] = json!(identifier); }
                server.link.request(id, "textDocument/diagnostic", params);
                let deadline = now + PULL_TIMEOUT;
                server.pull = Some(PullDiagnostic {
                    id, key: key.clone(), generation: server.generation, version: doc.version,
                    text: doc.sent.clone(), deadline, retried: doc.pull_retried, cancelled: false,
                });
                next_wake(deadline);
                break;
            }
        }
        if let Some(at) = wake { self.repaint_after(at.saturating_duration_since(now)); }
    }

    /// A late response only releases the fence. Never parse or publish its diagnostics.
    /// Retry the unchanged document at most once per version. New edits/opened
    /// documents retain their own scheduled pulls and retry budgets.
    fn finish_timed_out_pull(&mut self, kind: ServerKind, timed_out: TimedOutPull, message: &Value) {
        if !self.enabled || !self.root.as_deref().is_some_and(|root| {
            self.scope.same_root(root) && self.trust.trusted_now(root)
        }) {
            return;
        }
        let Some(server) = self.servers.get(&kind).filter(|s| s.ready) else { return };
        let Some(doc) = self.docs.get_mut(&timed_out.key) else { return };
        if !timed_out.matches_version(doc, kind, server.generation) || !self.scope.contains_now(&doc.path) {
            return;
        }
        doc.pull_failed = true;
        if !doc.pull_timeout_retried && message["error"]["data"]["retriggerRequest"] != false {
            doc.pull_timeout_retried = true;
            doc.pull_due = Some(Instant::now() + PULL_DELAY);
        } else {
            doc.pull_due = None; // this exact version has exhausted its timeout retry
        }
    }

    fn receive_pull_diagnostic(&mut self, kind: ServerKind, pending: PullDiagnostic, message: &Value) {
        if !self.enabled || !self.trusted() { return; }
        if Instant::now() >= pending.deadline {
            // The inbox is drained before polling deadlines: this response
            // already acknowledges the request. No cancellation/fence is needed.
            self.finish_timed_out_pull(kind, pending.into(), message);
            return;
        }
        let Some(server) = self.servers.get_mut(&kind) else { return };
        let Some(doc) = self.docs.get_mut(&pending.key) else { return };
        if pending.cancelled || doc.kind != kind || doc.opened != Some(pending.generation)
            || server.generation != pending.generation || doc.version != pending.version
            || !Arc::ptr_eq(&doc.sent, &pending.text)
            || !self.scope.contains_now(&doc.path)
        {
            return;
        }
        if doc.text != pending.text {
            // An unsent edit may revert without advancing the sent version.
            // Discard this report while retaining one bounded retry for that
            // version, just as for a server's content-modified response.
            doc.pull_failed = true;
            if !pending.retried && message["error"]["data"]["retriggerRequest"] != false {
                doc.pull_retried = true;
                doc.pull_due = Some(Instant::now() + PULL_DELAY);
            } else {
                doc.pull_due = None;
            }
            return;
        }
        if let Some(error) = message.get("error") {
            let code = error["code"].as_i64();
            if !pending.retried && error["data"]["retriggerRequest"] != false
                && matches!(code, Some(protocol::SERVER_CANCELLED | protocol::CONTENT_MODIFIED))
            {
                doc.pull_retried = true;
                doc.pull_due = Some(Instant::now() + PULL_DELAY);
            } else {
                doc.pull_failed = true;
            }
            return;
        }
        let Some(list) = protocol::pull_diagnostics(&message["result"], &LineIndex::new(&pending.text)) else {
            doc.pull_failed = true;
            return;
        };
        doc.pull_failed = false;
        doc.latest_diagnostic_version = Some(i64::from(pending.version));
        let path = doc.path.clone();
        self.store_diagnostics(pending.key, path, kind, list);
    }

    fn response(&mut self, kind: ServerKind, mut message: Value) {
        let Some(id) = message["id"].as_u64() else { return };
        if self.finish_kotlin_response(kind, id) { return; }
        // A bare or ambiguous ID is not a completed diagnostic request. Keep
        // the slot fenced until a result or an actual RPC error acknowledges it.
        if self.servers.get(&kind).is_some_and(|server| {
            server.pull.as_ref().is_some_and(|p| p.id == id)
                || server.pull_timeout.as_ref().is_some_and(|p| p.id == id)
        }) {
            let acknowledged = match (message.get("result"), message.get("error")) {
                (Some(_), None) => true,
                (None, Some(error)) => error["code"].is_i64(),
                _ => false,
            };
            if !acknowledged { return; }
        }
        if let Some(timed_out) = self.servers.get_mut(&kind).and_then(|server| server.pull_timeout.take_if(|p| p.id == id)) {
            self.finish_timed_out_pull(kind, timed_out, &message);
            return;
        }
        if let Some(pending) = self.servers.get_mut(&kind).and_then(|server| server.pull.take_if(|p| p.id == id)) {
            self.receive_pull_diagnostic(kind, pending, &message);
            return;
        }
        let Some(server) = self.servers.get_mut(&kind) else { return };
        let Some(mut pending) = server.pending.remove(&id) else { return };
        if pending.cancelled { return; }
        if let Some(error) = message.get("error") {
            let unchanged = self.docs.values().any(|d| Arc::ptr_eq(&d.text, &pending.text) && self.scope.contains_now(&d.path));
            if error["code"] == protocol::CONTENT_MODIFIED && pending.retries < MAX_RETRIES && unchanged {
                pending.retries += 1;
                server.link.request(id, pending.request.method(), pending.params.clone());
                server.pending.insert(id, pending);
            } else {
                self.events.push(pending.request.empty(id));
            }
            return;
        }
        let resolvable = server.capabilities.resolve;
        let has_result = message.get("result").is_some();
        let result = message["result"].take();
        let lines = LineIndex::new(&pending.text);
        let event = match pending.request {
            Request::Completion => {
                let (items, incomplete) = protocol::completion_position(&pending.params["position"], &lines)
                    .map_or_else(|| (Vec::new(), false), |at| {
                        if kind == ServerKind::Kotlin {
                            let context = kotlin::OfferContext::new(server,id,&pending,&lines,at);
                            protocol::completion_with_kotlin(result,&lines,resolvable,at,context.as_ref(),false)
                        } else if kind == ServerKind::Rx {
                            protocol::completion(result,&lines,resolvable,at)
                        } else {
                            protocol::completion_with_kotlin(result,&lines,resolvable,at,None,false)
                        }
                    });
                LspEvent::Completion { id, items, incomplete, source: Some(pending.text.clone()) }
            }
            Request::Resolve => {
                LspEvent::Resolved { id, item: protocol::completion_item_with_snippets(result, &lines, true, None, kind == ServerKind::Rx), source: Some(pending.text.clone()) }
            }
            Request::Hover => LspEvent::Hover { id, hover: protocol::hover(&result, &lines) },
            Request::Definition => {
                // The current UI only opens the first successfully resolved location.
                let locations = protocol::first_location(&result, |uri, range| self.location(uri, range)).into_iter().collect();
                LspEvent::Definition { id, locations }
            }
            Request::SignatureHelp => {
                LspEvent::SignatureHelp { id, help: protocol::signature_help(&result) }
            }
            Request::Feature(kind) => LspEvent::Feature { id, kind, result: has_result.then_some(result) },
            Request::Formatting => {
                let changes = if has_result { protocol::text_changes(&result, &lines) } else { None };
                let success = changes.is_some();
                LspEvent::Formatting { id, edits: changes.unwrap_or_default(), success }
            }
        };
        self.events.push(event);
    }

    /// 定義の場所を直す。開いていないファイルは、ここで 1 つだけ読む。
    fn location(&self, uri: &str, range: &Value) -> Option<Location> {
        let path = text::uri_to_path(uri)?;
        match self.docs.get(&text::key(&path)) {
            Some(doc) => Some(Location {
                path: doc.path.clone(),
                span: protocol::span(range, &LineIndex::new(&doc.sent))?,
            }),
            None => {
                let content = process::read_text(&path);
                let lines = content.as_deref().map_or_else(LineIndex::unknown, LineIndex::new);
                let span = protocol::span(range, &lines)?;
                Some(Location { path, span })
            }
        }
    }

    fn publish(&mut self, kind: ServerKind, params: &Value, disk: Option<String>) {
        let Some(path) = params["uri"].as_str().and_then(text::uri_to_path) else { return };
        let key = text::key(&path);
        // An old bundled worker may still report closed-file diagnostics after
        // a successful provider switch. Only the current route owns those.
        if !self.external.is_empty() && (self.route(&path).is_none_or(|(owner, _)| owner != kind)
            || (kind != ServerKind::Rx && !self.scope.contains_now(&path))) {
            return;
        }
        // 別の言語サーバーが、開いている文書の版や診断を上書きしないようにする。
        if self.docs.get(&key).is_some_and(|doc| doc.kind != kind) {
            return;
        }
        if !self.docs.contains_key(&key)
            && self.diagnostics.get(&key).is_some_and(|file| file.kind != kind)
            && !language_of(&path).is_some_and(|(preferred, _)| preferred == kind)
        {
            return;
        }
        let version = params["version"].as_i64();
        if let (Some(doc), Some(version)) = (self.docs.get_mut(&key), version) {
            let current = i64::from(doc.version);
            if !(current - 1..=current).contains(&version)
                || doc.latest_diagnostic_version.is_some_and(|seen| version < seen)
            {
                return;
            }
            doc.latest_diagnostic_version = Some(version);
        }
        let doc = self.docs.get(&key);
        // 1 つ前の版に対する診断は、その本文で位置を変換する。
        let base = doc.map(|doc| {
            let old = version == Some(i64::from(doc.version) - 1);
            if old { &doc.previous } else { &doc.sent }
        });
        let lines = match (base, &disk) {
            (Some(base), _) => LineIndex::new(base),
            (None, Some(disk)) => LineIndex::new(disk),
            (None, None) => LineIndex::unknown(),
        };
        let mut list = protocol::diagnostics(&params["diagnostics"], &lines);
        let path = doc.map_or(path, |d| d.path.clone());
        // 変換に使った本文より後の変更は、その分をずらす。
        if let Some((doc, base)) = doc.zip(base).filter(|(d, base)| d.text != **base) {
            let shift = LineShift::between(base, &doc.text);
            for diagnostic in &mut list {
                diagnostic.span.start = shift.apply(diagnostic.span.start);
                diagnostic.span.end = shift.apply(diagnostic.span.end).max(diagnostic.span.start);
            }
        }
        self.store_diagnostics(key, path, kind, list);
    }

    fn store_diagnostics(&mut self, key: String, path: PathBuf, kind: ServerKind, list: Vec<Diagnostic>) {
        if list.is_empty() {
            self.diagnostics.remove(&key);
        } else {
            self.diagnostics.insert(key, FileDiagnostics { path, kind, list });
        }
        self.recount();
        self.events.push(LspEvent::Diagnostics);
    }

    fn recount(&mut self) {
        self.counts = (0, 0);
        for diagnostic in self.diagnostics.values().flat_map(|f| &f.list) {
            match diagnostic.severity {
                Severity::Error => self.counts.0 += 1,
                Severity::Warning => self.counts.1 += 1,
                Severity::Info | Severity::Hint => {}
            }
        }
    }

    fn exited(&mut self, kind: ServerKind, reason: &str, started: bool) {
        let Some(server) = self.servers.remove(&kind) else { return };
        let name = server.name;
        self.retire_server(kind, server);
        self.diagnostics.retain(|_, f| f.kind != kind);
        self.recount();
        let slot = self.slots.entry(kind).or_default();
        let now = Instant::now();
        slot.crashes.retain(|t| now.duration_since(*t) < CRASH_WINDOW);
        slot.crashes.push(now);
        if !started {
            slot.failed = true;
            self.events.push(LspEvent::Message(format!("{name}: {reason}")));
        } else if slot.crashes.len() >= MAX_CRASHES {
            slot.failed = true;
            self.events.push(LspEvent::Message(crate::i18n::tf(
                "{name} stopped because it kept exiting. Use \"Language Server: Restart\" to try again ({reason})",
                &[("name", &name), ("reason", &reason)],
            )));
        } else {
            // 1, 2, 4 秒と間隔を空ける。
            let wait = Duration::from_secs(1 << (slot.crashes.len() - 1));
            slot.restart_at = Some(now + wait);
            self.repaint_after(wait);
        }
    }

    fn update_status(&mut self) {
        // Prefer a diagnostic problem over another server's Ready/progress.
        // Error/warning counts only contain received reports, not a promise
        // that an unavailable document has no errors.
        let pull_problem = self.servers.iter().find_map(|(&kind, server)| {
            let failed = server.capabilities.pull.is_some() && (server.pull_timeout.is_some()
                || self.docs.values().any(|doc| {
                    doc.kind == kind && doc.opened == Some(server.generation) && doc.pull_failed
                }));
            failed.then(|| format!("{}: {}", server.name, crate::i18n::t("Has problems")))
        });
        let busy = self.servers.iter().find_map(|(&kind, server)| {
            let name = server.name;
            if !server.ready {
                return Some(crate::i18n::tf("{name}: Starting…", &[("name", &name)]));
            }
            let progress =
                server.progress.values().find(|p| p.percentage.is_some()).or(server.progress.values().next());
            let pulling = server.capabilities.pull.is_some() && server.capabilities.sync.open_close
                && (server.pull.is_some() || self.docs.values().any(|doc| {
                    doc.kind == kind && doc.opened == Some(server.generation)
                        && (doc.pull_due.is_some() || doc.changed.is_some())
                }));
            match progress {
                Some(p) => Some(format!("{name}: {}", progress_label(p))),
                None => (!server.quiescent || pulling).then(|| crate::i18n::tf("{name}: Loading…", &[("name", &name)])),
            }
        });
        let untrusted = self
            .blocked
            .and_then(|kind| self.specs.found.get(&kind))
            .map(|spec| crate::i18n::tf("{name}: Untrusted folder", &[("name", &spec.name)]));
        self.status = pull_problem
            .or(busy)
            .or(untrusted)
            .or_else(|| {
                self.slots.iter().find_map(|(kind, slot)| {
                    if !self.docs.values().any(|doc| doc.kind == *kind) { return None; }
                    if slot.failed {
                        Some(crate::i18n::tf("{name}: Stopped", &[("name", &slot.name)]))
                    } else {
                        (!self.servers.contains_key(kind) && slot.restart_at.is_some())
                            .then(|| crate::i18n::tf("{name}: Waiting to restart", &[("name", &slot.name)]))
                    }
                })
            })
            .or_else(|| {
                let server = self.servers.values().find(|s| s.unhealthy).or(self.servers.values().next())?;
                let state = if server.unhealthy { crate::i18n::t("Has problems") } else { crate::i18n::t("Ready") };
                Some(format!("{}: {state}", server.name))
            });
    }

    /// 依頼を送る。扱えないとき(未起動・非対応)は None。
    fn send(
        &mut self,
        path: &Path,
        request: Request,
        params: impl FnOnce(&Capabilities, String, &LineIndex) -> Value,
    ) -> Option<RequestId> {
        if !self.enabled || !self.trusted() || self.docs.is_empty() || !self.scope.contains_now(path) { return None; }
        let key = text::key(path);
        self.flush(&key);
        let doc = self.docs.get(&key)?;
        let server = self.servers.get_mut(&doc.kind).filter(|s| s.ready)?;
        if doc.kind == ServerKind::Kotlin && matches!(request, Request::Completion | Request::Resolve)
            && (server.kotlin.active() || server.pending.values().any(|p| matches!(p.request, Request::Completion | Request::Resolve)))
        {
            return None;
        }
        let caps = &server.capabilities;
        let supported = match request {
            Request::Completion => caps.completion,
            Request::Resolve => caps.resolve,
            Request::Hover => caps.hover,
            Request::Definition => caps.definition,
            Request::SignatureHelp => caps.signature,
            Request::Formatting => caps.formatting,
            Request::Feature(feature) => caps.features.supports(feature),
        };
        if !supported || doc.opened != Some(server.generation)
            || !caps.sync.open_close || doc.sent != doc.text
        {
            return None;
        }
        let params = params(caps, text::path_to_uri(&doc.path), &LineIndex::new(&doc.sent));
        // 古い整形の返事が、後で頼んだ整形として使われないようにする。
        if request == Request::Formatting {
            server.pending.retain(|_, p| p.request != Request::Formatting);
        }
        // Explicit picker requests and the lazily opened Outline can coexist.
        // Still coalesce superseded requests of the same feature kind.
        if matches!(request, Request::Feature(_)) {
            server.pending.retain(|_, p| p.request != request);
        }
        let id = self.next_id;
        self.next_id += 1;
        server.link.request(id, request.method(), params.clone());
        let kotlin_version = (doc.kind == ServerKind::Kotlin && request == Request::Completion)
            .then_some(doc.version);
        if kotlin_version.is_some() {
            server.kotlin.latest = Some(id);
        } else if doc.kind == ServerKind::Kotlin && request == Request::Resolve {
            server.kotlin.latest = None;
        }
        let pending = Pending {
            request, document: key, params, cancelled: false,
            text: doc.sent.clone(), retries: 0, kotlin_version,
        };
        server.pending.insert(id, pending);
        Some(id)
    }

    /// A serialized Kotlin completion/resolve rejection is temporary, not
    /// an empty result. Ask only for the same checked document.
    pub(crate) fn kotlin_completion_busy(&self, path: &Path) -> bool {
        if !self.enabled || !self.scope.contains_now(path) { return false; }
        self.docs.get(&text::key(path)).is_some_and(|doc| {
            doc.kind == ServerKind::Kotlin && self.servers.get(&doc.kind).is_some_and(|server| {
                server.ready && (server.kotlin.active() ||
                    server.pending.values().any(|p| matches!(p.request, Request::Completion | Request::Resolve)))
            })
        })
    }

    fn send_at(&mut self, path: &Path, request: Request, pos: Pos, context: Option<Value>) -> Option<RequestId> {
        self.send(path, request, |_, uri, lines| {
            let (line, character) = lines.lsp(pos);
            let mut params = json!({
                "textDocument": {"uri": uri},
                "position": {"line": line, "character": character},
            });
            if let Some(context) = context {
                params["context"] = context;
            }
            params
        })
    }

    /// 補完・ホバー・定義ジャンプの依頼。扱えないときは None。結果は `poll` で同じ ID で返る。
    pub fn completion(&mut self, path: &Path, pos: Pos, trigger: Option<char>) -> Option<RequestId> {
        self.send(path, Request::Completion, |caps, uri, lines| {
            let (line, character) = lines.lsp(pos);
            let trigger = trigger.map(String::from).filter(|t| caps.triggers.contains(t));
            let context = match trigger {
                Some(c) => json!({"triggerKind": 2, "triggerCharacter": c}),
                None => json!({"triggerKind": 1}),
            };
            json!({
                "textDocument": {"uri": uri},
                "position": {"line": line, "character": character},
                "context": context,
            })
        })
    }

    /// Hover cache identity changes when a ready server opens this document or is retired.
    pub fn hover_generation(&self, path: &Path) -> Option<u64> {
        let doc = self.docs.get(&text::key(path))?;
        let server = self.servers.get(&doc.kind)?;
        (server.ready && server.capabilities.hover && doc.opened == Some(server.generation))
            .then_some(server.generation)
    }

    pub fn hover(&mut self, path: &Path, pos: Pos) -> Option<RequestId> {
        self.send_at(path, Request::Hover, pos, None)
    }

    pub fn definition(&mut self, path: &Path, pos: Pos) -> Option<RequestId> {
        self.send_at(path, Request::Definition, pos, None)
    }

    /// Explicit feature requests never advertise server-initiated edits or commands.
    pub(crate) fn feature(&mut self, path: &Path, kind: FeatureKind, pos: Pos, input: &str) -> Option<RequestId> {
        if !self.trusted() || input.len() > 1024 { return None; }
        let diagnostics: Vec<_> = if kind == FeatureKind::Actions {
            self.diagnostics(path).iter().filter(|d| d.span.start <= pos && pos <= d.span.end).take(32).cloned().collect()
        } else { Vec::new() };
        self.send(path, Request::Feature(kind), |_, uri, lines| {
            let (line, character) = lines.lsp(pos);
            let at = json!({"line":line,"character":character});
            match kind {
                FeatureKind::References => json!({"textDocument":{"uri":uri},"position":at,"context":{"includeDeclaration":true}}),
                FeatureKind::DocumentSymbols => json!({"textDocument":{"uri":uri}}),
                FeatureKind::WorkspaceSymbols => json!({"query":input}),
                FeatureKind::Rename => json!({"textDocument":{"uri":uri},"position":at,"newName":input}),
                FeatureKind::Actions => {
                    let diagnostics: Vec<_> = diagnostics.iter().map(|d| {
                        let (sl, sc) = lines.lsp(d.span.start);
                        let (el, ec) = lines.lsp(d.span.end);
                        let severity = match d.severity { Severity::Error => 1, Severity::Warning => 2, Severity::Info => 3, Severity::Hint => 4 };
                        let mut value = json!({"range":{"start":{"line":sl,"character":sc},"end":{"line":el,"character":ec}},"message":d.message,"severity":severity});
                        if !d.source.is_empty() { value["source"] = json!(d.source); }
                        if !d.code.is_empty() { value["code"] = json!(d.code); }
                        value
                    }).collect();
                    json!({"textDocument":{"uri":uri},"range":{"start":at,"end":at},"context":{"diagnostics":diagnostics,"only":["quickfix","refactor","source.organizeImports"],"triggerKind":1}})
                }
            }
        })
    }

    /// Recheck current workspace trust and physical scope for every explicit target.
    pub(crate) fn feature_uri(path: &Path) -> String { text::path_to_uri(path) }

    pub(crate) fn feature_path(&self, uri: &str) -> Option<PathBuf> {
        if !self.enabled || !self.trusted() { return None; }
        let path = features::strict_local_uri(uri)?;
        let root = self.root.as_deref()?;
        if !self.trust.trusted_now(root) { return None; }
        let anchor = if path.starts_with(root) {
            root.to_owned()
        } else {
            let canonical = root.canonicalize().ok()?;
            #[cfg(windows)]
            {
                // Local LSP URIs use ordinary drive paths, while the selected
                // or canonical workspace can use a verbatim drive prefix.
                // Only drop that prefix when the ordinary anchor still denotes
                // the exact same physical root. Keep the normal child verifier.
                let ordinary = text::normalize(&canonical);
                if !path.starts_with(&ordinary)
                    || !crate::plugin::probe_is_safe(&ordinary, Some(root))
                    || ordinary.canonicalize().ok()? != canonical
                {
                    return None;
                }
                ordinary
            }
            #[cfg(not(windows))]
            { canonical }
        };
        let (_, real)=crate::plugin::verified_under(&anchor, &path).ok()?;
        self.scope.contains_now(&path).then_some(real)
    }

    pub(crate) fn feature_origin(&self, path: &Path, text: &str) -> Option<FeatureVersion> {
        if !self.enabled || !self.trusted() || !self.scope.contains_now(path) { return None; }
        let doc = self.docs.get(&text::key(path))?;
        let server = self.servers.get(&doc.kind)?;
        (server.ready && server.capabilities.sync.open_close
            && doc.opened == Some(server.generation) && doc.sent == doc.text
            && doc.sent.as_str() == text).then(|| FeatureVersion {
                kind: doc.kind, generation: server.generation, version: doc.version,
                sent: Arc::downgrade(&doc.sent),
            })
    }

    pub(crate) fn signature_help(&mut self, path: &Path, pos: Pos) -> Option<RequestId> {
        self.send_at(path, Request::SignatureHelp, pos, Some(json!({"triggerKind": 1, "isRetrigger": false})))
    }

    /// 補完候補の詳しい情報(説明や use の追加)。
    pub fn resolve(&mut self, path: &Path, item: &CompletionItem) -> Option<RequestId> {
        let data = item.data.clone()?;
        self.send(path, Request::Resolve, |_, _, _| (*data).clone())
    }

    pub fn format(&mut self, path: &Path, tab_size: usize, insert_spaces: bool) -> Option<RequestId> {
        self.send(path, Request::Formatting, |_, uri, _| {
            json!({
                "textDocument": {"uri": uri},
                "options": {"tabSize": tab_size, "insertSpaces": insert_spaces},
            })
        })
    }

    pub fn diagnostics(&self, path: &Path) -> &[Diagnostic] {
        if self.diagnostics.is_empty() {
            return &[];
        }
        self.diagnostics.get(&text::key(path)).map_or(&[], |f| &f.list)
    }

    /// 診断のあるファイルの一覧。
    pub fn all_diagnostics(&self) -> impl Iterator<Item = (&Path, &[Diagnostic])> {
        self.diagnostics.values().map(|f| (f.path.as_path(), f.list.as_slice()))
    }

    /// (エラー数, 警告数)。
    pub fn counts(&self) -> (usize, usize) {
        self.counts
    }

    /// ステータスバーに出す状態(索引作成中など)。
    pub fn status(&self) -> Option<&str> {
        self.status.as_deref()
    }

    /// テスト用: 信頼の確認が必要な状態にする(保存はしない)。
    #[cfg(test)]
    pub(crate) fn require_trust(&mut self) {
        self.trust = Trust::load(None);
    }

    /// In-memory feature provider for application regression tests. It
    /// never starts a process. The optional separate provider models a
    /// document routed to another language server in the same workspace.
    #[cfg(test)]
    pub(crate) fn test_feature_link(&mut self, path: &Path, separate: bool) -> Receiver<Value> {
        let doc = self.docs.get_mut(&text::key(path)).expect("test document opened");
        if separate {
            assert!(doc.opened.is_none());
            doc.kind = language_of(path).expect("test language").0;
            assert_ne!(doc.kind, ServerKind::Rx);
        }
        let kind = doc.kind;
        assert!(!self.servers.contains_key(&kind));
        self.generation += 1;
        let (link, output) = process::test_selected_link();
        self.servers.insert(kind, Server {
            name: "fixture", generation: self.generation, link, ready: true, started: Instant::now(),
            capabilities: Capabilities::read(&json!({
                "textDocumentSync": {"openClose": true, "change": 2},
                "codeActionProvider": true, "renameProvider": true,
            })),
            pending: HashMap::new(), pull: None, pull_timeout: None,
            kotlin: kotlin::State::default(), progress: BTreeMap::new(), quiescent: true, unhealthy: false,
        });
        let keys: Vec<_> = self.docs.iter().filter(|(_, doc)| doc.kind == kind)
            .map(|(key, _)| key.clone()).collect();
        for key in keys { self.send_open(&key); }
        output
    }

    /// Only test harnesses may provide an explicit executable for a real self-mode smoke.
    #[cfg(test)]
    pub(crate) fn use_test_rx_executable(&mut self, path: &Path) {
        assert!(path.is_absolute() && path.is_file());
        self.specs.found.insert(ServerKind::Rx, ServerSpec { kind: ServerKind::Rx,
            managed: false, name: "rx-lsp", program: process::Program { program:path.to_owned(),
            args:vec!["--rx-lsp".into()], env:Vec::new() }});
        self.specs.wanted = false;
    }

    /// テスト用: このファイルのサーバーが準備できているか。
    #[cfg(test)]
    pub(crate) fn is_ready(&self, path: &Path) -> bool {
        self.docs.get(&text::key(path)).is_some_and(|doc| {
            self.servers.get(&doc.kind).is_some_and(|server| server.ready && server.quiescent
                && doc.opened == Some(server.generation) && doc.sent == doc.text)
        })
    }
}

impl Drop for LanguageService {
    fn drop(&mut self) {
        // 閉じた文書のサーバーも終了時に取り残さない。待ち時間は全サーバーで共有する。
        for retirement in self.retiring.values() {
            retirement.stop.force_stop();
        }
        for (kind, server) in std::mem::take(&mut self.servers) {
            self.retire_server(kind, server);
        }
        // Bound app shutdown while allowing the killed reader to finish
        // and drop its Java TempDir. Do not wait to signal until the deadline.
        let start = Instant::now();
        let deadline = start + Duration::from_secs(4);
        let force_at = start + Duration::from_millis(800);
        loop {
            self.retiring.retain(|_, retirement| retirement.done.try_recv().is_err());
            if self.retiring.is_empty() { break; }
            let now = Instant::now();
            if now >= force_at {
                for retirement in self.retiring.values() {
                    retirement.stop.force_stop();
                }
            }
            if now >= deadline { break; }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// 進み具合の表示。rust-analyzer の見出しは日本語にする。
fn progress_label(progress: &Progress) -> String {
    let title = progress.title.as_str();
    let label = match title {
        "Fetching" => crate::i18n::t("Fetching dependencies"),
        "Roots Scanned" => crate::i18n::t("Scanning files"),
        "Indexing" => crate::i18n::t("Indexing"),
        "Loading proc-macros" => crate::i18n::t("Loading proc-macros"),
        "Building compile-time-deps" | "Building" | "Building build-artifacts" => crate::i18n::t("Running build scripts"),
        t if t.starts_with("cargo check") || t.starts_with("cargo clippy") => crate::i18n::t("Checking code"),
        "" => crate::i18n::t("Working"),
        other => std::borrow::Cow::Borrowed(other),
    };
    match progress.percentage {
        Some(p) => format!("{label} {p}%"),
        None if !progress.message.is_empty() => {
            format!("{label} {}", progress.message.chars().take(40).collect::<String>())
        }
        None => format!("{label}…"),
    }
}
