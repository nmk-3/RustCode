//! Kotlin lexical-only formal parameter validation.
//! Kotlin overload candidates and even qualified type spellings can depend
//! on other source files. This pass deliberately makes no type, call, or
//! return inference. A duplicate ordinary formal name in one proven list
//! is invalid regardless of the types resolved by the compiler.
use crate::{
    code::{
        keywords,
        model::{File, Kind, ScopeKind, Span, Tk},
    },
    scan::Lang,
};
use std::collections::HashSet;

const MAX_PARAMS: usize = 128;
const MAX_TYPE_DEPTH: usize = 16;

fn identifier(file: &File, src: &str, i: usize) -> bool {
    let text = file.text(src, i);
    let mut bytes = text.bytes();
    // The Kotlin scanner already removes backticks only for ordinary
    // identifier spellings. Quoted keywords/whitespace names are opaque.
    // Do not normalize Unicode or infer those unsupported spellings.
    file.tokens.get(i).is_some_and(|t| t.kind == Tk::Ident)
        && bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !text.bytes().all(|b| b == b'_')
        && !keywords(Lang::Kotlin).contains(&text)
}

fn pair(file: &File, src: &str, open: usize, left: &str, right: &str) -> Option<usize> {
    if file.text(src, open) != left {
        return None;
    }
    let close = *file.mate.get(open)? as usize;
    (close > open && file.text(src, close) == right && file.mate.get(close) == Some(&(open as u32)))
        .then_some(close)
}

/// A bounded ordinary named type path, optionally nullable with generic
/// arguments. Names are never resolved; their meaning cannot affect a
/// duplicate in an already proven formal list.
fn after_type(file: &File, src: &str, start: usize, limit: usize) -> Option<usize> {
    fn parse(file: &File, src: &str, start: usize, limit: usize, depth: usize) -> Option<usize> {
        if depth >= MAX_TYPE_DEPTH || start >= limit || !identifier(file, src, start) {
            return None;
        }
        let mut i = start + 1;
        loop {
            if i < limit && file.text(src, i) == "<" {
                i += 1;
                loop {
                    if i >= limit {
                        return None;
                    }
                    if file.text(src, i) == "*" {
                        i += 1;
                    } else {
                        if matches!(file.text(src, i), "in" | "out") {
                            i += 1;
                        }
                        i = parse(file, src, i, limit, depth + 1)?;
                    }
                    match file.text(src, i) {
                        ">" if i < limit => {
                            i += 1;
                            break;
                        }
                        "," if i < limit => {
                            i += 1;
                            if i < limit && file.text(src, i) == ">" {
                                i += 1;
                                break;
                            }
                        }
                        _ => return None,
                    }
                }
            }
            if i >= limit || file.text(src, i) != "." {
                break;
            }
            if i + 1 >= limit || !identifier(file, src, i + 1) {
                return None;
            }
            i += 2;
        }
        if i < limit && file.text(src, i) == "?" {
            i += 1;
        }
        Some(i)
    }
    parse(file, src, start, limit.min(start.saturating_add(512)), 0)
}

/// Complete ordinary generic declaration prefix. Bounds are syntactic
/// only; constraints and reified or annotated formals remain outside the
/// proof. This locates the function's name, not a generic call target.
fn after_generics(file: &File, src: &str, start: usize) -> Option<usize> {
    let mut i = start + 1;
    let limit = file.tokens.len().min(start.saturating_add(256));
    loop {
        if i >= limit || !identifier(file, src, i) {
            return None;
        }
        i += 1;
        if file.text(src, i) == ":" {
            i = after_type(file, src, i + 1, limit)?;
        }
        match file.text(src, i) {
            ">" if i < limit => return Some(i + 1),
            "," if i < limit => {
                i += 1;
                if i < limit && file.text(src, i) == ">" {
                    return Some(i + 1);
                }
            }
            _ => return None,
        }
    }
}

fn simple_default(file: &File, src: &str, i: usize) -> bool {
    let word = file.text(src, i);
    match file.tokens.get(i).map(|t| t.kind) {
        Some(Tk::Ident) => matches!(word, "true" | "false" | "null"),
        Some(Tk::Number) => !word.is_empty() && word.bytes().all(|b| b.is_ascii_digit()),
        Some(Tk::Str) => {
            let Some(quote @ ('\'' | '"')) = word.chars().next() else {
                return false;
            };
            let Some(body) = word.strip_prefix(quote).and_then(|s| s.strip_suffix(quote)) else {
                return false;
            };
            !body
                .chars()
                .any(|c| c.is_control() || matches!(c, '\\' | '$') || c == quote)
                && (quote == '"' || body.encode_utf16().count() == 1)
        }
        _ => false,
    }
}

