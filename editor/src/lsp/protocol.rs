//! LSP の依頼の中身を作り、返事をアプリの型に直す。
use std::sync::Arc;

use serde_json::{Value, json};

use super::text::LineIndex;
use super::{CompletionItem, Diagnostic, Hover, Pos, Severity, SignatureHelp, Span, TextChange};

pub const CONTENT_MODIFIED: i64 = -32801;
pub const SERVER_CANCELLED: i64 = -32802;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ChangeMode {
    None,
    Full,
    Incremental,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SaveMode {
    None,
    Notify,
    IncludeText,
}

/// サーバーが受け付ける本文同期。古いサーバーが同期の指定全体を省略したときは従来の動作を保つ。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct DocumentSync {
    pub open_close: bool,
    change: ChangeMode,
    save: SaveMode,
}

impl Default for DocumentSync {
    fn default() -> Self {
        Self { open_close: true, change: ChangeMode::Full, save: SaveMode::Notify }
    }
}

impl DocumentSync {
    pub fn read(value: &Value) -> Self {
        if value.is_null() {
            return Self::default();
        }
        let mode = if value.is_object() { &value["change"] } else { value };
        let change = match mode.as_u64() {
            Some(1) => ChangeMode::Full,
            Some(2) => ChangeMode::Incremental,
            _ => ChangeMode::None,
        };
        if !value.is_object() {
            return Self {
                open_close: change != ChangeMode::None,
                change,
                save: if change == ChangeMode::None { SaveMode::None } else { SaveMode::Notify },
            };
        }
        let save = match &value["save"] {
            Value::Bool(true) => SaveMode::Notify,
            Value::Object(_) if value["save"]["includeText"] == true => SaveMode::IncludeText,
            Value::Object(_) => SaveMode::Notify,
            _ => SaveMode::None,
        };
        Self { open_close: value["openClose"] == true, change, save }
    }

    /// Incremental を選んだサーバーには、従来の全文を置き換える範囲を明示する。
    /// didOpen が無効なら、そのサーバーが持つ本文を特定できないので送らない。
    pub fn change_event(self, old: &str, new: &str) -> Option<Value> {
        if !self.open_close {
            return None;
        }
        match self.change {
            ChangeMode::None => None,
            ChangeMode::Full => Some(json!({ "text": new })),
            ChangeMode::Incremental => {
                let (line, character) = document_end(old);
                Some(json!({
                    "range": {
                        "start": { "line": 0, "character": 0 },
                        "end": { "line": line, "character": character },
                    },
                    "text": new,
                }))
            }
        }
    }

    pub fn save_event(self, uri: String, text: &str) -> Option<Value> {
        match self.save {
            SaveMode::None => None,
            SaveMode::Notify => Some(json!({ "textDocument": { "uri": uri } })),
            SaveMode::IncludeText => Some(json!({ "textDocument": { "uri": uri }, "text": text })),
        }
    }
}

/// LSP の EOF 位置。改行は LF・CRLF・CR、列は UTF-16。本文の行配列は作らない。
fn document_end(text: &str) -> (usize, usize) {
    let (mut line, mut start) = (0, 0);
    let mut bytes = text.bytes().enumerate().peekable();
    while let Some((at, byte)) = bytes.next() {
        if byte == b'\r' || byte == b'\n' {
            line += 1;
            start = at + 1;
            if byte == b'\r' && bytes.peek().is_some_and(|&(_, next)| next == b'\n') {
                bytes.next();
                start += 1;
            }
        }
    }
    (line, text[start..].encode_utf16().count())
}

/// RustCode は UTF-16 の位置だけを広告する。明示的に別の方式が選ばれた接続は使わない。
pub(super) fn utf16_positions(capabilities: &Value, legacy: Option<&Value>) -> bool {
    let utf16 = |selected: Option<&Value>| selected.is_none_or(|v| v.is_null() || v.as_str() == Some("utf-16"));
    utf16(capabilities.get("positionEncoding"))
        && utf16(capabilities.get("offsetEncoding"))
        && utf16(legacy)
}

