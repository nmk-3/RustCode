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

/// A complete ordinary primary constructor. Its parameter declarations
/// are split between the exact class scope (properties) and a synthetic
/// constructor function scope (plain parameters). Compare only names
/// from this one verified list, never members or other constructors.
fn primary_parameters(file: &File, src: &str, class: usize) -> Option<Vec<usize>> {
    let name = class + 1;
    if !identifier(file, src, name) {
        return None;
    }
    let symbol = &file.symbols[file.declaration(name)?];
    if symbol.kind != Kind::Class || !symbol.bases.is_empty() {
        return None;
    }
    // Recognize only class and data class, without unrelated declaration
    // modifiers or annotations (or a generic class header).
    let start = file.tokens[class].start;
    let data = class
        .checked_sub(1)
        .is_some_and(|p| file.text(src, p) == "data" && symbol.full.0 == file.tokens[p].start);
    if symbol.full.0 != start && !data {
        return None;
    }
    if symbol.head.0 != symbol.full.0 {
        return None;
    }
    let mut open = name + 1;
    if matches!(
        file.text(src, open),
        "private" | "protected" | "public" | "internal"
    ) && file.text(src, open + 1) == "constructor"
    {
        open += 1;
    }
    if file.text(src, open) == "constructor" {
        open += 1;
    }
    let close = pair(file, src, open, "(", ")")?;
    if close - open > MAX_PARAMS * 32
        || symbol.args != Some((file.tokens[open].end, file.tokens[close].start))
    {
        return None;
    }
    // Kotlin's scanner strips backticks from ordinary quoted identifiers;
    // this new proof excludes all quoted spellings and unsupported headers.
    let header = src.get(symbol.full.0 as usize..file.tokens[close].end as usize)?;
    if header.len() > 64 * 1024 || header.bytes().any(|b| matches!(b, b'@' | b'`')) {
        return None;
    }
    let next = close + 1;
    if file.text(src, next) == "{" {
        let end = pair(file, src, next, "{", "}")?;
        if symbol.head.1 != file.tokens[next].start || symbol.full.1 != file.tokens[end].end {
            return None;
        }
    } else if symbol.full.1 != file.tokens[close].end
        || symbol.head.1 != file.tokens[close].end
        || !(next == file.tokens.len()
            || matches!(file.text(src, next), ";" | "}")
            || src
                .get(file.tokens[close].end as usize..file.tokens.get(next)?.start as usize)?
                .contains(['\n', '\r']))
    {
        return None;
    }
    let mut result = Vec::new();
    let mut class_scope = None;
    let mut local_scope = None;
    let mut i = open + 1;
    while i < close {
        let lo = i;
        let property = matches!(file.text(src, i), "val" | "var");
        if property {
            i += 1;
        } else if data {
            // Data class primary constructor formals must be properties.
            return None;
        }
        if result.len() >= MAX_PARAMS || !identifier(file, src, i) || file.text(src, i + 1) != ":" {
            return None;
        }
        let param = &file.symbols[file.declaration(i)?];
        let id = i;
        let (a, b) = (file.tokens[i].start, file.tokens[i].end);
        if param.at != (a, b) {
            return None;
        }
        i = after_type(file, src, i + 2, close)?;
        if i < close && file.text(src, i) == "=" {
            i += 1;
            if i >= close || !simple_default(file, src, i) {
                return None;
            }
            i += 1;
        }
        let scope = file.scopes.get(param.scope as usize)?;
        let owner = if property {
            if param.kind != Kind::Field
                || scope.kind != ScopeKind::Type
                || param.full != (file.tokens[lo].start, file.tokens[i - 1].end)
                || param.head != param.full
            {
                return None;
            }
            param.scope
        } else {
            if param.kind != Kind::Parameter
                || scope.kind != ScopeKind::Function
                || scope.span != (file.tokens[open].start, file.tokens[close].start)
                || local_scope.is_some_and(|old| old != param.scope)
                || param.full != param.at
                || param.head != param.at
            {
                return None;
            }
            local_scope = Some(param.scope);
            scope.parent
        };
        let owner_scope = file.scopes.get(owner as usize)?;
        if owner_scope.kind != ScopeKind::Type
            || owner_scope.span != symbol.full
            || owner_scope.parent != symbol.scope
            || owner_scope.owner.as_ref() != symbol.name.as_ref()
            || class_scope.is_some_and(|old| old != owner)
        {
            return None;
        }
        class_scope = Some(owner);
        result.push(id);
        if i < close {
            if file.text(src, i) != "," {
                return None;
            }
            i += 1;
        }
    }
    Some(result)
}

