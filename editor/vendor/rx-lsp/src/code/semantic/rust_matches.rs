//! Bounded E0004-like exhaustiveness for a proven bool or inhabited enum.
//! Only whole, explicit patterns are interpreted. Unknown/partial patterns,
//! guards, bindings, reference ergonomics and arbitrary scrutinees leave
//! the entire match unchecked. Duplicates are not warnings here.

use super::{close, construction, enum_decl, incompatible, is, Actual, Enum, Payload};
use crate::{
    code::model::{File, Kind, Role, ScopeKind, Span, Tk},
    scan::Lang,
};
use std::collections::{HashMap, HashSet};

const MAX_MATCH_TOKENS: usize = 512;
const MAX_ARMS: usize = 64;
const MAX_NAMES_IN_MESSAGE: usize = 6;

enum Scrutinee<'a> {
    Bool,
    Enum(&'a Enum<'a>),
}

fn enum_ref(file: &File, src: &str, token: usize, e: &Enum<'_>) -> bool {
    let Some(t) = file.tokens.get(token) else {
        return false;
    };
    let Some(&scope) = file.scope_of.get(token) else {
        return false;
    };
    file.text(src, token) == file.text(src, e.token)
        && file.declaration(token).is_none()
        && !file.aliased.contains_key(&(token as u32))
        && file.lookup(file.text(src, token), scope, t.start, |s| s.kind.is_type()) == Some(e.id)
}

/// A known direct constructor may infer a nominal enum type. A bare tuple
/// variant is a function item rather than a value; never infer it as enum.
fn constructor_value(file: &File, src: &str, owner: usize, e: &Enum<'_>) -> bool {
    let Some(c) = construction(file, src, owner, e) else {
        return false;
    };
    let Some(payload) = e.variants.get(file.text(src, c.variant)) else {
        return false;
    };
    match (payload, c.actual) {
        (Payload::Unit, Actual::Bare) => true,
        (Payload::Tuple(expected), Actual::Tuple(args)) => {
            expected.len() == args.len()
                && expected
                    .iter()
                    .zip(args)
                    .all(|(ty, (_, actual))| !incompatible(ty.kind, actual))
        }
        (Payload::Named(expected), Actual::Named(fields)) => {
            let mut seen = HashSet::new();
            expected.len() == fields.len()
                && fields.into_iter().all(|(field, _, actual)| {
                    let name = file.text(src, field);
                    seen.insert(name)
                        && expected
                            .iter()
                            .find(|(n, _)| *n == name)
                            .is_some_and(|(_, ty)| !incompatible(ty.kind, actual))
                })
        }
        _ => false,
    }
}

/// Fields in a proven named enum variant occupy a member namespace, not
/// the bare local value namespace. Exclude only these exact declarations
/// from the homonym check; unknown and unrelated fields still block proof.
fn exact_enum_field(file: &File, id: usize, enums: &HashMap<&str, Enum<'_>>) -> bool {
    let Some(f) = file.symbols.get(id) else {
        return false;
    };
    if f.kind != Kind::Field || f.rename_unsafe || f.import.is_some() {
        return false;
    }
    let Some(scope) = file.scopes.get(f.scope as usize) else {
        return false;
    };
    let Some((owner, variant)) = scope.owner.split_once("::") else {
        return false;
    };
    let Some(parent) = file.scopes.get(scope.parent as usize) else {
        return false;
    };
    if scope.kind != ScopeKind::Type
        || parent.kind != ScopeKind::Type
        || parent.parent != 0
        || parent.owner.as_ref() != owner
    {
        return false;
    }
    let Some(e) = enums.get(owner) else {
        return false;
    };
    if file.declaration(e.token) != Some(e.id) {
        return false;
    }
    let Some(Payload::Named(fields)) = e.variants.get(variant) else {
        return false;
    };
    if !fields.iter().any(|(name, _)| *name == f.name.as_ref()) {
        return false;
    }
    let Ok(decl) = file.tokens.binary_search_by_key(&f.at.0, |t| t.start) else {
        return false;
    };
    file.declaration(decl) == Some(id)
}

