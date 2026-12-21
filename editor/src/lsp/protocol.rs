//! LSP の依頼の中身を作り、返事をアプリの型に直す。
use std::sync::Arc;

use serde_json::{Value, json};

use super::text::LineIndex;
use super::{CompletionItem, Diagnostic, Hover, Severity, SignatureHelp, Span, TextChange};

pub const CONTENT_MODIFIED: i64 = -32801;

/// rust-analyzer の設定。
pub fn rust_settings(linked_project: Option<&std::path::Path>) -> Value {
    let mut settings = json!({
        // 括弧だけを足す(引数の穴埋めは、Tab で移動できないので使わない)。
        "completion": {"callable": {"snippets": "add_parentheses"}},
        "files": {"watcher": "server"},
    });
    if let Some(manifest) = linked_project {
        settings["linkedProjects"] = json!([manifest.to_string_lossy()]);
    }
    settings
}

pub fn initialize_params(root: &std::path::Path, options: Value) -> Value {
    let uri = super::text::path_to_uri(root);
    let name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    json!({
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
            "workspace": {"configuration": true, "workspaceFolders": true},
            "textDocument": {
                "synchronization": {"didSave": true},
                "publishDiagnostics": {"tagSupport": {"valueSet": [1, 2]}, "versionSupport": true},
                "completion": {
                    "contextSupport": true,
                    "completionItem": {
                        "snippetSupport": true,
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
            },
            "experimental": {"serverStatusNotification": true},
        },
    })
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

fn text_change(edit: &Value, lines: &LineIndex) -> Option<TextChange> {
    Some(TextChange {
        span: span(&edit["range"], lines)?,
        new_text: edit["newText"].as_str()?.replace("\r\n", "\n"),
    })
}

pub fn text_changes(list: &Value, lines: &LineIndex) -> Vec<TextChange> {
    list.as_array().into_iter().flatten().filter_map(|e| text_change(e, lines)).collect()
}

/// 1 つの候補。`resolvable` なら、後で詳しく聞くために元の形を残す。
pub fn completion_item(item: Value, lines: &LineIndex, resolvable: bool) -> Option<CompletionItem> {
    let label = item["label"].as_str()?.to_owned();
    let text_edit = &item["textEdit"];
    let range = text_edit.get("insert").or_else(|| text_edit.get("range"));
    let insert_text = text_edit["newText"]
        .as_str()
        .or_else(|| item["insertText"].as_str())
        .unwrap_or(&label)
        .replace("\r\n", "\n");
    let detail = item["detail"]
        .as_str()
        .or_else(|| item["labelDetails"]["description"].as_str())
        .unwrap_or_default()
        .to_owned();
    let mut found = CompletionItem {
        label_detail: string(&item["labelDetails"]["detail"]),
        detail,
        documentation: markdown(&item["documentation"]),
        kind: item["kind"].as_u64().map_or(0, |k| u8::try_from(k).unwrap_or(0)),
        snippet: item["insertTextFormat"] == 2,
        replace: range.and_then(|r| span(r, lines)),
        filter_text: item["filterText"].as_str().unwrap_or(&label).to_owned(),
        sort_text: item["sortText"].as_str().unwrap_or(&label).to_owned(),
        extra_edits: text_changes(&item["additionalTextEdits"], lines),
        deprecated: item["deprecated"] == true
            || item["tags"].as_array().is_some_and(|t| t.iter().any(|t| *t == 1)),
        data: None,
        insert_text,
        label,
    };
    if resolvable {
        found.data = Some(Arc::new(item));
    }
    Some(found)
}

/// (候補, まだ続きがある)。
pub fn completion(result: Value, lines: &LineIndex, resolvable: bool) -> (Vec<CompletionItem>, bool) {
    let (items, incomplete) = match result {
        Value::Array(items) => (items, false),
        Value::Object(mut map) => {
            let incomplete = map.get("isIncomplete") == Some(&Value::Bool(true));
            match map.remove("items") {
                Some(Value::Array(items)) => (items, incomplete),
                _ => (Vec::new(), incomplete),
            }
        }
        _ => (Vec::new(), false),
    };
    let items = items.into_iter().filter_map(|i| completion_item(i, lines, resolvable)).collect();
    (items, incomplete)
}

pub fn hover(result: &Value, lines: &LineIndex) -> Option<Hover> {
    let contents = markdown(&result["contents"]);
    (!contents.trim().is_empty()).then(|| Hover { contents, span: span(&result["range"], lines) })
}

/// 定義の場所: (URI, LSP の範囲)。Location と LocationLink の両方を読む。
pub fn locations(result: &Value) -> Vec<(String, Value)> {
    let list = match result {
        Value::Array(list) => list.iter().collect(),
        Value::Object(_) => vec![result],
        _ => Vec::new(),
    };
    list.into_iter()
        .filter_map(|item| match item["targetUri"].as_str() {
            Some(uri) => {
                let selection = item.get("targetSelectionRange").filter(|r| !r.is_null());
                let range = selection.unwrap_or(&item["targetRange"]);
                Some((uri.to_owned(), range.clone()))
            }
            None => Some((item["uri"].as_str()?.to_owned(), item["range"].clone())),
        })
        .collect()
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
