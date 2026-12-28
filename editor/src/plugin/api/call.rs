//! プラグインからの依頼の一覧(担当: host API)。
//!
//! どちらの実行方式も、この型だけを通してアプリに依頼する。プロセス型は JSON-RPC の
//! `method` / `params` から `parse` で作り、Rhai は直接組み立てる。
//! 依頼を足すときは、`permission` に必要な権限を必ず書く(網羅していないとコンパイルできない)。
use serde::Deserialize;
use serde_json::{Value, json};

use super::HostError;
use crate::plugin::contrib::{CompletionItem, Decoration, PickItem, PluginDiagnostic};
use crate::plugin::permission::Permission;

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "method", content = "params", rename_all_fields = "camelCase")]
pub(crate) enum HostCall {
    // ---- エディター(権限なし)----------------------------------------------
    /// → {path, name, language, line, col, selection, text, workspace}
    #[serde(rename = "editor.get")]
    EditorGet {},
    #[serde(rename = "editor.getText")]
    EditorGetText {},
    #[serde(rename = "editor.getSelection")]
    EditorGetSelection {},
    /// 内容を持つ、名前のない新しいタブを開く。`language` は "rust" "json" "diff" などの名前か拡張子。
    #[serde(rename = "editor.newDocument")]
    EditorNewDocument { text: String, language: Option<String> },
    /// `path` を指定すると、表示中のファイルが違う場合は失敗する(非同期の処理のあとで使う)。
    #[serde(rename = "editor.setText")]
    EditorSetText { text: String, path: Option<String> },
    #[serde(rename = "editor.replaceSelection")]
    EditorReplaceSelection { text: String, path: Option<String> },
    #[serde(rename = "editor.goto")]
    EditorGoto { line: usize, col: usize },
    /// フォルダーの外は `fs` 権限が必要。
    #[serde(rename = "editor.open")]
    EditorOpen { path: String },
    /// `path` を省略すると表示中のファイル。空の配列で消す。
    #[serde(rename = "editor.setDecorations")]
    EditorSetDecorations { path: Option<String>, decorations: Vec<Decoration> },
    #[serde(rename = "editor.setDiagnostics")]
    EditorSetDiagnostics { path: Option<String>, diagnostics: Vec<PluginDiagnostic> },
    /// `language` は拡張子か "*"。空の配列で消す。
    #[serde(rename = "languages.setCompletions")]
    SetCompletions { language: String, items: Vec<CompletionItem> },

    // ---- ウィンドウ(権限なし)----------------------------------------------
    #[serde(rename = "commands.run")]
    CommandRun {
        command: String,
        #[serde(default)]
        arg: Value,
    },
    #[serde(rename = "window.notify")]
    Notify { message: String },
    #[serde(rename = "log")]
    Log { message: String },
    /// `id` ごとに 1 つ。`text` が "" なら消す。
    #[serde(rename = "window.setStatus")]
    SetStatus {
        #[serde(default)]
        id: String,
        text: String,
        #[serde(default)]
        tooltip: String,
        command: Option<String>,
    },
    /// 拡張機能のカードのパネル。`widgets` は部品の配列。
    #[serde(rename = "window.setPanel")]
    SetPanel { widgets: Value },
    /// plugin.toml の `[[contributes.views]]` の画面。
    #[serde(rename = "window.setView")]
    SetView { view: String, widgets: Value },
    /// → {部品の id: 現在の値}
    #[serde(rename = "window.viewValues")]
    ViewValues {
        #[serde(default)]
        view: String,
    },
    #[serde(rename = "window.showView")]
    ShowView { view: String },
    /// 非同期。→ 選んだ値(`multiple` なら配列)か null
    #[serde(rename = "window.quickPick")]
    QuickPick {
        #[serde(default)]
        title: String,
        #[serde(default)]
        placeholder: String,
        items: Vec<PickItem>,
        #[serde(default)]
        multiple: bool,
    },
    /// 非同期。→ 文字列か null
    #[serde(rename = "window.inputBox")]
    InputBox {
        #[serde(default)]
        title: String,
        #[serde(default)]
        prompt: String,
        #[serde(default)]
        value: String,
        #[serde(default)]
        placeholder: String,
        #[serde(default)]
        password: bool,
    },
    /// 非同期。→ 押したボタンの文字列か null
    #[serde(rename = "window.confirm")]
    Confirm {
        #[serde(default)]
        title: String,
        message: String,
        #[serde(default)]
        buttons: Vec<String>,
    },

