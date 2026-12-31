//! Read-only, exact local primitive type hints. No general inference,
//! workspace lookup, source refresh or insertion edits.
use super::{
    index::{uri_to_path, Source},
    model::{Kind, ScopeKind, Tk, NONE},
};
use crate::scan::Lang;
use serde_json::{json, Value};
use std::{collections::HashMap, ops::Range};

#[path = "parameter_hints.rs"]
mod parameter_hints;

const MAX_TEXT: usize = 256 * 1024;
const MAX_TOKENS: usize = 32 * 1024;
const MAX_HINTS: usize = 128;

fn numeric_type(text: &str) -> Option<&'static str> {
    // Decimal positive integer values, explicit suffix and checked range.
    // Pointer width may be unknown; accept only values representable even
    // on a 16-bit usize/isize target. No separator/radix/signed-expression
    // inference is attempted.
    for (suffix, max) in [
        ("u8", u8::MAX as u128),
        ("u16", u16::MAX as u128),
        ("u32", u32::MAX as u128),
        ("u64", u64::MAX as u128),
        ("u128", u128::MAX),
        ("usize", u16::MAX as u128),
        ("i8", i8::MAX as u128),
        ("i16", i16::MAX as u128),
        ("i32", i32::MAX as u128),
        ("i64", i64::MAX as u128),
        ("i128", i128::MAX as u128),
        ("isize", i16::MAX as u128),
    ] {
        if let Some(digits) = text.strip_suffix(suffix) {
            return (!digits.is_empty()
                && digits.bytes().all(|b| b.is_ascii_digit())
                && digits.parse::<u128>().ok()? <= max)
                .then_some(suffix);
        }
    }
    // Explicit float suffix, simple decimal spelling only, and a finite
    // value at the actual declared width (not a default f64 assumption).
    let decimal = |text: &str| {
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        digits(text)
            || text
                .split_once('.')
                .is_some_and(|(a, b)| digits(a) && digits(b))
    };
    if let Some(body) = text.strip_suffix("f32") {
        return (decimal(body) && body.parse::<f32>().ok()?.is_finite()).then_some("f32");
    }
    if let Some(body) = text.strip_suffix("f64") {
        return (decimal(body) && body.parse::<f64>().ok()?.is_finite()).then_some("f64");
    }
    None
}

fn rust_literal_type(source: &Source, i: usize) -> Option<&'static str> {
    let token = source.file.tokens.get(i)?;
    let text = source.file.text(&source.text, i);
    match token.kind {
        Tk::Ident if matches!(text, "true" | "false") => Some("bool"),
        Tk::Number => numeric_type(text),
        Tk::Str => {
            let inner = text.strip_prefix('\'')?.strip_suffix('\'')?;
            let mut chars = inner.chars();
            let c = chars.next()?;
            (chars.next().is_none() && !c.is_control() && !matches!(c, '\\' | '\''))
                .then_some("char")
        }
        _ => None,
    }
}

/// A complete borrow of one intrinsic literal retains its explicitly known
/// referent type. The lifetime is intentionally elided; no place, deref,
/// coercion target or unsuffixed numeric inference is attempted.
fn rust_literal_reference_type(source: &Source, start: usize) -> Option<&'static str> {
    let file = &source.file;
    let text = &source.text;
    if file.text(text, start) != "&" {
        return None;
    }
    let mutable = file.text(text, start + 1) == "mut";
    let value = start + 1 + usize::from(mutable);
    if file.text(text, value + 1) != ";" {
        return None;
    }
    let ty = rust_literal_type(source, value)?;
    if file.named(ty).next().is_some() {
        return None;
    }
    let (shared, exclusive) = match ty {
        "bool" => ("&bool", "&mut bool"),
        "char" => ("&char", "&mut char"),
        "u8" => ("&u8", "&mut u8"),
        "u16" => ("&u16", "&mut u16"),
        "u32" => ("&u32", "&mut u32"),
        "u64" => ("&u64", "&mut u64"),
        "u128" => ("&u128", "&mut u128"),
        "usize" => ("&usize", "&mut usize"),
        "i8" => ("&i8", "&mut i8"),
        "i16" => ("&i16", "&mut i16"),
        "i32" => ("&i32", "&mut i32"),
        "i64" => ("&i64", "&mut i64"),
        "i128" => ("&i128", "&mut i128"),
        "isize" => ("&isize", "&mut isize"),
        "f32" => ("&f32", "&mut f32"),
        "f64" => ("&f64", "&mut f64"),
        _ => return None,
    };
    Some(if mutable { exclusive } else { shared })
}

/// Lang::JS is shared by TypeScript and JavaScript. Only an actual ordinary
/// TypeScript document path is positive evidence for these widened hints,
/// not the shared parser language or a guessed editor filename.
fn typescript(source: &Source) -> bool {
    if source.file.lang != Lang::JS {
        return false;
    }
    let Some(path) = uri_to_path(&source.uri) else {
        return false;
    };
    let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    matches!(
        path.extension().and_then(|s| s.to_str()),
        Some("ts" | "mts" | "cts")
    ) && ![".d.ts", ".d.mts", ".d.cts"]
        .iter()
        .any(|ext| lower.ends_with(*ext))
}

fn ts_literal_type(source: &Source, i: usize) -> Option<&'static str> {
    let token = source.file.tokens.get(i)?;
    let text = source.file.text(&source.text, i);
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let integer = |s: &str| digits(s) && (s.len() == 1 || !s.starts_with('0'));
    match token.kind {
        Tk::Ident if matches!(text, "true" | "false") => Some("boolean"),
        Tk::Number => {
            if let Some(body) = text.strip_suffix('n') {
                // Plain decimal bigint literal, not a target-availability
                // claim (TS may separately diagnose an older emit target).
                return integer(body).then_some("bigint");
            }
            ((integer(text)
                || text
                    .split_once('.')
                    .is_some_and(|(a, b)| integer(a) && digits(b)))
                && text.parse::<f64>().ok()?.is_finite())
            .then_some("number")
        }
        Tk::Str => {
            let quote = text.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
            let body = text.strip_prefix(quote)?.strip_suffix(quote)?;
            (!body.chars().any(|c| {
                c.is_control() || matches!(c, '\\' | '\u{2028}' | '\u{2029}') || c == quote
            }))
            .then_some("string")
        }
        _ => None,
    }
}