pub fn initialize_params(root: &std::path::Path, options: Value, pull_diagnostics: bool, snippet_support: bool) -> Value {
    let uri = super::text::path_to_uri(root);
    let name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut params = json!({
        "processId": std::process::id(),
        "clientInfo": {"name": "RustCode"},
        "locale": "en",
        "rootPath": root.to_string_lossy(),
        "rootUri": uri,
        "workspaceFolders": [{"uri": uri, "name": name}],
        "initializationOptions": options,
        "capabilities": {
            "general": {"positionEncodings": ["utf-16"]},
            "window": {"workDoneProgress": true},
            "workspace": {"configuration": true, "workspaceFolders": true,
                "symbol": {}, "didChangeWatchedFiles": {"dynamicRegistration": true}, "workspaceEdit": {"documentChanges": true, "resourceOperations": []}},
            "textDocument": {
                "synchronization": {"didSave": true},
                "publishDiagnostics": {"tagSupport": {"valueSet": [1, 2]}, "versionSupport": true},
                "completion": {
                    "contextSupport": true,
                    "completionItem": {
                        "snippetSupport": snippet_support,
                        "insertReplaceSupport": true,
                        "labelDetailsSupport": true,
                        "deprecatedSupport": true,
                        "documentationFormat": ["markdown", "plaintext"],
                        // これがないと rust-analyzer は use の自動追加を出さない。
                        "resolveSupport": {
                            "properties": ["documentation", "detail", "additionalTextEdits"],
                        },
                    },
                },
                "hover": {"contentFormat": ["markdown", "plaintext"]},
                "definition": {"linkSupport": true},
                "signatureHelp": {
                    "contextSupport": true,
                    "signatureInformation": {
                        "documentationFormat": ["markdown", "plaintext"],
                        "parameterInformation": {"labelOffsetSupport": true},
                        "activeParameterSupport": true,
                    },
                },
                "formatting": {},
                "references": {},
                "documentSymbol": {"hierarchicalDocumentSymbolSupport": true},
                "rename": {"prepareSupport": false},
                "codeAction": {"codeActionLiteralSupport": {"codeActionKind":{"valueSet":["quickfix","refactor","source.organizeImports"]}}},

            },
            "experimental": {"serverStatusNotification": true},
        },
    });
    if pull_diagnostics {
        params["capabilities"]["textDocument"]["diagnostic"] = json!({
            "dynamicRegistration": false, "relatedDocumentSupport": false,
            "tagSupport": {"valueSet": [1, 2]},
        });
    }
    params
}

fn number(value: &Value) -> u32 {
    value.as_u64().map_or(0, |n| u32::try_from(n).unwrap_or(u32::MAX))
}

fn string(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

pub fn span(range: &Value, lines: &LineIndex) -> Option<Span> {
    let pos = |p: &Value| {
        p["line"].is_u64().then(|| lines.pos(number(&p["line"]), number(&p["character"])))
    };
    let start = pos(&range["start"])?;
    let end = pos(&range["end"])?.max(start);
    Some(Span { start, end })
}

/// 文字列か {kind, value} か {language, value}、またはその配列。
pub fn markdown(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(list) => {
            let parts: Vec<String> =
                list.iter().map(markdown).filter(|t| !t.trim().is_empty()).collect();
            parts.join("\n\n---\n\n")
        }
        Value::Object(map) => {
            let text = map.get("value").and_then(Value::as_str).unwrap_or_default();
            match map.get("language").and_then(Value::as_str) {
                Some(language) => format!("```{language}\n{text}\n```"),
                None if map.get("kind").and_then(Value::as_str) == Some("plaintext") => {
                    format!("```text\n{text}\n```")
                }
                None => text.to_owned(),
            }
        }
        _ => String::new(),
    }
}

pub fn diagnostics(list: &Value, lines: &LineIndex) -> Vec<Diagnostic> {
    let mut found: Vec<Diagnostic> = list
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let severity = match item["severity"].as_u64() {
                Some(2) => Severity::Warning,
                Some(3) => Severity::Info,
                Some(4) => Severity::Hint,
                _ => Severity::Error,
            };
            let code = match &item["code"] {
                Value::String(code) => code.clone(),
                Value::Number(code) => code.to_string(),
                _ => String::new(),
            };
            Some(Diagnostic {
                span: span(&item["range"], lines)?,
                severity,
                message: string(&item["message"]),
                source: string(&item["source"]),
                code,
                unnecessary: item["tags"].as_array().is_some_and(|t| t.iter().any(|t| *t == 1)),
            })
        })
        .collect();
    found.sort_by_key(|d| (d.severity, d.span.start));
    found
}

