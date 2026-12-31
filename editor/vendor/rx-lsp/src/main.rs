mod check;
mod code;
mod decode;
mod document;
mod formatting;
mod hover;
mod markup;
mod scan;
mod syntax;

use code::{
    features::{self, Code},
    index::{
        key, possible_document_alias, uri_to_path, MAX_URI_BYTES, WORKSPACE_SEMANTIC_SUPPORTED,
    },
};
use document::Document;
use scan::Lang;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    io::{self, BufRead, Read, Write},
    process::ExitCode,
};

const MAX_HEADERS: u64 = 8 * 1024;
const MAX_BODY: usize = 32 * 1024 * 1024;

fn invalid_frame(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn read_frame(input: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    let mut headers = input.by_ref().take(MAX_HEADERS);
    let mut length = None;
    let mut line = String::new();
    loop {
        line.clear();
        if headers.read_line(&mut line)? == 0 {
            if headers.limit() == MAX_HEADERS {
                return Ok(None);
            }
            return Err(invalid_frame("incomplete or oversized LSP headers"));
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
        let (name, value) = line
            .split_once(':')
            .ok_or_else(|| invalid_frame("invalid LSP header"))?;
        if name.eq_ignore_ascii_case("Content-Length") {
            if length.is_some() {
                return Err(invalid_frame("duplicate Content-Length"));
            }
            length = Some(
                value
                    .trim()
                    .parse::<usize>()
                    .map_err(|_| invalid_frame("invalid Content-Length"))?,
            );
        }
    }
    let size = length
        .filter(|&n| n <= MAX_BODY)
        .ok_or_else(|| invalid_frame("missing or oversized Content-Length"))?;
    let mut body = vec![0; size];
    input.read_exact(&mut body)?;
    Ok(Some(body))
}

fn send(message: Value) -> io::Result<()> {
    let body = serde_json::to_vec(&message)?;
    let mut out = io::stdout().lock();
    write!(out, "Content-Length: {}\r\n\r\n", body.len())?;
    out.write_all(&body)?;
    out.flush()
}

fn error(id: &Value, code: i32, message: &str) -> io::Result<()> {
    send(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}}))
}

/// Up to this size, code is analyzed on every edit to report bracket errors;
/// beyond it, only when a request needs the result.
const LIVE: usize = 256 * 1024;
const MAX_OPEN_DOCUMENTS: usize = 256;
const MAX_OPEN_BYTES: usize = 64 * 1024 * 1024;

struct OpenDocument {
    lang: Lang,
    version: i64,
    /// The code analysis is older than the text.
    stale: bool,
    // None means the client and our buffer are no longer synchronized, or
    // this document exceeded budget. Incremental changes cannot recover it;
    // only a full replacement or a subsequent didOpen can.
    document: Option<Document>,
}

impl OpenDocument {
    fn bytes(&self) -> usize {
        self.document.as_ref().map_or(0, |d| d.text().len())
    }
}

type Documents = HashMap<String, OpenDocument>;

/// Formatting is a pure, bounded operation on the client's current buffer.
/// Never fall back to the index or a file on disk: a TextEdit must describe
/// the exact open-document version the server is synchronized with.
const MAX_FORMAT_BYTES: usize = 1024 * 1024;
const INVALID_FORMAT: (i32, &str) = (
    -32602,
    "Expected textDocument.uri and valid formatting options",
);

fn format_options(params: &Value) -> Option<formatting::Options> {
    let options = params["options"].as_object()?;
    // LSP FormattingOptions also allows client-specific scalar properties.
    if options
        .values()
        .any(|v| !(v.is_boolean() || v.is_string() || v.is_i64() || v.is_u64()))
    {
        return None;
    }
    let tab_size = usize::try_from(options.get("tabSize")?.as_u64()?).ok()?;
    if !(1..=16).contains(&tab_size) {
        return None;
    }
    let optional_bool = |key| match options.get(key) {
        Some(v) => v.as_bool(),
        None => Some(false),
    };
    Some(formatting::Options {
        tab_size,
        insert_spaces: options.get("insertSpaces")?.as_bool()?,
        trim_trailing_whitespace: optional_bool("trimTrailingWhitespace")?,
        insert_final_newline: optional_bool("insertFinalNewline")?,
        trim_final_newlines: optional_bool("trimFinalNewlines")?,
    })
}

/// CR, LF, and CRLF all count as one newline in LSP. UTF-16 columns
/// count astral characters as two units. Only the final line is needed, so
/// formatting doesn't have to allocate an additional whole-file line index.
fn format_end_position(text: &str) -> Value {
    let bytes = text.as_bytes();
    let mut line = 0;
    let mut start = 0;
    for (i, b) in bytes.iter().copied().enumerate() {
        if b == b'\n' || (b == b'\r' && bytes.get(i + 1) != Some(&b'\n')) {
            line += 1;
            start = i + 1;
        }
    }
    json!({"line":line,"character":text[start..].encode_utf16().count()})
}

fn without_last_newline(text: &str) -> Option<&str> {
    text.strip_suffix("\r\n")
        .or_else(|| text.strip_suffix(['\r', '\n']))
}

fn has_extra_final_newline(text: &str) -> bool {
    // A final whitespace-only line also counts, since it is still a blank
    // line in the editor. Never trim it here: it might be literal content.
    let last = text.trim_end_matches([' ', '\t']);
    without_last_newline(last)
        .is_some_and(|s| without_last_newline(s.trim_end_matches([' ', '\t'])).is_some())
}