fn function_context(source: &Source, start: u32) -> bool {
    let mut scope = start;
    for _ in 0..128 {
        let Some(s) = source.file.scopes.get(scope as usize) else {
            return false;
        };
        match s.kind {
            ScopeKind::Function => return true,
            ScopeKind::Block => {}
            _ => return false,
        }
        if s.parent == NONE || s.parent == scope {
            return false;
        }
        scope = s.parent;
    }
    false
}

/// Shared declaration provenance for existing and exact generic hints.
fn binding_initializer(source: &Source, i: usize) -> Option<(usize, usize)> {
    let file = &source.file;
    let text = &source.text;
    // A complete direct ordinary statement, not a pattern, annotation,
    // ref binding, let-else, ambiguous expression, or macro token. A plain
    // Rust mut binding still has the same statically fixed initializer type.
    if i == 0 || !matches!(file.text(text, i - 1), "{" | ";" | "}") || file.text(text, i) != "let" {
        return None;
    }
    let name_at = i + 1 + usize::from(file.lang == Lang::Rust && file.text(text, i + 1) == "mut");
    if file.text(text, name_at + 1) != "=" {
        return None;
    }
    let init = name_at + 2;
    let name = file.tokens.get(name_at)?;
    let word = file.text(text, name_at);
    let mut bytes = word.bytes();
    if name.kind != Tk::Ident
        || !bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        || !bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        || word == "_"
        || super::keywords(file.lang).contains(&word)
    {
        return None;
    }
    let symbol = &file.symbols[file.declaration(name_at)?];
    if symbol.kind != Kind::Variable
        || symbol.at != (name.start, name.end)
        || symbol.name.as_ref() != word
        || symbol.rename_unsafe
        || symbol.import.is_some()
        || !function_context(source, symbol.scope)
    {
        return None;
    }
    let at = name.end as usize;
    if at > text.len()
        || !text.is_char_boundary(at)
        || text.get(name.start.saturating_sub(2) as usize..name.start as usize) == Some("r#")
    {
        return None;
    }
    Some((at, init))
}

fn binding<'a>(
    source: &'a Source,
    i: usize,
    rust_calls: bool,
    ts_returns: &HashMap<usize, &'static str>,
    nominal_hints: &HashMap<usize, &'a str>,
) -> Option<(usize, &'a str)> {
    let file = &source.file;
    let text = &source.text;
    let (at, init) = binding_initializer(source, i)?;
    let (ty, nominal) = if file.lang == Lang::Rust {
        if file.text(text, init + 1) == ";" {
            (rust_literal_type(source, init)?, false)
        } else if file.text(text, init) == "&" {
            (rust_literal_reference_type(source, init)?, false)
        } else if rust_calls
            && file.text(text, init + 1) == "("
            && file.text(text, init + 2) == ")"
            && file.text(text, init + 3) == ";"
        {
            // Reuse the exact declaration/signature proof behind local
            // return diagnostics. No unsuffixed/general expression inference.
            (
                super::semantic::rust_exact_zero_arg_return_type(file, text, init)?,
                false,
            )
        } else {
            // Exact ordinary nominal constructor with all fields/payload
            // proven, including the identity of its local type declaration.
            (*nominal_hints.get(&i)?, true)
        }
    } else if file.text(text, init + 1) == ";" {
        (ts_literal_type(source, init)?, false)
    } else {
        // The bounded semantic pass proved the entire direct call,
        // including target identity, arity and each argument category.
        (*ts_returns.get(&i)?, false)
    };
    // Primitive labels must not look like shadowing aliases. A nominal
    // label instead necessarily has its own, already-proven declaration.
    if (!nominal && file.named(ty).next().is_some()) || !file.globs.is_empty() || ty.len() > 128 {
        return None;
    }
    Some((at, ty))
}

/// A direct generic local call with an exact literal type in each bound
/// slot. Its return shape is determined by the same signature proof as the
/// diagnostics, but only explicit literal widths justify a type label.
fn rust_generic_binding(
    source: &Source,
    i: usize,
    requested: &Range<usize>,
) -> Option<(usize, String)> {
    let file = &source.file;
    let text = &source.text;
    let (at, init) = binding_initializer(source, i)?;
    if !requested.contains(&at)
        || file.text(text, init + 1) != "("
        || file.text(text, init + 2) == ")"
        || !file.globs.is_empty()
    {
        return None;
    }
    let (label, next) = super::semantic::rust_exact_generic_result(file, text, init, |arg| {
        let token = file.tokens.get(arg)?;
        if token.end.checked_sub(token.start)? > 128 {
            return None;
        }
        let exact = rust_literal_type(source, arg)?;
        (file.named(exact).next().is_none()).then_some(exact)
    })?;
    (file.text(text, next) == ";").then_some((at, label))
}

// Untyped Go number/string literals have intrinsic default types, even
// if a package shadows the spelling of a predeclared type. These labels
// are informational (never insertion edits). Unknown architecture or
// predeclared value names such as true/false are deliberately not inferred.
fn go_literal_type(source: &Source, i: usize) -> Option<&'static str> {
    let file = &source.file;
    let token = file.tokens.get(i)?;
    let text = file.text(&source.text, i);
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let decimal_integer = |s: &str| digits(s) && (s.len() == 1 || !s.starts_with('0'));
    match token.kind {
        Tk::Number if decimal_integer(text) => {
            (text.parse::<u64>().ok()? <= i32::MAX as u64).then_some("int")
        }
        Tk::Number => {
            let (a, b) = text.split_once('.')?;
            (decimal_integer(a) && digits(b) && text.parse::<f64>().ok()?.is_finite())
                .then_some("float64")
        }
        Tk::Str => {
            let body = text.strip_prefix('"')?.strip_suffix('"')?;
            (!body
                .chars()
                .any(|c| c.is_control() || matches!(c, '\\' | '"')))
            .then_some("string")
        }
        _ => None,
    }
}