/// A secondary constructor with a complete ordinary declaration and direct
/// class owner. Name repetition is lexical, independent of the constructor's
/// parameter types, overload selection or this-delegation target.
fn secondary_parameters(file: &File, src: &str, ctor: usize) -> Option<Vec<usize>> {
    let symbol = &file.symbols[file.declaration(ctor)?];
    let token = file.tokens.get(ctor)?;
    if symbol.kind != Kind::Constructor || symbol.at != (token.start, token.end) {
        return None;
    }
    let owner_scope = file.scopes.get(symbol.scope as usize)?;
    if owner_scope.kind != ScopeKind::Type
        || owner_scope.owner.is_empty()
        || owner_scope.owner != symbol.container
    {
        return None;
    }
    let mut owners = file.named(&owner_scope.owner).filter(|&id| {
        let m = &file.symbols[id];
        m.kind == Kind::Class && m.scope == owner_scope.parent && m.full == owner_scope.span
    });
    let owner = &file.symbols[owners.next()?];
    if owners.next().is_some() || !owner.bases.is_empty() {
        return None;
    }
    let head = file.tokens.partition_point(|t| t.start < owner.full.0);
    let class = head + usize::from(file.text(src, head) == "data");
    let name = class + 1;
    if file.text(src, class) != "class"
        || !identifier(file, src, name)
        || owner.at != (file.tokens.get(name)?.start, file.tokens[name].end)
    {
        return None;
    }
    let mut owner_body = name + 1;
    if file.text(src, owner_body) == "(" {
        let z = pair(file, src, owner_body, "(", ")")?;
        if owner.args != Some((file.tokens[owner_body].end, file.tokens[z].start)) {
            return None;
        }
        owner_body = z + 1;
    } else if owner.args.is_some() {
        return None;
    }
    let owner_end = pair(file, src, owner_body, "{", "}")?;
    if owner.head.1 != file.tokens[owner_body].start
        || owner.full.1 != file.tokens[owner_end].end
        || owner_body >= ctor
        || symbol.full.1 > file.tokens[owner_end].start
    {
        return None;
    }
    let begin = file.tokens.partition_point(|t| t.start < symbol.full.0);
    if begin != ctor
        && !(begin + 1 == ctor
            && matches!(
                file.text(src, begin),
                "private" | "protected" | "public" | "internal"
            ))
    {
        return None;
    }
    let open = ctor + 1;
    let close = pair(file, src, open, "(", ")")?;
    if close - open > MAX_PARAMS * 32
        || symbol.args != Some((file.tokens[open].end, file.tokens[close].start))
    {
        return None;
    }
    let mut body = close + 1;
    if file.text(src, body) == ":" {
        if file.text(src, body + 1) != "this" {
            return None;
        }
        let a = body + 2;
        let z = pair(file, src, a, "(", ")")?;
        if z - a > MAX_PARAMS * 4 {
            return None;
        }
        let mut i = a + 1;
        while i < z {
            if identifier(file, src, i) && file.text(src, i + 1) == "=" {
                i += 2;
            }
            i = after_argument(file, src, i, z, 0)?;
            if i < z {
                if file.text(src, i) != "," {
                    return None;
                }
                i += 1;
            }
        }
        body = z + 1;
    }
    let end = pair(file, src, body, "{", "}")?;
    if symbol.head.0 != symbol.full.0
        || symbol.head.1 != file.tokens[body].start
        || symbol.full.1 != file.tokens[end].end
    {
        return None;
    }
    let header = src.get(symbol.full.0 as usize..file.tokens[body].start as usize)?;
    if header.len() > 64 * 1024 || header.bytes().any(|b| matches!(b, b'@' | b'`')) {
        return None;
    }
    let mut result = Vec::new();
    let mut common_scope = None;
    let mut i = open + 1;
    while i < close {
        let lo = i;
        if file.text(src, i) == "vararg" {
            i += 1;
        }
        if result.len() >= MAX_PARAMS || !identifier(file, src, i) || file.text(src, i + 1) != ":" {
            return None;
        }
        let index = i;
        let param = &file.symbols[file.declaration(i)?];
        i = after_type(file, src, i + 2, close)?;
        if i < close && file.text(src, i) == "=" {
            i += 1;
            if i >= close || !simple_default(file, src, i) {
                return None;
            }
            i += 1;
        }
        let scope = file.scopes.get(param.scope as usize)?;
        if param.kind != Kind::Parameter
            || param.at != (file.tokens[index].start, file.tokens[index].end)
            || param.full != (file.tokens[lo].start, file.tokens[i - 1].end)
            || param.head != param.full
            || scope.kind != ScopeKind::Function
            || scope.parent != symbol.scope
            || scope.span != symbol.full
            || common_scope.is_some_and(|old| old != param.scope)
        {
            return None;
        }
        common_scope = Some(param.scope);
        result.push(index);
        if i < close {
            if file.text(src, i) != "," {
                return None;
            }
            i += 1;
        }
    }
    Some(result)
}

