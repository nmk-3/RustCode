//! One explicit, versioned quick fix for a proven strict JSON object comma.
//! No commands, file access, automatic edits or index fallback.
use super::{
    index::{uri_to_path, Source},
    model::{Span, Tk},
    web::MISSING_COMMA_MESSAGE,
};
use crate::scan::Lang;
use serde_json::{json, Value};

pub const MAX_BYTES: usize = 64 * 1024;
const MAX_TOKENS: usize = 8192;
const MAX_CONTEXT_DIAGNOSTICS: usize = 64;
pub(super) const CODE: &str = "rx-lsp.json.objectMissingComma";
const INVALID_RANGE: (i32, &str) = (-32602, "Expected an exact UTF-16 code action range");

#[derive(Clone, Copy)]
pub(super) struct Candidate {
    pub issue: Span,
    insert: u32,
}

/// A literal quick fix must be supported, as must a versioned document edit.
/// Never fall back to unversioned changes or a server command.
pub fn supported(client: &Value) -> bool {
    client["workspace"]["workspaceEdit"]["documentChanges"] == true
        && client["textDocument"]["codeAction"]["codeActionLiteralSupport"]["codeActionKind"]
            ["valueSet"]
            .as_array()
            .is_some_and(|kinds| kinds.iter().any(|kind| kind == "quickfix"))
}

fn paired(s: &Source, at: usize, mate: usize) -> bool {
    let f = &s.file;
    f.mate.get(at) == Some(&(mate as u32))
        && f.mate.get(mate) == Some(&(at as u32))
        && matches!(
            (f.text(&s.text, at), f.text(&s.text, mate)),
            ("{", "}") | ("}", "{") | ("[", "]") | ("]", "[")
        )
}

/// Identify the innermost paired JSON container around the offending key.
/// Completed preceding subcontainers are skipped as units.
fn in_object(s: &Source, key: usize) -> bool {
    let f = &s.file;
    let mut at = key;
    while at > 0 {
        at -= 1;
        let mate = f.mate[at] as usize;
        match f.text(&s.text, at) {
            "}" | "]" => {
                if mate >= at || !paired(s, at, mate) {
                    return false;
                }
                at = mate;
            }
            "{" | "[" => {
                return mate > key && paired(s, at, mate) && f.text(&s.text, at) == "{";
            }
            _ => {}
        }
    }
    false
}

/// Cheap diagnostic identity and insertion witness. Strict whole-document
/// parse validation is deferred until a user requests a code action.
pub(super) fn candidate(s: &Source) -> Option<Candidate> {
    let f = &s.file;
    if f.lang != Lang::Json
        || s.text.len() > MAX_BYTES
        || f.tokens.len() > MAX_TOKENS
        || !f.comments.is_empty()
        || uri_to_path(&s.uri)?.extension()? != "json"
    {
        return None;
    }
    let [(issue, message)] = f.errors.as_slice() else {
        return None;
    };
    if message != MISSING_COMMA_MESSAGE {
        return None;
    }
    let key = f.tokens.partition_point(|t| t.start < issue.0);
    let tok = f.tokens.get(key)?;
    let colon = f.tokens.get(key + 1)?;
    let prior = f.tokens.get(key.checked_sub(1)?)?;
    let raw = f.text(&s.text, key);
    if tok.kind != Tk::Str
        || (tok.start, tok.end) != *issue
        || raw.len() < 2
        || !raw.starts_with('"')
        || !raw.ends_with('"')
        || colon.kind != Tk::Op
        || f.text(&s.text, key + 1) != ":"
        || !in_object(s, key)
    {
        return None;
    }
    let gap = s.text.get(prior.end as usize..tok.start as usize)?;
    if gap.is_empty()
        || !gap
            .bytes()
            .all(|c| matches!(c, b' ' | b'\t' | b'\r' | b'\n'))
    {
        return None;
    }
    let value_end = f.text(&s.text, key - 1);
    let complete_value = match prior.kind {
        Tk::Str => value_end.starts_with('"') || matches!(value_end, "true" | "false" | "null"),
        Tk::Number => true,
        Tk::Op => {
            matches!(value_end, "}" | "]")
                && (f.mate[key - 1] as usize) < key - 1
                && paired(s, key - 1, f.mate[key - 1] as usize)
        }
        _ => false,
    };
    complete_value.then_some(Candidate {
        issue: *issue,
        insert: prior.end,
    })
}