fn go_binding(source: &Source, start: usize) -> Option<(usize, &'static str)> {
    let file = &source.file;
    let text = &source.text;
    let name = if file.text(text, start) == "var" {
        if file.text(text, start + 2) != "=" {
            return None;
        }
        start + 1
    } else {
        if file.text(text, start + 1) != ":=" {
            return None;
        }
        start
    };
    let prior = start.checked_sub(1)?;
    let prev = file.tokens.get(prior)?;
    let first = file.tokens.get(start)?;
    let gap = text.get(prev.end as usize..first.start as usize)?;
    let prev_word = file.text(text, prior);
    // Explicit statement boundary, or Go automatic semicolon insertion
    // after an ordinary complete token. Do not infer a control header.
    let newline_boundary = gap.contains('\n')
        && gap.chars().all(char::is_whitespace)
        && (matches!(prev.kind, Tk::Number | Tk::Str)
            || prev.kind == Tk::Ident && !super::keywords(file.lang).contains(&prev_word)
            || matches!(prev_word, ")" | "]" | "}" | "++" | "--"));
    if !matches!(prev_word, "{" | ";" | "}") && !newline_boundary {
        return None;
    }
    let token = file.tokens.get(name)?;
    let word = file.text(text, name);
    let mut bytes = word.bytes();
    if token.kind != Tk::Ident
        || !bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        || !bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        || word == "_"
        || super::keywords(file.lang).contains(&word)
    {
        return None;
    }
    let literal = name + 2;
    let ty = go_literal_type(source, literal)?;
    let value = file.tokens.get(literal)?;
    if let Some(next) = file.tokens.get(literal + 1) {
        let gap = text.get(value.end as usize..next.start as usize)?;
        if !(matches!(file.text(text, literal + 1), ";" | "}")
            || gap.contains('\n') && gap.chars().all(char::is_whitespace))
        {
            return None;
        }
    }
    let id = file.declaration(name)?;
    let symbol = &file.symbols[id];
    let mut names = file.named(word);
    if symbol.kind != Kind::Variable
        || symbol.at != (token.start, token.end)
        || symbol.full != (token.start, value.end)
        || symbol.head != symbol.full
        || symbol.from != value.end
        || symbol.name.as_ref() != word
        || symbol.rename_unsafe
        || symbol.import.is_some()
        || symbol.scope == 0
        || file.scope_of.get(name).copied() != Some(symbol.scope)
        || !function_context(source, symbol.scope)
        || names.next() != Some(id)
        || names.next().is_some()
        || file.named(ty).next().is_some()
        || !file.globs.is_empty()
    {
        return None;
    }
    Some((token.end as usize, ty))
}

// Modern Java local var with a direct intrinsic literal. This is a type
// label for that syntax, not a claim about a project's configured release.
// Do not infer arbitrary constructors, calls, null, casts or mixed expressions.
fn java_literal_type(source: &Source, i: usize) -> Option<&'static str> {
    let token = source.file.tokens.get(i)?;
    let text = source.file.text(&source.text, i);
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let integer = |s: &str| digits(s) && (s.len() == 1 || !s.starts_with('0'));
    let decimal = |s: &str| {
        integer(s)
            || s.split_once('.')
                .is_some_and(|(a, b)| integer(a) && digits(b))
    };
    match token.kind {
        Tk::Ident if matches!(text, "true" | "false") => Some("boolean"),
        Tk::Number => {
            if let Some(body) = text.strip_suffix(['l', 'L']) {
                return (integer(body) && body.parse::<u64>().ok()? <= i64::MAX as u64)
                    .then_some("long");
            }
            if let Some(body) = text.strip_suffix(['f', 'F']) {
                return (decimal(body) && body.parse::<f32>().ok()?.is_finite()).then_some("float");
            }
            if let Some(body) = text.strip_suffix(['d', 'D']) {
                return (decimal(body) && body.parse::<f64>().ok()?.is_finite())
                    .then_some("double");
            }
            if integer(text) {
                return (text.parse::<u64>().ok()? <= i32::MAX as u64).then_some("int");
            }
            (decimal(text) && text.parse::<f64>().ok()?.is_finite()).then_some("double")
        }
        Tk::Str if text.starts_with('\'') => {
            let body = text.strip_prefix('\'')?.strip_suffix('\'')?;
            let mut chars = body.chars();
            let c = chars.next()?;
            (chars.next().is_none()
                && c.len_utf16() == 1
                && !c.is_control()
                && !matches!(c, '\\' | '\''))
            .then_some("char")
        }
        Tk::Str => {
            let body = text.strip_prefix('"')?.strip_suffix('"')?;
            (!body
                .chars()
                .any(|c| c.is_control() || matches!(c, '\\' | '"')))
            .then_some("java.lang.String")
        }
        _ => None,
    }
}

