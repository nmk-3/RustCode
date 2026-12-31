//! Positive-evidence call checks for ordinary Rust and Go calls.
//!
//! This is deliberately not overload resolution or a compiler. A candidate
//! must have one exact, simple, file-local function declaration and every
//! other same-spelled identifier must be a proven bare call. Unknown bindings,
//! imports, macros, generics and unproven argument expressions are not guessed.
use crate::{
    code::{
        keywords,
        model::{File, Kind, Role, ScopeKind, Span, Tk, NONE},
    },
    scan::Lang,
};
use std::collections::{HashMap, HashSet};

const MAX_TEXT_BYTES: usize = 256 * 1024;
const MAX_TOKENS: usize = 32 * 1024;
const MAX_SCOPE_WALK: usize = 128;

#[derive(Clone, Copy)]
struct Signature {
    symbol: usize,
    name: usize,
    count: usize,
    params_close: usize,
    body_open: usize,
    body_close: usize,
}

fn is(file: &File, src: &str, i: usize, spelling: &str) -> bool {
    file.text(src, i) == spelling
}

fn pair(file: &File, src: &str, open: usize, left: &str, right: &str) -> Option<usize> {
    if !is(file, src, open, left) {
        return None;
    }
    let close = *file.mate.get(open)?;
    if close == NONE || close as usize <= open || !is(file, src, close as usize, right) {
        return None;
    }
    if file.mate.get(close as usize) != Some(&(open as u32)) {
        return None;
    }
    Some(close as usize)
}

fn identifier(file: &File, src: &str, i: usize) -> bool {
    if !file.tokens.get(i).is_some_and(|t| t.kind == Tk::Ident) {
        return false;
    }
    let name = file.text(src, i);
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && name != "_"
        && !keywords(file.lang).contains(&name)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RustCategory {
    Boolean,
    Character,
    String,
    Integer,
    Float,
}

impl RustCategory {
    fn description(self) -> &'static str {
        match self {
            Self::Boolean => "boolean",
            Self::Character => "character",
            Self::String => "string",
            Self::Integer => "integer",
            Self::Float => "floating-point",
        }
    }

    fn incompatible(self, actual: Self) -> bool {
        // Do not infer numeric widths, ranges or context-dependent numeric
        // literal conversions. In particular leave integer-to-float alone.
        self != actual && !(self == Self::Float && actual == Self::Integer)
    }
}

fn rust_primitive(name: &str) -> Option<RustCategory> {
    use RustCategory::*;
    Some(match name {
        "bool" => Boolean,
        "char" => Character,
        "i8" | "i16" | "i32" | "i64" | "i128" | "isize" | "u8" | "u16" | "u32" | "u64" | "u128"
        | "usize" => Integer,
        "f32" | "f64" => Float,
        _ => return None,
    })
}

fn primitive(lang: Lang, name: &str) -> bool {
    match lang {
        Lang::Rust => rust_primitive(name).is_some(),
        Lang::Go => matches!(
            name,
            "bool"
                | "byte"
                | "rune"
                | "string"
                | "int"
                | "int8"
                | "int16"
                | "int32"
                | "int64"
                | "uint"
                | "uint8"
                | "uint16"
                | "uint32"
                | "uint64"
                | "uintptr"
                | "float32"
                | "float64"
                | "complex64"
                | "complex128"
        ),
        _ => false,
    }
}

fn declared_parameter(file: &File, src: &str, token: usize) -> bool {
    identifier(file, src, token)
        && file
            .declaration(token)
            .is_some_and(|id| file.symbols[id].kind == Kind::Parameter)
}

struct RustParameter<'a> {
    category: RustCategory,
    spelling: &'a str,
    base: &'a str,
    next: usize,
}

fn rust_parameter<'a>(
    file: &File,
    src: &'a str,
    name: usize,
    end: usize,
) -> Option<RustParameter<'a>> {
    if !declared_parameter(file, src, name) || !is(file, src, name + 1, ":") {
        return None;
    }
    let ty = name + 2;
    if ty >= end {
        return None;
    }
    let spelling = file.text(src, ty);
    if spelling == "&" && ty + 1 < end && is(file, src, ty + 1, "str") {
        return Some(RustParameter {
            category: RustCategory::String,
            spelling: "&str",
            base: "str",
            next: ty + 2,
        });
    }
    Some(RustParameter {
        category: rust_primitive(spelling)?,
        spelling,
        base: spelling,
        next: ty + 1,
    })
}

/// Count named primitive parameter groups. Every name, including preceding
/// names in a Go group, must have an explicit parser Parameter declaration.
/// A trailing comma is accepted; unnamed, mixed, destructured or variadic
/// parameters are not.
fn parameters(file: &File, src: &str, open: usize, close: usize) -> Option<usize> {
    let mut i = open + 1;
    let mut count = 0;
    while i < close {
        if file.lang == Lang::Rust {
            i = rust_parameter(file, src, i, close)?.next;
            count += 1;
        } else {
            // Go: `a, b int, c, d string`. Commas before the type bind
            // further names to that type, commas after it start a new group.
            loop {
                if i >= close || !declared_parameter(file, src, i) {
                    return None;
                }
                count += 1;
                i += 1;
                if i >= close || !is(file, src, i, ",") {
                    break;
                }
                i += 1;
            }
            if i >= close || !primitive(Lang::Go, file.text(src, i)) {
                return None;
            }
            i += 1;
        }
        if i < close {
            if !is(file, src, i, ",") {
                return None;
            }
            i += 1;
        }
    }
    Some(count)
}

fn signature(file: &File, src: &str, symbol: usize) -> Option<Signature> {
    let s = &file.symbols[symbol];
    if s.kind != Kind::Function
        || s.scope != 0
        || !s.container.is_empty()
        || s.import.is_some()
        || s.name.len() > 128
    {
        return None;
    }
    // The actual declaration, not an inferred callable or a similarly
    // spelled imported/member symbol, must be unique in the file.
    let mut named = file.named(&s.name);
    if named.next() != Some(symbol) || named.next().is_some() {
        return None;
    }
    let name = file.tokens.partition_point(|t| t.start < s.at.0);
    let token = file.tokens.get(name)?;
    if (token.start, token.end) != s.at
        || !identifier(file, src, name)
        || file.declaration(name) != Some(symbol)
        || (file.lang == Lang::Go && s.name.as_ref() == "init")
    {
        return None;
    }
    let keyword = name.checked_sub(1)?;
    if !is(
        file,
        src,
        keyword,
        if file.lang == Lang::Rust {
            "fn"
        } else {
            "func"
        },
    ) {
        return None;
    }
    // A plain function or plain `pub fn`, but no async/extern/unsafe,
    // attributes, receiver, generics, where-clause, or forward declaration.
    let start = if file.lang == Lang::Rust && keyword > 0 && is(file, src, keyword - 1, "pub") {
        keyword - 1
    } else {
        keyword
    };
    if s.full.0 != file.tokens[start].start || s.head.0 != s.full.0 {
        return None;
    }
    let open = name + 1;
    let close = pair(file, src, open, "(", ")")?;
    if s.args != Some((file.tokens[open].end, file.tokens[close].start)) {
        return None;
    }
    let count = parameters(file, src, open, close)?;
    let mut body_open = close + 1;
    if file.lang == Lang::Rust && is(file, src, body_open, "->") {
        body_open += 1;
        if !primitive(file.lang, file.text(src, body_open)) {
            return None;
        }
        body_open += 1;
    } else if file.lang == Lang::Go && primitive(file.lang, file.text(src, body_open)) {
        body_open += 1;
    }
    let body_close = pair(file, src, body_open, "{", "}")?;
    if s.full.1 != file.tokens[body_close].end || s.head.1 != file.tokens[body_open - 1].end {
        return None;
    }
    Some(Signature {
        symbol,
        name,
        count,
        params_close: close,
        body_open,
        body_close,
    })
}

fn newline_between(file: &File, src: &str, left: usize, right: usize) -> bool {
    let (Some(a), Some(b)) = (file.tokens.get(left), file.tokens.get(right)) else {
        return false;
    };
    src.get(a.end as usize..b.start as usize)
        .is_some_and(|gap| gap.contains(['\r', '\n']))
}

fn go_statement_after(file: &File, src: &str, previous: usize, current: usize) -> bool {
    // Go inserts a semicolon at a newline following these token classes.
    let text = file.text(src, previous);
    let kind = file.tokens[previous].kind;
    let terminates = match kind {
        Tk::Str | Tk::Number => true,
        Tk::Ident => {
            !keywords(Lang::Go).contains(&text)
                || matches!(text, "break" | "continue" | "fallthrough" | "return")
        }
        _ => matches!(text, ")" | "]" | "}" | "++" | "--"),
    };
    terminates && newline_between(file, src, previous, current)
}

fn containing_body_close(bodies: &[Signature], token: usize) -> Option<usize> {
    let i = bodies.partition_point(|s| s.body_open < token);
    i.checked_sub(1)
        .map(|n| bodies[n].body_close)
        .filter(|&close| token < close)
}

fn resolves_to_file_function(file: &File, token: usize, sig: Signature) -> bool {
    // The declaration has already been shown unique. Require a parser scope
    // chain of ordinary blocks/functions anchored to that same file scope;
    // nested types/modules and aliases are not considered. This avoids heap
    // allocation or a repeated workspace lookup for each call.
    let mut scope = file.scope_of.get(token).copied().unwrap_or(NONE);
    for _ in 0..MAX_SCOPE_WALK {
        if scope == 0 {
            return file.visible(sig.symbol, file.tokens[token].start, true);
        }
        let Some(s) = file.scopes.get(scope as usize) else {
            return false;
        };
        if !matches!(s.kind, ScopeKind::Block | ScopeKind::Function) {
            return false;
        }
        scope = s.parent;
    }
    false
}

/// Require a bare direct call in an ordinary statement, return, assignment
/// or Rust tail-expression position. Do not mistake patterns, function
/// values, selectors, paths or generic instantiations for calls.
fn direct_call(
    file: &File,
    src: &str,
    token: usize,
    sig: Signature,
    bodies: &[Signature],
) -> Option<usize> {
    let close = direct_call_context(file, src, token, bodies)?;
    resolves_to_file_function(file, token, sig).then_some(close)
}

// Shared lexical/context proof. The local caller and workspace caller
// establish their binding identity separately before using it.
fn direct_call_context(
    file: &File,
    src: &str,
    token: usize,
    bodies: &[Signature],
) -> Option<usize> {
    let body_close = containing_body_close(bodies, token)?;
    if file.declaration(token).is_some()
        || file.aliased.contains_key(&(token as u32))
        || file
            .roles
            .get(&(token as u32))
            .is_some_and(|role| *role != Role::Call)
    {
        return None;
    }
    let before = token.checked_sub(1)?;
    let prev = file.text(src, before);
    if !(matches!(prev, "{" | "}" | ";" | "=" | ":=" | "return")
        || file.lang == Lang::Go && go_statement_after(file, src, before, token))
    {
        return None;
    }
    if file.lang == Lang::Go && newline_between(file, src, token, token + 1) {
        // This newline ends the identifier's statement, not a call.
        return None;
    }
    let close = pair(file, src, token + 1, "(", ")")?;
    if close >= body_close {
        return None;
    }
    let next = file.text(src, close + 1);
    if !(matches!(next, "}" | ";")
        || file.lang == Lang::Go && newline_between(file, src, close, close + 1))
    {
        return None;
    }
    Some(close)
}

