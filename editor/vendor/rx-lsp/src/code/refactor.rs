//! A bounded extract-variable proposal for a plain Python return expression.
//! No commands, execution, filesystem reads, index fallback or auto-apply.
use super::{
    index::{uri_to_path, Source},
    model::{File, Kind, ScopeKind, Span, Tk},
};
use crate::scan::Lang;
use serde_json::{json, Value};

const MAX_BYTES: usize = 64 * 1024;
const MAX_TOKENS: usize = 8192;
const MAX_EXPRESSION_TOKENS: usize = 128;
const MAX_FORMALS: usize = 32;
const MAX_DEPTH: usize = 16;
const MAX_TOP_LEVEL: usize = 32;
const NAME: &str = "extracted_value";
const KIND: &str = "refactor.extract";
const INVALID_RANGE: (i32, &str) = (-32602, "Expected an exact UTF-16 refactoring range");

pub fn supported(client: &Value) -> bool {
    client["workspace"]["workspaceEdit"]["documentChanges"] == true
        && client["textDocument"]["codeAction"]["codeActionLiteralSupport"]["codeActionKind"]
            ["valueSet"]
            .as_array()
            .is_some_and(|kinds| kinds.iter().any(|kind| kind == KIND))
}

fn allows_extract(context: &Value) -> bool {
    context["diagnostics"].as_array().is_some_and(Vec::is_empty)
        && match context.get("only") {
            None => true,
            Some(only) => only.as_array().is_some_and(|kinds| {
                kinds
                    .iter()
                    .any(|kind| kind == KIND || kind == "refactor" || kind == "")
            }),
        }
}

fn offset(s: &Source, pos: &Value) -> Option<u32> {
    s.lines
        .checked_offset(&s.text, pos["line"].as_u64()?, pos["character"].as_u64()?)
}

fn position(s: &Source, offset: u32) -> Value {
    let (line, character) = s.lines.position(&s.text, offset);
    json!({"line":line,"character":character})
}

fn range(s: &Source, span: Span) -> Value {
    json!({"start":position(s,span.0),"end":position(s,span.1)})
}

fn text(s: &Source, i: usize) -> &str {
    s.file.text(&s.text, i)
}

fn ordinary_name(s: &Source, i: usize) -> bool {
    let name = text(s, i);
    let mut bytes = name.bytes();
    s.file.tokens.get(i).is_some_and(|t| t.kind == Tk::Ident)
        && name.len() <= 128
        && name != "__debug__"
        && bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !super::keywords(Lang::Python).contains(&name)
}

fn gap(s: &Source, a: usize, b: usize) -> Option<&str> {
    s.text
        .get(s.file.tokens.get(a)?.end as usize..s.file.tokens.get(b)?.start as usize)
}

fn spaces(x: &str) -> bool {
    x.bytes().all(|b| b == b' ')
}

fn safe_file(f: &File) -> bool {
    f.lang == Lang::Python
        && f.tokens.len() <= MAX_TOKENS
        && f.errors.is_empty()
        && !f.rename_incomplete
        && !f.rename_member_incomplete
}