fn formatting_request(docs: &Documents, params: &Value) -> Result<Value, (i32, &'static str)> {
    let uri = params["textDocument"]["uri"]
        .as_str()
        .filter(|uri| !uri.is_empty() && uri.len() <= MAX_URI_BYTES)
        .ok_or(INVALID_FORMAT)?;
    let options = format_options(params).ok_or(INVALID_FORMAT)?;
    let Some(open) = docs.get(uri) else {
        return Ok(json!([]));
    };
    let Some(document) = &open.document else {
        return Ok(json!([]));
    };
    let source = document.text();
    if source.len() > MAX_FORMAT_BYTES || !formatting::supported(open.lang) {
        return Ok(json!([]));
    }
    let Some(new_text) = formatting::format(open.lang, source, &options) else {
        return Ok(json!([]));
    };
    // Optional preferences don't justify unsafe changes to literals or
    // another formatter's unsupported constructs. Decline if they cannot
    // be met safely instead of appending or trimming bytes here.
    if new_text.len() > MAX_FORMAT_BYTES
        || new_text == source
        || (options.trim_trailing_whitespace
            && new_text
                .split(['\r', '\n'])
                .any(|line| line.ends_with([' ', '\t'])))
        || (options.insert_final_newline && without_last_newline(&new_text).is_none())
        || (options.trim_final_newlines && has_extra_final_newline(&new_text))
    {
        return Ok(json!([]));
    }
    Ok(json!([{
        "range":{"start":{"line":0,"character":0},"end":format_end_position(source)},
        "newText":new_text
    }]))
}

const INVALID_FORMAT_RANGE: (i32, &str) = (
    -32602,
    "Expected a valid UTF-16 formatting range in the current document",
);

fn format_position(value: &Value) -> Option<(usize, usize)> {
    Some((
        usize::try_from(value["line"].as_u64()?).ok()?,
        usize::try_from(value["character"].as_u64()?).ok()?,
    ))
}

/// Unlike normal editor change synchronization, a format request must
/// not clamp positions: edits have to address the exact selected bytes.
/// CR/LF/CRLF count as one separator; an astral scalar is two UTF-16 units.
fn strict_format_offset(src: &str, (line, mut col): (usize, usize)) -> Option<usize> {
    let mut cursor = 0usize;
    let mut current = 0usize;
    loop {
        let tail = &src[cursor..];
        let body_end = tail.find(['\r', '\n']).unwrap_or(tail.len());
        if current == line {
            for (i, c) in tail[..body_end].char_indices() {
                if col == 0 {
                    return Some(cursor + i);
                }
                col = col.checked_sub(c.len_utf16())?;
            }
            return (col == 0).then_some(cursor + body_end);
        }
        if body_end == tail.len() {
            return None;
        }
        cursor += body_end
            + if tail[body_end..].starts_with("\r\n") {
                2
            } else {
                1
            };
        current += 1;
    }
}

fn range_formatting_request(
    docs: &Documents,
    params: &Value,
) -> Result<Value, (i32, &'static str)> {
    let uri = params["textDocument"]["uri"]
        .as_str()
        .filter(|uri| !uri.is_empty() && uri.len() <= MAX_URI_BYTES)
        .ok_or(INVALID_FORMAT)?;
    let options = format_options(params).ok_or(INVALID_FORMAT)?;
    let range = &params["range"];
    let start = format_position(&range["start"]).ok_or(INVALID_FORMAT_RANGE)?;
    let end = format_position(&range["end"]).ok_or(INVALID_FORMAT_RANGE)?;
    if start > end {
        return Err(INVALID_FORMAT_RANGE);
    }
    let Some(open) = docs.get(uri) else {
        return Ok(json!([]));
    };
    let Some(document) = &open.document else {
        return Ok(json!([]));
    };
    let source = document.text();
    if source.len() > MAX_FORMAT_BYTES {
        return Ok(json!([]));
    }
    let a = strict_format_offset(source, start).ok_or(INVALID_FORMAT_RANGE)?;
    let b = strict_format_offset(source, end).ok_or(INVALID_FORMAT_RANGE)?;
    if a > b {
        return Err(INVALID_FORMAT_RANGE);
    }
    let Some(new_text) = formatting::format_range(open.lang, source, &options, a..b) else {
        return Ok(json!([]));
    };
    Ok(json!([{"range":{
        "start":{"line":start.0,"character":start.1},
        "end":{"line":end.0,"character":end.1}
    },"newText":new_text}]))
}

const INVALID_INLAY_RANGE: (i32, &str) = (
    -32602,
    "Expected textDocument.uri and a valid UTF-16 inlay hint range",
);

const INVALID_SEMANTIC_RANGE: (i32, &str) = (
    -32602,
    "Expected textDocument.uri and valid semantic token range",
);