fn enum_binding<'a>(
    file: &File,
    src: &str,
    i: usize,
    enums: &'a HashMap<&'a str, Enum<'a>>,
) -> Option<&'a Enum<'a>> {
    let t = file.tokens.get(i)?;
    if t.kind != Tk::Ident
        || file.declaration(i).is_some()
        || file.roles.contains_key(&(i as u32))
        || file.aliased.contains_key(&(i as u32))
    {
        return None;
    }
    let mut named = file
        .named(file.text(src, i))
        .filter(|&id| !exact_enum_field(file, id, enums));
    let id = named.next()?;
    if named.next().is_some() {
        return None;
    }
    let s = &file.symbols[id];
    if s.rename_unsafe
        || s.import.is_some()
        || s.at.0 >= t.start
        || s.from > t.start
        || file.scope_of.get(i).copied() != Some(s.scope)
        || !matches!(
            file.scopes.get(s.scope as usize)?.kind,
            ScopeKind::Function | ScopeKind::Block
        )
        || file.lookup(file.text(src, i), s.scope, t.start, |_| true) != Some(id)
    {
        return None;
    }
    let decl = file
        .tokens
        .binary_search_by_key(&s.at.0, |token| token.start)
        .ok()?;
    if file.declaration(decl) != Some(id) {
        return None;
    }
    let mut prior = decl.checked_sub(1)?;
    if is(file, src, prior, "mut") {
        prior = prior.checked_sub(1)?;
    }
    match s.kind {
        Kind::Parameter => {
            if !matches!(file.text(src, prior), "(" | ",")
                || !is(file, src, decl + 1, ":")
                || !matches!(file.text(src, decl + 3), "," | ")")
            {
                return None;
            }
            let e = enums.get(file.text(src, decl + 2))?;
            enum_ref(file, src, decl + 2, e).then_some(e)
        }
        Kind::Variable => {
            if !is(file, src, prior, "let") || file.scope_of.get(decl).copied() != Some(s.scope) {
                return None;
            }
            if is(file, src, decl + 1, ":") && is(file, src, decl + 3, "=") {
                let e = enums.get(file.text(src, decl + 2))?;
                return enum_ref(file, src, decl + 2, e).then_some(e);
            }
            if is(file, src, decl + 1, "=") {
                let e = enums.get(file.text(src, decl + 2))?;
                return constructor_value(file, src, decl + 2, e).then_some(e);
            }
            None
        }
        _ => None,
    }
}

enum Covered<'a> {
    Wildcard,
    Name(&'a str),
}

fn tuple_whole(file: &File, src: &str, open: usize, arity: usize) -> Option<usize> {
    let end = close(file, src, open, "(", ")")?;
    let mut i = open + 1;
    if is(file, src, i, "..") && i + 1 == end {
        return Some(end + 1);
    }
    let mut count = 0;
    while i < end {
        if count >= arity || !is(file, src, i, "_") {
            return None;
        }
        count += 1;
        i += 1;
        if i == end {
            break;
        }
        if !is(file, src, i, ",") {
            return None;
        }
        i += 1;
    }
    (i == end && count == arity).then_some(end + 1)
}