/// Only exact ordinary arithmetic over decimal integer atoms and the actual
/// plain formal names. Operators are not evaluated by the server. Adjacent
/// atoms, calls, attributes, strings, walrus expressions, indexing, unary and
/// dynamic syntax outside this small grammar are not inferred.
fn expression(s: &Source, lo: usize, hi: usize, formals: &[&str], require_operator: bool) -> bool {
    if hi <= lo || hi - lo > MAX_EXPRESSION_TOKENS {
        return false;
    }
    let mut depth = 0usize;
    let mut operand = true;
    let mut operator = false;
    for i in lo..hi {
        if i > lo && !gap(s, i - 1, i).is_some_and(spaces) {
            return false;
        }
        let tok = text(s, i);
        match tok {
            "(" if operand => {
                let mate = s.file.mate[i] as usize;
                if depth >= MAX_DEPTH
                    || mate <= i
                    || mate >= hi
                    || s.file.mate.get(mate) != Some(&(i as u32))
                    || text(s, mate) != ")"
                {
                    return false;
                }
                depth += 1;
            }
            ")" if !operand && depth > 0 => {
                depth -= 1;
            }
            "+" | "-" | "*" | "/" | "//" | "%" | "**" if !operand => {
                operator = true;
                operand = true;
            }
            _ if operand => {
                let decimal = s.file.tokens[i].kind == Tk::Number
                    && !tok.is_empty()
                    && tok.len() <= 32
                    && tok.bytes().all(|b| b.is_ascii_digit())
                    && (tok == "0" || !tok.starts_with('0'));
                if !(decimal || ordinary_name(s, i) && formals.contains(&tok)) {
                    return false;
                }
                operand = false;
            }
            _ => return false,
        }
    }
    depth == 0 && !operand && (!require_operator || operator)
}

struct Extraction {
    target: Span,
    replacement: String,
}

/// Reconstruct only an exact top-level undecorated def followed immediately
/// by one physical return line. Its symbols and scope are checked too, but
/// the heuristic parser alone does not certify this grammar.
fn plain_return(s: &Source, selection: Span, require_operator: bool) -> Option<Extraction> {
    let f = &s.file;
    if selection.0 >= selection.1 {
        return None;
    }
    let lo = f.tokens.partition_point(|t| t.start < selection.0);
    let hi = f.tokens.partition_point(|t| t.end <= selection.1);
    if hi <= lo
        || f.tokens.get(lo)?.start != selection.0
        || f.tokens.get(hi - 1)?.end != selection.1
    {
        return None;
    }
    let ret = lo.checked_sub(1)?;
    if text(s, ret) != "return" || !gap(s, ret, lo).is_some_and(|g| !g.is_empty() && spaces(g)) {
        return None;
    }
    let ret_token = f.tokens[ret];
    let function = f.symbols.iter().find(|symbol| {
        symbol.kind == Kind::Function
            && symbol.scope == 0
            && symbol.container.is_empty()
            && symbol.full.0 == symbol.head.0
            && symbol.full.0 < ret_token.start
            && symbol.full.1 == selection.1
    })?;
    if f.named(&function.name).take(2).count() != 1
        || f.comments
            .iter()
            .any(|&(a, b)| a < selection.1 && b > function.full.0)
    {
        return None;
    }
    let begin = f.tokens.partition_point(|t| t.start < function.full.0);
    let name = begin + 1;
    let open = name + 1;
    let close = *f.mate.get(open)? as usize;
    let colon = close.checked_add(1)?;
    if text(s, begin) != "def"
        || f.tokens[begin].start != function.full.0
        || !ordinary_name(s, name)
        || f.tokens.get(name).map(|t| (t.start, t.end)) != Some(function.at)
        || text(s, open) != "("
        || close <= open
        || close >= ret
        || text(s, close) != ")"
        || f.mate.get(close) != Some(&(open as u32))
        || text(s, colon) != ":"
        || colon + 1 != ret
        || function.args != Some((f.tokens[open].end, f.tokens[close].start))
        || !gap(s, begin, name).is_some_and(|g| !g.is_empty() && spaces(g))
        || !(begin..colon).all(|i| gap(s, i, i + 1).is_some_and(spaces))
    {
        return None;
    }
    // The physical line starts exactly with def. No preceding inline
    // statement, nesting, escaped line continuation or tab indentation.
    if function.full.0 > 0 && s.text.as_bytes().get(function.full.0 as usize - 1) != Some(&b'\n') {
        return None;
    }
    let (head_end, indent) = gap(s, colon, ret)?.split_once('\n')?;
    let newline = if let Some(prefix) = head_end.strip_suffix('\r') {
        if !spaces(prefix) {
            return None;
        }
        "\r\n"
    } else {
        if !spaces(head_end) {
            return None;
        }
        "\n"
    };
    if indent.is_empty() || indent.len() > 16 || !spaces(indent) {
        return None;
    }
    let tail = s.text.get(selection.1 as usize..)?;
    let line_end = tail.find('\n').unwrap_or(tail.len());
    let trailing = &tail[..line_end];
    let trailing = if line_end < tail.len() {
        if let Some(prefix) = trailing.strip_suffix('\r') {
            if newline != "\r\n" {
                return None;
            }
            prefix
        } else {
            if newline != "\n" {
                return None;
            }
            trailing
        }
    } else {
        trailing
    };
    if !spaces(trailing) {
        return None;
    }

    // A complete raw formal list, no annotations/defaults/star separators,
    // keyword-only or tuple forms. Every name also has a parameter symbol
    // in this exact function scope, rather than a global-name guess.
    let scope = f.scope_at(ret_token.start);
    let body = f.scopes.get(scope as usize)?;
    if body.kind != ScopeKind::Function || body.parent != 0 {
        return None;
    }
    let mut formals = Vec::new();
    let mut i = open + 1;
    while i < close {
        let formal = text(s, i);
        let declared = f.declaration(i)?;
        if formals.len() >= MAX_FORMALS
            || !ordinary_name(s, i)
            || formals.contains(&formal)
            || f.symbols[declared].kind != Kind::Parameter
            || f.symbols[declared].scope != scope
        {
            return None;
        }
        formals.push(formal);
        i += 1;
        if i == close {
            break;
        }
        if text(s, i) != "," || i + 1 == close {
            return None;
        }
        i += 1;
    }
    if !expression(s, lo, hi, &formals, require_operator) {
        return None;
    }
    let expr = s.text.get(selection.0 as usize..selection.1 as usize)?;
    Some(Extraction {
        target: (ret_token.start, selection.1),
        replacement: format!("{NAME} = {expr}{newline}{indent}return {NAME}"),
    })
}

