mod check;
mod code;
mod decode;
mod document;
mod hover;
mod markup;
mod scan;
mod syntax;

use code::{
    features::{self, Code},
    index::{key, possible_document_alias, uri_to_path, MAX_URI_BYTES},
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

/// `code` is None if only regular expressions are wanted.
fn notify(
    docs: &mut Documents,
    code: &mut Option<Code>,
    method: &str,
    params: &mut Value,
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
                    return Some(
                        json!({"jsonrpc":"2.0","method":"textDocument/publishDiagnostics",
                        "params":{"uri":uri,"version":version,"diagnostics":[unavailable_diagnostic()]}}),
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
    let mut payload = json!({"uri":uri});
    if let Some(v) = version {
        payload["version"] = v.into();
    }
    let mut diagnostics = Vec::new();
    if let Some(open) = docs.get_mut(&uri) {
        if let Some(document) = &open.document {
            diagnostics = document.diagnostics();
            let live = document.text().len() <= LIVE;
            if let Some(code) = code {
                if live {
                    refresh(code, &uri, open);
                    diagnostics.extend(code.diagnostics(&uri));
                } else if open.stale && open.lang != Lang::Regex {
                    code.invalidate(&uri);
                }
            }
        } else {
            diagnostics.push(unavailable_diagnostic());
            if let Some(code) = code {
                if open.lang != Lang::Regex {
                    code.invalidate(&uri);
                }
            }
        }
    }
    payload["diagnostics"] = diagnostics.into();
    let mut message = json!({"jsonrpc":"2.0","method":"textDocument/publishDiagnostics"});
    message["params"] = payload;
    Some(message)
}

fn unavailable_diagnostic() -> Value {
    json!({"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},
        "severity":2,"source":"rx-lsp",
        "message":"解析上限または同期エラーが発生しました。ファイルを開き直してください"})
}

fn refresh(code: &mut Code, uri: &str, open: &mut OpenDocument) {
    if open.stale {
        if let Some(document) = &open.document {
            code.update(uri, open.lang, document.text().to_owned());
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
                if let Some(message) = notify(&mut docs, &mut code, method, &mut params) {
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
                let capabilities = match &mut code {
                    Some(code) => {
                        let client = &params["capabilities"];
                        code.flat_symbols = client["textDocument"]["documentSymbol"]
                            ["hierarchicalDocumentSymbolSupport"]
                            != true;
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