fn java_binding(source: &Source, i: usize) -> Option<(usize, &'static str)> {
    let file = &source.file;
    let text = &source.text;
    if i == 0
        || !matches!(file.text(text, i - 1), "{" | ";" | "}")
        || file.text(text, i) != "var"
        || file.text(text, i + 2) != "="
        || file.text(text, i + 4) != ";"
        || file.named("var").next().is_some()
    {
        return None;
    }
    let token = file.tokens.get(i + 1)?;
    let word = file.text(text, i + 1);
    let mut bytes = word.bytes();
    if token.kind != Tk::Ident
        || !bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        || !bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        || word == "_"
        || super::keywords(file.lang).contains(&word)
    {
        return None;
    }
    let id = file.declaration(i + 1)?;
    let symbol = &file.symbols[id];
    let mut names = file.named(word);
    if symbol.kind != Kind::Variable
        || symbol.at != (token.start, token.end)
        || symbol.name.as_ref() != word
        || symbol.rename_unsafe
        || symbol.import.is_some()
        || file.scope_of.get(i + 1).copied() != Some(symbol.scope)
        || !function_context(source, symbol.scope)
        || names.next() != Some(id)
        || names.next().is_some()
    {
        return None;
    }
    Some((token.end as usize, java_literal_type(source, i + 3)?))
}

// Kotlin's ordinary standalone literal defaults are intrinsic. Labels use
// the fully qualified standard types; no interpretation of user type names,
// expected types, delegated properties or general expressions is involved.
fn kotlin_literal_type(source: &Source, i: usize) -> Option<&'static str> {
    let text = source.file.text(&source.text, i);
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let integer = |s: &str| digits(s) && (s.len() == 1 || !s.starts_with('0'));
    let fraction = |s: &str| {
        s.split_once('.')
            .is_some_and(|(a, b)| integer(a) && digits(b))
    };
    match source.file.tokens.get(i)?.kind {
        Tk::Ident if matches!(text, "true" | "false") => Some("kotlin.Boolean"),
        Tk::Number => {
            if let Some(body) = text.strip_suffix('L') {
                return (integer(body) && body.parse::<u64>().ok()? <= i64::MAX as u64)
                    .then_some("kotlin.Long");
            }
            if let Some(body) = text.strip_suffix(['f', 'F']) {
                return ((integer(body) || fraction(body))
                    && body.parse::<f32>().ok()?.is_finite())
                .then_some("kotlin.Float");
            }
            if integer(text) {
                return (text.parse::<u64>().ok()? <= i32::MAX as u64).then_some("kotlin.Int");
            }
            (fraction(text) && text.parse::<f64>().ok()?.is_finite()).then_some("kotlin.Double")
        }
        Tk::Str if text.starts_with('\'') => {
            let body = text.strip_prefix('\'')?.strip_suffix('\'')?;
            let mut chars = body.chars();
            let c = chars.next()?;
            (chars.next().is_none()
                && c.len_utf16() == 1
                && !c.is_control()
                && !matches!(c, '\\' | '\''))
            .then_some("kotlin.Char")
        }
        Tk::Str => {
            let body = text.strip_prefix('"')?.strip_suffix('"')?;
            (!body
                .chars()
                .any(|c| c.is_control() || matches!(c, '\\' | '"' | '$')))
            .then_some("kotlin.String")
        }
        _ => None,
    }
}

pub(super) fn kotlin_binding(source: &Source, i: usize) -> Option<(usize, &'static str)> {
    let file = &source.file;
    let text = &source.text;
    let prior = i.checked_sub(1)?;
    let first = file.tokens.get(i)?;
    let prev = file.tokens.get(prior)?;
    let gap = text.get(prev.end as usize..first.start as usize)?;
    if !matches!(file.text(text, i), "val" | "var")
        || file.text(text, i + 2) != "="
        || !(matches!(file.text(text, prior), "{" | ";" | "}")
            || (gap.contains('\n')
                && gap.chars().all(char::is_whitespace)
                && (matches!(prev.kind, Tk::Number | Tk::Str)
                    || matches!(file.text(text, prior), ")" | "true" | "false"))))
    {
        return None;
    }
    let literal = file.tokens.get(i + 3)?;
    let next = file.tokens.get(i + 4)?;
    let end_gap = text.get(literal.end as usize..next.start as usize)?;
    if !(matches!(file.text(text, i + 4), ";" | "}")
        || matches!(file.text(text, i + 4), "val" | "var" | "return")
            && end_gap.contains('\n')
            && end_gap.chars().all(char::is_whitespace))
    {
        return None;
    }
    let token = file.tokens.get(i + 1)?;
    let word = file.text(text, i + 1);
    let mut bytes = word.bytes();
    if token.kind != Tk::Ident
        || !bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        || !bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        || word == "_"
        || text.as_bytes().get(token.start.saturating_sub(1) as usize) == Some(&b'`')
        || text.as_bytes().get(token.end as usize) == Some(&b'`')
        || super::keywords(file.lang).contains(&word)
    {
        return None;
    }
    let id = file.declaration(i + 1)?;
    let sym = &file.symbols[id];
    let expected = if file.text(text, i) == "val" {
        Kind::Constant
    } else {
        Kind::Variable
    };
    let mut names = file.named(word);
    if sym.kind != expected
        || sym.at != (token.start, token.end)
        || sym.name.as_ref() != word
        || sym.rename_unsafe
        || sym.import.is_some()
        || !sym.ty.is_empty()
        || file.scope_of.get(i + 1).copied() != Some(sym.scope)
        || !function_context(source, sym.scope)
        || names.next() != Some(id)
        || names.next().is_some()
    {
        return None;
    }
    let ty = kotlin_literal_type(source, i + 3)?;
    let tail = ty.strip_prefix("kotlin.")?;
    if file.named("kotlin").next().is_some()
        || file.named(tail).next().is_some()
        || !file.globs.is_empty()
    {
        return None;
    }
    Some((token.end as usize, ty))
}

