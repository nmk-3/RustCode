//! Exact ordinary Rust function unit/non-unit return mismatches not already
//! covered by the existing whole-body typed tuple/array checker. No control
//! flow, divergence, arbitrary expressions or type/coercion inference.

use crate::{
    code::model::{File, Kind, ScopeKind, Span, Tk},
    scan::Lang,
};

const MAX_PREFIX: usize = 32;
const MAX_ITEMS: usize = 32;

fn is(file: &File, src: &str, i: usize, word: &str) -> bool {
    file.tokens.get(i).is_some_and(|t| t.kind != Tk::Str) && file.text(src, i) == word
}

fn pair(file: &File, src: &str, i: usize, left: &str, right: &str) -> Option<usize> {
    if !is(file, src, i, left) {
        return None;
    }
    let end = *file.mate.get(i)? as usize;
    (end > i && is(file, src, end, right) && file.mate.get(end) == Some(&(i as u32))).then_some(end)
}

fn primitive_type(file: &File, src: &str, i: usize) -> bool {
    let word = file.text(src, i);
    matches!(
        word,
        "bool"
            | "char"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "i128"
            | "isize"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "u128"
            | "usize"
            | "f32"
            | "f64"
    ) && file.named(word).next().is_none()
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn literal(file: &File, src: &str, i: usize) -> bool {
    let s = file.text(src, i);
    match file.tokens.get(i).map(|t| t.kind) {
        Some(Tk::Ident) => matches!(s, "true" | "false"),
        Some(Tk::Number) => {
            s.len() <= 64
                && (digits(s)
                    || s.split_once('.')
                        .is_some_and(|(a, b)| digits(a) && digits(b)))
        }
        Some(Tk::Str) => s
            .strip_prefix('\'')
            .and_then(|s| s.strip_suffix('\''))
            .is_some_and(|body| {
                body.chars().count() == 1
                    && !body
                        .chars()
                        .any(|c| c.is_control() || matches!(c, '\\' | '\''))
            }),
        _ => false,
    }
}

fn length(file: &File, src: &str, i: usize) -> bool {
    file.tokens.get(i).is_some_and(|t| t.kind == Tk::Number)
        && digits(file.text(src, i))
        && file
            .text(src, i)
            .parse::<usize>()
            .is_ok_and(|n| n <= 1_000_000)
}

#[derive(Clone, Copy)]
enum Return {
    Unit { explicit: bool },
    NonUnit,
}

/// Primitive and flat tuple/fixed-array annotations only. The distinction is
/// unit versus definitely non-unit, not element type or length compatibility.
fn annotation(file: &File, src: &str, start: usize) -> Option<(Return, usize)> {
    if is(file, src, start, "{") {
        return Some((Return::Unit { explicit: false }, start));
    }
    if !is(file, src, start, "->") {
        return None;
    }
    let i = start + 1;
    if primitive_type(file, src, i) {
        return Some((Return::NonUnit, i + 1));
    }
    if let Some(end) = pair(file, src, i, "(", ")") {
        if end == i + 1 {
            return Some((Return::Unit { explicit: true }, end + 1));
        }
        let mut at = i + 1;
        let mut count = 0;
        while at < end {
            if count >= MAX_ITEMS || !primitive_type(file, src, at) {
                return None;
            }
            count += 1;
            at += 1;
            if at == end {
                break;
            }
            if !is(file, src, at, ",") {
                return None;
            }
            at += 1;
        }
        return (at == end).then_some((Return::NonUnit, end + 1));
    }
    let end = pair(file, src, i, "[", "]")?;
    (end == i + 4
        && primitive_type(file, src, i + 1)
        && is(file, src, i + 2, ";")
        && length(file, src, i + 3))
    .then_some((Return::NonUnit, end + 1))
}

/// Whole closed literal or flat literal tuple/array expression. Unit is
/// intentionally not classified as non-unit; references/calls are unknown.
fn nonunit_value(file: &File, src: &str, start: usize) -> Option<usize> {
    if literal(file, src, start) {
        return Some(start + 1);
    }
    let left = file.text(src, start);
    let right = match left {
        "(" => ")",
        "[" => "]",
        _ => return None,
    };
    let end = pair(file, src, start, left, right)?;
    if left == "(" && end == start + 1 {
        return None;
    }
    if left == "["
        && end == start + 4
        && literal(file, src, start + 1)
        && is(file, src, start + 2, ";")
        && length(file, src, start + 3)
    {
        return Some(end + 1);
    }
    let mut at = start + 1;
    let mut count = 0;
    while at < end {
        if count >= MAX_ITEMS || !literal(file, src, at) {
            return None;
        }
        count += 1;
        at += 1;
        if at == end {
            break;
        }
        if !is(file, src, at, ",") {
            return None;
        }
        at += 1;
    }
    (at == end).then_some(end + 1)
}

fn prefix(file: &File, src: &str, i: usize, body: usize) -> Option<usize> {
    if !is(file, src, i, "let") {
        return None;
    }
    let name = i + 1 + usize::from(is(file, src, i + 1, "mut"));
    let id = file.declaration(name)?;
    let s = &file.symbols[id];
    if s.kind != Kind::Variable
        || s.rename_unsafe
        || s.import.is_some()
        || s.name.as_ref() != file.text(src, name)
        || file.scope_of.get(name).copied() != Some(s.scope)
        || file.scope_of.get(body + 1).copied() != Some(s.scope)
        || !file
            .scopes
            .get(s.scope as usize)
            .is_some_and(|s| s.kind == ScopeKind::Function || s.kind == ScopeKind::Block)
        || !is(file, src, name + 1, "=")
        || !literal(file, src, name + 2)
        || !is(file, src, name + 3, ";")
    {
        return None;
    }
    Some(name + 4)
}

/// Ordinary, exact primitive-annotated parameter names. Restrict this pass
/// to the existing guarded free function subset, never patterns or aliases.
fn parameters(file: &File, src: &str, open: usize, close: usize) -> bool {
    if close - open > MAX_ITEMS * 4 + 1 {
        return false;
    }
    let mut i = open + 1;
    let mut names = Vec::new();
    while i < close {
        let Some(id) = file.declaration(i) else {
            return false;
        };
        let s = &file.symbols[id];
        let t = &file.tokens[i];
        let name = file.text(src, i);
        if names.len() >= MAX_ITEMS
            || t.kind != Tk::Ident
            || name == "_"
            || s.kind != Kind::Parameter
            || s.name.as_ref() != name
            || s.at != (t.start, t.end)
            || s.rename_unsafe
            || s.import.is_some()
            || names.contains(&name)
            || !is(file, src, i + 1, ":")
            || !primitive_type(file, src, i + 2)
        {
            return false;
        }
        names.push(name);
        i += 3;
        if i == close {
            break;
        }
        if !is(file, src, i, ",") {
            return false;
        }
        i += 1;
    }
    i == close
}

/// A whole expression consisting solely of a unique, explicitly typed
/// parameter name has the already-proved non-unit primitive type.
fn parameter_value(file: &File, src: &str, open: usize, close: usize, at: usize) -> Option<usize> {
    if file.tokens.get(at)?.kind != Tk::Ident {
        return None;
    }
    let name = file.text(src, at);
    let mut names = file.named(name);
    let id = names.next()?;
    if names.next().is_some() {
        return None;
    }
    let sym = &file.symbols[id];
    if sym.kind != Kind::Parameter || sym.rename_unsafe || sym.import.is_some() {
        return None;
    }
    (open + 1..close)
        .any(|i| file.declaration(i) == Some(id))
        .then_some(at + 1)
}

fn function(file: &File, src: &str, name: usize) -> Option<(Span, String)> {
    let id = file.declaration(name)?;
    let s = &file.symbols[id];
    let f = name.checked_sub(1)?;
    if s.kind != Kind::Function
        || s.scope != 0
        || s.rename_unsafe
        || s.import.is_some()
        || file.named(&s.name).any(|other| other != id)
        || !is(file, src, f, "fn")
        || (f > 0 && !matches!(file.text(src, f - 1), ";" | "}"))
    {
        return None;
    }
    let params = name + 1;
    let params_end = pair(file, src, params, "(", ")")?;
    if !parameters(file, src, params, params_end) {
        return None;
    }
    let (expected, body) = annotation(file, src, params_end + 1)?;
    let close = pair(file, src, body, "{", "}")?;
    let mut start = body + 1;
    let mut prefixes = 0;
    while is(file, src, start, "let") {
        if prefixes >= MAX_PREFIX {
            return None;
        }
        start = prefix(file, src, start, body)?;
        prefixes += 1;
    }
    // The previous structural checker already handles a single explicit
    // unit-return expression or sole return of a literal with no prefix.
    let direct_return = is(file, src, start, "return");
    let value = start + usize::from(direct_return);
    match expected {
        Return::NonUnit
            if direct_return
                && (value == close || is(file, src, value, ";") && value + 1 == close) =>
        {
            let t = file.tokens[start];
            Some((
                (t.start, t.end),
                "This function declares a non-unit return type, but returns no value.".to_owned(),
            ))
        }
        Return::Unit { .. } => {
            let parameter = parameter_value(file, src, params, params_end, value);
            if parameter.is_none()
                && matches!(expected, Return::Unit { explicit: true })
                && prefixes == 0
            {
                return None;
            }
            let end = parameter.or_else(|| nonunit_value(file, src, value))?;
            if end != close && !(direct_return && is(file, src, end, ";") && end + 1 == close) {
                return None;
            }
            Some((
                (file.tokens[value].start, file.tokens[end - 1].end),
                "This function returns unit '()', but this expression has a non-unit value."
                    .to_owned(),
            ))
        }
        _ => None,
    }
}

#[cfg(test)]
pub(super) fn check(file: &File, src: &str, errors: &mut Vec<(Span, String)>) {
    check_with_rust_guard(file, src, errors, super::typed::rust_type_guards(file, src));
}

pub(super) fn check_with_rust_guard(
    file: &File,
    src: &str,
    errors: &mut Vec<(Span, String)>,
    rust_guard: bool,
) {
    if file.lang != Lang::Rust
        || file.rename_incomplete
        || file.rename_member_incomplete
        || !src.contains("fn")
        || !rust_guard
        || file.tokens.iter().enumerate().any(|(i, t)| {
            t.kind != Tk::Str
                && matches!(
                    file.text(src, i),
                    "mod" | "type" | "impl" | "trait" | "<" | ">"
                )
        })
    {
        return;
    }
    for (i, t) in file.tokens.iter().enumerate() {
        if errors.len() >= super::MAX_DIAGNOSTICS {
            break;
        }
        if t.kind == Tk::Ident && i > 0 && is(file, src, i - 1, "fn") {
            if let Some(d) = function(file, src, i) {
                errors.push(d);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn checks(src: &str) -> Vec<(Span, String)> {
        let file = crate::code::analyze(Lang::Rust, src).unwrap();
        let mut out = vec![];
        check(&file, src, &mut out);
        out
    }
    #[test]
    fn exact_unit_and_bare_returns() {
        for value in ["1", "true", "'a'", "1.25", "(1,)", "[1,2]", "[]", "[1;2]"] {
            for (annotation, prefix) in [("->()", "let a=0;"), ("", "let a=0;"), ("", "")] {
                for expression in [value.to_owned(), format!("return {value};")] {
                    let src = format!("fn f(){annotation}{{{prefix}{expression}}}");
                    let d = checks(&src);
                    assert_eq!(d.len(), 1, "{src}: {d:?}");
                    let (a, b) = d[0].0;
                    assert_eq!(&src[a as usize..b as usize], value);
                    assert!(d[0].1.contains("non-unit value"));
                }
            }
        }
        for ty in [
            "bool",
            "char",
            "i32",
            "u64",
            "f64",
            "(bool,i32)",
            "[bool;2]",
        ] {
            for prefix in ["", "let a=0;"] {
                let src = format!("fn f()->{ty}{{{prefix}return;}}");
                let d = checks(&src);
                assert_eq!(d.len(), 1, "{src}: {d:?}");
                let (a, b) = d[0].0;
                assert_eq!(&src[a as usize..b as usize], "return");
                assert!(d[0].1.contains("returns no value"));
            }
        }
    }

    #[test]
    fn ordinary_parameters_and_exact_parameter_values() {
        for (src, span) in [
            ("fn f(x:i32,y:bool,){return 1;}", "1"),
            ("fn f(x:i32)->bool{return;}", "return"),
            ("fn f(x:i32)->(){return x;}", "x"),
            ("fn f(x:bool){x}", "x"),
            ("fn f(x:i32)->(){let z=0; x}", "x"),
        ] {
            let ds = checks(src);
            assert_eq!(ds.len(), 1, "{src}: {ds:?}");
            let (a, b) = ds[0].0;
            assert_eq!(&src[a as usize..b as usize], span);
        }
        for src in [
            "fn f(x:i32)->i32{x}",
            "fn f(x:i32){x;}",
            "fn f(x:i32)->(){let x=0; x}",
            "fn f(x:i32)->(){x+1}",
            "fn f(x:&i32)->(){x}",
            "fn f((x,y):(i32,i32))->(){x}",
            "fn f(x:Custom)->(){x}",
        ] {
            assert!(checks(src).is_empty(), "{src}: {:?}", checks(src));
        }
    }

    #[test]
    fn valid_and_unproved_return_paths() {
        for src in [
            "fn f()->(){let a=0; return;}",
            "fn f()->(){let a=0; ()}",
            "fn f()->(){let a=0; 1;}",
            "fn f()->(){let a=0; return ();}",
            "fn f()->(){return;}",
            "fn f()->(){1;}",
            "fn f()->bool{return true;}",
            "fn f()->bool{let a=0; true}",
            "fn f()->(){let a=0; let c=||{return 1;};}",
            "fn f()->(){let a=0; {let b=true;}}",
            "fn f()->bool{let a=0; if true{return false;} true}",
            "fn f()->(){let a=0; if true {return;} }",
            "fn f()->(){let a=0; let b=(1,2);}",
            "fn f()->(){let a=0; panic!()}",
            "fn f()->() { let x=1; return () }",
            "fn f()->(){let x=1; let y=[1;2];}",
            "fn f()->(){return true;}", // previous structural checker owns
            "fn f()->(){(1,2)}",
            "fn f()->(){let a=unknown(); return true;}",
            "fn f()->bool{if true{return; } false}",
            "fn f()->() {let a=0; return some();}",
            "fn f()->() {let a=0; return &true;}",
            "fn f(a:i32)->(){return 1;}",
            "fn f<T>() -> T {return;}",
            "type B=bool;fn f()->B{return;}",
            "fn f()->!{return;}",
            "fn f(){let a=0; return ();}",
            "fn f(){let a=0; (1,2);}",
        ] {
            assert!(checks(src).is_empty(), "{src}: {:?}", checks(src));
        }
    }
}