fn atom(file: &File, src: &str, i: usize) -> bool {
    let Some(t) = file.tokens.get(i) else {
        return false;
    };
    let text = file.text(src, i);
    match t.kind {
        Tk::Number => true,
        Tk::Ident => matches!(text, "true" | "false") || identifier(file, src, i),
        Tk::Str => {
            // Restrict to a complete ordinary quoted literal, not pieces of
            // an interpolated/macro string or an unsupported raw construct.
            let mut chars = text.chars();
            match chars.next() {
                Some(c @ ('"' | '\'')) => {
                    chars.next_back() == Some(c) && !text.contains(['\r', '\n'])
                }
                _ => false,
            }
        }
        _ => false,
    }
}

fn argument_atom(file: &File, src: &str, start: usize, close: usize) -> Option<usize> {
    let mut i = start;
    if is(file, src, i, "-") || (file.lang == Lang::Go && is(file, src, i, "+")) {
        i += 1;
        if i >= close || file.tokens[i].kind != Tk::Number {
            return None;
        }
    }
    (i < close && atom(file, src, i)).then_some(i)
}

#[derive(Clone, Copy)]
struct Argument {
    next: usize,
    category: Option<RustCategory>,
    form: &'static str,
}

fn rust_category_description(description: &str) -> Option<RustCategory> {
    Some(match description {
        "boolean" => RustCategory::Boolean,
        "character" => RustCategory::Character,
        "string" => RustCategory::String,
        "integer" => RustCategory::Integer,
        "floating-point" => RustCategory::Float,
        _ => return None,
    })
}

fn argument_boundary(file: &File, src: &str, next: usize, close: usize) -> bool {
    next == close || next < close && is(file, src, next, ",")
}

/// A small bounded Go expression grammar for arity only. Each accepted
/// operand is an atom or a grouping of the same grammar; unary/binary
/// operators cannot yield multiple values. Precedence is irrelevant to the
/// number of values, so no type checking or evaluation is performed here.
/// In particular, calls, type assertions, receives, selectors, indexing,
/// composite literals and variadic expansions are not admitted.
fn go_single_value(
    file: &File,
    src: &str,
    start: usize,
    limit: usize,
    depth: usize,
) -> Option<usize> {
    const MAX_DEPTH: usize = 24;
    const MAX_TOKENS: usize = 128;
    if depth >= MAX_DEPTH || start >= limit {
        return None;
    }
    let limit = limit.min(start.saturating_add(MAX_TOKENS));
    let mut i = start;
    loop {
        // Prefix unary operators can be repeated, but every prefix still
        // needs a following operand in the bounded token window.
        while i < limit
            && file.tokens[i].kind == Tk::Op
            && matches!(file.text(src, i), "+" | "-" | "!" | "^")
        {
            i += 1;
        }
        if i >= limit {
            return None;
        }
        if is(file, src, i, "(") {
            let close = pair(file, src, i, "(", ")")?;
            if close >= limit || go_single_value(file, src, i + 1, close, depth + 1) != Some(close)
            {
                return None;
            }
            i = close + 1;
        } else if atom(file, src, i) {
            i += 1;
        } else {
            return None;
        }
        // Go auto-inserts a semicolon after an operand before a newline.
        // A valid expression's operator or comma/closer cannot follow that
        // automatic terminator; decline rather than merge two statements.
        if go_statement_after(file, src, i - 1, i) {
            return None;
        }
        if i >= limit
            || file.tokens[i].kind != Tk::Op
            || !matches!(
                file.text(src, i),
                "+" | "-"
                    | "*"
                    | "/"
                    | "%"
                    | "&"
                    | "|"
                    | "^"
                    | "&^"
                    | "<<"
                    | ">>"
                    | "=="
                    | "!="
                    | "<"
                    | "<="
                    | ">"
                    | ">="
                    | "&&"
                    | "||"
            )
        {
            return Some(i);
        }
        i += 1;
    }
}

fn argument(file: &File, src: &str, start: usize, close: usize) -> Option<Argument> {
    // Preserve stage3's literal category and diagnostic wording for the
    // known simple literals. Unknown identifiers still count for arity;
    // only the typed expression checker may assign a type.
    let atom = argument_atom(file, src, start, close)
        .filter(|&end| argument_boundary(file, src, end + 1, close));
    if file.lang == Lang::Rust {
        if let Some(end) = atom {
            if let Some(category) = rust_literal(file, src, end) {
                return Some(Argument {
                    next: end + 1,
                    category: Some(category),
                    form: "literal",
                });
            }
        }
        // Same type/scope proof used by primitive diagnostics. Require the
        // complete argument, not a proven prefix of an unknown expression.
        if let Some((description, next, compound)) =
            super::typed::rust_argument_expression(file, src, start)
        {
            if next > start && argument_boundary(file, src, next, close) {
                let category = rust_category_description(description);
                return Some(Argument {
                    next,
                    category,
                    form: if next == start + 1 && identifier(file, src, start) {
                        "value"
                    } else if compound {
                        "expression"
                    } else {
                        "literal"
                    },
                });
            }
        }
    } else if file.lang == Lang::Go {
        // The Go-specific grammar supplies a single-value proof, never
        // a type. Keep the exact argument delimiter requirement.
        let next = go_single_value(file, src, start, close, 0)?;
        if argument_boundary(file, src, next, close) {
            return Some(Argument {
                next,
                category: None,
                form: "value",
            });
        }
        return None;
    }
    atom.map(|end| Argument {
        next: end + 1,
        category: None,
        form: "value",
    })
}

/// Count only explicitly single-valued simple arguments. In particular Go's
/// `f(g())` may receive multiple values from one expression and is not a
/// one-argument proof. Bounded Rust primitive and Go single-valued operator
/// expressions may also count; unknown calls, spreads, tuples and closures
/// are not interpreted.
fn arguments(file: &File, src: &str, open: usize, close: usize) -> Option<usize> {
    let mut i = open + 1;
    let mut count = 0;
    while i < close {
        i = argument(file, src, i, close)?.next;
        count += 1;
        if i < close {
            if !is(file, src, i, ",") {
                return None;
            }
            i += 1;
        }
    }
    Some(count)
}

fn decimal_digits(s: &str) -> bool {
    s.as_bytes().first().is_some_and(u8::is_ascii_digit)
        && s.bytes().all(|b| b.is_ascii_digit() || b == b'_')
}

/// Only the common decimal subset, with a verified optional primitive
/// suffix. Radix-prefixed and uncommon numerals are left to the compiler.
fn decimal_core(s: &str) -> Option<RustCategory> {
    if decimal_digits(s) {
        return Some(RustCategory::Integer);
    }
    let exponent = s.find(['e', 'E']);
    let (mantissa, exponent) = exponent.map_or((s, None), |at| (&s[..at], Some(&s[at + 1..])));
    if let Some(exp) = exponent {
        if !decimal_digits(exp.strip_prefix(['+', '-']).unwrap_or(exp)) {
            return None;
        }
    }
    if let Some((before, after)) = mantissa.split_once('.') {
        if !decimal_digits(before) || !decimal_digits(after) {
            return None;
        }
    } else if exponent.is_none() || !decimal_digits(mantissa) {
        return None;
    }
    Some(RustCategory::Float)
}

fn rust_number(text: &str) -> Option<RustCategory> {
    if let Some(category) = decimal_core(text) {
        return Some(category);
    }
    [
        "i128", "u128", "isize", "usize", "i16", "u16", "i32", "u32", "i64", "u64", "i8", "u8",
        "f32", "f64",
    ]
    .into_iter()
    .find_map(|suffix| {
        let core = decimal_core(text.strip_suffix(suffix)?)?;
        let ty = rust_primitive(suffix)?;
        (ty == RustCategory::Float || core == RustCategory::Integer).then_some(ty)
    })
}

fn rust_literal(file: &File, src: &str, token: usize) -> Option<RustCategory> {
    let t = file.tokens.get(token)?;
    let text = file.text(src, token);
    Some(match t.kind {
        Tk::Number => rust_number(text)?,
        Tk::Ident if matches!(text, "true" | "false") => RustCategory::Boolean,
        Tk::Str if text.starts_with('"') => RustCategory::String,
        Tk::Str if text.starts_with('\'') => RustCategory::Character,
        // Variables, calls, borrowed values and other expressions have no
        // inferred type here, even if they might be obvious to a compiler.
        _ => return None,
    })
}

/// Only Rust's directly spelled primitive type categories. Go's predeclared
/// types can be shadowed by declarations in another file of the same
/// package, so Go gets arity checks, not guessed type mismatch diagnostics.
/// This runs only after both signature and complete argument count passed.
fn rust_argument_types(
    file: &File,
    src: &str,
    sig: Signature,
    open: usize,
    close: usize,
    errors: &mut Vec<(Span, String)>,
) {
    let mut param = sig.name + 2;
    let mut arg = open + 1;
    let name = file.text(src, sig.name);
    for n in 1..=sig.count {
        if errors.len() >= super::MAX_DIAGNOSTICS {
            return;
        }
        let Some(expected) = rust_parameter(file, src, param, sig.params_close) else {
            return;
        };
        let Some(actual) = argument(file, src, arg, close) else {
            return;
        };
        // The same name may denote an alias or a user-declared type rather
        // than the primitive. Imports/macros/raw aliases already suppress
        // this checker for the whole file; never guess local shadowed names.
        if file.named(expected.base).next().is_none() {
            if let Some(category) = actual.category {
                if expected.category.incompatible(category) {
                    errors.push((
                        (file.tokens[arg].start, file.tokens[actual.next - 1].end),
                        format!(
                            "Function '{name}' argument {n} expects `{}`, found an incompatible {} {}.",
                            expected.spelling,
                            category.description(),
                            actual.form
                        ),
                    ));
                }
            }
        }
        param = expected.next + usize::from(expected.next < sig.params_close);
        arg = actual.next;
        arg += usize::from(arg < close);
    }
}

fn supported_file(file: &File, src: &str) -> bool {
    supported_file_with_modules(file, src, false)
}

fn supported_file_with_modules(file: &File, src: &str, allow_modules: bool) -> bool {
    if !matches!(file.lang, Lang::Rust | Lang::Go)
        || src.len() > MAX_TEXT_BYTES
        || file.tokens.len() > MAX_TOKENS
        || !file.errors.is_empty()
        || file.rename_incomplete
        || file.rename_member_incomplete
    {
        return false;
    }
    if file.lang == Lang::Go
        && (!is(file, src, 0, "package")
            || !identifier(file, src, 1)
            || src.contains("//go:")
            || src.contains("// +build")
            || src.contains("//+build"))
    {
        return false;
    }
    !file.tokens.iter().enumerate().any(|(i, t)| {
        let text = file.text(src, i);
        // Rust identifiers have Unicode normalization and raw-identifier
        // aliases. This bounded checker has no normalization/alias machinery.
        // Suppress rather than miss a same-name binding.
        if t.kind == Tk::Ident && (!text.is_ascii() || text.starts_with("r#")) {
            return true;
        }
        if matches!(t.kind, Tk::Str | Tk::Comment) {
            return false;
        }
        match file.lang {
            Lang::Rust => {
                matches!(text, "#" | "use" | "macro" | "macro_rules" | "extern")
                    || text == "mod" && !allow_modules
                    || text == "!" && matches!(file.text(src, i + 1), "(" | "[" | "{")
            }
            Lang::Go => text == "import",
            _ => true,
        }
    })
}