/// Requested byte range has already been checked against strict UTF-16 LSP
/// offsets by the caller. Hints are deterministic and half-open so adjacent
/// ranges cannot return the same hint. Labels are informational only.
pub fn encode(source: &Source, requested: Range<usize>) -> Vec<Value> {
    let file = &source.file;
    let text = &source.text;
    if (!matches!(file.lang, Lang::Rust | Lang::Go | Lang::Java | Lang::Kotlin) && !typescript(source))
        || text.len() > MAX_TEXT
        || file.tokens.len() > MAX_TOKENS
        || !file.errors.is_empty()
        || file.rename_incomplete
        || file.rename_member_incomplete
        || requested.start >= requested.end
        || requested.end > text.len()
        || !text.is_char_boundary(requested.start)
        || !text.is_char_boundary(requested.end)
        // No macro/conditional attribute context is inferred. Comments and
        // literal contents are opaque and cannot introduce these markers.
        || file.tokens.iter().enumerate().any(|(i,t)| {
            !matches!(t.kind,Tk::Str|Tk::Comment)
                && match file.lang {
                    Lang::Rust => matches!(file.text(text,i), "#"|"!"|"macro"|"macro_rules"),
                    Lang::JS => matches!(file.text(text,i), "declare" | "with" | "eval" | "@"),
                    // Imported package names cannot change intrinsic literal
                    // types. Known shadow names and dot imports are still
                    // vetoed by the exact Go binding proof.
                    Lang::Go => false,
                    Lang::Java | Lang::Kotlin => matches!(file.text(text,i), "@"),
                    _ => true,
                }
        })
        || file.lang == Lang::Go && (text.contains("//go:") || text.contains("// +build") || text.contains("//+build"))
        || file.lang == Lang::Java && text.contains("\\u")
        // Ambient/no-check contexts and escaped identifiers are outside
        // this simple source-only proof. No compiler configuration guessed.
        || file.lang == Lang::JS && (
            text.contains("\\u")
                || text.contains("@ts-nocheck")
                || text.contains("@ts-ignore")
                || text.contains("@ts-expect-error")
        )
    {
        return Vec::new();
    }
    // The optional call proof requires the same conservative whole-file
    // identity guards as typed local diagnostics. Compute them once, not
    // once per binding, because a large buffer can contain many lets.
    let rust_calls = file.lang == Lang::Rust
        && text.contains("->")
        && super::semantic::rust_return_hints_eligible(file, text);
    let ts_returns = if file.lang == Lang::JS && text.contains("function") {
        super::semantic::typescript_return_hints(file, text)
    } else {
        HashMap::new()
    };
    let nominal_hints =
        if file.lang == Lang::Rust && (text.contains("struct") || text.contains("enum")) {
            super::semantic::rust_nominal_hints(file, text)
        } else {
            HashMap::new()
        };
    let mut hints = Vec::new();
    // Collect new exact generic hints separately so existing type and
    // parameter hints retain their prior priority under the aggregate cap.
    let mut generic = Vec::new();
    for (i, token) in file.tokens.iter().enumerate() {
        if hints.len() >= MAX_HINTS || token.start as usize >= requested.end {
            break;
        }
        if token.kind != Tk::Ident {
            continue;
        }
        let hint = match file.lang {
            Lang::Go => go_binding(source, i),
            Lang::Java => java_binding(source, i),
            Lang::Kotlin => kotlin_binding(source, i),
            _ => binding(source, i, rust_calls, &ts_returns, &nominal_hints),
        };
        if let Some((at, ty)) = hint {
            if requested.contains(&at) {
                let (line, character) = source.lines.position(text, at as u32);
                hints.push(json!({
                    "position":{"line":line,"character":character},
                    "label":format!(": {ty}"),
                    "kind":1
                }));
            }
        } else if rust_calls && generic.len() < MAX_HINTS {
            if let Some(hint) = rust_generic_binding(source, i, &requested) {
                generic.push(hint);
            }
        }
    }
    // Existing type hints retain priority under the shared cap. Parameter
    // hints are informational only and share the deterministic UTF-16 order.
    if hints.len() < MAX_HINTS {
        let remaining = MAX_HINTS - hints.len();
        let parameters = parameter_hints::encode(source, requested, remaining);
        if !parameters.is_empty() {
            hints.extend(parameters);
            hints.sort_by_key(|hint| {
                (
                    hint["position"]["line"].as_u64().unwrap_or(0),
                    hint["position"]["character"].as_u64().unwrap_or(0),
                )
            });
        }
    }
    if hints.len() < MAX_HINTS && !generic.is_empty() {
        let remaining = MAX_HINTS - hints.len();
        for (at, ty) in generic.into_iter().take(remaining) {
            let (line, character) = source.lines.position(text, at as u32);
            hints.push(json!({
                "position":{"line":line,"character":character},
                "label":format!(": {ty}"),
                "kind":1
            }));
        }
        hints.sort_by_key(|hint| {
            (
                hint["position"]["line"].as_u64().unwrap_or(0),
                hint["position"]["character"].as_u64().unwrap_or(0),
            )
        });
    }
    hints
}

#[cfg(test)]
mod tests {
    use super::*;
    fn source(text: &str) -> Source {
        Source::new(
            "file:///inlay-test.rs".to_owned(),
            Lang::Rust,
            text.to_owned(),
        )
        .unwrap()
    }

    #[test]
    fn kotlin_local_literal_hints_use_intrinsic_types_only() {
        let src = r#"fun f() { val a=1; var b=2L; val c=1.25f; val d=1.25; val e=true;val ch='x';val s="hello"; }"#;
        let s = Source::new("file:///K.kt".to_owned(), Lang::Kotlin, src.to_owned()).unwrap();
        let hints = encode(&s, 0..src.len());
        assert_eq!(
            hints
                .iter()
                .map(|h| h["label"].as_str().unwrap())
                .collect::<Vec<_>>(),
            [
                ": kotlin.Int",
                ": kotlin.Long",
                ": kotlin.Float",
                ": kotlin.Double",
                ": kotlin.Boolean",
                ": kotlin.Char",
                ": kotlin.String"
            ],
            "{hints:?}"
        );
        let src = "fun f() {\n val x=1\n val flag=true\n return\n}";
        let s = Source::new("file:///K.kt".to_owned(), Lang::Kotlin, src.to_owned()).unwrap();
        assert_eq!(encode(&s, 0..src.len()).len(), 2);
        for text in [
            "val x=1;",
            "class C {val x=1;}",
            "fun f() {val x: Any=1;}",
            "fun f() {val x=1+2;}",
            "fun f() {val x=2147483648;}",
            "fun f() {val x=1e3;}",
            "fun f() {val x=null;}",
            "fun f() {val x=call();}",
            "fun f() {val x=1\n +2;}",
            "fun f() {val x=\"$other\";}",
            "class Int {} fun f() {val x=1;}",
            "fun f() {val `x`=1;}",
        ] {
            let s = Source::new("file:///K.kt".to_owned(), Lang::Kotlin, text.to_owned()).unwrap();
            assert!(encode(&s, 0..text.len()).is_empty(), "{text}");
        }
    }