/// Exact non-code gaps. In particular a skipped backslash continuation,
/// unusual whitespace or unknown encoding cookie is not accepted as blank
/// space. A cookie could change the meaning of file bytes at compile time.
fn blank_or_comment_lines(gap: &str) -> bool {
    gap.split_inclusive('\n').all(|line| {
        let body = if let Some(body) = line.strip_suffix('\n') {
            body.strip_suffix('\r').unwrap_or(body)
        } else {
            line
        };
        let body = body.trim_start_matches([' ', '\t']);
        !body.contains('\r')
            && (body.is_empty()
                || body.starts_with('#') && !body.contains("coding:") && !body.contains("coding="))
    })
}

/// An ordinary unrelated global binding is allowed, but only a plain
/// identifier = integer expression on a single physical line. This is not
/// a general statement parser and no globals are inferred in the selection.
fn plain_global(s: &Source, at: usize) -> Option<usize> {
    let f = &s.file;
    if !ordinary_name(s, at) || text(s, at + 1) != "=" {
        return None;
    }
    let declared = f.declaration(at)?;
    let symbol = &f.symbols[declared];
    if symbol.scope != 0
        || !matches!(symbol.kind, Kind::Variable | Kind::Constant)
        || !gap(s, at, at + 1).is_some_and(spaces)
        || !gap(s, at + 1, at + 2).is_some_and(spaces)
    {
        return None;
    }
    let start = f.tokens[at].start as usize;
    let line_end = start
        + s.text
            .get(start..)?
            .find('\n')
            .unwrap_or(s.text.len() - start);
    let end = f.tokens.partition_point(|t| t.end as usize <= line_end);
    expression(s, at + 2, end, &[], false).then_some(end)
}