/// Related-document reports and cached/partial results are not requested.
/// A malformed or excessive full report must not clear a valid previous result.
pub(super) fn pull_diagnostics(report: &Value, lines: &LineIndex) -> Option<Vec<Diagnostic>> {
    if report["kind"] != "full" { return None; }
    let items = report["items"].as_array()?;
    if items.len() > 1024 { return None; }
    let mut bytes = 0usize;
    let mut position_work = 0usize;
    for item in items {
        let message = item["message"].as_str()?;
        for value in [Some(message), item["source"].as_str(), item["code"].as_str()].into_iter().flatten() {
            bytes = bytes.checked_add(value.len())?;
            if bytes > 1024 * 1024 { return None; }
        }
        // Span conversion scans UTF-16 positions. Bound the *cumulative* work even
        // when a server reports thousands of positions on one very long line.
        let mut position = |value: &Value| {
            let line = usize::try_from(value["line"].as_u64()?).ok()?;
            let column = usize::try_from(value["character"].as_u64()?).ok()?;
            if line >= lines.count() { return None; }
            let content = lines.line(line);
            position_work = position_work.checked_add(content.len())?;
            if position_work > 16 * 1024 * 1024 || column > content.encode_utf16().count() { return None; }
            Some((line, column))
        };
        if position(&item["range"]["start"])? > position(&item["range"]["end"])? { return None; }
    }
    Some(diagnostics(&report["items"], lines))
}

/// Formatting is one atomic edit. Keep strict starts and UTF-16 boundaries,
/// allowing only the conventional whole-document EOF end sentinel and the
/// protocol's end-column clamp. Completion and other edit ranges stay strict.
pub fn text_changes(list: &Value, lines: &LineIndex) -> Option<Vec<TextChange>> {
    if list.is_null() { return Some(Vec::new()); }
    let edits = list.as_array()?;
    // The 64 MiB transport bound does not bound positional conversion work.
    // Leave ample room for a large document's normal formatting changes.
    if edits.len() > 100_000 { return None; }
    let mut work = 16 * 1024 * 1024;
    let mut bytes = 16 * 1024 * 1024usize;
    let mut changes: Vec<_> = edits.iter().map(|edit| {
        let new_text = edit["newText"].as_str()?;
        bytes = bytes.checked_sub(new_text.len())?;
        Some(TextChange {
            span: formatting_span(&edit["range"], lines, &mut work)?,
            new_text: new_text.replace("\r\n", "\n"),
        })
    }).collect::<Option<_>>()?;
    changes.sort_by_key(|edit| (edit.span.start, edit.span.end));
    if changes.windows(2).any(|pair| pair[0].span.end > pair[1].span.start) {
        return None;
    }
    Some(changes)
}

// A formatting reply can use the start of the line just past the document
// to denote EOF (e.g. when the source has no trailing newline). Other
// impossible line positions remain errors. An oversized character on an
// existing end line denotes EOL; never split a surrogate pair.
fn formatting_span(value: &Value, lines: &LineIndex, work: &mut usize) -> Option<Span> {
    let start = completion_position_bounded(&value["start"], lines, work)?;
    let end = &value["end"];
    let mut line = usize::try_from(end["line"].as_u64()?).ok()?;
    let mut units = usize::try_from(end["character"].as_u64()?).ok()?;
    // LSP uinteger is at most i32::MAX; do not normalize malformed numbers.
    if line > i32::MAX as usize || units > i32::MAX as usize { return None; }
    if line == lines.count() && units == 0 && line > 0 {
        line -= 1;
        units = lines.line(line).len(); // UTF-8 bytes >= UTF-16 units; clamp at EOF.
    } else if line >= lines.count() {
        return None;
    }
    let content = lines.line(line);
    // Charge the actual worst-case scan, including an EOL clamp.
    let cost = units.min(content.len()).saturating_add(1);
    *work = work.checked_sub(cost)?;
    let mut col = 1;
    for ch in content.chars() {
        if units == 0 { break; }
        units = units.checked_sub(ch.len_utf16())?; // invalid surrogate-split.
        col += 1;
    }
    let end = Pos { line: line + 1, col };
    (start <= end).then_some(Span { start, end })
}