    #[test]
    fn java_var_literal_hints_are_intrinsic_and_exact() {
        let src = r#"class C{static void f(){var a=1;var b=2L;var c=1.25f;var d=1.25;var e=true;var ch='x';var s="a";}}"#;
        let s = Source::new("file:///C.java".to_owned(), Lang::Java, src.to_owned()).unwrap();
        let hints = encode(&s, 0..src.len());
        assert_eq!(
            hints
                .iter()
                .map(|h| h["label"].as_str().unwrap())
                .collect::<Vec<_>>(),
            [
                ": int",
                ": long",
                ": float",
                ": double",
                ": boolean",
                ": char",
                ": java.lang.String"
            ],
            "{hints:?}"
        );
        for text in [
            "class C{static void f(){var x=0x10;}}",
            "class C{static void f(){var x=2147483648;}}",
            "class C{static void f(){var x=1e3;}}",
            "class C{static void f(){var x=null;}}",
            "class C{static void f(){var x=call();}}",
            "class C{static void f(){int x=1;}}",
            "class C{static void f(){var x=1,y=2;}}",
            "class var{} class C{static void f(){var x=1;}}",
        ] {
            let s = Source::new("file:///C.java".to_owned(), Lang::Java, text.to_owned()).unwrap();
            assert!(encode(&s, 0..text.len()).is_empty(), "{text}");
        }
    }

    #[test]
    fn mutable_rust_direct_initializer_types_are_still_fixed() {
        let src = "fn flag()->bool{true} fn f(){let mut x=1u16; x=2;let mut b=flag();b=false;let mut n=1;}";
        let s = source(src);
        let hints = encode(&s, 0..src.len());
        assert_eq!(
            hints
                .iter()
                .map(|h| h["label"].as_str().unwrap())
                .collect::<Vec<_>>(),
            [": u16", ": bool"],
            "{hints:?}"
        );
    }

    #[test]
    fn rust_reference_literal_hints_have_exact_referent_and_mutability() {
        let src =
            "fn f(){let a=&true;let b=&mut 1u16;let mut c=&'界';let d=&mut 1.5f32;let e=&1i8;}";
        let s = source(src);
        assert_eq!(
            encode(&s, 0..src.len())
                .iter()
                .map(|h| h["label"].as_str().unwrap())
                .collect::<Vec<_>>(),
            [": &bool", ": &mut u16", ": &char", ": &mut f32", ": &i8"]
        );
        for uncertain in [
            "fn f(){let x=&1;}",
            "fn f(){let x=&foo;}",
            "fn f(){let x=&mut *y;}",
            "fn f(){let x=&(1u8);}",
            "fn f(){let x=&raw const true;}",
            "fn f(){let x=&255i8;}",
            "fn f(){let x=&mut 1u8 as u16;}",
            "fn f(){let x:&u8=&1u8;}",
            "type u8=bool; fn f(){let x=&1u8;}",
        ] {
            assert!(
                encode(&source(uncertain), 0..uncertain.len()).is_empty(),
                "{uncertain}"
            );
        }
    }

    #[test]
    fn go_imports_do_not_change_intrinsic_literal_type() {
        let good = r#"package p
import "fmt"
func f(){x:=1;fmt.Println(x)}"#;
        let s = Source::new(
            "file:///inlay-test.go".to_owned(),
            Lang::Go,
            good.to_owned(),
        )
        .unwrap();
        let hints = encode(&s, 0..good.len());
        assert_eq!(hints.len(), 1, "{hints:?}");
        assert_eq!(hints[0]["label"], ": int");
        for uncertain in [
            r#"package p
import . "fmt"
func f(){x:=1;Println(x)}"#,
            r#"package p
import int "example.com/other"
func f(){x:=1;int.Use(x)}"#,
        ] {
            let s = Source::new(
                "file:///inlay-test.go".to_owned(),
                Lang::Go,
                uncertain.to_owned(),
            )
            .unwrap();
            assert!(encode(&s, 0..uncertain.len()).is_empty(), "{uncertain}");
        }
    }

    #[test]
    fn go_intrinsic_local_literal_hints_are_exact_and_portable() {
        let src = r#"package p
func f(){
 var count = 42
 total := 1.5
 label := "hi"
}"#;
        let s = Source::new("file:///inlay-test.go".to_owned(), Lang::Go, src.to_owned()).unwrap();
        let hints = encode(&s, 0..src.len());
        assert_eq!(
            hints
                .iter()
                .map(|h| h["label"].as_str().unwrap())
                .collect::<Vec<_>>(),
            [": int", ": float64", ": string"],
            "{hints:?}"
        );
        for text in [
            "package p\nvar count=1",
            "package p\nfunc f(){var n int=1;}",
            "package p\nfunc f(){var n=2147483648;}",
            "package p\nfunc f(){var n=true;}",
            "package p\nfunc f(){var n=0x10;}",
            "package p\nfunc f(){x,y:=1,2;}",
            "package p\ntype int string\nfunc f(){var n=1;}",
        ] {
            let s = Source::new(
                "file:///inlay-test.go".to_owned(),
                Lang::Go,
                text.to_owned(),
            )
            .unwrap();
            assert!(encode(&s, 0..text.len()).is_empty(), "{text}");
        }
    }