    // ---- 設定・保存・タイマー(権限なし)------------------------------------
    /// plugin.toml の `[[settings]]` の値。
    #[serde(rename = "config.get")]
    ConfigGet { key: String },
    /// プラグインごとの保存領域(アプリを終了しても残る)。
    #[serde(rename = "storage.get")]
    StorageGet { key: String },
    /// null で削除。
    #[serde(rename = "storage.set")]
    StorageSet {
        key: String,
        #[serde(default)]
        value: Value,
    },
    #[serde(rename = "storage.keys")]
    StorageKeys {},
    /// 繰り返し結果が届く(`repeat` が false なら 1 回)。→ task
    #[serde(rename = "timers.start")]
    TimerStart {
        delay_ms: u64,
        #[serde(default)]
        repeat: bool,
    },
    #[serde(rename = "tasks.cancel")]
    TaskCancel { task: u64 },

    // ---- 開いているフォルダー ------------------------------------------------
    /// 権限なし。→ フォルダーのパスか ""
    #[serde(rename = "workspace.root")]
    WorkspaceRoot {},
    /// 非同期。`workspace.read`
    #[serde(rename = "workspace.list")]
    WorkspaceList {
        #[serde(default)]
        path: String,
        #[serde(default)]
        recursive: bool,
    },
    /// 非同期。glob に合うファイル。`workspace.read`
    #[serde(rename = "workspace.findFiles")]
    WorkspaceFindFiles { pattern: String, limit: Option<usize> },
    /// 非同期。`workspace.read`
    #[serde(rename = "workspace.search")]
    WorkspaceSearch {
        query: String,
        #[serde(default)]
        regex: bool,
        #[serde(default)]
        case_sensitive: bool,
        include: Option<String>,
        limit: Option<usize>,
    },
    /// `workspace.read`
    #[serde(rename = "workspace.readFile")]
    WorkspaceReadFile { path: String },
    /// `workspace.write`
    #[serde(rename = "workspace.writeFile")]
    WorkspaceWriteFile { path: String, text: String },
    #[serde(rename = "workspace.createDir")]
    WorkspaceCreateDir { path: String },
    #[serde(rename = "workspace.rename")]
    WorkspaceRename { from: String, to: String },
    /// 非同期。ごみ箱に移す。`permanent` なら完全に削除する。`workspace.write`
    #[serde(rename = "workspace.delete")]
    WorkspaceDelete {
        path: String,
        #[serde(default)]
        permanent: bool,
    },
    /// → {exists, isFile, isDir, size, modifiedMs}。`workspace.read`
    #[serde(rename = "workspace.stat")]
    WorkspaceStat { path: String },

    // ---- PC 全体のファイル(`fs`)-------------------------------------------
    #[serde(rename = "fs.readFile")]
    FsReadFile { path: String },
    #[serde(rename = "fs.writeFile")]
    FsWriteFile { path: String, text: String },
    #[serde(rename = "fs.list")]
    FsList { path: String },
    #[serde(rename = "fs.stat")]
    FsStat { path: String },
    #[serde(rename = "fs.createDir")]
    FsCreateDir { path: String },
    #[serde(rename = "fs.rename")]
    FsRename { from: String, to: String },
    /// 非同期。ごみ箱に移す。`permanent` なら完全に削除する。
    #[serde(rename = "fs.delete")]
    FsDelete {
        path: String,
        #[serde(default)]
        permanent: bool,
    },

    // ---- 外部プログラム(`process`)-----------------------------------------
    /// 非同期。終了まで待つ。→ {code, stdout, stderr}
    #[serde(rename = "process.exec")]
    ProcessExec {
        command: Vec<String>,
        cwd: Option<String>,
        stdin: Option<String>,
        timeout_ms: Option<u64>,
    },
    /// 出力が届くたびに結果が来る。→ task
    #[serde(rename = "process.spawn")]
    ProcessSpawn { command: Vec<String>, cwd: Option<String> },
    /// `process.spawn` したプロセスの標準入力に送る。`close` なら、そのあと入力を閉じる。
    #[serde(rename = "process.write")]
    ProcessWrite {
        task: u64,
        #[serde(default)]
        data: String,
        #[serde(default)]
        close: bool,
    },