// Bound untrusted completion list processing independently of the transport limit.
const MAX_COMPLETION_ITEMS: usize = 4096;
const MAX_COMPLETION_POSITION_WORK: usize = 16 * 1024 * 1024;
const MAX_COMPLETION_NAME_BYTES: usize = 4096;
const MAX_COMPLETION_DETAIL_BYTES: usize = 8192;
const MAX_COMPLETION_DOC_BYTES: usize = 64 * 1024;

/// 補完の編集範囲は診断の表示位置と違い、範囲外やサロゲートペアの途中を丸めない。
pub(super) fn completion_position(value: &Value, lines: &LineIndex) -> Option<Pos> {
    let mut work = MAX_COMPLETION_POSITION_WORK;
    completion_position_bounded(value, lines, &mut work)
}

fn completion_position_bounded(value: &Value, lines: &LineIndex, work: &mut usize) -> Option<Pos> {
    let line = usize::try_from(value["line"].as_u64()?).ok()?;
    let mut units = usize::try_from(value["character"].as_u64()?).ok()?;
    if line >= lines.count() {
        return None;
    }
    let content = lines.line(line);
    if units > content.len() { return None; } // UTF-16 units cannot exceed UTF-8 bytes.
    // The scan visits at most units + 1 characters. Charge even failed conversions.
    let cost = units.saturating_add(1);
    if cost > *work {
        *work = 0;
        return None;
    }
    *work -= cost;
    let mut col = 1;
    for c in content.chars() {
        if units == 0 {
            return Some(Pos { line: line + 1, col });
        }
        units = units.checked_sub(c.len_utf16())?;
        col += 1;
    }
    (units == 0).then_some(Pos { line: line + 1, col })
}

fn completion_span(value: &Value, lines: &LineIndex, work: &mut usize) -> Option<Span> {
    let start = completion_position_bounded(&value["start"], lines, work)?;
    let end = completion_position_bounded(&value["end"], lines, work)?;
    (start <= end).then_some(Span { start, end })
}

fn main_completion_span(edit: &Value, lines: &LineIndex, asked: Option<Pos>, work: &mut usize) -> Option<Span> {
    let field = |name| edit.get(name).filter(|value| !value.is_null());
    let range = match (field("range"), field("insert"), field("replace")) {
        (Some(range), None, None) => completion_span(range, lines, work)?,
        (None, Some(insert), Some(replace)) => {
            let insert = completion_span(insert, lines, work)?;
            let replace = completion_span(replace, lines, work)?;
            if insert.start != replace.start || insert.end > replace.end
                || replace.start.line != replace.end.line
            {
                return None;
            }
            // InsertReplaceEdit は従来どおり insert を使う。
            insert
        }
        _ => return None,
    };
    (range.start.line == range.end.line
        && asked.is_none_or(|at| range.start <= at && at <= range.end))
        .then_some(range)
}

fn completion_extra_edits(item: &Value, lines: &LineIndex, work: &mut usize) -> Option<Vec<TextChange>> {
    let Some(list) = item.get("additionalTextEdits").filter(|value| !value.is_null()) else {
        return Some(Vec::new());
    };
    // 不正な追加編集の一部だけを適用しない。
    let edits = list.as_array()?;
    if edits.len() > 256 { return None; }
    edits.iter().map(|edit| Some(TextChange {
        span: completion_span(&edit["range"], lines, work)?,
        new_text: edit["newText"].as_str()?.replace("\r\n", "\n"),
    })).collect()
}

/// 1 つの候補。`resolvable` なら、後で詳しく聞くために元の形を残す。
#[cfg(test)]
pub fn completion_item(item: Value, lines: &LineIndex, resolvable: bool, asked: Option<Pos>) -> Option<CompletionItem> {
    completion_item_with_snippets(item, lines, resolvable, asked, true)
}