fn semantic_tokens_range_request(
    docs: &Documents,
    code: &Code,
    params: &Value,
) -> Result<Value, (i32, &'static str)> {
    let uri = params["textDocument"]["uri"]
        .as_str()
        .filter(|uri| !uri.is_empty() && uri.len() <= MAX_URI_BYTES)
        .ok_or(INVALID_SEMANTIC_RANGE)?;
    let range = &params["range"];
    let start = format_position(&range["start"]).ok_or(INVALID_SEMANTIC_RANGE)?;
    let end = format_position(&range["end"]).ok_or(INVALID_SEMANTIC_RANGE)?;
    if start > end {
        return Err(INVALID_SEMANTIC_RANGE);
    }
    let Some(open) = docs.get(uri) else {
        return Ok(json!({"data":[]}));
    };
    let Some(document) = &open.document else {
        return Ok(json!({"data":[]}));
    };
    if document.text().len() > LIVE {
        return Ok(json!({"data":[]}));
    }
    let a = strict_format_offset(document.text(), start).ok_or(INVALID_SEMANTIC_RANGE)?;
    let b = strict_format_offset(document.text(), end).ok_or(INVALID_SEMANTIC_RANGE)?;
    if a > b {
        return Err(INVALID_SEMANTIC_RANGE);
    }
    if open.stale || a == b {
        return Ok(json!({"data":[]}));
    }
    let Some(source) = code.source(uri).filter(|s| document.matches_text(&s.text)) else {
        return Ok(json!({"data":[]}));
    };
    Ok(json!({"data":code::semantic_tokens::encode_range(source, a..b)}))
}

fn inlay_hint_request(
    docs: &Documents,
    code: &Code,
    params: &Value,
) -> Result<Value, (i32, &'static str)> {
    let uri = params["textDocument"]["uri"]
        .as_str()
        .filter(|uri| !uri.is_empty() && uri.len() <= MAX_URI_BYTES)
        .ok_or(INVALID_INLAY_RANGE)?;
    let range = &params["range"];
    let start = format_position(&range["start"]).ok_or(INVALID_INLAY_RANGE)?;
    let end = format_position(&range["end"]).ok_or(INVALID_INLAY_RANGE)?;
    if start > end {
        return Err(INVALID_INLAY_RANGE);
    }
    let Some(open) = docs.get(uri) else {
        return Ok(json!([]));
    };
    let Some(document) = &open.document else {
        return Ok(json!([]));
    };
    let text = document.text();
    if text.len() > LIVE {
        return Ok(json!([]));
    }
    let a = strict_format_offset(text, start).ok_or(INVALID_INLAY_RANGE)?;
    let b = strict_format_offset(text, end).ok_or(INVALID_INLAY_RANGE)?;
    if a > b {
        return Err(INVALID_INLAY_RANGE);
    }
    // Exactly the synchronized URI and buffer, never index/disk/refresh.
    // A stale or unsupported analysis is an empty result, not inference.
    if open.stale
        || !matches!(
            open.lang,
            Lang::Rust | Lang::JS | Lang::Go | Lang::Java | Lang::Kotlin
        )
        || a == b
    {
        return Ok(json!([]));
    }
    let Some(source) = code
        .source(uri)
        .filter(|source| document.matches_text(&source.text))
    else {
        return Ok(json!([]));
    };
    Ok(json!(code::inlay_hints::encode(source, a..b)))
}

fn code_action_request(
    docs: &Documents,
    code: &Code,
    params: &Value,
    quickfix: bool,
    extract: bool,
) -> Result<Value, (i32, &'static str)> {
    let uri = params["textDocument"]["uri"]
        .as_str()
        .filter(|uri| !uri.is_empty() && uri.len() <= MAX_URI_BYTES)
        .ok_or((-32602, "Expected textDocument.uri"))?;
    let Some(open) = docs.get(uri) else {
        return Ok(json!([]));
    };
    let Some(document) = &open.document else {
        return Ok(json!([]));
    };
    // Exactly the synchronized, immutable open buffer. No index refresh,
    // closed-file access or edit proposal for an unavailable snapshot.
    if open.stale
        || !(quickfix && open.lang == Lang::Json || extract && open.lang == Lang::Python)
        || open.bytes() > code::quickfix::MAX_BYTES
        || !document.diagnostics().is_empty()
    {
        return Ok(json!([]));
    }
    let Some(source) = code.source(uri).filter(|s| document.matches_text(&s.text)) else {
        return Ok(json!([]));
    };
    match open.lang {
        Lang::Json if quickfix => code::quickfix::actions(source, open.version, params),
        Lang::Python if extract => code::refactor::actions(source, open.version, params),
        _ => Ok(json!([])),
    }
}