pub(super) fn check(file: &File, src: &str, errors: &mut Vec<(Span, String)>) {
    if errors.len() >= super::MAX_DIAGNOSTICS || !supported_file(file, src) {
        return;
    }
    let mut bodies: Vec<_> = (0..file.symbols.len())
        .filter_map(|symbol| signature(file, src, symbol))
        .collect();
    bodies.sort_unstable_by_key(|s| s.body_open);
    if bodies.windows(2).any(|w| w[0].body_close >= w[1].body_open) {
        return;
    }
    let by_name: HashMap<_, _> = bodies
        .iter()
        .enumerate()
        .map(|(i, sig)| (file.text(src, sig.name), i))
        .collect();
    let mut certain = vec![true; bodies.len()];
    // First pass: a name with even one unaccounted same-spelling token
    // might be shadowed, imported, a pattern, a function value, etc. Reject
    // that candidate altogether instead of relying solely on parser guesses.
    for (i, t) in file.tokens.iter().enumerate() {
        if t.kind != Tk::Ident {
            continue;
        }
        let Some(&n) = by_name.get(file.text(src, i)) else {
            continue;
        };
        let sig = bodies[n];
        if i != sig.name && certain[n] && direct_call(file, src, i, sig, &bodies).is_none() {
            certain[n] = false;
        }
    }
    // Second pass: only emit for proven candidates and completely understood
    // argument lists. Supported simple arguments cannot contain nested calls,
    // so scans are bounded by the file's existing token budget.
    for (i, t) in file.tokens.iter().enumerate() {
        if errors.len() >= super::MAX_DIAGNOSTICS {
            break;
        }
        if t.kind != Tk::Ident {
            continue;
        }
        let name = file.text(src, i);
        let Some(&n) = by_name.get(name) else {
            continue;
        };
        let sig = bodies[n];
        if !certain[n] || i == sig.name {
            continue;
        }
        let Some(close) = pair(file, src, i + 1, "(", ")") else {
            continue;
        };
        let Some(actual) = arguments(file, src, i + 1, close) else {
            continue;
        };
        if actual != sig.count {
            errors.push((
                (t.start, t.end),
                format!(
                    "Function '{name}' expects {} argument(s), but this call supplies {actual}.",
                    sig.count,
                ),
            ));
        } else if file.lang == Lang::Rust {
            rust_argument_types(file, src, sig, i + 1, close, errors);
        }
    }
}

/// A bounded site whose complete Go argument list has a single-valued
/// arity proof. Private fields keep arbitrary argument counts out of the
/// workspace diagnostic path.
pub(super) struct GoWorkspaceCall {
    token: usize,
    supplied: usize,
}

impl GoWorkspaceCall {
    pub(super) fn token(&self) -> usize {
        self.token
    }
}

fn ordinary_go_scope(file: &File, token: usize) -> bool {
    let mut scope = file.scope_of.get(token).copied().unwrap_or(NONE);
    let mut function = false;
    for _ in 0..MAX_SCOPE_WALK {
        if scope == 0 {
            return function;
        }
        let Some(s) = file.scopes.get(scope as usize) else {
            return false;
        };
        match s.kind {
            ScopeKind::Function => function = true,
            ScopeKind::Block => {}
            _ => return false,
        }
        scope = s.parent;
    }
    false
}

fn go_workspace_call_context(
    file: &File,
    src: &str,
    token: usize,
    bodies: &[Signature],
) -> Option<usize> {
    let name = file.text(src, token);
    if !identifier(file, src, token)
        || matches!(
            name,
            "append"
                | "cap"
                | "clear"
                | "close"
                | "complex"
                | "copy"
                | "delete"
                | "imag"
                | "len"
                | "make"
                | "max"
                | "min"
                | "new"
                | "panic"
                | "print"
                | "println"
                | "real"
                | "recover"
                | "init"
                | "main"
        )
        || file.named(name).next().is_some()
        || !ordinary_go_scope(file, token)
    {
        return None;
    }
    direct_call_context(file, src, token, bodies)
}

/// Cross-file Go candidates use the same ordinary-function/context and
/// bounded single-value argument grammar as local arity checks. Every
/// same-spelled occurrence must be a direct bare call and no local named
/// declaration may compete. Package membership and target identity are
/// *not* inferred here; the independent project/resolver proof follows.
pub(super) fn go_workspace_sites(
    caller: &super::super::index::Source,
    limit: usize,
) -> Vec<GoWorkspaceCall> {
    let file = &caller.file;
    let src = &caller.text;
    if limit == 0 || file.lang != Lang::Go || !supported_file(file, src) {
        return Vec::new();
    }
    let mut bodies: Vec<_> = (0..file.symbols.len())
        .filter_map(|symbol| signature(file, src, symbol))
        .collect();
    bodies.sort_unstable_by_key(|s| s.body_open);
    if bodies.windows(2).any(|w| w[0].body_close >= w[1].body_open) {
        return Vec::new();
    }
    let mut sites = Vec::new();
    let mut certain = HashSet::new();
    for (i, token) in file.tokens.iter().enumerate() {
        if sites.len() >= limit {
            break;
        }
        if token.kind != Tk::Ident || !is(file, src, i + 1, "(") {
            continue;
        }
        let Some(close) = go_workspace_call_context(file, src, i, &bodies) else {
            continue;
        };
        let Some(supplied) = arguments(file, src, i + 1, close) else {
            continue;
        };
        sites.push(GoWorkspaceCall { token: i, supplied });
        certain.insert(file.text(src, i));
    }
    // Check the complete caller, even occurrences after the candidate cap.
    for (i, token) in file.tokens.iter().enumerate() {
        if certain.is_empty() {
            break;
        }
        if token.kind != Tk::Ident {
            continue;
        }
        let name = file.text(src, i);
        if certain.contains(name) && go_workspace_call_context(file, src, i, &bodies).is_none() {
            certain.remove(name);
        }
    }
    sites.retain(|site| certain.contains(file.text(src, site.token)));
    sites
}

/// Same-file sites for the optional package-proven type pass. Local
/// arity diagnostics still use check() above, with their original scope
/// and wording. Only matching arity reaches this second pass.
pub(super) fn go_local_package_sites(
    caller: &super::super::index::Source,
    limit: usize,
) -> Vec<GoWorkspaceCall> {
    let file = &caller.file;
    let src = &caller.text;
    if limit == 0 || file.lang != Lang::Go || !supported_file(file, src) {
        return Vec::new();
    }
    let mut bodies: Vec<_> = (0..file.symbols.len())
        .filter_map(|symbol| signature(file, src, symbol))
        .collect();
    bodies.sort_unstable_by_key(|s| s.body_open);
    if bodies.windows(2).any(|w| w[0].body_close >= w[1].body_open) {
        return Vec::new();
    }
    let by_name: HashMap<_, _> = bodies
        .iter()
        .enumerate()
        .map(|(i, sig)| (file.text(src, sig.name), i))
        .collect();
    let mut certain = vec![true; bodies.len()];
    let mut sites = Vec::new();
    for (i, t) in file.tokens.iter().enumerate() {
        if t.kind != Tk::Ident {
            continue;
        }
        let Some(&n) = by_name.get(file.text(src, i)) else {
            continue;
        };
        let sig = bodies[n];
        if i == sig.name || !certain[n] {
            continue;
        }
        let Some(close) = direct_call(file, src, i, sig, &bodies) else {
            certain[n] = false;
            continue;
        };
        if sites.len() < limit
            && ordinary_go_scope(file, i)
            && arguments(file, src, i + 1, close) == Some(sig.count)
        {
            sites.push((
                n,
                GoWorkspaceCall {
                    token: i,
                    supplied: sig.count,
                },
            ));
        }
    }
    sites
        .into_iter()
        .filter_map(|(n, site)| certain[n].then_some(site))
        .collect()
}

/// The caller was proven as a complete package member. Re-read and compare
/// its exact file-local signature with the same package-wide predeclared
/// evidence as the cross-file path; do not emit another arity diagnostic.
pub(super) fn go_local_package_check(
    caller: &super::super::index::Source,
    site: &GoWorkspaceCall,
    proof: &GoWorkspaceLiteralProof<'_>,
    errors: &mut Vec<(Span, String)>,
) {
    let f = &caller.file;
    let src = &caller.text;
    let name = f.text(src, site.token);
    let Some(symbol) = f.named(name).next() else {
        return;
    };
    let Some(sig) = signature(f, src, symbol) else {
        return;
    };
    if sig.count == site.supplied
        && errors.len() < super::MAX_DIAGNOSTICS
        && go_workspace_argument_types(caller, sig, caller, site.token, proof, errors)
    {
        go_workspace_result_type(caller, sig, caller, site.token, proof, errors);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GoLiteralCategory {
    Boolean,
    String,
    Numeric,
}

impl GoLiteralCategory {
    fn description(self) -> &'static str {
        match self {
            Self::Boolean => "boolean",
            Self::String => "string",
            Self::Numeric => "numeric",
        }
    }
}

const GO_PRIMITIVE_NAMES: &[&str] = &[
    "bool",
    "string",
    "byte",
    "rune",
    "int",
    "int8",
    "int16",
    "int32",
    "int64",
    "uint",
    "uint8",
    "uint16",
    "uint32",
    "uint64",
    "uintptr",
    "float32",
    "float64",
    "complex64",
    "complex128",
];

fn go_type_category(name: &str) -> Option<GoLiteralCategory> {
    if !GO_PRIMITIVE_NAMES.contains(&name) {
        return None;
    }
    Some(match name {
        "bool" => GoLiteralCategory::Boolean,
        "string" => GoLiteralCategory::String,
        _ => GoLiteralCategory::Numeric,
    })
}

#[derive(Clone, Copy)]
enum BooleanEvidence<'a> {
    Absent,
    Unique(&'a super::super::index::Source, usize),
    Ambiguous,
}

/// Request-local predeclared-name evidence from the independently proven
/// whole package. This does not infer aliases or arbitrary Go types.
pub(super) struct GoWorkspaceLiteralProof<'a> {
    types: HashSet<&'static str>,
    booleans: [BooleanEvidence<'a>; 2],
}

fn go_boolean_index(name: &str) -> Option<usize> {
    match name {
        "true" => Some(0),
        "false" => Some(1),
        _ => None,
    }
}

/// Potential package-scope declaration-name positions, including grouped
/// type/var/const specifications and newline/semicolon boundaries which
/// a partial parser might not have recognized as declarations. This is
/// intentionally conservative: e.g. an unnamed signature's `(int)`
/// also suppresses type checking of `int` for this package.
fn possible_go_package_binding(file: &File, src: &str, token: usize) -> bool {
    let Some(prev) = token.checked_sub(1) else {
        return true;
    };
    matches!(
        file.text(src, prev),
        "type" | "var" | "const" | "func" | "package" | "import" | "(" | "[" | "," | ";" | "{"
    ) || newline_between(file, src, prev, token)
}

/// The package proof already excludes parsed predeclared-name symbols.
/// Add an independent lexical veto on possible hidden package-level
/// declarations. Boolean literals are more subtle (local shadowing); a
/// category claim is made only when that spelling occurs once in the
/// complete package and exactly at the selected literal argument token.
pub(super) fn go_workspace_literal_proof<'a>(
    sources: impl Iterator<Item = &'a super::super::index::Source>,
) -> GoWorkspaceLiteralProof<'a> {
    let mut proof = GoWorkspaceLiteralProof {
        types: GO_PRIMITIVE_NAMES.iter().copied().collect(),
        booleans: [BooleanEvidence::Absent; 2],
    };
    for source in sources {
        let f = &source.file;
        let src = &source.text;
        for symbol in &f.symbols {
            proof.types.remove(symbol.name.as_ref());
            if let Some(n) = go_boolean_index(&symbol.name) {
                proof.booleans[n] = BooleanEvidence::Ambiguous;
            }
        }
        let mut brace_depth = 0usize;
        for (i, token) in f.tokens.iter().enumerate() {
            let word = f.text(src, i);
            if token.kind == Tk::Op {
                match word {
                    "{" => brace_depth = brace_depth.saturating_add(1),
                    "}" => brace_depth = brace_depth.saturating_sub(1),
                    _ => {}
                }
            }
            if token.kind != Tk::Ident {
                continue;
            }
            if brace_depth == 0
                && proof.types.contains(word)
                && possible_go_package_binding(f, src, i)
            {
                proof.types.remove(word);
            }
            if let Some(n) = go_boolean_index(word) {
                proof.booleans[n] = match proof.booleans[n] {
                    BooleanEvidence::Absent => BooleanEvidence::Unique(source, i),
                    _ => BooleanEvidence::Ambiguous,
                };
            }
        }
    }
    proof
}