    // ---- ネットワーク(`network`)-------------------------------------------
    /// 非同期。→ {status, headers, body}
    #[serde(rename = "http.request")]
    HttpRequest {
        method: Option<String>,
        url: String,
        #[serde(default)]
        headers: std::collections::BTreeMap<String, String>,
        body: Option<String>,
        timeout_ms: Option<u64>,
    },

    // ---- クリップボード(`clipboard`)--------------------------------------
    #[serde(rename = "clipboard.readText")]
    ClipboardRead {},
    #[serde(rename = "clipboard.writeText")]
    ClipboardWrite { text: String },
}

impl HostCall {
    /// JSON-RPC の依頼を型にする。
    pub(crate) fn parse(method: &str, params: Value) -> Result<Self, HostError> {
        let params = if params.is_null() { json!({}) } else { params };
        serde_json::from_value(json!({ "method": method, "params": params }))
            .map_err(|e| {
                let detail = e.to_string();
                let unknown_method = detail.starts_with("unknown variant")
                    // Invalid enum values inside params have the same serde
                    // error prefix. Reparse an empty params object to identify
                    // an unknown outer method, even if an inner enum value
                    // happens to equal the method name.
                    && serde_json::from_value::<Self>(json!({ "method": method, "params": {} }))
                        .is_err_and(|e| e.to_string().starts_with("unknown variant"));
                if unknown_method {
                    HostError::new(HostError::UNKNOWN_METHOD, crate::tr!("No such function: {method}", method = method))
                } else {
                    HostError::invalid(crate::tr!("Invalid request for {method}: {detail}", method = method, detail = detail))
                }
            })
    }

    /// この依頼に必要な権限。`dispatch` がここだけを見て判定する。
    /// 条件で決まる権限(フォルダー外を開くなど)は、処理の中で `CallCx::require` を使う。
    pub(crate) fn permission(&self) -> Option<Permission> {
        use Permission as P;
        match self {
            Self::EditorGet {}
            | Self::EditorGetText {}
            | Self::EditorGetSelection {}
            | Self::EditorSetText { .. }
            | Self::EditorReplaceSelection { .. }
            | Self::EditorGoto { .. }
            | Self::EditorOpen { .. }
            | Self::EditorNewDocument { .. }
            | Self::EditorSetDecorations { .. }
            | Self::EditorSetDiagnostics { .. }
            | Self::SetCompletions { .. }
            | Self::CommandRun { .. }
            | Self::Notify { .. }
            | Self::Log { .. }
            | Self::SetStatus { .. }
            | Self::SetPanel { .. }
            | Self::SetView { .. }
            | Self::ViewValues { .. }
            | Self::ShowView { .. }
            | Self::QuickPick { .. }
            | Self::InputBox { .. }
            | Self::Confirm { .. }
            | Self::ConfigGet { .. }
            | Self::StorageGet { .. }
            | Self::StorageSet { .. }
            | Self::StorageKeys {}
            | Self::TimerStart { .. }
            | Self::TaskCancel { .. }
            | Self::WorkspaceRoot {} => None,
            Self::WorkspaceList { .. }
            | Self::WorkspaceFindFiles { .. }
            | Self::WorkspaceSearch { .. }
            | Self::WorkspaceReadFile { .. }
            | Self::WorkspaceStat { .. } => Some(P::WorkspaceRead),
            Self::WorkspaceWriteFile { .. }
            | Self::WorkspaceCreateDir { .. }
            | Self::WorkspaceRename { .. }
            | Self::WorkspaceDelete { .. } => Some(P::WorkspaceWrite),
            Self::FsReadFile { .. }
            | Self::FsWriteFile { .. }
            | Self::FsList { .. }
            | Self::FsStat { .. }
            | Self::FsCreateDir { .. }
            | Self::FsRename { .. }
            | Self::FsDelete { .. } => Some(P::Fs),
            Self::ProcessExec { .. } | Self::ProcessSpawn { .. } | Self::ProcessWrite { .. } => Some(P::Process),
            Self::HttpRequest { .. } => Some(P::Network),
            Self::ClipboardRead {} | Self::ClipboardWrite { .. } => Some(P::Clipboard),
        }
    }
}