fn named_whole(
    file: &File,
    src: &str,
    open: usize,
    fields: &[(&str, super::Ty<'_>)],
) -> Option<usize> {
    let end = close(file, src, open, "{", "}")?;
    let mut i = open + 1;
    if is(file, src, i, "..") && i + 1 == end {
        return Some(end + 1);
    }
    let mut seen = HashSet::new();
    while i < end {
        let field = file.text(src, i);
        if i + 2 >= end
            || !fields.iter().any(|(n, _)| *n == field)
            || !seen.insert(field)
            || file.roles.get(&(i as u32)) != Some(&Role::Member)
            || !is(file, src, i + 1, ":")
            || !is(file, src, i + 2, "_")
        {
            return None;
        }
        i += 3;
        if i == end {
            break;
        }
        if !is(file, src, i, ",") {
            return None;
        }
        i += 1;
    }
    (i == end && seen.len() == fields.len()).then_some(end + 1)
}

fn whole_pattern<'a>(
    file: &File,
    src: &'a str,
    i: usize,
    scrutinee: &Scrutinee<'_>,
) -> Option<(Covered<'a>, usize)> {
    if is(file, src, i, "_") {
        return Some((Covered::Wildcard, i + 1));
    }
    match scrutinee {
        Scrutinee::Bool => {
            let n = file.text(src, i);
            matches!(n, "true" | "false").then_some((Covered::Name(n), i + 1))
        }
        Scrutinee::Enum(e) => {
            if !enum_ref(file, src, i, e) || !is(file, src, i + 1, "::") {
                return None;
            }
            let variant = file.text(src, i + 2);
            let payload = e.variants.get(variant)?;
            let end = match payload {
                Payload::Unit => i + 3,
                Payload::Tuple(fields) => tuple_whole(file, src, i + 3, fields.len())?,
                Payload::Named(fields) => named_whole(file, src, i + 3, fields)?,
            };
            Some((Covered::Name(variant), end))
        }
    }
}

/// Skip a complete explicit arm body to the next top-level comma or the
/// enclosing match brace. If a comma-free block separates another arm,
/// decline rather than accidentally omit that second arm from coverage.
fn body_end(file: &File, src: &str, start: usize, end: usize) -> Option<usize> {
    let mut i = start;
    while i < end && !is(file, src, i, ",") {
        if is(file, src, i, "=>") {
            return None;
        }
        let right = match file.text(src, i) {
            "(" => ")",
            "[" => "]",
            "{" => "}",
            _ => "",
        };
        if !right.is_empty() {
            let next = close(file, src, i, file.text(src, i), right)?;
            if next >= end {
                return None;
            }
            i = next + 1;
        } else {
            i += 1;
        }
    }
    (i > start).then_some(i + usize::from(i < end))
}

fn missing(file: &File, src: &str, open: usize, scrutinee: &Scrutinee<'_>) -> Option<Vec<String>> {
    let end = close(file, src, open, "{", "}")?;
    if end - open > MAX_MATCH_TOKENS {
        return None;
    }
    let mut i = open + 1;
    let mut arms = 0;
    let mut wildcard = false;
    let mut seen = HashSet::new();
    while i < end {
        if arms >= MAX_ARMS {
            return None;
        }
        let (covered, next) = whole_pattern(file, src, i, scrutinee)?;
        if !is(file, src, next, "=>") {
            return None;
        } // includes guard/or/partial
        match covered {
            Covered::Wildcard => wildcard = true,
            Covered::Name(name) => {
                seen.insert(name);
            }
        }
        i = body_end(file, src, next + 1, end)?;
        arms += 1;
    }
    if i != end {
        return None;
    }
    if wildcard {
        return Some(Vec::new());
    }
    let mut missing = match scrutinee {
        Scrutinee::Bool => ["false", "true"]
            .into_iter()
            .filter(|n| !seen.contains(n))
            .map(str::to_owned)
            .collect::<Vec<_>>(),
        Scrutinee::Enum(e) => e
            .variants
            .keys()
            .filter(|n| !seen.contains(**n))
            .map(|n| format!("{}::{n}", file.text(src, e.token)))
            .collect::<Vec<_>>(),
    };
    missing.sort_unstable();
    Some(missing)
}

fn supported(file: &File, src: &str) -> bool {
    file.lang == Lang::Rust
        && src.contains("match")
        && file.errors.is_empty()
        && !file.rename_incomplete
        && !file.rename_member_incomplete
        && !file.tokens.iter().enumerate().any(|(i, t)| {
            if matches!(t.kind, Tk::Str | Tk::Comment) {
                return false;
            }
            let text = file.text(src, i);
            t.kind == Tk::Ident && (!text.is_ascii() || text.starts_with("r#"))
                || matches!(
                    text,
                    "#" | "!"
                        | "use"
                        | "mod"
                        | "type"
                        | "impl"
                        | "trait"
                        | "union"
                        | "extern"
                        | "macro"
                        | "macro_rules"
                        | "<"
                        | ">"
                )
        })
}

pub(super) fn check(file: &File, src: &str, errors: &mut Vec<(Span, String)>) {
    if errors.len() >= super::super::MAX_DIAGNOSTICS || !supported(file, src) {
        return;
    }
    let mut enums = HashMap::new();
    if src.contains("enum") {
        let mut i = 0;
        while i < file.tokens.len() {
            if is(file, src, i, "enum") {
                if let Some(e) = enum_decl(file, src, i) {
                    enums.insert(file.text(src, e.token), e);
                }
            }
            if matches!(file.text(src, i), "(" | "[" | "{") {
                let Some(&end) = file.mate.get(i) else {
                    return;
                };
                let end = end as usize;
                if end <= i || file.mate.get(end) != Some(&(i as u32)) {
                    return;
                }
                i = end + 1;
            } else {
                i += 1;
            }
        }
    }
    for (i, t) in file.tokens.iter().enumerate() {
        if errors.len() >= super::super::MAX_DIAGNOSTICS {
            break;
        }
        if t.kind != Tk::Ident || !is(file, src, i, "match") || !is(file, src, i + 2, "{") {
            continue;
        }
        let token = i + 1;
        let Some(scrutinee) = file.tokens.get(token) else {
            continue;
        };
        if scrutinee.kind != Tk::Ident {
            continue;
        }
        let kind = if super::super::typed::rust_bool_binding(file, src, token) {
            Scrutinee::Bool
        } else if let Some(e) = enum_binding(file, src, token, &enums) {
            Scrutinee::Enum(e)
        } else {
            continue;
        };
        let Some(mut cases) = missing(file, src, i + 2, &kind) else {
            continue;
        };
        if cases.is_empty() {
            continue;
        }
        let total = cases.len();
        cases.truncate(MAX_NAMES_IN_MESSAGE);
        let more = total - cases.len();
        let suffix = if more > 0 {
            format!(" and {more} more")
        } else {
            String::new()
        };
        errors.push((
            (scrutinee.start, scrutinee.end),
            format!(
                "Non-exhaustive match: missing {}{suffix}.",
                cases.join(", ")
            ),
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn checks(src: &str) -> Vec<(Span, String)> {
        let f = crate::code::analyze(Lang::Rust, src).unwrap();
        let mut out = vec![];
        check(&f, src, &mut out);
        out
    }
    fn bad(src: &str, span: &str, part: &str) {
        let d = checks(src);
        assert_eq!(d.len(), 1, "{src}: {d:?}");
        let (a, b) = d[0].0;
        assert_eq!(&src[a as usize..b as usize], span);
        assert!(d[0].1.contains(part), "{d:?}");
    }
    #[test]
    fn complete_simple_patterns_missing_cases() {
        bad("fn f(x:bool){match x{true=>(),}}", "x", "missing false.");
        bad(
            "fn f(){let b=true;match b{false=>(),}}",
            "b",
            "missing true.",
        );
        bad("fn f(x:bool){match x{}}", "x", "missing false, true.");
        bad(
            "enum E{A,B(i32)} fn f(x:E){match x{E::A=>(),}}",
            "x",
            "missing E::B.",
        );
        bad(
            "enum E{A,B(i32,bool),C{v:bool}} fn f(x:E){match x{E::A=>(),E::B(_,_)=>(),}}",
            "x",
            "missing E::C.",
        );
        bad(
            "enum E{A,B()} fn f(x:E){match x{E::A=>(),}}",
            "x",
            "missing E::B.",
        );
        bad(
            "enum E{A,B(i32)} fn f(){let x:E=E::A;match x{E::A=>(),}}",
            "x",
            "missing E::B.",
        );
        bad(
            "enum E{A,B(i32)} fn f(){let x=E::A;match x{E::A=>(),}}",
            "x",
            "missing E::B.",
        );
    }
    #[test]
    fn variant_field_namespace_is_not_a_local_shadow() {
        bad(
            "enum E{A,B(i32,bool),C{x:bool}}fn f(x:E){match x{E::A=>(),E::B(_,_)=>(),}}",
            "x",
            "missing E::C.",
        );
        assert!(checks("enum E{A,B(i32,bool),C{x:bool}}fn other(x:bool){}fn f(x:E){match x{E::A=>(),E::B(_,_)=>(),}}").is_empty());
        assert!(checks("enum E{A,B(i32,bool),C{x:bool}}struct S{x:bool}fn f(x:E){match x{E::A=>(),E::B(_,_)=>(),}}").is_empty());
        assert!(checks("enum E{A,B(i32,bool),C{x:bool}}fn f(x:E){match x{E::A=>(),E::B(_,_)=>(),E::C{..}=>(),}}").is_empty());
    }

    #[test]
    fn exhaustive_or_unknown_patterns_decline() {
        for src in [
            "fn f(x:bool){match x{true=>(),false=>(),}}",
            "fn f(x:bool){match x{_=>(),}}",
            "fn f(x:bool){match x{true=>(),true=>(),false=>(),}}",
            "enum E{A,B(i32,bool),C{v:bool}} fn f(x:E){match x{E::A=>(),E::B(_,_)=>(),E::C{v:_}=>(),}}",
            "enum E{A,B(i32,bool),C{v:bool}} fn f(x:E){match x{E::A=>(),E::B(..)=>(),E::C{..}=>(),}}",
            "fn f(x:bool){match x{true|false=>(),}}",
            "fn f(x:bool){match x{true if x=>(),_=>(),}}",
            "enum E{A,B(i32)} fn f(x:E){match x{E::B(0)=>(),_=>(),}}",
            "enum Void{} enum E{A,B(Void)} fn f(x:E){match x{E::A=>(),}}",
            "enum Empty{} fn f(x:Empty){match x{}}",
            "fn f(x:bool){match &x{true=>(),false=>(),}}",
            "fn f(x:bool){match x{_ if x=>(),true=>(),false=>(),}}",
            "fn f(x:bool){match x{true=>{} false=>{} }}",
            "fn f(x:bool){match x{b=>(),}}",
            "const TRUE:bool=true; fn f(x:bool){match x{TRUE=>(),false=>(),}}",
            "enum E{A,B(i32)} fn f(){let x=E::B;match x{_=>(),}}",
            "fn f(){let x:bool=true;let x=1;match x{1=>(),_=>(),}}",
        ]{assert!(checks(src).is_empty(),"{src}: {:?}",checks(src));}
    }
}