/// Ordinary decimal/base-prefixed numeric literal subset, including the
/// imaginary suffix. All are treated as one untyped numeric category;
/// representability, ranges, integer/float/complex widths are never
/// diagnosed by this checker.
fn go_numeric_literal(text: &str) -> bool {
    let core = text.strip_suffix('i').unwrap_or(text);
    if decimal_core(core).is_some() {
        return true;
    }
    let Some((digits, radix)) = [
        ("0x", 16),
        ("0X", 16),
        ("0b", 2),
        ("0B", 2),
        ("0o", 8),
        ("0O", 8),
    ]
    .into_iter()
    .find_map(|(prefix, radix)| core.strip_prefix(prefix).map(|d| (d, radix))) else {
        return false;
    };
    digits.chars().any(|c| c.is_digit(radix))
        && digits.chars().all(|c| c == '_' || c.is_digit(radix))
}

fn go_literal_category(
    caller: &super::super::index::Source,
    start: usize,
    next: usize,
    proof: &GoWorkspaceLiteralProof<'_>,
) -> Option<GoLiteralCategory> {
    let f = &caller.file;
    let src = &caller.text;
    let token = if next == start + 2 && matches!(f.text(src, start), "+" | "-") {
        start + 1
    } else if next == start + 1 {
        start
    } else {
        return None;
    };
    let t = f.tokens.get(token)?;
    let word = f.text(src, token);
    match t.kind {
        Tk::Number if go_numeric_literal(word) => Some(GoLiteralCategory::Numeric),
        Tk::Str if token == start && atom(f, src, token) => match word.as_bytes().first() {
            Some(b'"') => Some(GoLiteralCategory::String),
            Some(b'\'') => Some(GoLiteralCategory::Numeric), // untyped rune
            _ => None,
        },
        Tk::Ident if token == start => {
            let n = go_boolean_index(word)?;
            match proof.booleans[n] {
                BooleanEvidence::Unique(source, at)
                    if std::ptr::eq(source, caller) && at == token =>
                {
                    Some(GoLiteralCategory::Boolean)
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// Check a preselected direct ordinary Go return literal only after the
/// same complete-package proof used by existing argument diagnostics.
pub(super) fn go_return_literal_check(
    caller: &super::super::index::Source,
    site: &super::go_return_arity::LiteralReturnSite,
    proof: &GoWorkspaceLiteralProof<'_>,
    errors: &mut Vec<(Span, String)>,
) {
    if errors.len() >= super::MAX_DIAGNOSTICS {
        return;
    }
    let f = &caller.file;
    let src = &caller.text;
    let spelling = f.text(src, site.ty);
    let Some(expected) = go_type_category(spelling) else {
        return;
    };
    if !proof.types.contains(spelling) {
        return;
    }
    let Some(actual) = go_literal_category(caller, site.start, site.next, proof) else {
        return;
    };
    if actual != expected {
        errors.push((
            (f.tokens[site.start].start, f.tokens[site.next - 1].end),
            format!(
                "Return expects `{spelling}`, found an incompatible {} literal.",
                actual.description()
            ),
        ));
    }
}

/// Only a single direct, explicitly typed primitive local or ordinary
/// named parameter. Called solely after the existing whole-package proof;
/// neither Symbol.ty inference nor a name-only/foreign scope guess suffices.
fn go_direct_typed_argument(
    caller: &super::super::index::Source,
    at: usize,
    next: usize,
    proof: &GoWorkspaceLiteralProof<'_>,
) -> Option<GoLiteralCategory> {
    let f = &caller.file;
    let src = &caller.text;
    if next != at + 1
        || !identifier(f, src, at)
        || f.declaration(at).is_some()
        || f.roles.contains_key(&(at as u32))
        || f.aliased.contains_key(&(at as u32))
    {
        return None;
    }
    let token = f.tokens.get(at)?;
    let mut named = f.named(f.text(src, at));
    let id = named.next()?;
    if named.next().is_some() {
        return None;
    }
    let sym = f.symbols.get(id)?;
    let scope = f.scopes.get(sym.scope as usize)?;
    if sym.rename_unsafe
        || sym.import.is_some()
        || !sym.container.is_empty()
        || sym.at.0 >= token.start
        || sym.from > token.start
        || sym.scope == 0
        || f.scope_of.get(at).copied() != Some(sym.scope)
        || !matches!(scope.kind, ScopeKind::Function | ScopeKind::Block)
        || !f.visible(id, token.start, true)
    {
        return None;
    }
    let decl = f.tokens.binary_search_by_key(&sym.at.0, |t| t.start).ok()?;
    // Independently veto potential hidden same-name declarations, including
    // short/range bindings or partially recovered declaration groups. The
    // exact use and declaration are exempt; other lexical ambiguous uses
    // intentionally suppress this optional diagnostic.
    if f.tokens.iter().enumerate().take(at).any(|(i, t)| {
        i != decl
            && t.kind == Tk::Ident
            && f.text(src, i) == f.text(src, at)
            && (possible_go_package_binding(f, src, i)
                || matches!(f.text(src, i + 1), "=" | ":=" | "," | ":"))
    }) {
        return None;
    }
    let ty = decl + 1;
    let spelling = f.text(src, ty);
    let category = go_type_category(spelling)?;
    if sym.ty.as_ref() != spelling
        || f.declaration(decl) != Some(id)
        || !go_local_annotation_unshadowed(caller, ty, proof)
    {
        return None;
    }
    match sym.kind {
        Kind::Variable => {
            let var = decl.checked_sub(1)?;
            if !is(f, src, var, "var") || !go_statement_start(f, src, var) {
                return None;
            }
            // An ordinary explicit scalar declaration, optionally followed
            // by a single atomic initializer. Recheck the parser's exact
            // span and statement ending, never scan for a later semicolon.
            let end = f.tokens.binary_search_by_key(&sym.full.1, |t| t.end).ok()?;
            if end != ty
                && (!is(f, src, ty + 1, "=") || argument_atom(f, src, ty + 2, end + 1) != Some(end))
            {
                return None;
            }
            if !matches!(f.text(src, end + 1), ";" | "}")
                && !go_statement_after(f, src, end, end + 1)
            {
                return None;
            }
            if exact_go_local_annotation(f, src, decl, ty, end) != Some(id) {
                return None;
            }
        }
        Kind::Parameter => {
            if scope.kind != ScopeKind::Function
                || !matches!(f.text(src, ty + 1), "," | ")")
                || !declared_parameter(f, src, decl)
            {
                return None;
            }
            // Its enclosing function must itself pass the same exact
            // signature proof; do not accept a closure, receiver, named
            // result, variadic, or a recovered parameter in an unknown body.
            let function = f
                .tokens
                .binary_search_by_key(&scope.span.0, |t| t.start)
                .ok()?;
            if !is(f, src, function, "func") {
                return None;
            }
            let sig = signature(f, src, f.declaration(function + 1)?)?;
            if decl < sig.name + 2
                || ty >= sig.params_close
                || f.scope_of.get(decl).copied() != Some(sym.scope)
            {
                return None;
            }
            if f.tokens.get(sig.body_close)?.end != scope.span.1 {
                return None;
            }
        }
        _ => return None,
    }
    Some(category)
}

fn go_workspace_argument_types(
    target: &super::super::index::Source,
    sig: Signature,
    caller: &super::super::index::Source,
    call: usize,
    proof: &GoWorkspaceLiteralProof<'_>,
    errors: &mut Vec<(Span, String)>,
) -> bool {
    let f = &target.file;
    let tf = &target.text;
    let cf = &caller.file;
    let src = &caller.text;
    let Some(close) = pair(cf, src, call + 1, "(", ")") else {
        return false;
    };
    let mut param = sig.name + 2;
    let mut arg = call + 2;
    let mut number = 1;
    let name = cf.text(src, call);
    let mut all_proven = true;
    while param < sig.params_close {
        // Re-read the same exact named parameter grouping that signature()
        // certified. No inferred/unnamed/generic/variadic parameter types.
        let mut group_count = 0;
        loop {
            if param >= sig.params_close || !declared_parameter(f, tf, param) {
                return false;
            }
            group_count += 1;
            param += 1;
            if param >= sig.params_close || !is(f, tf, param, ",") {
                break;
            }
            param += 1;
        }
        let spelling = f.text(tf, param);
        let Some(expected) = go_type_category(spelling) else {
            return false;
        };
        let proven_type = proof.types.contains(spelling);
        param += 1;
        param += usize::from(param < sig.params_close);
        for _ in 0..group_count {
            if errors.len() >= super::MAX_DIAGNOSTICS {
                return false;
            }
            let Some(actual_arg) = argument(cf, src, arg, close) else {
                return false;
            };
            if proven_type {
                if let Some(actual) = go_literal_category(caller, arg, actual_arg.next, proof) {
                    if expected != actual {
                        all_proven = false;
                        errors.push((
                            (cf.tokens[arg].start, cf.tokens[actual_arg.next - 1].end),
                            format!(
                                "Function '{name}' argument {number} expects `{spelling}`, found an incompatible {} literal.",
                                actual.description()
                            ),
                        ));
                    }
                } else {
                    // Keep the existing literal-only result-annotation
                    // dependency unchanged; these typed values add only
                    // a direct argument category mismatch diagnostic.
                    all_proven = false;
                    if let Some(actual) =
                        go_direct_typed_argument(caller, arg, actual_arg.next, proof)
                    {
                        if expected != actual {
                            errors.push((
                                (cf.tokens[arg].start,cf.tokens[arg].end),
                                format!("Function '{name}' argument {number} expects `{spelling}`, found an incompatible {} value.",actual.description()),
                            ));
                        }
                    }
                }
            } else {
                all_proven = false;
            }
            number += 1;
            arg = actual_arg.next;
            arg += usize::from(arg < close);
        }
    }
    all_proven && arg == close
}

fn go_statement_start(file: &File, src: &str, token: usize) -> bool {
    token.checked_sub(1).is_some_and(|prev| {
        matches!(file.text(src, prev), "{" | "}" | ";")
            || go_statement_after(file, src, prev, token)
    })
}

/// Re-read a single explicit typed local declaration and require its
/// exact parser binding/span/scope. Never use an inferred Symbol.ty by
/// itself, or guess through multiple declaration names.
fn exact_go_local_annotation(
    file: &File,
    src: &str,
    name: usize,
    ty: usize,
    end: usize,
) -> Option<usize> {
    let id = file.declaration(name)?;
    let symbol = file.symbols.get(id)?;
    let name_token = file.tokens.get(name)?;
    let spelling = file.text(src, ty);
    let end_byte = file.tokens.get(end)?.end;
    let mut named = file.named(file.text(src, name));
    if !identifier(file, src, name)
        || go_type_category(spelling).is_none()
        || symbol.kind != Kind::Variable
        || symbol.scope == 0
        || symbol.rename_unsafe
        || symbol.import.is_some()
        || !symbol.container.is_empty()
        || symbol.at != (name_token.start, name_token.end)
        || symbol.full != (name_token.start, end_byte)
        || symbol.head != symbol.full
        || symbol.from != end_byte
        || symbol.ty.as_ref() != spelling
        || named.next() != Some(id)
        || named.next().is_some()
        || file.scope_of.get(name).copied() != Some(symbol.scope)
        || file.scope_of.get(ty).copied() != Some(symbol.scope)
    {
        return None;
    }
    Some(id)
}

/// Only an exact single-name `var x bool = f(...)` initializer or the
/// immediately adjacent bare declaration and assignment
/// `var x bool; x = f(...)` (including Go's newline semicolon).
fn go_result_annotation(
    caller: &super::super::index::Source,
    call: usize,
    close: usize,
) -> Option<usize> {
    let f = &caller.file;
    let src = &caller.text;
    let lhs = call.checked_sub(2)?;
    if !is(f, src, call - 1, "=") {
        return None;
    }
    if let Some(var) = call.checked_sub(4).filter(|&i| is(f, src, i, "var")) {
        if !go_statement_start(f, src, var) {
            return None;
        }
        let ty = lhs;
        let id = exact_go_local_annotation(f, src, var + 1, ty, close)?;
        return (f.scope_of.get(call).copied() == Some(f.symbols[id].scope)).then_some(ty);
    }

    // Bare assignment must immediately follow the explicit declaration;
    // no intervening statement, initialization, or shadowing/rebinding.
    let previous = lhs.checked_sub(1)?;
    let ty = if is(f, src, previous, ";") {
        previous.checked_sub(1)?
    } else if newline_between(f, src, previous, lhs) {
        previous
    } else {
        return None;
    };
    let name = ty.checked_sub(1)?;
    let var = name.checked_sub(1)?;
    if !is(f, src, var, "var")
        || !go_statement_start(f, src, var)
        || !identifier(f, src, lhs)
        || f.text(src, lhs) != f.text(src, name)
        || f.declaration(lhs).is_some()
        || f.roles.contains_key(&(lhs as u32))
        || f.aliased.contains_key(&(lhs as u32))
    {
        return None;
    }
    let id = exact_go_local_annotation(f, src, name, ty, ty)?;
    let scope = f.symbols[id].scope;
    if f.scope_of.get(lhs).copied() != Some(scope)
        || f.scope_of.get(call).copied() != Some(scope)
        || !f.visible(id, f.tokens[lhs].start, true)
    {
        return None;
    }
    Some(ty)
}

/// A local type annotation can shadow a predeclared primitive independently
/// of the target's package-level return spelling. In addition to the
/// package declaration proof, veto other same-spelling tokens in possible
/// local declaration/short-assignment positions. Exempt only the exact
/// explicit type token we already verified.
fn go_local_annotation_unshadowed(
    caller: &super::super::index::Source,
    ty: usize,
    proof: &GoWorkspaceLiteralProof<'_>,
) -> bool {
    let f = &caller.file;
    let src = &caller.text;
    let name = f.text(src, ty);
    proof.types.contains(name)
        && f.named(name).next().is_none()
        && !f.tokens.iter().enumerate().any(|(i, t)| {
            i != ty
                && t.kind == Tk::Ident
                && f.text(src, i) == name
                && (possible_go_package_binding(f, src, i)
                    || matches!(f.text(src, i + 1), "=" | ":=" | "," | ":"))
        })
}

/// Only an exact declared single primitive return, compared against a
/// proven explicit local type. Go typed numeric widths may be incompatible
/// too, but this deliberately reports broad category mismatches only.
fn go_workspace_result_type(
    target: &super::super::index::Source,
    sig: Signature,
    caller: &super::super::index::Source,
    call: usize,
    proof: &GoWorkspaceLiteralProof<'_>,
    errors: &mut Vec<(Span, String)>,
) {
    if errors.len() >= super::MAX_DIAGNOSTICS {
        return;
    }
    let f = &target.file;
    let tf = &target.text;
    let result_token = sig.params_close + 1;
    if result_token + 1 != sig.body_open {
        return;
    }
    let result = f.text(tf, result_token);
    let Some(actual) = go_type_category(result) else {
        return;
    };
    if !proof.types.contains(result) {
        return;
    }
    let cf = &caller.file;
    let src = &caller.text;
    let Some(close) = pair(cf, src, call + 1, "(", ")") else {
        return;
    };
    let Some(ty) = go_result_annotation(caller, call, close) else {
        return;
    };
    let expected = cf.text(src, ty);
    let Some(expected_category) = go_type_category(expected) else {
        return;
    };
    if expected_category == actual || !go_local_annotation_unshadowed(caller, ty, proof) {
        return;
    }
    let token = &cf.tokens[call];
    let name = cf.text(src, call);
    errors.push((
        (token.start, token.end),
        format!("Function '{name}' returns `{result}`, but this annotation expects `{expected}`."),
    ));
}

/// Re-read the exact verified target's ordinary declaration, rather than
/// guessing arity from a stale workspace symbol. Category mismatches
/// require separate whole-package predeclared-name evidence; without it
/// this remains the Stage11 arity-only check.
pub(super) fn go_workspace_check(
    target: &super::super::index::Source,
    definition: Span,
    caller: &super::super::index::Source,
    site: &GoWorkspaceCall,
    literal_proof: Option<&GoWorkspaceLiteralProof<'_>>,
    errors: &mut Vec<(Span, String)>,
) {
    if errors.len() >= super::MAX_DIAGNOSTICS
        || target.file.lang != Lang::Go
        || caller.file.lang != Lang::Go
        || !supported_file(&target.file, &target.text)
    {
        return;
    }
    let f = &target.file;
    let name = f.tokens.partition_point(|t| t.start < definition.0);
    let Some(token) = f.tokens.get(name) else {
        return;
    };
    if (token.start, token.end) != definition {
        return;
    }
    let Some(symbol) = f.declaration(name) else {
        return;
    };
    let Some(sig) = signature(f, &target.text, symbol) else {
        return;
    };
    let Some(call_token) = caller.file.tokens.get(site.token) else {
        return;
    };
    let written = caller.file.text(&caller.text, site.token);
    if sig.name != name || f.text(&target.text, name) != written {
        return;
    }
    if site.supplied != sig.count {
        errors.push((
            (call_token.start, call_token.end),
            format!(
                "Function '{written}' expects {} argument(s), but this call supplies {}.",
                sig.count, site.supplied
            ),
        ));
    } else if let Some(proof) = literal_proof {
        // An independently proven compatible literal argument list is
        // required before comparing the declared result category. Empty
        // arguments satisfy the proof; unknown expressions do not.
        if go_workspace_argument_types(target, sig, caller, site.token, proof, errors) {
            go_workspace_result_type(target, sig, caller, site.token, proof, errors);
        }
    }
}

/// Compare a separately verified workspace function definition with a
/// literal-only call in another synchronized buffer. Module identity and
/// unique resolver proof are the caller's responsibility; this function
/// reuses the local signature and primitive category checks, requiring a
/// plain public declaration and a full argument list of literal atoms.
pub(super) fn workspace_literal_check(
    target: &super::super::index::Source,
    definition: Span,
    caller: &super::super::index::Source,
    callee: usize,
    export_name: &str,
    errors: &mut Vec<(Span, String)>,
) {
    if errors.len() >= super::MAX_DIAGNOSTICS
        || !supported_file_with_modules(&target.file, &target.text, true)
        || target.file.lang != Lang::Rust
        || caller.file.lang != Lang::Rust
    {
        return;
    }
    let f = &target.file;
    let name = f.tokens.partition_point(|t| t.start < definition.0);
    let Some(token) = f.tokens.get(name) else {
        return;
    };
    if (token.start, token.end) != definition {
        return;
    }
    let Some(symbol) = f.declaration(name) else {
        return;
    };
    let Some(sig) = signature(f, &target.text, symbol) else {
        return;
    };
    if sig.name != name || name < 2 || !is(f, &target.text, name - 2, "pub") {
        return;
    }
    let cf = &caller.file;
    let src = &caller.text;
    let Some(call_token) = cf.tokens.get(callee) else {
        return;
    };
    // The resolver and independent import proof establish the written
    // alias. The target name itself must still match the explicit import
    // export name rather than trusting a similarly spelled declaration.
    if export_name != f.text(&target.text, name) {
        return;
    }
    let Some(close) = pair(cf, src, callee + 1, "(", ")") else {
        return;
    };
    // No partial prefix or unknown argument, even for arity. Unlike the
    // local checker this first workspace pass accepts only literal atoms.
    let literal_argument = |start| {
        let end = argument_atom(cf, src, start, close)?;
        let category = rust_literal(cf, src, end)?;
        if !argument_boundary(cf, src, end + 1, close) {
            return None;
        }
        Some((end, category))
    };
    let mut count = 0usize;
    let mut i = callee + 2;
    while i < close {
        let Some((end, _)) = literal_argument(i) else {
            return;
        };
        count += 1;
        i = end + 1;
        i += usize::from(i < close);
    }
    let name = cf.text(src, callee);
    if count != sig.count {
        errors.push((
            (call_token.start, call_token.end),
            format!(
                "Function '{name}' expects {} argument(s), but this call supplies {}.",
                sig.count, count
            ),
        ));
        return;
    }
    let mut param = sig.name + 2;
    let mut arg = callee + 2;
    for n in 0..count {
        if errors.len() >= super::MAX_DIAGNOSTICS {
            break;
        }
        let Some(expected) = rust_parameter(f, &target.text, param, sig.params_close) else {
            return;
        };
        let Some((end, actual)) = literal_argument(arg) else {
            return;
        };
        let span = (cf.tokens[arg].start, cf.tokens[end].end);
        if f.named(expected.base).next().is_none() && expected.category.incompatible(actual) {
            errors.push((
                span,
                format!(
                    "Function '{name}' argument {} expects `{}`, found an incompatible {} literal.",
                    n + 1,
                    expected.spelling,
                    actual.description()
                ),
            ));
        }
        param = expected.next + usize::from(expected.next < sig.params_close);
        arg = end + 1;
        arg += usize::from(arg < close);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diagnostics(lang: Lang, src: &str) -> Vec<(Span, String)> {
        let file = crate::code::analyze(lang, src).unwrap();
        let mut errors = Vec::new();
        check(&file, src, &mut errors);
        errors
    }

    fn bad(lang: Lang, src: &str, name: &str, expected: usize, actual: usize) {
        let found = diagnostics(lang, src);
        assert_eq!(found.len(), 1, "{src:?}: {found:?}");
        let ((a, b), message) = &found[0];
        assert_eq!(&src[*a as usize..*b as usize], name);
        assert!(
            message.contains(&format!("expects {expected} argument(s)")),
            "{message}"
        );
        assert!(message.contains(&format!("supplies {actual}")), "{message}");
    }

    fn good(lang: Lang, src: &str) {
        let found = diagnostics(lang, src);
        assert!(found.is_empty(), "{src:?}: {found:?}");
    }

    fn bad_type(src: &str, literal: &str, argument: usize, expected: &str, actual: &str) {
        let found = diagnostics(Lang::Rust, src);
        assert_eq!(found.len(), 1, "{src:?}: {found:?}");
        let ((a, b), message) = &found[0];
        assert_eq!(&src[*a as usize..*b as usize], literal);
        assert!(
            message.contains(&format!("argument {argument} expects `{expected}`"))
                && message.contains(&format!("incompatible {actual} literal")),
            "{message}"
        );
    }

    fn go_source(name: &str, text: &str) -> crate::code::index::Source {
        crate::code::index::Source::new(
            format!("file:///workspace/p/{name}.go"),
            Lang::Go,
            text.into(),
        )
        .unwrap()
    }

    #[test]
    fn go_workspace_return_literal_categories_require_predeclared_proof() {
        for (body, peer, wanted) in [
            (
                "func f() bool { return 1 }",
                "",
                Some(("1", "bool", "numeric")),
            ),
            (
                "func f() int { return \"🌱\" }",
                "",
                Some(("\"🌱\"", "int", "string")),
            ),
            (
                "func f() string { return true }",
                "",
                Some(("true", "string", "boolean")),
            ),
            ("func f() bool { return 1 }", "type bool int", None),
            (
                "func f() string { return true }",
                "const true = \"x\"",
                None,
            ),
            ("func f() int { return 1 }", "", None),
            ("func f() string { return \"x\" }", "", None),
            ("func f() bool { return false }", "", None),
            ("func f() bool { return (1) }", "", None),
            ("func f() (x bool) { return 1 }", "", None),
            (
                "func f() bool { if 1 == 1 { return 1 }; return false }",
                "",
                None,
            ),
            ("func f() any { return 1 }", "", None),
            ("func f(n int) bool { return n }", "", None),
            ("func f() bool { return 1, 2 }", "", None),
            ("func f() bool { return\n1 }", "", None),
        ] {
            let src = format!("package p\n{body}");
            let caller = go_source("caller", &src);
            let peer = go_source("peer", &format!("package p\n{peer}"));
            let proof = go_workspace_literal_proof([&caller, &peer].into_iter());
            let sites =
                super::super::go_return_arity::literal_sites(&caller.file, &caller.text, 24);
            let mut errors = Vec::new();
            for site in &sites {
                go_return_literal_check(&caller, site, &proof, &mut errors);
            }
            if let Some((span, ty, cat)) = wanted {
                assert_eq!(errors.len(), 1, "{body:?} {errors:?}");
                let ((a, b), msg) = &errors[0];
                assert_eq!(&src[*a as usize..*b as usize], span);
                assert_eq!(
                    msg,
                    &format!("Return expects `{ty}`, found an incompatible {cat} literal.")
                );
            } else {
                assert!(errors.is_empty(), "{body:?} {errors:?}");
            }
        }
    }

    #[test]
    fn go_local_package_sites_only_matching_arity_and_proven_categories() {
        let caller = go_source("caller", "package p\nfunc take(a bool) int{return 1}\nfunc run(){take(1);var x bool=take(true);_=x;take()}");
        let sites = go_local_package_sites(&caller, 24);
        assert_eq!(sites.len(), 2);
        let mut errors = Vec::new();
        let proof = go_workspace_literal_proof(std::iter::once(&caller));
        for site in &sites {
            go_local_package_check(&caller, site, &proof, &mut errors);
        }
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(errors[0].1.contains("argument 1 expects `bool`"));
        assert!(errors[1]
            .1
            .contains("returns `int`, but this annotation expects `bool`"));
        let shadow = go_source(
            "shadow",
            "package p\nfunc take(a bool) int{return 1}\nfunc run(){take := func(a int){};take(1)}",
        );
        assert!(go_local_package_sites(&shadow, 24).is_empty());
    }

    #[test]
    fn go_workspace_arity_is_single_valued_and_checks_plain_package_functions() {
        let caller = go_source(
            "caller",
            "package p\nfunc run(){ take((1+2)); take(1,2); take(pair()); take(1,2,3) }",
        );
        let sites = go_workspace_sites(&caller, 24);
        assert_eq!(sites.len(), 3);
        let target = go_source("target", "package p\nfunc take(a,b int){}");
        let symbol = &target.file.symbols[target.file.named("take").next().unwrap()];
        let mut errors = Vec::new();
        for site in &sites {
            go_workspace_check(&target, symbol.at, &caller, site, None, &mut errors);
        }
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(errors[0].1.contains("expects 2 argument(s)"));
        assert!(errors[0].1.contains("supplies 1"));
        assert!(errors[1].1.contains("supplies 3"));
        for ((a, b), _) in &errors {
            assert_eq!(&caller.text[*a as usize..*b as usize], "take");
        }
        // A named Go predeclared type may be shadowed in the package.
        // Only the count is asserted, not literal or variable types.
        let caller = go_source("caller", "package p\nfunc run(){take(1,true)}");
        let target = go_source(
            "target",
            "package p\ntype int = string\nfunc take(a,b int){}",
        );
        let symbol = &target.file.symbols[target.file.named("take").next().unwrap()];
        let mut errors = Vec::new();
        let sites = go_workspace_sites(&caller, 24);
        assert_eq!(sites.len(), 1);
        go_workspace_check(&target, symbol.at, &caller, &sites[0], None, &mut errors);
        assert!(errors.is_empty());
    }

    #[test]
    fn go_workspace_arity_declines_shadowed_and_uncertain_contexts() {
        for source in [
            "package p\nfunc take(a int){}\nfunc run(){take(1)}",
            "package p\nfunc run(){take := func(a int){}; take(1)}",
            "package p\nfunc run(){f:=take; f(1); take(1)}",
            "package p\nfunc run(){take[int](1); take(1)}",
            "package p\nfunc run(){obj.take(1); take(1)}",
            "package p\nfunc run(){take(pair())}",
            "package p\nfunc run(){xs:=[]int{1}; take(xs...)}",
            "package p\nfunc run(){take(<-ch)}",
            "package p\nfunc run(){take\n(1)}",
            "package p\nimport \"fmt\"\nfunc run(){take(1);fmt.Println()}",
            "//go:build linux\npackage p\nfunc run(){take(1)}",
        ] {
            let caller = go_source("caller", source);
            assert!(
                go_workspace_sites(&caller, 24)
                    .iter()
                    .all(|site| caller.file.text(&caller.text, site.token()) != "take"),
                "{source}"
            );
        }
        // An uncertain occurrence after the candidate cap must still
        // veto the earlier candidate binding.
        let caller = go_source(
            "caller",
            "package p\nfunc run(){take(1); take(2); f:=take; _=f}",
        );
        assert!(go_workspace_sites(&caller, 1).is_empty());

        let caller = go_source("caller", "package p\nfunc run(){take(1)}");
        let sites = go_workspace_sites(&caller, 24);
        assert_eq!(sites.len(), 1);
        for source in [
            "package p\nfunc take(a,b int, rest ...int){}",
            "package p\nfunc take[T any](a,b T){}",
            "package p\nfunc take(int,string){}",
            "package p\nfunc (x T) take(a,b int){}",
            "package p\nfunc take(a,b int)",
        ] {
            let target = go_source("target", source);
            if let Some(id) = target.file.named("take").next() {
                let mut errors = Vec::new();
                go_workspace_check(
                    &target,
                    target.file.symbols[id].at,
                    &caller,
                    &sites[0],
                    None,
                    &mut errors,
                );
                assert!(errors.is_empty(), "{source}: {errors:?}");
            };
        }
    }

    fn go_literal_findings(
        caller_code: &str,
        target_code: &str,
        extra_code: Option<&str>,
    ) -> Vec<(Span, String)> {
        let caller = go_source("caller", caller_code);
        let target = go_source("target", target_code);
        let extra = extra_code.map(|code| go_source("extra", code));
        let proof =
            go_workspace_literal_proof([&caller, &target].into_iter().chain(extra.as_ref()));
        let symbol = &target.file.symbols[target.file.named("take").next().unwrap()];
        let mut errors = Vec::new();
        for site in go_workspace_sites(&caller, 24) {
            go_workspace_check(
                &target,
                symbol.at,
                &caller,
                &site,
                Some(&proof),
                &mut errors,
            );
        }
        errors
    }

    #[test]
    fn go_workspace_literal_categories_compare_only_proven_primitive_arguments() {
        let caller = "package p\nfunc run(){take(1,2,\"🌱\",42,'a')}";
        let found = go_literal_findings(
            caller,
            "package p\nfunc take(a bool,b string,c int,d float64,e complex128){}",
            None,
        );
        assert_eq!(found.len(), 3, "{found:?}");
        for (n, literal, ty) in [(0, "1", "bool"), (1, "2", "string"), (2, "\"🌱\"", "int")] {
            let ((a, b), msg) = &found[n];
            assert_eq!(&caller[*a as usize..*b as usize], literal);
            assert!(msg.contains(&format!("expects `{ty}`")), "{msg}");
        }
        for (argument, ty, category) in [
            ("true", "int", "boolean"),
            ("'a'", "string", "numeric"),
            ("0xff", "bool", "numeric"),
            ("-2", "string", "numeric"),
            ("1i", "string", "numeric"),
            ("\"ok\"", "bool", "string"),
        ] {
            let caller = format!("package p\nfunc run(){{take({argument})}}");
            let target = format!("package p\nfunc take(a {ty}){{}}");
            let found = go_literal_findings(&caller, &target, None);
            assert_eq!(found.len(), 1, "{caller}: {found:?}");
            assert!(
                found[0]
                    .1
                    .contains(&format!("incompatible {category} literal")),
                "{found:?}"
            );
        }
        let found = go_literal_findings(
            "package p\nfunc run(){take(1,true)}",
            "package p\nfunc take(a,b bool){}",
            None,
        );
        assert_eq!(found.len(), 1, "{found:?}");
    }

    #[test]
    fn go_workspace_literal_categories_preserve_untyped_numeric_and_decline_shadows() {
        for (caller, target, extra) in [
            (
                "package p\nfunc run(){take(1)}",
                "package p\nfunc take(a float64){}",
                None,
            ),
            (
                "package p\nfunc run(){take(1i)}",
                "package p\nfunc take(a complex128){}",
                None,
            ),
            (
                "package p\nfunc run(){take('a')}",
                "package p\nfunc take(a int){}",
                None,
            ),
            (
                "package p\nfunc run(){take(256)}",
                "package p\nfunc take(a uint8){}",
                None,
            ),
            (
                "package p\nfunc run(){take(1+2)}",
                "package p\nfunc take(a bool){}",
                None,
            ),
            (
                "package p\nfunc run(){take(\"ok\")}",
                "package p\nfunc take(a int){}",
                Some("package p\ntype int = string"),
            ),
            (
                "package p\nfunc run(){take(true)}",
                "package p\nfunc take(a int){}",
                Some("package p\nconst true = 1"),
            ),
            (
                "package p\nfunc run(){true:=1;take(true)}",
                "package p\nfunc take(a int){}",
                None,
            ),
            (
                "package p\nfunc run(){take(true)}",
                "package p\nfunc take(a int){_=true}",
                None,
            ),
            (
                "package p\nfunc run(){take(nil)}",
                "package p\nfunc take(a bool){}",
                None,
            ),
            (
                "package p\nfunc run(){n:=true;take(n)}",
                "package p\nfunc take(a int){}",
                None,
            ),
        ] {
            let found = go_literal_findings(caller, target, extra);
            assert!(found.is_empty(), "{caller}: {found:?}");
        }
        // Arity still takes precedence over category diagnostics.
        let found = go_literal_findings(
            "package p\nfunc run(){take(1,2)}",
            "package p\nfunc take(a bool){}",
            None,
        );
        assert_eq!(found.len(), 1);
        assert!(found[0].1.contains("expects 1 argument(s)"));
    }

    #[test]
    fn go_workspace_declared_result_mismatch_requires_direct_explicit_annotation() {
        for (caller, target, actual, expected) in [
            (
                "package p\nfunc run(){var x bool=take();_=x}",
                "package p\nfunc take() int{return 1}",
                "int",
                "bool",
            ),
            (
                "package p\nfunc run(){var x bool; x=take();_=x}",
                "package p\nfunc take() int{return 1}",
                "int",
                "bool",
            ),
            (
                "package p\nfunc run(){var x bool\nx=take();_=x}",
                "package p\nfunc take() int{return 1}",
                "int",
                "bool",
            ),
            (
                "package p\nfunc run(){var x int=take();_=x}",
                "package p\nfunc take() string{return \"ok\"}",
                "string",
                "int",
            ),
            (
                "package p\nfunc run(){var x string=take(1);_=x}",
                "package p\nfunc take(n int) bool{return true}",
                "bool",
                "string",
            ),
        ] {
            let found = go_literal_findings(caller, target, None);
            assert_eq!(found.len(), 1, "{caller}: {found:?}");
            let ((a, b), message) = &found[0];
            assert_eq!(&caller[*a as usize..*b as usize], "take");
            assert_eq!(
                message,
                &format!(
                    "Function 'take' returns `{actual}`, but this annotation expects `{expected}`."
                )
            );
        }
    }

    #[test]
    fn go_workspace_result_mismatch_declines_unknowns_and_numeric_widths() {
        for (caller, target, extra) in [
            (
                "package p\nfunc run(){var x bool=take();_=x}",
                "package p\nfunc take() bool{return true}",
                None,
            ),
            (
                "package p\nfunc run(){var x float64=take();_=x}",
                "package p\nfunc take() int{return 1}",
                None,
            ),
            (
                "package p\nfunc run(){var x uint8=take();_=x}",
                "package p\nfunc take() int{return 1}",
                None,
            ),
            (
                "package p\nfunc run(){type B=bool;var x B=take();_=x}",
                "package p\nfunc take() bool{return true}",
                None,
            ),
            (
                "package p\nfunc run(){type bool=int;var x bool=take();_=x}",
                "package p\nfunc take() int{return 1}",
                None,
            ),
            (
                "package p\nfunc run(){var x bool=take();_=x}",
                "package p\nfunc take() int{return 1}",
                Some("package p\ntype bool=int"),
            ),
            (
                "package p\nfunc run(){x:=take();_=x}",
                "package p\nfunc take() int{return 1}",
                None,
            ),
            (
                "package p\nfunc run(){var x,y bool=take();_,_=x,y}",
                "package p\nfunc take()(int,bool){return 1,true}",
                None,
            ),
            (
                "package p\nfunc run(){var x bool;_=x;x=take()}",
                "package p\nfunc take() int{return 1}",
                None,
            ),
            (
                "package p\nfunc run(){var x bool=true;x=take();_=x}",
                "package p\nfunc take() int{return 1}",
                None,
            ),
            (
                "package p\nfunc run(){n:=1;var x bool=take(n);_=x}",
                "package p\nfunc take(a int) int{return 1}",
                None,
            ),
            (
                "package p\nfunc run(){var x bool=take(1+2);_=x}",
                "package p\nfunc take(a int) int{return 1}",
                None,
            ),
            (
                "package p\nfunc run(){var x bool=bool(take());_=x}",
                "package p\nfunc take() int{return 1}",
                None,
            ),
            (
                "package p\nfunc run(){var x bool=take()+1;_=x}",
                "package p\nfunc take() int{return 1}",
                None,
            ),
            (
                "package p\nfunc run(){var x bool=take();_=x}",
                "package p\nfunc take()(n int){return 1}",
                None,
            ),
        ] {
            let found = go_literal_findings(caller, target, extra);
            assert!(found.is_empty(), "{caller}: {found:?}");
        }
        // Existing argument diagnostics take precedence.
        let found = go_literal_findings(
            "package p\nfunc run(){var x bool=take(\"x\");_=x}",
            "package p\nfunc take(a int) int{return 1}",
            None,
        );
        assert_eq!(found.len(), 1);
        assert!(found[0].1.contains("argument 1"));
        assert!(!found[0].1.contains("returns"));
    }

    #[test]
    fn exact_local_rust_arity() {
        bad(
            Lang::Rust,
            "fn take(a: i32, b: i32) {} fn main() { take(1); }",
            "take",
            2,
            1,
        );
        bad(
            Lang::Rust,
            "pub fn zero() {} fn main() { zero(1); }",
            "zero",
            0,
            1,
        );
        bad(
            Lang::Rust,
            "fn take(a: i32) -> i32 { a } fn main() { let x = take(); }",
            "take",
            1,
            0,
        );
        bad(
            Lang::Rust,
            "fn take(a: i32) -> i32 { a } fn other() -> i32 { return take(1, 2); }",
            "take",
            1,
            2,
        );
        good(
            Lang::Rust,
            "fn take(a: i32, b: bool) {} fn main() { take(-1, true,); }",
        );
        good(
            Lang::Rust,
            "fn take(a: i32) -> i32 { a } fn other() -> i32 { take(1) }",
        );
        // Known primitive expressions count; unknown expressions remain skipped.
        good(Lang::Rust, "fn take(a: i32) {} fn main() { take(1 + 2); }");
        bad(
            Lang::Rust,
            "fn take(a: i32) {} fn main() { take(1 + 2); take(); }",
            "take",
            1,
            0,
        );
    }

    #[test]
    fn exact_local_go_arity_and_statement_boundaries() {
        bad(
            Lang::Go,
            "package main\nfunc take(a int, b int) {}\nfunc main(){ take(1, 2, 3) }",
            "take",
            2,
            3,
        );
        bad(
            Lang::Go,
            "package main\nfunc zero() {}\nfunc main(){\n zero(1)\n zero()\n}",
            "zero",
            0,
            1,
        );
        bad(
            Lang::Go,
            "package main\nfunc take(a int) int { return a }\nfunc other() int { return take() }",
            "take",
            1,
            0,
        );
        good(
            Lang::Go,
            "package main\nfunc take(a int, b bool) {}\nfunc main(){\n take(-1, true,)\n}",
        );
        good(
            Lang::Go,
            "package main\nfunc take(a int) int { return a }\nfunc main(){ x := take(1)\n _ = x }",
        );
        good(Lang::Go, "package main\nfunc take(a int, b int) {}\nfunc pair() (int,int) { return 1, 2 }\nfunc main(){ take(pair()) }");
    }

    #[test]
    fn go_single_valued_grouped_operator_expressions() {
        for src in [
            "package main\nfunc take(a,b int) {}\nfunc main(){ take((1 + 2) * 3) }",
            "package main\nfunc take(a,b int) {}\nfunc main(){ take(1 +\n2) }",
            "package main\nfunc take(a,b int) {}\nfunc main(){ n:=2; take(-n + 1) }",
            "package main\nfunc take(a,b int) {}\nfunc main(){ take(((1)),) }",
        ] {
            bad(Lang::Go, src, "take", 2, 1);
        }
        bad(
            Lang::Go,
            "package main\nfunc take(a int) {}\nfunc main(){ take(1+2, (3)) }",
            "take",
            1,
            2,
        );
        good(
            Lang::Go,
            "package main\nfunc take(a,b int) {}\nfunc main(){ take((1+2)*3, -2) }",
        );
        good(
            Lang::Go,
            "package main\nfunc take(a,b int) {}\nfunc pair() (int,int){return 1,2}\nfunc main(){ take(pair()) }",
        );
        good(
            Lang::Go,
            "package main\nfunc take(a,b int) {}\nfunc pair() (int,int){return 1,2}\nfunc main(){ take((pair())) }",
        );
        good(
            Lang::Go,
            "package main\nfunc take(a,b int) {}\nfunc pair() (int,int){return 1,2}\nfunc main(){ take(1+pair()) }",
        );
        good(
            Lang::Go,
            "package main\nfunc take(a,b int) {}\nfunc main(){ xs:=[]int{1,2}; take(xs[0]) }",
        );
        good(
            Lang::Go,
            "package main\nfunc take(a,b int) {}\nfunc main(){ take(1\n+2) }",
        );
        let deep = format!(
            "package main\nfunc take(a,b int) {{}}\nfunc main(){{ take({}1{}) }}",
            "(".repeat(25),
            ")".repeat(25)
        );
        good(Lang::Go, &deep);
    }

    #[test]
    fn grouped_named_go_parameters_have_exact_arity_but_unknown_types_stay_unknown() {
        bad(
            Lang::Go,
            "package main\nfunc take(a, b int) {}\nfunc main(){ take(1) }",
            "take",
            2,
            1,
        );
        bad(
            Lang::Go,
            "package main\nfunc take(a,b int, c,d string,) {}\nfunc main(){ take(1,2,\"x\",\"y\",5) }",
            "take",
            4,
            5,
        );
        good(
            Lang::Go,
            "package main\nfunc take(a,b int, c,d string,) {}\nfunc main(){ take(1,2,\"x\",\"y\",) }",
        );
        good(
            Lang::Go,
            "package main\nfunc take(a, b int) {}\nfunc pair() (int,int){ return 1,2 }\nfunc main(){ take(pair()) }",
        );
        good(
            Lang::Go,
            "package main\nfunc take(a, b int, rest ...int) {}\nfunc main(){ take(1,2,3,4) }",
        );
        good(
            Lang::Go,
            "package main\nfunc take(int, string) {}\nfunc main(){ take(1,\"x\") }",
        );
        // Go's predeclared names can be shadowed in the same package, so
        // counts are safe but spelling alone is not a primitive type proof.
        good(
            Lang::Go,
            "package main\ntype int = string\nfunc take(a,b int) {}\nfunc main(){ take(\"x\",\"y\") }",
        );
        good(
            Lang::Go,
            "package main\nfunc take(a,b float64) {}\nfunc main(){ take(1,2) }",
        );
    }

    #[test]
    fn rust_direct_literal_categories_only_after_exact_arity() {
        bad_type(
            "fn take(x: bool) {} fn main(){ take(1); }",
            "1",
            1,
            "bool",
            "integer",
        );
        bad_type(
            "fn take(x: i32) {} fn main(){ take(\"🌱\"); }",
            "\"🌱\"",
            1,
            "i32",
            "string",
        );
        bad_type(
            "fn take(x: &str, y: bool) {} fn main(){ take(\"ok\", 1); }",
            "1",
            2,
            "bool",
            "integer",
        );
        bad_type(
            "fn take(x: &str) {} fn main(){ take(-2); }",
            "-2",
            1,
            "&str",
            "integer",
        );
        bad_type(
            "fn take(x: char) {} fn main(){ take(\"x\"); }",
            "\"x\"",
            1,
            "char",
            "string",
        );
        bad_type(
            "fn take(x: f64) {} fn main(){ take(true); }",
            "true",
            1,
            "f64",
            "boolean",
        );
        bad_type(
            "fn take(x: i32) {} fn main(){ take(1.25); }",
            "1.25",
            1,
            "i32",
            "floating-point",
        );
        bad_type(
            "fn take(x: i32) {} fn main(){ take(1e3); }",
            "1e3",
            1,
            "i32",
            "floating-point",
        );
        bad_type(
            "fn take(x: bool) {} fn main(){ take(1f32); }",
            "1f32",
            1,
            "bool",
            "floating-point",
        );
        // Incorrect count is reported once, with no positional type guesses.
        bad(
            Lang::Rust,
            "fn take(x: bool) {} fn main(){ take(1,2); }",
            "take",
            1,
            2,
        );
    }

    #[test]
    fn rust_valid_and_uncertain_literal_conversions_are_not_overclaimed() {
        for src in [
            "fn take(x: bool) {} fn main(){ take(true); }",
            "fn take(x: char) {} fn main(){ take('🌱'); }",
            "fn take(x: &str) {} fn main(){ take(\"🌱\"); }",
            "fn take(x: &str) {} fn main(){ let s = String::from(\"ok\"); take(&s); }",
            "fn take(x: &str, y: i32) {} fn main(){ take(\"ok\", 1); }",
            "fn take(x: u8) {} fn main(){ take(42); }",
            "fn take(x: u64) {} fn main(){ take(1_000u64); }",
            "fn take(x: f64) {} fn main(){ take(1.0); }",
            "fn take(x: f64) {} fn main(){ take(1f64); }",
            "fn take(x: u8) {} fn main(){ take(0xff); }",
            "fn take(x: bool) {} fn main(){ let n = true; take(n); }",
            "type bool = i32; fn take(x: bool) {} fn main(){ take(1); }",
            "type i32 = bool; fn take(x: i32) {} fn main(){ take(true); }",
            "fn take(x: i32) {} fn main(){ take(1 + 2); }",
            "fn take(x: i32) {} fn main(){ take({ 1 }); }",
            "fn take(x: i32) {} fn main(){ take(panic!()); }",
            // Deliberate omissions: same numeric category width and the
            // context-dependent integer-to-float boundary aren't diagnosed.
            "fn take(x: i32) {} fn main(){ take(1u8); }",
            "fn take(x: f64) {} fn main(){ take(1); }",
        ] {
            good(Lang::Rust, src);
        }
    }

    #[test]
    fn rust_proven_primitive_values_and_expressions() {
        for (src, target, form) in [
            (
                "fn take(x: bool) {} fn main(){ let n: i32 = 7; take(n); }",
                "n",
                "value",
            ),
            (
                "fn take(x: bool) {} fn invoke(n: i32){ take(n); }",
                "n",
                "value",
            ),
            (
                "fn take(x: bool) {} fn main(){ let mut n: i32 = 7; n = 8; take(n); }",
                "n",
                "value",
            ),
            (
                "fn take(x: bool) {} fn main(){ take(1 + 2); }",
                "1 + 2",
                "expression",
            ),
            (
                "fn take(x: i32) {} fn main(){ take((1 < 2)); }",
                "(1 < 2)",
                "expression",
            ),
        ] {
            let found = diagnostics(Lang::Rust, src);
            assert_eq!(found.len(), 1, "{src:?}: {found:?}");
            let ((a, b), message) = &found[0];
            assert_eq!(&src[*a as usize..*b as usize], target);
            assert!(message.ends_with(&format!(" {form}.")), "{message}");
        }
        bad(
            Lang::Rust,
            "fn take(a: i32,b: i32) {} fn main(){ take(1+2); }",
            "take",
            2,
            1,
        );
    }

    #[test]
    fn rust_proven_inferred_local_arguments() {
        for (src, expected) in [
            ("fn take(x:bool){} fn main(){let n=1;take(n);}", "integer"),
            ("fn take(x:i32){} fn main(){let n=true;take(n);}", "boolean"),
            (
                "fn take(x:bool){} fn main(){let mut n=1; n=2;take(n);}",
                "integer",
            ),
            (
                "fn take(x:i32){} fn main(){let n='a';take(n);}",
                "character",
            ),
        ] {
            let found = diagnostics(Lang::Rust, src);
            assert_eq!(found.len(), 1, "{src:?}: {found:?}");
            let ((a, b), message) = &found[0];
            assert_eq!(&src[*a as usize..*b as usize], "n");
            assert!(
                message.contains(&format!("incompatible {expected} value")),
                "{message}"
            );
        }
        for src in [
            "fn take(x:bool){} fn main(){let n=true;take(n);}",
            "fn take(x:u8){} fn main(){let n=42;take(n);}",
            "fn take(x:bool){} fn main(){let n=1;let n=true;take(n);}",
            "fn take(x:&str){} fn main(){let n=String::from(\"ok\");take(&n);}",
            "fn take(x:char){} fn main(){let n='a';take(n);}",
            "fn take(x:bool){} fn get()->bool{true} fn main(){let n=get();take(n);}",
            "fn take(x:&str){} fn main(){let n=\"ok\";take(n);}",
        ] {
            good(Lang::Rust, src);
        }
    }

    #[test]
    fn rust_uncertain_values_and_safe_coercions_are_not_guessed() {
        for src in [
            "fn take(x: bool) {} fn main(){ let n: bool = true; take(n); }",
            "fn take(x: bool) {} fn invoke(n: bool){ take(n); }",
            "fn take(x: bool) {} fn main(){ let mut n: bool = true; n = false; take(n); }",
            "fn take(x: bool) {} fn main(){ let n: i32 = 0; let n = true; take(n); }",
            "fn take(x: bool) {} fn main(){ let n: i32 = 0; { let n = true; take(n); } }",
            "fn take(x: bool) {} fn main(){ let n: i32 = 0; let f = |n: bool| { take(n); }; }",
            "fn take(x: bool) {} fn main(){ let n: i32 = 0; match true { n => { take(n); } } }",
            "fn take(x: bool) {} fn main(){ let n = true; take(n); }",
            "fn take(x: bool) {} fn main(){ let n: bool = true; take(!n); }",
            "fn take(x: &str) {} fn main(){ let n = String::from(\"ok\"); take(&n); }",
            "fn take(x: &str) {} fn main(){ let n: &str = \"ok\"; take(n); }",
            "fn take(x: i32) {} fn main(){ let n: i32 = 2; take(n + 1); }",
            "fn take(x: f64) {} fn main(){ take(1.0 + 2.0); }",
            "fn take(x: bool) {} fn main(){ take(1 < 2); }",
            "type i32 = bool; fn take(x: bool) {} fn main(){ let n: i32 = true; take(n); }",
        ] {
            good(Lang::Rust, src);
        }
    }

    #[test]
    fn ambiguous_binding_and_unsupported_signatures_are_not_guessed() {
        for src in [
            "fn take(a: i32) {} fn main() { let take = || {}; take(); }",
            "fn take(a: i32) {} fn main() { let r#take = || {}; take(); }",
            "fn K(a: i32) {} fn main() { let K = || {}; K(); }",
            "fn take(a: i32) {} fn main() { let f = take; f(1); take(); }",
            "fn take(a: i32) {} fn main() { fn take() {} take(); }",
            "fn take<T>(x: T) {} fn main() { take::<i32>(1); }",
            "fn take(a: (i32, i32)) {} fn main() { take((1, 2)); }",
            "fn take(a: i32) {} fn main() { some::take(); }",
            "fn take(a: i32) {} fn main() { m!(); take(); }",
            "#[cfg(feature = \"a\")] fn take(a: i32) {} fn main() { take(); }",
            "use other::take; fn main() { take(); }",
            "fn take(a: i32) {} fn main(){ take( }",
        ] {
            good(Lang::Rust, src);
        }
        for src in [
            "package main\nfunc take(a int) {}\nfunc main(){ take := func(){}; take() }",
            "package main\nfunc take(a int) {}\nfunc main(){ f := take; f(1); take() }",
            "package main\nfunc take(a, b int) {}\nfunc main(){ take(1, 2) }",
            "package main\nfunc take(a ...int) {}\nfunc main(){ xs := []int{1, 2}; take(xs...) }",
            "package main\nfunc take[T any](a T) {}\nfunc main(){ take[int](1) }",
            "package main\nfunc take(a int) {}\nfunc main(){ obj.take() }",
            "package main\nfunc take(a int) {}\nfunc main(){ take\n(1) }",
            "package main\nimport \"fmt\"\nfunc take(a int) {}\nfunc main(){ take(); fmt.Println() }",
            "//go:build linux\npackage main\nfunc take(a int) {}\nfunc main(){ take() }",
        ] {
            good(Lang::Go, src);
        }
    }
}