fn parameters(file: &File, src: &str, fun: usize) -> Option<Vec<(usize, Option<usize>)>> {
    let mut name = fun + 1;
    if file.text(src, name) == "<" {
        name = after_generics(file, src, name)?;
    }
    // The parser records exact ordinary extension receivers as type
    // containers. Keep this diagnostic independent of receiver resolution.
    if identifier(file, src, name)
        && file.text(src, name + 1) == "."
        && identifier(file, src, name + 2)
    {
        name += 2;
    }
    if !identifier(file, src, name) {
        return None;
    }
    let id = file.declaration(name)?;
    let symbol = &file.symbols[id];
    if !matches!(symbol.kind, Kind::Function | Kind::Method) {
        return None;
    }
    let open = name + 1;
    let close = pair(file, src, open, "(", ")")?;
    if symbol.args != Some((file.tokens[open].end, file.tokens[close].start)) {
        return None;
    }
    // Ordinary complete block or single-token expression body, or an
    // exact completed bodyless member signature. Complex defaults and
    // annotations, constructors and destructuring are not inferred.
    let mut body = close + 1;
    if file.text(src, body) == ":" {
        body = after_type(file, src, body + 1, file.tokens.len())?;
    }
    if file.text(src, body) == "=" {
        let expression = file.tokens.get(body + 1)?;
        if !matches!(expression.kind, Tk::Ident | Tk::Number | Tk::Str)
            || symbol.head.1 != file.tokens[body].start
            || symbol.full.1 != expression.end
        {
            return None;
        }
    } else if file.text(src, body) == "{" {
        let end = pair(file, src, body, "{", "}")?;
        if symbol.full.1 != file.tokens[end].end {
            return None;
        }
    } else {
        let prev = file.tokens.get(body.checked_sub(1)?)?;
        if file.scopes.get(symbol.scope as usize)?.kind != ScopeKind::Type
            || symbol.full.1 != prev.end
            || symbol.head.1 != prev.end
            || !(body == file.tokens.len()
                || matches!(file.text(src, body), ";" | "}")
                || src
                    .get(prev.end as usize..file.tokens.get(body)?.start as usize)?
                    .contains(['\r', '\n']))
        {
            return None;
        }
    }
    let mut params = Vec::new();
    let mut scope = None;
    let mut i = open + 1;
    while i < close {
        let vararg = (file.text(src, i) == "vararg").then_some(i);
        if vararg.is_some() {
            i += 1;
        }
        if !identifier(file, src, i) || file.text(src, i + 1) != ":" || params.len() >= MAX_PARAMS {
            return None;
        }
        let p = &file.symbols[file.declaration(i)?];
        if p.kind != Kind::Parameter
            || file.scopes.get(p.scope as usize)?.kind != ScopeKind::Function
            || scope.is_some_and(|old| old != p.scope)
        {
            return None;
        }
        scope = Some(p.scope);
        params.push((i, vararg));
        i = after_type(file, src, i + 2, close)?;
        if i < close && file.text(src, i) == "=" {
            // An ordinary literal default must occupy exactly one token.
            // The name collision is independent of its type or value.
            i += 1;
            if i >= close || !simple_default(file, src, i) {
                return None;
            }
            i += 1;
        }
        if i < close {
            if file.text(src, i) != "," {
                return None;
            }
            i += 1;
        }
    }
    Some(params)
}