fn position(s: &Source, offset: u32) -> Value {
    let (line, character) = s.lines.position(&s.text, offset);
    json!({"line":line,"character":character})
}

fn range(s: &Source, span: Span) -> Value {
    json!({"start":position(s,span.0),"end":position(s,span.1)})
}

fn offset(s: &Source, pos: &Value) -> Option<u32> {
    s.lines
        .checked_offset(&s.text, pos["line"].as_u64()?, pos["character"].as_u64()?)
}

fn allows_quickfix(context: &Value) -> bool {
    match context.get("only") {
        None => true,
        Some(only) => only
            .as_array()
            .is_some_and(|kinds| kinds.iter().any(|kind| kind == "quickfix" || kind == "")),
    }
}

/// Return an edit proposal only after checking the current immutable source
/// and the client's exact diagnostic and selection; the document version
/// protects against edits made after the proposal is returned.
pub fn actions(s: &Source, version: i64, params: &Value) -> Result<Value, (i32, &'static str)> {
    let Some(c) = candidate(s) else {
        return Ok(json!([]));
    };
    let selection = &params["range"];
    let a = offset(s, &selection["start"]).ok_or(INVALID_RANGE)?;
    let b = offset(s, &selection["end"]).ok_or(INVALID_RANGE)?;
    if a > b {
        return Err(INVALID_RANGE);
    }
    let intersects = if a == b {
        c.issue.0 <= a && a <= c.issue.1
    } else {
        a < c.issue.1 && b > c.issue.0
    };
    let context = &params["context"];
    if !intersects || !allows_quickfix(context) {
        return Ok(json!([]));
    }
    let issue_range = range(s, c.issue);
    let Some(diagnostics) = context["diagnostics"]
        .as_array()
        .filter(|d| d.len() <= MAX_CONTEXT_DIAGNOSTICS)
    else {
        return Ok(json!([]));
    };
    if !diagnostics.iter().any(|d| {
        d["source"] == "rx-lsp"
            && d["code"] == CODE
            && d["message"] == MISSING_COMMA_MESSAGE
            && d["range"] == issue_range
    }) {
        return Ok(json!([]));
    }
    let Some(key) = s.text.get(c.issue.0 as usize..c.issue.1 as usize) else {
        return Ok(json!([]));
    };
    // The shared parser tolerates JSONC/JSON5. A strict JSON parse of the
    // whole buffer is essential here: the exact one-byte edit must be the
    // only change needed for a syntactically valid strict JSON document.
    if serde_json::from_str::<String>(key).is_err()
        || serde_json::from_str::<Value>(&s.text).is_ok()
        || !s.text.is_char_boundary(c.insert as usize)
    {
        return Ok(json!([]));
    }
    let mut corrected = s.text.as_str().to_owned();
    corrected.insert(c.insert as usize, ',');
    if serde_json::from_str::<Value>(&corrected).is_err() {
        return Ok(json!([]));
    }
    let edit_range = range(s, (c.insert, c.insert));
    Ok(json!([{
        "title":"Insert missing comma",
        "kind":"quickfix",
        "diagnostics":[{"range":issue_range,"source":"rx-lsp","severity":1,
            "code":CODE,"message":MISSING_COMMA_MESSAGE}],
        "edit":{"documentChanges":[{"textDocument":{"uri":s.uri,"version":version},
            "edits":[{"range":edit_range,"newText":","}]}]}
    }]))
}
