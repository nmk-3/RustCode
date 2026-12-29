//! 画面側とやり取りする型。必要な項目は足してよい。
use std::path::PathBuf;
use std::sync::Arc;

/// 行も列も 1 始まり。列は文字数。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub line: usize,
    pub col: usize,
}

/// `end` の位置の文字は含まない。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub start: Pos,
    pub end: Pos,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warning,
    Info,
    Hint,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub span: Span,
    pub severity: Severity,
    pub message: String,
    /// "rustc" や "clippy"。
    pub source: String,
    /// "E0308" など。なければ空。
    pub code: String,
    /// 使われていないコード。薄く表示する。
    pub unnecessary: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextChange {
    pub span: Span,
    pub new_text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KotlinOffer {
    pub(super) key: u64,
    pub(super) request: RequestId,
    pub(super) generation: u64,
    pub(super) version: i32,
    pub(super) at: Pos,
    pub(super) suffix: String,
    pub(super) callable: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompletionItem {
    pub label: String,
    /// 名前のすぐ後ろに出す補足(`(use std::fs)` など)。
    pub label_detail: String,
    pub detail: String,
    /// Markdown。
    pub documentation: String,
    /// LSP の CompletionItemKind の番号。
    pub kind: u8,
    pub insert_text: String,
    /// `insert_text` が `$0` などを含むスニペット。
    pub snippet: bool,
    /// 置き換える範囲。None なら、カーソル直前の単語を置き換える。
    pub replace: Option<Span>,
    pub filter_text: String,
    pub sort_text: String,
    /// use の追加など、離れた場所の編集。
    pub extra_edits: Vec<TextChange>,
    pub deprecated: bool,
    /// 詳しい情報を後から問い合わせるときに送り返す元のデータ。
    pub data: Option<Arc<serde_json::Value>>,
    pub kotlin_offer: Option<Arc<KotlinOffer>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hover {
    /// Markdown。
    pub contents: String,
    pub span: Option<Span>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    pub path: PathBuf,
    pub span: Span,
}

/// 関数の引数のヒント。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SignatureHelp {
    pub label: String,
    /// 今入力している引数の、`label` の中の文字の範囲。
    pub active: Option<(usize, usize)>,
    /// Markdown。
    pub documentation: String,
    /// 表示中の定義の番号(0 始まり)と総数。
    pub index: usize,
    pub count: usize,
}

pub type RequestId = u64;

#[derive(Clone, Debug)]
pub enum LspEvent {
    Completion { id: RequestId, items: Vec<CompletionItem>, incomplete: bool, source: Option<Arc<String>> },
    /// 補完候補の詳しい情報。失敗したときは None。
    Resolved { id: RequestId, item: Option<CompletionItem>, source: Option<Arc<String>> },
    Hover { id: RequestId, hover: Option<Hover> },
    Definition { id: RequestId, locations: Vec<Location> },
    SignatureHelp { id: RequestId, help: Option<SignatureHelp> },
    Formatting { id: RequestId, edits: Vec<TextChange>, success: bool },
    Feature { id: RequestId, kind: super::features::FeatureKind, result: Option<serde_json::Value> },
    /// A selected Kotlin completion has offered one insertion; the editor still decides.
    KotlinEdit { id: RequestId },
    KotlinDone { id: RequestId },
    /// 診断が変わった。
    Diagnostics,
    /// ユーザーに見せる通知。
    Message(String),
}