    #[test]
    fn rust_nominal_hints_require_complete_valid_constructor_identity() {
        for (src, expected) in [
            (
                "struct Point{x:bool} fn f(){let p=Point{x:true};}",
                vec![": Point"],
            ),
            (
                "enum E{A,B(bool)} fn f(){let a=E::A;let b=E::B(true);}",
                vec![": E", ": E"],
            ),
            ("struct P{x:bool} fn f(){let p=P{x:1};}", vec![]),
            ("struct P{x:i8} fn f(){let p=P{x:256};}", vec![]),
            ("struct P{x:bool} fn f(){let p=P{};}", vec![]),
            ("struct P<T>{x:T} fn f(){let p=P{x:true};}", vec![]),
            ("enum E{A,B(bool)} fn f(){let b=E::B;}", vec![]),
            ("enum E{A,B(bool)} fn f(){let b=E::B(1);}", vec![]),
        ] {
            let s = source(src);
            let hints = encode(&s, 0..src.len());
            assert_eq!(
                hints
                    .iter()
                    .map(|h| h["label"].as_str().unwrap())
                    .collect::<Vec<_>>(),
                expected,
                "{src}: {hints:?}"
            );
        }
    }

    #[test]
    fn typescript_inlay_uses_only_exact_local_declared_call_result() {
        let src = "function outer(){function f(a:number):number{return a;} let result=f(1);}";
        let s = Source::new(
            "file:///C:/inlay-return-test.ts".to_owned(),
            Lang::JS,
            src.to_owned(),
        )
        .unwrap();
        let hints = encode(&s, 0..src.len());
        assert_eq!(hints.len(), 1, "{hints:?}");
        assert_eq!(hints[0]["label"], ": number");
        // Complete, compatible primitive defaults and trailing optional
        // parameters now establish exact return evidence. Keep the former
        // unsupported fixture as a positive control, and retain a complex
        // default as an explicitly unsupported control below.
        for supported in [
            "function outer(){function f(a:number=1):number{return a;} let result=f();}",
            "function outer(){function f(a:number,b?:boolean):number{return a;} let result=f(1);}",
        ] {
            let supported_source = Source::new(
                "file:///C:/inlay-return-test.ts".to_owned(),
                Lang::JS,
                supported.to_owned(),
            )
            .unwrap();
            let hints = encode(&supported_source, 0..supported.len());
            assert_eq!(hints.len(), 1, "{supported}: {hints:?}");
            assert_eq!(hints[0]["label"], ": number");
        }
        for uncertain in [
            "function outer(){function f(a:number):number{return a;} let result=f(true);}",
            "function outer(){function f(a:number=1+2):number{return a;} let result=f();}",
            "function outer(){function f(a:number,b?:boolean):number{return a;} let result=f(1,2);}",
            "function outer(){function f(a:number):number{return a;} f(1); let result=f(1);}",
            "function outer(){function f(a:number):number{return a;} const result=f(1);}",
        ] {
            let s = Source::new(
                "file:///C:/inlay-return-test.ts".to_owned(),
                Lang::JS,
                uncertain.to_owned(),
            )
            .unwrap();
            assert!(encode(&s, 0..uncertain.len()).is_empty(), "{uncertain}");
        }
        let js = Source::new(
            "file:///C:/inlay-return-test.js".to_owned(),
            Lang::JS,
            src.to_owned(),
        )
        .unwrap();
        assert!(encode(&js, 0..src.len()).is_empty());
    }

    #[test]
    fn exact_local_zero_argument_function_return_hints() {
        let src =
            "fn flag()->bool{true} fn make()->u64{1} fn f(){let a=flag();let b=make();let c=true;}";
        let s = source(src);
        let hints = encode(&s, 0..src.len());
        assert_eq!(
            hints
                .iter()
                .map(|h| h["label"].as_str().unwrap())
                .collect::<Vec<_>>(),
            [": bool", ": u64", ": bool"],
            "{hints:?}"
        );
        // The new exact positional parameter hint is independent of the
        // intentionally zero-argument-only return-type hint proof.
        let with_argument = "fn get(n:bool)->bool{n} fn f(){let a=get(true);}";
        let argument_hints = encode(&source(with_argument), 0..with_argument.len());
        assert_eq!(argument_hints.len(), 1, "{argument_hints:?}");
        assert_eq!(argument_hints[0]["kind"], 2);
        assert_eq!(argument_hints[0]["label"], "n:");
        for uncertain in [
            "fn get(n:bool)->bool{n} fn f(){let a=get(true||false);}",
            r#"fn get()->&'static str{"x"} fn f(){let a=get();}"#,
            "fn get()->bool{true} fn f(){let a=crate::get();}",
            "use std::mem; fn get()->bool{true} fn f(){let a=get();}",
            "fn get()->bool{true} fn f(){let get=||false;let a=get();}",
        ] {
            let s = source(uncertain);
            // Shadowing fixture's initializer is a closure (not a literal),
            // so none of these cases has a separate literal binding hint.
            assert!(encode(&s, 0..uncertain.len()).is_empty(), "{uncertain}");
        }
    }