pub(super) fn check(file: &File, src: &str, errors: &mut Vec<(Span, String)>) {
    if file.lang != Lang::Kotlin
        || src.len() > super::MAX_TEXT_BYTES
        || file.tokens.len() > super::MAX_TOKENS
        || !file.errors.is_empty()
        || file.rename_incomplete
        || file.rename_member_incomplete
        || errors.len() >= super::MAX_DIAGNOSTICS
    {
        return;
    }
    for (i, t) in file.tokens.iter().enumerate() {
        if errors.len() >= super::MAX_DIAGNOSTICS {
            break;
        }
        if t.kind != Tk::Ident || file.text(src, i) != "fun" {
            continue;
        }
        let Some(params) = parameters(file, src, i) else {
            continue;
        };
        let mut seen = HashSet::new();
        let mut seen_vararg = false;
        for (index, vararg) in params {
            if errors.len() >= super::MAX_DIAGNOSTICS {
                return;
            }
            let name = file.text(src, index);
            if !seen.insert(name) {
                let at = file.tokens[index];
                errors.push((
                    (at.start, at.end),
                    format!("Duplicate formal parameter '{name}'."),
                ));
            }
            if let Some(at) = vararg {
                if seen_vararg && errors.len() < super::MAX_DIAGNOSTICS {
                    let at = file.tokens[at];
                    errors.push((
                        (at.start, at.end),
                        "Only one vararg parameter is permitted.".into(),
                    ));
                }
                seen_vararg = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn diagnostics(src: &str) -> Vec<(Span, String)> {
        let file = crate::code::analyze(Lang::Kotlin, src).unwrap();
        let mut errors = Vec::new();
        check(&file, src, &mut errors);
        errors
    }

    #[test]
    fn ordinary_duplicate_names_are_local_to_each_formal_list() {
        for src in [
            "fun test(x: Int, x: String) {}",
            "fun test(x: kotlin.Int, x: kotlin.String?,) {}",
            "fun test(`x`: Int, x: String) {}",
            "fun outer(){ fun inner(x: Int, x: String) {} }",
            "class C { fun item(x: Int, x: String) {} }",
            "fun f(x: Int, x: Int) = x",
            "fun f(x: Int, x: Int): Int = 1",
            "fun f(x: Int = 1, x: Int) {}",
            "fun f(x: Int, x: String = \"a\") {}",
            "fun f(vararg x: Int, x: Int) {}",
            "fun <T> f(x: T, x: T) {}",
            "fun <T : Any> f(x: T, x: List<T>) {}",
            "fun String.f(x: Int, x: Int) {}",
            "fun <T> T.f(x: T, x: T) {}",
            "fun f(x: List<Int>, x: Int) {}",
            "fun f(x: Map<String, List<out Int?>>, x: Int): List<Int> {}",
            "interface Shape { fun f(x: Int, x: Int): Int }",
            "abstract class C { abstract fun f(x: Int, x: Int): Int }",
        ] {
            let found = diagnostics(src);
            assert_eq!(found.len(), 1, "{src:?}: {found:?}");
            let ((a, b), m) = &found[0];
            assert_eq!(&src[*a as usize..*b as usize], "x");
            assert!(m.contains("Duplicate formal parameter 'x'"), "{m}");
        }
        let found = diagnostics("fun f(x: Int, x: Int, x: Int) {}");
        assert_eq!(found.len(), 2, "{found:?}");
    }

    #[test]
    fn valid_and_unsupported_names_are_not_combined() {
        for src in [
            "fun f(x: Int, y: Int) {}",
            "fun f(x: Int) {} fun f(x: String) {}",
            "fun f(x: Int) { fun nested(x: String) {} }",
            "class C(x: Int) { fun f(x: Int) {} }",
            "fun f(`when`: Int, x: Int) {}",
            "fun f(x: Int, `x y`: String) {}",
            "fun f(x: Int = 1, y: Int) {}",
            "fun f(vararg x: Int, y: Int) {}",
            "fun f(x: Int = g(), x: Int) {}",
            "fun <T> f(x: T, y: T) {}",
            "fun String.f(x: Int, y: Int) {}",
            "fun f(x: List<Int>, y: Int) {}",
            "fun f(x: Map<String, List<*>>, y: Int) {}",
            "interface Shape { fun f(x: Int, y: Int): Int }",
            "fun f(x: (Int) -> Int, x: Int) {}",
            "fun f(x: Int, y: Int) = x",
            "fun f(x: Int, x: Int) = x + 1",
            "class C(x: Int, x: Int)",
            "fun f(x: Int, x: Int) {",
        ] {
            assert!(diagnostics(src).is_empty(), "{src:?}");
        }
    }

    #[test]
    fn multiple_varargs_require_one_complete_proven_list() {
        for src in [
            "fun f(vararg x: Int, vararg y: Int) {}",
            "fun <T> f(vararg x: T, vararg y: T) {}",
            "interface Shape { fun f(vararg x: Int, vararg y: Int): Int }",
        ] {
            let found = diagnostics(src);
            assert_eq!(found.len(), 1, "{src:?}: {found:?}");
            let ((a, b), msg) = &found[0];
            assert_eq!(&src[*a as usize..*b as usize], "vararg");
            assert_eq!(*a as usize, src.rfind("vararg").unwrap());
            assert_eq!(msg, "Only one vararg parameter is permitted.");
        }
        for src in [
            "fun f(vararg x: Int, y: Int) {}",
            "fun f(vararg x: Int) {} fun g(vararg y: Int) {}",
            "fun f(vararg x: Int, vararg y: (Int) -> Int) {}",
            "fun f(vararg x: Int, vararg y: Int) {",
        ] {
            assert!(diagnostics(src).is_empty(), "{src:?}");
        }
    }
}