/// `code` is None if only regular expressions are wanted.
fn notify(
    docs: &mut Documents,
    code: &mut Option<Code>,
    method: &str,
    params: &mut Value,
    pull_diagnostics: bool,
) -> Option<Value> {
    let raw_uri = params["textDocument"]["uri"].as_str()?;
    if raw_uri.len() > MAX_URI_BYTES {
        if matches!(method, "textDocument/didOpen" | "textDocument/didChange") {
            if let Some(code) = code {
                code.shared.lock().truncated = true;
            }
        }
        return None;
    }
    let uri = raw_uri.to_owned();
    if matches!(method, "textDocument/didOpen" | "textDocument/didClose") {
        if let Some(code) = code.as_mut() {
            code.manifest_lifecycle(&uri, method == "textDocument/didOpen");
        }
    }
    let version = params["textDocument"]["version"].as_i64();
    let retained = docs.values().map(OpenDocument::bytes).sum::<usize>();
    let prior = docs.get(&uri).map_or(0, OpenDocument::bytes);
    let limit = MAX_OPEN_BYTES
        .saturating_sub(retained.saturating_sub(prior))
        .min(document::MAX_BYTES);
    match method {
        "textDocument/didOpen" => {
            let version = version?;
            // LSP requires a stable URI for a live document. Reject a second
            // spelling of the same canonical file, rather than replacing the
            // first buffer's indexed source with different text.
            if docs
                .keys()
                .any(|other| other != &uri && possible_document_alias(other, &uri))
            {
                // A case-variant alias can be a distinct physical file in a
                // case-sensitive directory. Never merge its live buffer.
                if cfg!(windows)
                    && docs.keys().any(|o| {
                        o != &uri && possible_document_alias(o, &uri) && key(o) != key(&uri)
                    })
                {
                    if let Some(code) = code {
                        code.shared.lock().truncated = true;
                    }
                }
                return None;
            }
            if docs.get(&uri).is_some_and(|old| version <= old.version) {
                return None;
            }
            let item = &mut params["textDocument"];
            if let Some(lang) = Lang::parse(item["languageId"].as_str()?) {
                if !docs.contains_key(&uri) && docs.len() >= MAX_OPEN_DOCUMENTS {
                    // An untracked live file might contain references. Keep
                    // the index bounded and refuse cross-file edits for this
                    // session rather than accumulating rejected URI markers.
                    if let Some(code) = code {
                        code.shared.lock().truncated = true;
                    }
                    return (!pull_diagnostics).then(||
                        json!({"jsonrpc":"2.0","method":"textDocument/publishDiagnostics",
                        "params":{"uri":uri,"version":version,"diagnostics":[unavailable_diagnostic()]}})
                    );
                }
                let Value::String(text) = item.get_mut("text")?.take() else {
                    return None;
                };
                let document = (text.len() <= limit).then(|| Document::new(lang, text));
                docs.insert(
                    uri.clone(),
                    OpenDocument {
                        lang,
                        version,
                        stale: true,
                        document,
                    },
                );
            } else {
                docs.remove(&uri);
                if let Some(code) = code {
                    code.close(&uri);
                }
            }
        }
        "textDocument/didChange" => {
            let open = docs.get_mut(&uri)?;
            let version = version?;
            if version <= open.version {
                return None;
            }
            let updated = match params
                .get_mut("contentChanges")
                .and_then(Value::as_array_mut)
            {
                Some(changes) if changes.first().is_some_and(|c| c["range"].is_null()) => {
                    // Only a full replacement can restore an unavailable
                    // document. Never allocate beyond aggregate text budget.
                    if let Some(Value::String(text)) = changes[0].get_mut("text").map(Value::take) {
                        if text.len() <= limit {
                            let mut doc = Document::new(open.lang, text);
                            if changes.len() == 1 || doc.change_limited(&changes[1..], limit) {
                                open.document = Some(doc);
                                true
                            } else {
                                false
                            }
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                }
                Some(changes) => open
                    .document
                    .as_mut()
                    .is_some_and(|doc| doc.change_limited(changes, limit)),
                None => false,
            };
            if !updated {
                open.document = None;
            }
            open.version = version;
            open.stale = true;
        }
        "textDocument/didClose" => {
            let was_open = docs.remove(&uri).is_some();
            if let Some(code) = code.as_mut().filter(|_| was_open) {
                code.close(&uri);
            }
        }
        _ => return None,
    }
    // Keep document and declaration-index lifecycle identical in either
    // protocol mode. Pull-capable clients request diagnostics themselves.
    if let (Some(code), Some(open)) = (code.as_mut(), docs.get_mut(&uri)) {
        if open.document.is_some() && open.bytes() <= LIVE {
            refresh(code, &uri, open);
        } else if open.lang != Lang::Regex && (open.stale || open.document.is_none()) {
            code.invalidate(&uri);
        }
    }
    if pull_diagnostics {
        return None;
    }
    let mut payload = json!({"uri":uri});
    if let Some(v) = version {
        payload["version"] = v.into();
    }
    payload["diagnostics"] = document_diagnostics(docs, code.as_ref(), &uri, false).into();
    Some(json!({"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":payload}))
}

/// Diagnostics only from the currently stored, exact synchronized buffer.
/// No disk access, workspace refresh, or stale analysis fallback.
fn document_diagnostics(
    docs: &Documents,
    code: Option<&Code>,
    uri: &str,
    workspace_allowed: bool,
) -> Vec<Value> {
    let Some(open) = docs.get(uri) else {
        return Vec::new();
    };
    let Some(document) = &open.document else {
        return vec![unavailable_diagnostic()];
    };
    let mut items = document.diagnostics();
    if !open.stale && open.bytes() <= LIVE {
        if let Some(code) = code.filter(|c| {
            c.source(uri)
                .is_some_and(|s| document.matches_text(&s.text))
        }) {
            items.extend(code.diagnostics(uri, workspace_allowed));
        }
    }
    items
}

fn unavailable_diagnostic() -> Value {
    json!({"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},
        "severity":2,"source":"rx-lsp",
        "message":"解析上限または同期エラーが発生しました。ファイルを開き直してください"})
}

fn refresh(code: &mut Code, uri: &str, open: &mut OpenDocument) {
    if open.stale {
        if let Some(document) = &open.document {
            code.update_shared(uri, open.lang, document.shared_text());
        }
        open.stale = false;
    }
}

#[derive(PartialEq)]
enum State {
    Starting,
    Running,
    Shutdown,
}

/// Source files whose changes on disk matter to the index.
const WATCHED: &str = "**/*.{rs,js,mjs,cjs,jsx,ts,mts,cts,tsx,py,pyi,pyw,go,java,c,h,cc,cpp,cxx,hh,hpp,hxx,cs,php,rb,rake,gemspec,swift,kt,kts,sh,bash,lua,html,htm,css,scss,json,jsonc,json5}";

/// Folders to index, from the parameters of `initialize`.
fn roots(params: &Value) -> Vec<&str> {
    let folders = params["workspaceFolders"].as_array();
    let mut out: Vec<&str> = folders
        .into_iter()
        .flatten()
        .filter_map(|f| f["uri"].as_str())
        .collect();
    if out.is_empty() {
        out.extend(params["rootUri"].as_str());
    }
    out
}

fn register_root(code: &mut Code, uri: &str) {
    if let Some(path) = uri_to_path(uri) {
        code.shared.scan(path);
    } else {
        // An unsupported or malformed root is not an empty workspace.
        code.shared.lock().truncated = true;
    }
}

/// Notifications that concern the workspace rather than one open document.
fn workspace(code: &mut Code, method: &str, params: &Value) {
    match method {
        "workspace/didChangeWorkspaceFolders" => {
            for folder in params["event"]["removed"].as_array().into_iter().flatten() {
                if let Some(uri) = folder["uri"].as_str() {
                    code.shared.lock().forget_under(uri);
                }
            }
            for folder in params["event"]["added"].as_array().into_iter().flatten() {
                if let Some(uri) = folder["uri"].as_str() {
                    register_root(code, uri);
                } else {
                    code.shared.lock().truncated = true;
                }
            }
        }
        "workspace/didChangeWatchedFiles" => {
            for change in params["changes"].as_array().into_iter().flatten() {
                if let Some(uri) = change["uri"].as_str() {
                    code.shared.lock().refresh(uri, false);
                }
            }
        }
        _ => {}
    }
}

fn serve(regex_only: bool) -> io::Result<ExitCode> {
    let mut input = io::stdin().lock();
    let mut docs = Documents::new();
    let mut state = State::Starting;
    let mut code = (!regex_only).then(Code::default);
    let mut watch = false;
    let mut pull_diagnostics = false;
    let mut quickfix = false;
    let mut extract = false;
    let mut semantic_delta: Option<code::semantic_tokens::DeltaCache> = None;
    while let Some(body) = read_frame(&mut input)? {
        let Ok(mut m) = serde_json::from_slice::<Value>(&body) else {
            error(&Value::Null, -32700, "Parse error")?;
            continue;
        };
        drop(body);
        let mut params = m.get_mut("params").map(Value::take).unwrap_or_default();
        let id = &m["id"];
        if m["jsonrpc"] != "2.0" || !(id.is_null() || id.is_i64() || id.is_string()) {
            error(&Value::Null, -32600, "Invalid request")?;
            continue;
        }
        let Some(method) = m["method"].as_str() else {
            if m.get("result").is_none() && m.get("error").is_none() {
                error(id, -32600, "Missing method")?;
            }
            continue;
        };
        if m.get("id").is_none() {
            if method == "exit" {
                return Ok(if state == State::Shutdown {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::FAILURE
                });
            }
            if state == State::Running {
                if let Some(code) = &mut code {
                    if method == "initialized" && watch {
                        send(json!({
                            "jsonrpc":"2.0","id":"rx-lsp-watch","method":"client/registerCapability",
                            "params":{"registrations":[{
                                "id":"rx-lsp-watch","method":"workspace/didChangeWatchedFiles",
                                "registerOptions":{"watchers":[{"globPattern":WATCHED}]}
                            }]}
                        }))?;
                    }
                    workspace(code, method, &params);
                }
                if matches!(method, "textDocument/didOpen" | "textDocument/didClose") {
                    if let (Some(cache), Some(uri)) = (
                        semantic_delta.as_mut(),
                        params["textDocument"]["uri"].as_str(),
                    ) {
                        cache.forget(uri);
                    }
                }
                if let Some(message) =
                    notify(&mut docs, &mut code, method, &mut params, pull_diagnostics)
                {
                    send(message)?;
                }
            }
            continue;
        }
        if state == State::Shutdown {
            error(id, -32600, "Server shut down")?;
            continue;
        }
        if state == State::Starting && method != "initialize" {
            error(id, -32002, "Server not initialized")?;
            continue;
        }
        if params["textDocument"]["uri"]
            .as_str()
            .is_some_and(|u| u.len() > MAX_URI_BYTES)
        {
            error(id, -32602, "Document URI exceeds byte limit")?;
            continue;
        }
        let result = match method {
            "initialize" if state == State::Starting => {
                state = State::Running;
                pull_diagnostics = params["capabilities"]["textDocument"]["diagnostic"].is_object();
                let mut capabilities = match &mut code {
                    Some(code) => {
                        let client = &params["capabilities"];
                        code.flat_symbols = client["textDocument"]["documentSymbol"]
                            ["hierarchicalDocumentSymbolSupport"]
                            != true;
                        code.completion_insert_replace = client["textDocument"]["completion"]
                            ["completionItem"]["insertReplaceSupport"]
                            == true;
                        code.signature_label_offsets = client["textDocument"]["signatureHelp"]
                            ["signatureInformation"]["parameterInformation"]["labelOffsetSupport"]
                            == true;
                        watch = client["workspace"]["didChangeWatchedFiles"]["dynamicRegistration"]
                            == true;
                        if params["workspaceFolders"]
                            .as_array()
                            .is_some_and(|folders| {
                                folders.iter().any(|f| f["uri"].as_str().is_none())
                            })
                        {
                            code.shared.lock().truncated = true;
                        }
                        for uri in roots(&params) {
                            register_root(code, uri);
                        }
                        features::capabilities()
                    }
                    None => json!({
                        "textDocumentSync":{"openClose":true,"change":2},
                        "hoverProvider":true,"positionEncoding":"utf-16"
                    }),
                };
                if code.is_some()
                    && params["capabilities"]["textDocument"]["semanticTokens"]["requests"]["full"]
                        ["delta"]
                        == true
                {
                    semantic_delta = Some(code::semantic_tokens::DeltaCache::new());
                    capabilities["semanticTokensProvider"]["full"] = json!({"delta":true});
                }
                quickfix = code.is_some() && code::quickfix::supported(&params["capabilities"]);
                extract = code.is_some() && code::refactor::supported(&params["capabilities"]);
                let mut action_kinds = Vec::new();
                if quickfix {
                    action_kinds.push("quickfix");
                }
                if extract {
                    action_kinds.push("refactor.extract");
                }
                if !action_kinds.is_empty() {
                    capabilities["codeActionProvider"] =
                        json!({"codeActionKinds":action_kinds,"resolveProvider":false});
                }
                if pull_diagnostics {
                    capabilities["diagnosticProvider"] = json!({"identifier":"rx-lsp","interFileDependencies":!regex_only && WORKSPACE_SEMANTIC_SUPPORTED,"workspaceDiagnostics":false});
                }
                json!({
                    "capabilities":capabilities,
                    "serverInfo":{"name":"rx-lsp","version":env!("CARGO_PKG_VERSION")}
                })
            }
            "initialize" => {
                error(id, -32600, "Already initialized")?;
                continue;
            }
            "shutdown" => {
                state = State::Shutdown;
                Value::Null
            }
            "textDocument/hover" => {
                let pos = &params["position"];
                let uri = params["textDocument"]["uri"].as_str();
                let (Some(uri), Some(_), Some(_)) =
                    (uri, pos["line"].as_u64(), pos["character"].as_u64())
                else {
                    error(id, -32602, "Expected textDocument.uri and position")?;
                    continue;
                };
                let regex = docs
                    .get(uri)
                    .and_then(|d| d.document.as_ref())
                    .and_then(|d| d.hover(pos));
                match (&mut code, docs.get_mut(uri)) {
                    (Some(code), Some(_)) if regex.is_none() => {
                        for (uri, open) in &mut docs {
                            refresh(code, uri, open);
                        }
                        code.hover(&params).unwrap_or_default()
                    }
                    _ => regex.unwrap_or_default(),
                }
            }
            "textDocument/diagnostic" if pull_diagnostics => {
                let Some(uri) = params["textDocument"]["uri"]
                    .as_str()
                    .filter(|u| !u.is_empty())
                else {
                    error(id, -32602, "Expected textDocument.uri")?;
                    continue;
                };
                if !params["identifier"].is_null()
                    && params["identifier"].as_str() != Some("rx-lsp")
                    || !params["previousResultId"].is_null()
                        && !params["previousResultId"].is_string()
                {
                    error(
                        id,
                        -32602,
                        "Invalid diagnostic identifier or previousResultId",
                    )?;
                    continue;
                }
                // Always a complete report. This server never maintains or
                // returns result IDs, so no unsupported unchanged response.
                json!({"kind":"full","items":document_diagnostics(&docs, code.as_ref(), uri, true)})
            }
            "textDocument/semanticTokens/range" if code.is_some() => {
                match semantic_tokens_range_request(&docs, code.as_ref().unwrap(), &params) {
                    Ok(result) => result,
                    Err((number, message)) => {
                        error(id, number, message)?;
                        continue;
                    }
                }
            }
            "textDocument/semanticTokens/full" | "textDocument/semanticTokens/full/delta"
                if code.is_some()
                    && (method == "textDocument/semanticTokens/full"
                        || semantic_delta.is_some()) =>
            {
                let Some(uri) = params["textDocument"]["uri"]
                    .as_str()
                    .filter(|u| !u.is_empty())
                else {
                    error(id, -32602, "Expected textDocument.uri")?;
                    continue;
                };
                let previous_id = if method == "textDocument/semanticTokens/full/delta" {
                    let Some(previous) = params["previousResultId"]
                        .as_str()
                        .filter(|s| s.len() <= 256)
                    else {
                        error(id, -32602, "Expected previousResultId")?;
                        continue;
                    };
                    Some(previous)
                } else {
                    None
                };
                // Only the exact synchronized open buffer and its existing analysis.
                // Never refresh the workspace or run analysis for this request.
                let data = docs
                    .get(uri)
                    .filter(|open| !open.stale && open.bytes() <= LIVE)
                    .and_then(|open| open.document.as_ref())
                    .and_then(|doc| {
                        code.as_ref()?
                            .source(uri)
                            .filter(|s| doc.matches_text(&s.text))
                    })
                    .map(code::semantic_tokens::encode);
                match (semantic_delta.as_mut(), data) {
                    (Some(cache), Some(data)) => cache.result(uri, data, previous_id),
                    (Some(cache), None) => {
                        cache.forget(uri);
                        json!({"data":[]})
                    }
                    (None, data) => json!({"data":data.unwrap_or_default()}),
                }
            }
            "textDocument/inlayHint" if code.is_some() => {
                match inlay_hint_request(&docs, code.as_ref().unwrap(), &params) {
                    Ok(result) => result,
                    Err((number, message)) => {
                        error(id, number, message)?;
                        continue;
                    }
                }
            }
            "textDocument/codeAction" if code.is_some() => {
                if !quickfix && !extract {
                    json!([])
                } else {
                    match code_action_request(
                        &docs,
                        code.as_ref().unwrap(),
                        &params,
                        quickfix,
                        extract,
                    ) {
                        Ok(result) => result,
                        Err((number, message)) => {
                            error(id, number, message)?;
                            continue;
                        }
                    }
                }
            }
            "textDocument/formatting" | "textDocument/rangeFormatting" if code.is_some() => {
                let result = if method == "textDocument/rangeFormatting" {
                    range_formatting_request(&docs, &params)
                } else {
                    formatting_request(&docs, &params)
                };
                match result {
                    Ok(result) => result,
                    Err((number, message)) => {
                        error(id, number, message)?;
                        continue;
                    }
                }
            }
            _ => {
                let answer = code.as_mut().and_then(|code| {
                    for (uri, open) in &mut docs {
                        refresh(code, uri, open);
                    }
                    code.request(method, &params)
                });
                match answer {
                    Some(Ok(result)) => result,
                    Some(Err((number, message))) => {
                        error(id, number, &message)?;
                        continue;
                    }
                    None => {
                        error(id, -32601, "Method not found")?;
                        continue;
                    }
                }
            }
        };
        send(json!({"jsonrpc":"2.0","id":id,"result":result}))?;
    }
    Ok(ExitCode::SUCCESS)
}

/// Embedded stdio endpoint used by the RustCode worker process. The caller
/// must dispatch before initializing any GUI, updater, or user profile.
pub fn run_stdio() -> io::Result<ExitCode> {
    serve(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semantic_range_returns_whole_boundary_token_and_document_relative_delta() {
        let uri = "file:///rx-semantic-range-test.rs";
        let text = "fn alpha() {}\nfn beta() { let s = \"🌱\"; let value = true; }";
        let mut docs = Documents::new();
        docs.insert(
            uri.to_owned(),
            OpenDocument {
                lang: Lang::Rust,
                version: 1,
                stale: true,
                document: Some(Document::new(Lang::Rust, text.to_owned())),
            },
        );
        let mut code = Code::default();
        refresh(&mut code, uri, docs.get_mut(uri).unwrap());
        let req = |line, a, b| json!({"textDocument":{"uri":uri},"range":{"start":{"line":line,"character":a},"end":{"line":line,"character":b}}});
        assert_eq!(
            semantic_tokens_range_request(&docs, &code, &req(0, 4, 5)).unwrap(),
            json!({"data":[0,3,5,8,1]})
        );
        assert_eq!(
            semantic_tokens_range_request(&docs, &code, &req(1, 4, 5)).unwrap(),
            json!({"data":[1,3,4,8,1]})
        );
        assert_eq!(
            semantic_tokens_range_request(&docs, &code, &req(1, 4, 4)).unwrap(),
            json!({"data":[]})
        );
        assert_eq!(
            semantic_tokens_range_request(&docs, &code, &req(1, 5, 4)),
            Err(INVALID_SEMANTIC_RANGE)
        );
        let inside_astral = "fn beta() { let s = \"".encode_utf16().count() + 1;
        assert_eq!(
            semantic_tokens_range_request(&docs, &code, &req(1, inside_astral, inside_astral + 1)),
            Err(INVALID_SEMANTIC_RANGE)
        );
        docs.get_mut(uri).unwrap().stale = true;
        assert_eq!(
            semantic_tokens_range_request(&docs, &code, &req(0, 4, 5)).unwrap(),
            json!({"data":[]})
        );
        docs.remove(uri);
        assert_eq!(
            semantic_tokens_range_request(&docs, &code, &req(0, 4, 5)).unwrap(),
            json!({"data":[]})
        );
        assert_eq!(
            features::capabilities()["semanticTokensProvider"]["range"],
            true
        );
    }

    #[test]
    fn refresh_reuses_exact_immutable_document_text() {
        use std::sync::Arc;
        let uri = "file:///rx-lsp-shared-refresh-test.rs";
        let before = "fn f() { let a = true; }";
        let after = "fn f() { let a = false; }";
        let mut open = OpenDocument {
            lang: Lang::Rust,
            version: 1,
            stale: true,
            document: Some(Document::new(Lang::Rust, before.to_owned())),
        };
        let mut code = Code::default();
        refresh(&mut code, uri, &mut open);
        let old = open.document.as_ref().unwrap().shared_text();
        assert!(Arc::ptr_eq(&old, &code.source(uri).unwrap().text));
        assert!(!open.stale);
        assert!(open.document.as_mut().unwrap().change_limited(
            &[json!({"range":{"start":{"line":0,"character":17},"end":{"line":0,"character":21}},"text":"false"})],
            document::MAX_BYTES,
        ));
        open.stale = true;
        open.version = 2;
        assert_eq!(code.source(uri).unwrap().text.as_str(), before);
        refresh(&mut code, uri, &mut open);
        let new = open.document.as_ref().unwrap().shared_text();
        assert!(Arc::ptr_eq(&new, &code.source(uri).unwrap().text));
        assert!(!Arc::ptr_eq(&old, &new));
        assert_eq!(old.as_str(), before);
        assert_eq!(new.as_str(), after);
        code.close(uri);
        assert!(code.source(uri).is_none());
        assert_eq!(new.as_str(), after);
    }
    #[test]
    fn inlay_request_exact_utf16_and_synchronized_document_only() {
        let uri = "file:///rx-inlay-request-test.rs";
        let text = "fn f(){\r\nlet c='😀'; let b=true;\r\n}";
        let mut docs = Documents::new();
        docs.insert(
            uri.to_owned(),
            OpenDocument {
                lang: Lang::Rust,
                version: 1,
                stale: false,
                document: Some(Document::new(Lang::Rust, text.to_owned())),
            },
        );
        let mut code = Code::default();
        code.update(uri, Lang::Rust, text.to_owned());
        let request = |a: u64, b: u64| {
            json!({"textDocument":{"uri":uri},"range":{
                "start":{"line":1,"character":a},"end":{"line":1,"character":b}
            }})
        };
        let full = inlay_hint_request(&docs, &code, &request(0, 23)).unwrap();
        assert_eq!(full.as_array().unwrap().len(), 2, "{full:?}");
        assert_eq!(
            full[0],
            json!({"position":{"line":1,"character":5},"label":": char","kind":1})
        );
        assert_eq!(
            full[1],
            json!({"position":{"line":1,"character":17},"label":": bool","kind":1})
        );
        assert_eq!(
            inlay_hint_request(&docs, &code, &request(5, 6)).unwrap(),
            json!([full[0].clone()])
        );
        assert_eq!(
            inlay_hint_request(&docs, &code, &request(0, 5)).unwrap(),
            json!([])
        );
        assert_eq!(
            inlay_hint_request(&docs, &code, &request(5, 5)).unwrap(),
            json!([])
        );
        for invalid in [
            request(8, 23),
            request(0, 24),
            request(5, 4),
            request(u64::MAX, u64::MAX),
        ] {
            assert_eq!(
                inlay_hint_request(&docs, &code, &invalid),
                Err(INVALID_INLAY_RANGE)
            );
        }
        for invalid in [
            json!({"textDocument":{"uri":uri}}),
            json!({"textDocument":{"uri":""},"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}}}),
            json!({"textDocument":{"uri":uri},"range":{"start":{"line":-1,"character":0},"end":{"line":1,"character":0}}}),
            json!({"textDocument":{"uri":uri},"range":{"start":{"line":1,"character":0},"end":{"line":9,"character":0}}}),
        ] {
            assert_eq!(
                inlay_hint_request(&docs, &code, &invalid),
                Err(INVALID_INLAY_RANGE)
            );
        }
        docs.get_mut(uri).unwrap().stale = true;
        assert_eq!(
            inlay_hint_request(&docs, &code, &request(0, 23)).unwrap(),
            json!([])
        );
        docs.get_mut(uri).unwrap().stale = false;
        code.update(uri, Lang::Rust, "fn f(){let z=false;}".to_owned());
        assert_eq!(
            inlay_hint_request(&docs, &code, &request(0, 23)).unwrap(),
            json!([])
        );
        code.update(uri, Lang::Rust, text.to_owned());
        docs.remove(uri);
        assert_eq!(
            inlay_hint_request(&docs, &code, &request(0, 23)).unwrap(),
            json!([])
        );
        assert_eq!(features::capabilities()["inlayHintProvider"], true);
    }

    #[test]
    fn formatting_full_range_uses_lsp_lines_and_utf16() {
        for (text, line, character) in [
            ("", 0, 0),
            ("🌱", 0, 2),
            ("日本\t🌱", 0, 5),
            ("a\r\n🌱", 1, 2),
            ("a\rb\n🌱", 2, 2),
            ("a\r\n", 1, 0),
            ("a\r", 1, 0),
            ("\n\r\n\r", 3, 0),
            ("a\n\t🌱b", 1, 4),
        ] {
            assert_eq!(
                format_end_position(text),
                json!({"line":line,"character":character})
            );
        }
    }

    #[test]
    fn formatting_final_newline_checks_count_lsp_line_breaks() {
        for good in ["", "x", "x\r\n", "x\n", "x\r"] {
            assert!(!has_extra_final_newline(good), "{good:?}");
        }
        for extra in ["x\r\n\r\n", "x\n \t\r", "x\n\n ", "\r\r"] {
            assert!(has_extra_final_newline(extra), "{extra:?}");
        }
    }

    #[test]
    fn framing_limits_and_extra_headers() {
        let mut frames = &b"content-length: 2\r\nContent-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\n{}"[..];
        assert_eq!(read_frame(&mut frames).unwrap().unwrap(), b"{}");
        assert!(read_frame(&mut frames).unwrap().is_none());
        for bad in [
            format!("Content-Length: {}\r\n\r\n", MAX_BODY + 1),
            format!(
                "X: {}\r\nContent-Length: 0\r\n\r\n",
                "x".repeat(MAX_HEADERS as usize)
            ),
            "Content-Length: 0\r\nContent-Length: 0\r\n\r\n".into(),
            "Content-Length: 2\r\n\r\n{".into(),
        ] {
            assert!(read_frame(&mut bad.as_bytes()).is_err());
        }
    }
}