    #[test]
    fn exact_local_type_labels_and_ranges() {
        let src = "fn f(){\r\nlet c='😀'; let yes=true; let n=12u16; let f=1.0f32;\r\n}";
        let s = source(src);
        let hints = encode(&s, 0..src.len());
        assert_eq!(hints.len(), 4, "{hints:?}");
        assert_eq!(
            hints
                .iter()
                .map(|h| h["label"].as_str().unwrap())
                .collect::<Vec<_>>(),
            [": char", ": bool", ": u16", ": f32"]
        );
        assert_eq!(hints[1]["position"], json!({"line":1,"character":19}));
        let at = src.find("yes").unwrap() + 3;
        assert_eq!(encode(&s, at..at + 1), vec![hints[1].clone()]);
        assert!(encode(&s, 0..at).iter().all(|h| h["label"] != ": bool"));
        assert!(encode(&s, at..at).is_empty());
        assert!(hints
            .iter()
            .all(|h| h.get("textEdits").is_none() && h.get("data").is_none()));
    }
    #[test]
    fn no_unproven_initializers_or_overflow() {
        let src="fn f(){let a=1;let b=1.0;let c=256u8;let d=128i8;let e=-1i8;let f=1_000u16;let g=0xffu8;let h=\"abc\";let i=call();let j:bool=true;let mut k=true;let (l,m)=(true,false);let r#n=true;}";
        let k_end = src.find("let mut k").unwrap() + "let mut k".len();
        assert_eq!(
            encode(&source(src), 0..src.len()),
            vec![json!({"position":{"line":0,"character":k_end},"label":": bool","kind":1})]
        );
        for src in [
            "fn f(){let x=true; println!(\"x\");}",
            "#[cfg(test)] fn f(){let x=true;}",
            "fn f(){let x=true",
            "fn f(){let x='\\n';}",
            "type bool=i32; fn f(){let x=true;}",
        ] {
            assert!(encode(&source(src), 0..src.len()).is_empty(), "{src:?}");
        }
        assert_eq!(numeric_type("65535usize"), Some("usize"));
        assert_eq!(numeric_type("65536usize"), None);
        assert_eq!(numeric_type("32768isize"), None);
        assert_eq!(
            numeric_type("9999999999999999999999999999999999999999f32"),
            None
        );
        assert_eq!(numeric_type("1f64"), Some("f64"));
    }
    #[test]
    fn bounded_deterministic_hints() {
        let src = format!(
            "fn f(){{{}}}",
            (0..MAX_HINTS + 3)
                .map(|i| format!("let value{i}=false;"))
                .collect::<String>()
        );
        let s = source(&src);
        let first = encode(&s, 0..src.len());
        assert_eq!(first.len(), MAX_HINTS);
        assert_eq!(first, encode(&s, 0..src.len()));
    }

    fn ts_source(uri: &str, lang: Lang, text: &str) -> Source {
        Source::new(uri.to_owned(), lang, text.to_owned()).unwrap()
    }

    #[test]
    fn typescript_exact_widened_primitive_labels() {
        let src = "function f(){\r\nlet text='😀';let yes=true;let n=1.25;let big=2n;\r\n}";
        for uri in [
            "file:///C:/inlay.ts",
            "file:///C:/inlay.mts",
            "file:///C:/inlay.cts",
        ] {
            let s = ts_source(uri, Lang::JS, src);
            let hints = encode(&s, 0..src.len());
            assert_eq!(hints.len(), 4, "{uri}: {hints:?}");
            assert_eq!(
                hints
                    .iter()
                    .map(|h| h["label"].as_str().unwrap())
                    .collect::<Vec<_>>(),
                [": string", ": boolean", ": number", ": bigint"]
            );
            assert_eq!(hints[1]["position"], json!({"line":1,"character":21}));
            let at = src.find("yes").unwrap() + 3;
            assert_eq!(encode(&s, at..at + 1), vec![hints[1].clone()]);
            assert!(encode(&s, 0..at)
                .iter()
                .all(|hint| hint["label"] != ": boolean"));
        }
        let src = "function f(){let x=true; x=false;}";
        let s = ts_source("file:///C:/inlay.ts", Lang::JS, src);
        assert_eq!(
            encode(&s, 0..src.len())
                .iter()
                .map(|h| h["label"].as_str().unwrap())
                .collect::<Vec<_>>(),
            [": boolean"]
        );
    }

    #[test]
    fn typescript_dialect_and_literal_refusals() {
        let valid = "function f(){let x=true;}";
        for uri in [
            "file:///C:/inlay.js",
            "file:///C:/inlay.jsx",
            "file:///C:/inlay.tsx",
            "file:///C:/inlay.d.ts",
            "file:///C:/inlay.d.mts",
            "file:///C:/inlay.d.cts",
            "file:///C:/inlay.ts?foo",
            "untitled:inlay.ts",
            "file:///C:/inlay.TS",
        ] {
            let source = ts_source(uri, Lang::JS, valid);
            assert!(encode(&source, 0..valid.len()).is_empty(), "{uri}");
        }
        assert!(encode(
            &ts_source("file:///C:/inlay.ts", Lang::Jsx, valid),
            0..valid.len()
        )
        .is_empty());
        for src in [
            "function f(){const x=true;}",
            "function f(){var x=true;}",
            "function f(){let x:boolean=true;}",
            "function f(){let x=true as const;}",
            "function f(){let x=1 satisfies number;}",
            "function f(){let x=1+2;}",
            "function f(){let x=1e3;}",
            "function f(){let x=0xFF;}",
            "function f(){let x=1_000;}",
            "function f(){let x=00;}",
            "function f(){let x=01n;}",
            "function f(){let x=-1;}",
            "function f(){let x=\"a\\n\";}",
            "function f(){let x=`hi`;}",
            "function f(){let x=/a/;}",
            "function f(){let x=null;}",
            "function f(){let x={};}",
            "function f(){let x=[1];}",
            "function f(){let x=call();}",
            "function f(){let {x}={x:true};}",
            "function f(){let x=true,y=false;}",
            "function f(){let x=true}",
            "declare function f(){let x=true;}",
            "// @ts-nocheck\nfunction f(){let x=true;}",
            "let x=true;",
            "function f(){let x=true;",
        ] {
            let source = ts_source("file:///C:/inlay.ts", Lang::JS, src);
            assert!(encode(&source, 0..src.len()).is_empty(), "{src:?}");
        }
    }
}