pub(super) fn completion_item_with_snippets(item: Value, lines: &LineIndex, resolvable: bool, asked: Option<Pos>,
    snippet_support: bool) -> Option<CompletionItem> {
    let mut work = MAX_COMPLETION_POSITION_WORK;
    completion_item_bounded(item, lines, resolvable, asked, &mut work, None, snippet_support)
}

fn completion_item_bounded(item: Value, lines: &LineIndex, resolvable: bool, asked: Option<Pos>, work: &mut usize,
    kotlin: Option<&super::kotlin::OfferContext<'_>>, snippet_support: bool) -> Option<CompletionItem> {
    // The external server was told we do not implement LSP snippet sessions.
    // Reject the whole unsolicited snippet, including its additional edits.
    if !snippet_support && item.get("insertTextFormat").is_some_and(|f| !f.is_null() && *f != 1) {
        return None;
    }
    let label = item["label"].as_str()?;
    let filter = item["filterText"].as_str().unwrap_or(label);
    let sort = item["sortText"].as_str().unwrap_or(label);
    if [label, filter, sort].iter().any(|text| text.len() > MAX_COMPLETION_NAME_BYTES) {
        return None;
    }
    let (insert_text, replace) = if let Some(edit) = item.get("textEdit").filter(|value| !value.is_null()) {
        // 範囲や newText が不正でも、単語置換へ切り替えてはいけない。
        (edit["newText"].as_str()?, Some(main_completion_span(edit, lines, asked, work)?))
    } else {
        // CompletionList.itemDefaults は要求していない。範囲の分からない
        // textEditText をラベルや単語置換として使わない。
        if item.get("textEditText").is_some_and(|value| !value.is_null()) {
            return None;
        }
        let text = match item.get("insertText").filter(|value| !value.is_null()) {
            Some(value) => value.as_str()?,
            None => label,
        };
        (text, None)
    };
    // Only an explicitly qualified Kotlin no-op can carry the opaque selected key.
    // Other command-only/implicit empty candidates must not delete a prefix.
    // A valid ordinary explicit empty TextEdit remains an ordinary edit.
    let kotlin_offer = if insert_text.is_empty() {
        replace?;
        if item["command"].is_null() { None } else { Some(kotlin?.offer(&item)?) }
    } else { None };
    let insert_text = insert_text.replace("\r\n", "\n");
    let display = |text: &str, max: usize| text[..text.floor_char_boundary(max.min(text.len()))].to_owned();
    let detail = item["detail"].as_str()
        .or_else(|| item["labelDetails"]["description"].as_str()).unwrap_or_default();
    let docs = &item["documentation"];
    let raw = docs.as_str().or_else(|| docs["value"].as_str()).unwrap_or_default();
    let documentation = if raw.len() > MAX_COMPLETION_DOC_BYTES {
        display(raw, MAX_COMPLETION_DOC_BYTES)
    } else {
        let formatted = markdown(docs);
        if formatted.len() > MAX_COMPLETION_DOC_BYTES {
            display(&formatted, MAX_COMPLETION_DOC_BYTES)
        } else { formatted }
    };
    let mut found = CompletionItem {
        label_detail: display(item["labelDetails"]["detail"].as_str().unwrap_or_default(), MAX_COMPLETION_DETAIL_BYTES),
        detail: display(detail, MAX_COMPLETION_DETAIL_BYTES),
        documentation,
        kind: item["kind"].as_u64().map_or(0, |k| u8::try_from(k).unwrap_or(0)),
        snippet: item["insertTextFormat"] == 2,
        replace,
        filter_text: filter.to_owned(),
        sort_text: sort.to_owned(),
        extra_edits: completion_extra_edits(&item, lines, work)?,
        deprecated: item["deprecated"] == true
            || item["tags"].as_array().is_some_and(|t| t.iter().any(|t| *t == 1)),
        data: None,
        kotlin_offer,
        insert_text,
        label: label.to_owned(),
    };
    if resolvable {
        found.data = Some(Arc::new(item));
    }
    Some(found)
}

/// (候補, まだ続きがある)。
pub fn completion(result: Value, lines: &LineIndex, resolvable: bool, asked: Pos) -> (Vec<CompletionItem>, bool) {
    completion_with_kotlin(result,lines,resolvable,asked,None,true)
}