/// One completely recognized local argument expression. This deliberately
/// does not interpret its type or the callee: a single literal, ordinary
/// identifier, or bounded, syntactically complete unqualified call is enough
/// to recognize the surrounding argument list. Compound expressions, lambdas,
/// qualification and generic calls remain outside the proof.
fn after_argument(
    file: &File,
    src: &str,
    start: usize,
    limit: usize,
    depth: usize,
) -> Option<usize> {
    if start >= limit || depth >= 4 {
        return None;
    }
    if simple_default(file, src, start) {
        return Some(start + 1);
    }
    if !identifier(file, src, start) {
        return None;
    }
    let open = start + 1;
    if file.text(src, open) != "(" {
        return Some(open);
    }
    let close = pair(file, src, open, "(", ")")?;
    if close >= limit || close - open > MAX_PARAMS * 4 {
        return None;
    }
    let mut i = open + 1;
    while i < close {
        if identifier(file, src, i) && file.text(src, i + 1) == "=" {
            i += 2;
        }
        i = after_argument(file, src, i, close, depth + 1)?;
        if i < close {
            if file.text(src, i) != "," {
                return None;
            }
            i += 1;
        }
    }
    Some(close + 1)
}

/// A complete ordinary call with supported local argument expressions.
/// Named-argument repetition is invalid independently of overload resolution.
/// Do not inspect incomplete, complicated, or declaration parameter lists.
fn named_arguments(file: &File, src: &str, callee: usize) -> Option<Vec<usize>> {
    if !identifier(file, src, callee)
        || file.declaration(callee).is_some()
        || matches!(
            file.text(src, callee.checked_sub(1)?),
            "fun" | "class" | "interface"
        )
    {
        return None;
    }
    let open = callee + 1;
    let close = pair(file, src, open, "(", ")")?;
    if close - open > MAX_PARAMS * 4 {
        return None;
    }
    let mut names = Vec::new();
    let mut count = 0;
    let mut i = open + 1;
    while i < close {
        count += 1;
        if count > MAX_PARAMS {
            return None;
        }
        if identifier(file, src, i) && file.text(src, i + 1) == "=" {
            names.push(i);
            i += 2;
        }
        i = after_argument(file, src, i, close, 0)?;
        if i < close {
            if file.text(src, i) != "," {
                return None;
            }
            i += 1;
        }
    }
    Some(names)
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
        if t.kind != Tk::Ident {
            continue;
        }
        if matches!(file.text(src, i), "class" | "constructor") {
            let params = if file.text(src, i) == "class" {
                primary_parameters(file, src, i)
            } else {
                secondary_parameters(file, src, i)
            };
            if let Some(params) = params {
                let mut seen = HashSet::new();
                for index in params {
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
                }
            }
            continue;
        }
        if file.text(src, i) != "fun" {
            if let Some(names) = named_arguments(file, src, i) {
                let mut seen = HashSet::new();
                for index in names {
                    if errors.len() >= super::MAX_DIAGNOSTICS {
                        return;
                    }
                    let name = file.text(src, index);
                    if !seen.insert(name) {
                        let at = file.tokens[index];
                        errors.push((
                            (at.start, at.end),
                            format!("Duplicate named argument '{name}'."),
                        ));
                    }
                }
            }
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
    fn duplicate_named_argument_is_invalid_without_overload_resolution() {
        for src in [
            "fun f(){ target(x=1,x=2) }",
            r#"fun f(){ target(1,x="a",x="b",) }"#,
            "fun f(){ target(x=true,x=false) }",
            "fun f(){ receiver.target(x=1,x=2) }",
            "fun f(){ target(x=first,x=second) }",
            "fun f(){ target(x=call(1),x=call(2)) }",
            "fun f(){ target(x=call(name=first),x=call(name=second)) }",
            "fun f(){ target(x=call(nested(1)), x=call(nested(2))) }",
        ] {
            let found = diagnostics(src);
            assert_eq!(found.len(), 1, "{src:?}: {found:?}");
            let ((a, b), message) = &found[0];
            assert_eq!(&src[*a as usize..*b as usize], "x");
            assert_eq!(*a as usize, src.rfind("x=").unwrap(), "{src:?}");
            assert!(message.contains("Duplicate named argument 'x'"));
        }
        for src in [
            "fun f(x: Int=1,y: Int=2) {}",
            "fun f(){ target(x=1,y=2) }",
            "fun f(){ target(x=1); target(x=2) }",
            "fun f(){ target(x=call(1), y=call(2)) }",
            "fun f(){ target(x=call(name=first), y=call(name=second)) }",
            "fun f(){ target(x=call(1) + 1, x=call(2)) }",
            "fun f(){ target(x=receiver.call(), x=call(2)) }",
            "fun f(){ target(x=call(, x=call(2)) }",
            "fun f(){ target(x=1, x=) }",
        ] {
            assert!(diagnostics(src).is_empty(), "{src:?}");
        }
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
            "fun f(x: Int, x: Int) {",
        ] {
            assert!(diagnostics(src).is_empty(), "{src:?}");
        }
    }

    #[test]
    fn ordinary_primary_constructor_names_are_proven_in_one_list() {
        for src in [
            "class C(x: Int, x: Int)",
            "class C(x: Int, x: String) {}",
            "class C(val x: Int, val x: String) {}",
            "class C(var x: Int, x: String) {}",
            "class C(x: Int, val x: String) {}",
            "data class C(val x: Int, var x: String)",
            "class C private constructor(x: Int, x: Int) {}",
            "class C constructor(val x: Int, x: Int) {}",
            "class C(x: List<Int>, x: String = \"🌱\",)",
            "class C(x: Int = 1, x: Int)",
        ] {
            let found = diagnostics(src);
            assert_eq!(found.len(), 1, "{src:?}: {found:?}");
            let ((a, b), message) = &found[0];
            assert_eq!(&src[*a as usize..*b as usize], "x");
            assert_eq!(*a as usize, src.rfind("x:").unwrap(), "{src:?}");
            assert_eq!(message, "Duplicate formal parameter 'x'.");
        }
    }

    #[test]
    fn primary_constructor_declines_unproven_headers_and_keeps_names_separate() {
        for src in [
            "class C(x: Int, y: Int)",
            "class C(val x: Int, y: String) { fun f(x: Int) {} }",
            "class C(val x: Int) {}\nclass D(val x: Int) {}",
            "class C(x: Int) { constructor(x: String): this(1) {} }",
            "class C<T>(x: T, x: T)",
            "class C(x: Int, x: Int): Base()",
            "@Ann class C(x: Int, x: Int)",
            "class C(`x`: Int, x: Int)",
            "class C(x: Int, `x`: Int)",
            "class C(x: (Int) -> Int, x: Int)",
            "class C(x: Int = f(), x: Int)",
            "class C(vararg x: Int, x: Int)",
            "class C(x: Int, x: Int",
            "class C(x: Int, x: Int) {",
            "class C(x: Int, x: Int) where T: Any",
        ] {
            assert!(
                diagnostics(src).is_empty(),
                "{src:?}: {:?}",
                diagnostics(src)
            );
        }
        let long = format!(
            "class C(x: Int, {}, x: Int)",
            (0..127)
                .map(|i| format!("a{i}: Int"))
                .collect::<Vec<_>>()
                .join(", ")
        );
        assert!(diagnostics(&long).is_empty());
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