/// Require the entire input to fit a deliberately small raw grammar:
/// independent top-level plain functions and simple integer bindings.
/// This is stronger than trusting the heuristic parser's lack of errors:
/// unrelated incomplete syntax or a prior escaped continuation declines.
/// More complex otherwise valid files are outside this first refactoring.
fn extraction(s: &Source, selection: Span) -> Option<Extraction> {
    let f = &s.file;
    if !safe_file(f)
        || s.text.contains(NAME)
        || s.text.contains(['\x0c', '\0'])
        || selection.0 >= selection.1
    {
        return None;
    }
    let mut at = 0usize;
    let mut previous = 0usize;
    let mut seen = 0usize;
    let mut selected = None;
    while at < f.tokens.len() {
        seen += 1;
        let start = f.tokens[at].start as usize;
        if seen > MAX_TOP_LEVEL
            || !blank_or_comment_lines(s.text.get(previous..start)?)
            || start > 0 && s.text.as_bytes().get(start - 1) != Some(&b'\n')
        {
            return None;
        }
        let end = if text(s, at) == "def" {
            let symbol = &f.symbols[f.declaration(at + 1)?];
            let close = *f.mate.get(at + 2)? as usize;
            let expr = close.checked_add(3)?;
            let result = (f.tokens.get(expr)?.start, symbol.full.1);
            let end = f.tokens.partition_point(|t| t.end <= result.1);
            if end <= at || symbol.full.0 as usize != start || result.0 >= result.1 {
                return None;
            }
            let this_selection = result == selection;
            let proposal = plain_return(s, result, this_selection)?;
            if this_selection {
                if selected.is_some() {
                    return None;
                }
                selected = Some(proposal);
            }
            end
        } else {
            plain_global(s, at)?
        };
        if end <= at || end > f.tokens.len() {
            return None;
        }
        previous = f.tokens[end - 1].end as usize;
        at = end;
    }
    if !blank_or_comment_lines(s.text.get(previous..)?) {
        return None;
    }
    selected
}

pub fn actions(s: &Source, version: i64, params: &Value) -> Result<Value, (i32, &'static str)> {
    if s.file.lang != Lang::Python
        || s.text.len() > MAX_BYTES
        || uri_to_path(&s.uri).is_none_or(|p| p.extension().is_none_or(|ext| ext != "py"))
        || !allows_extract(&params["context"])
    {
        return Ok(json!([]));
    }
    let selection = &params["range"];
    let a = offset(s, &selection["start"]).ok_or(INVALID_RANGE)?;
    let b = offset(s, &selection["end"]).ok_or(INVALID_RANGE)?;
    if a > b {
        return Err(INVALID_RANGE);
    }
    let Some(proposal) = extraction(s, (a, b)) else {
        return Ok(json!([]));
    };
    // Parse the prospective whole buffer locally. The exact fresh binding
    // must be recognized as one local of this function. This is an extra
    // check, not a claim of full compiler-grade semantic equivalence.
    let mut edited = s.text.as_str().to_owned();
    edited.replace_range(
        proposal.target.0 as usize..proposal.target.1 as usize,
        &proposal.replacement,
    );
    let Some(parsed) = super::analyze(Lang::Python, &edited).filter(safe_file) else {
        return Ok(json!([]));
    };
    let mut names = parsed.named(NAME);
    let binding = names.next().map(|i| &parsed.symbols[i]);
    if names.next().is_some()
        || !binding.is_some_and(|sym| {
            sym.kind == Kind::Variable
                && sym.at == (proposal.target.0, proposal.target.0 + NAME.len() as u32)
                && parsed
                    .scopes
                    .get(sym.scope as usize)
                    .is_some_and(|scope| scope.kind == ScopeKind::Function && scope.parent == 0)
        })
    {
        return Ok(json!([]));
    }
    Ok(json!([{
        "title":"Extract return expression to local variable",
        "kind":KIND,
        "edit":{"documentChanges":[{"textDocument":{"uri":s.uri,"version":version},
            "edits":[{"range":range(s,proposal.target),"newText":proposal.replacement}]}]}
    }]))
}