pub(super) fn completion_with_kotlin(result: Value, lines: &LineIndex, resolvable: bool, asked: Pos,
    kotlin: Option<&super::kotlin::OfferContext<'_>>, snippet_support: bool) -> (Vec<CompletionItem>, bool) {
    let (items, incomplete, unsupported_default_format) = match result {
        Value::Array(items) => (items, false, false),
        Value::Object(mut map) => {
            let incomplete = map.get("isIncomplete") == Some(&Value::Bool(true));
            // We do not request itemDefaults; even an unsolicited default must
            // not turn a snippet into seemingly plain text.
            let unsupported = map.get("itemDefaults").and_then(|d| d.get("insertTextFormat"))
                .is_some_and(|f| !f.is_null() && *f != 1);
            match map.remove("items") {
                Some(Value::Array(items)) => (items, incomplete, unsupported),
                _ => (Vec::new(), incomplete, unsupported),
            }
        }
        _ => (Vec::new(), false, false),
    };
    // Keep a bounded server-ordered prefix, and do not reinterpret a local cap as
    // isIncomplete: that would invite repeated requests for the same oversized reply.
    let mut work = MAX_COMPLETION_POSITION_WORK;
    let mut found = Vec::new();
    for item in items.into_iter().take(MAX_COMPLETION_ITEMS) {
        if !snippet_support && unsupported_default_format && item["insertTextFormat"] != 1 { continue; }
        if let Some(item) = completion_item_bounded(item, lines, resolvable, Some(asked), &mut work, kotlin, snippet_support) {
            found.push(item);
        }
        if work == 0 { break; }
    }
    (found, incomplete)
}

pub fn hover(result: &Value, lines: &LineIndex) -> Option<Hover> {
    let contents = markdown(&result["contents"]);
    (!contents.trim().is_empty()).then(|| Hover { contents, span: span(&result["range"], lines) })
}

/// 定義の場所: (URI, LSP の範囲)。Location と LocationLink の両方を読む。
fn location_candidates(result: &Value) -> impl Iterator<Item = (&str, &Value)> {
    let list: &[Value] = match result {
        Value::Array(items) => items.as_slice(),
        Value::Object(_) => std::slice::from_ref(result),
        _ => &[],
    };
    list.iter().filter_map(|item| match item["targetUri"].as_str() {
        Some(uri) => {
            let selection = item.get("targetSelectionRange").filter(|r| !r.is_null());
            Some((uri, selection.unwrap_or(&item["targetRange"])))
        }
        None => Some((item["uri"].as_str()?, &item["range"])),
    })
}

#[cfg(test)]
pub fn locations(result: &Value) -> Vec<(String, Value)> {
    location_candidates(result).map(|(uri, range)| (uri.to_owned(), range.clone())).collect()
}

pub(super) fn first_location<T>(result: &Value, mut resolve: impl FnMut(&str, &Value) -> Option<T>) -> Option<T> {
    location_candidates(result).find_map(|(uri, range)| resolve(uri, range))
}

pub fn signature_help(result: &Value) -> Option<SignatureHelp> {
    let signatures = result["signatures"].as_array()?;
    let index = (result["activeSignature"].as_u64().unwrap_or(0) as usize)
        .min(signatures.len().checked_sub(1)?);
    let signature = &signatures[index];
    let label = signature["label"].as_str()?.to_owned();
    let active = signature["activeParameter"]
        .as_u64()
        .or_else(|| result["activeParameter"].as_u64());
    let parameter = active.and_then(|i| signature["parameters"].get(i as usize));
    let range = parameter.and_then(|p| match &p["label"] {
        // [開始, 終了] は UTF-16 の位置。
        Value::Array(range) if range.len() == 2 => {
            let at = |v: &Value| super::text::chars_of_utf16(&label, number(v));
            Some((at(&range[0]), at(&range[1])))
        }
        Value::String(name) => {
            let byte = label.find(name.as_str())?;
            let start = label[..byte].chars().count();
            Some((start, start + name.chars().count()))
        }
        _ => None,
    });
    let mut documentation = parameter.map(|p| markdown(&p["documentation"])).unwrap_or_default();
    if documentation.trim().is_empty() {
        documentation = markdown(&signature["documentation"]);
    }
    Some(SignatureHelp { label, active: range, documentation, index, count: signatures.len() })
}
