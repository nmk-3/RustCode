//! Exact direct construction of a same-file root Rust enum. Known unit,
//! tuple and named primitive payloads only. Patterns, imports, aliases,
//! associated items, generics, references and arbitrary field expressions
//! remain outside this local proof. Never guess that an unknown variant
//! name is absent: it might be an associated item beyond this subset.

use crate::{
    code::{
        keywords,
        model::{File, Kind, Role, ScopeKind, Span, Tk},
    },
    scan::Lang,
};
use std::collections::{HashMap, HashSet};

#[path = "rust_matches.rs"]
mod matches;

const MAX_VARIANTS: usize = 32;
const MAX_FIELDS: usize = 16;
const MAX_CONSTRUCTOR_TOKENS: usize = 128;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Category {
    Bool,
    Int,
    Float,
    Char,
    Str,
}

impl Category {
    fn description(self) -> &'static str {
        match self {
            Self::Bool => "boolean",
            Self::Int => "integer",
            Self::Float => "floating-point",
            Self::Char => "character",
            Self::Str => "string",
        }
    }
    fn numeric(self) -> bool {
        matches!(self, Self::Int | Self::Float)
    }
}

fn primitive(text: &str) -> Option<Category> {
    Some(match text {
        "bool" => Category::Bool,
        "char" => Category::Char,
        "i8" | "i16" | "i32" | "i64" | "i128" | "isize" | "u8" | "u16" | "u32" | "u64" | "u128"
        | "usize" => Category::Int,
        "f32" | "f64" => Category::Float,
        _ => return None,
    })
}

fn identifier(file: &File, src: &str, i: usize) -> bool {
    let name = file.text(src, i);
    let mut b = name.bytes();
    file.tokens.get(i).is_some_and(|t| t.kind == Tk::Ident)
        && b.next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && b.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && name != "_"
        && !keywords(Lang::Rust).contains(&name)
}

fn is(file: &File, src: &str, i: usize, value: &str) -> bool {
    file.tokens.get(i).is_some_and(|t| t.kind != Tk::Str) && file.text(src, i) == value
}

fn close(file: &File, src: &str, i: usize, l: &str, r: &str) -> Option<usize> {
    if !is(file, src, i, l) {
        return None;
    }
    let end = *file.mate.get(i)? as usize;
    (end > i && is(file, src, end, r) && file.mate.get(end) == Some(&(i as u32))).then_some(end)
}

fn literal(file: &File, src: &str, i: usize) -> Option<Category> {
    let text = file.text(src, i);
    match file.tokens.get(i)?.kind {
        Tk::Ident if matches!(text, "true" | "false") => Some(Category::Bool),
        Tk::Number => {
            let digits = |x: &str| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit());
            if digits(text) {
                Some(Category::Int)
            } else if text
                .split_once('.')
                .is_some_and(|(a, b)| digits(a) && digits(b))
            {
                Some(Category::Float)
            } else {
                None
            }
        }
        Tk::Str => {
            let quote = text.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
            let body = text.strip_prefix(quote)?.strip_suffix(quote)?;
            if (quote == '\'' && body.chars().count() != 1)
                || body
                    .chars()
                    .any(|c| c.is_control() || c == '\\' || c == quote)
            {
                return None;
            }
            Some(if quote == '\'' {
                Category::Char
            } else {
                Category::Str
            })
        }
        _ => None,
    }
}

#[derive(Clone, Copy)]
struct Ty<'a> {
    spelling: &'a str,
    kind: Category,
}

fn ty<'a>(file: &File, src: &'a str, i: usize) -> Option<Ty<'a>> {
    let spelling = file.text(src, i);
    if file.named(spelling).next().is_some() {
        return None;
    }
    Some(Ty {
        spelling,
        kind: primitive(spelling)?,
    })
}

enum Payload<'a> {
    Unit,
    Tuple(Vec<Ty<'a>>),
    Named(Vec<(&'a str, Ty<'a>)>),
}

struct Enum<'a> {
    token: usize,
    id: usize,
    variants: HashMap<&'a str, Payload<'a>>,
}

fn enum_decl<'a>(file: &File, src: &'a str, start: usize) -> Option<Enum<'a>> {
    let token = start + 1;
    if !identifier(file, src, token) {
        return None;
    }
    let name = file.text(src, token);
    let id = file.declaration(token)?;
    let s = &file.symbols[id];
    if s.kind != Kind::Enum
        || s.scope != 0
        || s.rename_unsafe
        || s.import.is_some()
        || file.named(name).any(|other| other != id)
    {
        return None;
    }
    let end = close(file, src, token + 1, "{", "}")?;
    let mut i = token + 2;
    let mut variants = HashMap::new();
    while i < end {
        if variants.len() >= MAX_VARIANTS || !identifier(file, src, i) {
            return None;
        }
        let variant = file.text(src, i);
        let v = &file.symbols[file.declaration(i)?];
        let scope = file.scopes.get(v.scope as usize)?;
        if v.kind != Kind::EnumMember
            || v.rename_unsafe
            || v.ty.as_ref() != name
            || scope.kind != ScopeKind::Type
            || scope.owner.as_ref() != name
            || scope.parent != 0
        {
            return None;
        }
        let variant_scope = v.scope;
        i += 1;
        let payload = if is(file, src, i, "(") {
            let e = close(file, src, i, "(", ")")?;
            let mut fields = Vec::new();
            i += 1;
            while i < e {
                if fields.len() >= MAX_FIELDS {
                    return None;
                }
                fields.push(ty(file, src, i)?);
                i += 1;
                if i == e {
                    break;
                }
                if !is(file, src, i, ",") {
                    return None;
                }
                i += 1;
            }
            if i != e {
                return None;
            }
            i = e + 1;
            Payload::Tuple(fields)
        } else if is(file, src, i, "{") {
            let e = close(file, src, i, "{", "}")?;
            let owner = format!("{name}::{variant}");
            let mut fields = Vec::new();
            i += 1;
            while i < e {
                if fields.len() >= MAX_FIELDS
                    || i + 2 >= e
                    || !identifier(file, src, i)
                    || !is(file, src, i + 1, ":")
                {
                    return None;
                }
                let f = &file.symbols[file.declaration(i)?];
                let scope = file.scopes.get(f.scope as usize)?;
                if f.kind != Kind::Field
                    || scope.kind != ScopeKind::Type
                    || scope.owner.as_ref() != owner
                    || scope.parent != variant_scope
                {
                    return None;
                }
                let field = file.text(src, i);
                if fields.iter().any(|(n, _)| *n == field) {
                    return None;
                }
                fields.push((field, ty(file, src, i + 2)?));
                i += 3;
                if i == e {
                    break;
                }
                if !is(file, src, i, ",") {
                    return None;
                }
                i += 1;
            }
            if i != e {
                return None;
            }
            i = e + 1;
            Payload::Named(fields)
        } else {
            Payload::Unit
        };
        if variants.insert(variant, payload).is_some() {
            return None;
        }
        if i == end {
            break;
        }
        if !is(file, src, i, ",") {
            return None;
        }
        i += 1;
    }
    if i != end || variants.is_empty() {
        return None;
    }
    Some(Enum {
        token,
        id,
        variants,
    })
}

/// Verify direct let binding and exact nominal path. No patterns, typed
/// annotations, arbitrary nested operands or uncertain scope resolution.
fn constructor_context(file: &File, src: &str, i: usize, e: &Enum<'_>) -> Option<()> {
    let eq = i.checked_sub(1)?;
    let binding = eq.checked_sub(1)?;
    let mut prior = binding.checked_sub(1)?;
    if is(file, src, prior, "mut") {
        prior = prior.checked_sub(1)?;
    }
    if !is(file, src, eq, "=")
        || !is(file, src, prior, "let")
        || !identifier(file, src, binding)
        || file.declaration(i).is_some()
        || file.aliased.contains_key(&(i as u32))
        || file
            .roles
            .get(&(i as u32))
            .is_some_and(|r| *r != Role::Type)
        || !is(file, src, i + 1, "::")
        || !identifier(file, src, i + 2)
        || file.declaration(i + 2).is_some()
        || file.aliased.contains_key(&((i + 2) as u32))
    {
        return None;
    }
    let binder = &file.symbols[file.declaration(binding)?];
    let scope = *file.scope_of.get(i)?;
    if binder.kind != Kind::Variable
        || binder.scope != scope
        || file.scope_of.get(binding).copied() != Some(scope)
        || scope == 0
    {
        return None;
    }
    let mut walk = scope;
    for _ in 0..32 {
        if walk == 0 {
            return (file.lookup(file.text(src, i), scope, file.tokens[i].start, |s| {
                s.kind.is_type()
            }) == Some(e.id))
            .then_some(());
        }
        let s = file.scopes.get(walk as usize)?;
        if !matches!(s.kind, ScopeKind::Function | ScopeKind::Block) {
            return None;
        }
        walk = s.parent;
    }
    None
}

enum Actual {
    Bare,
    Tuple(Vec<(usize, Category)>),
    Named(Vec<(usize, usize, Category)>),
}

struct Constructor {
    variant: usize,
    actual: Actual,
}

fn construction(file: &File, src: &str, i: usize, e: &Enum<'_>) -> Option<Constructor> {
    constructor_context(file, src, i, e)?;
    let variant = i + 2;
    let expected = e.variants.get(file.text(src, variant))?;
    let start = variant + 1;
    let actual = if is(file, src, start, ";") {
        // The bare spelling of a tuple variant is a valid function item.
        if matches!(expected, Payload::Named(_)) {
            return None;
        }
        Actual::Bare
    } else if let Some(end) = close(file, src, start, "(", ")") {
        if matches!(expected, Payload::Named(_))
            || end - i > MAX_CONSTRUCTOR_TOKENS
            || !is(file, src, end + 1, ";")
        {
            return None;
        }
        let mut args = Vec::new();
        let mut j = start + 1;
        while j < end {
            if args.len() >= MAX_FIELDS {
                return None;
            }
            args.push((j, literal(file, src, j)?));
            j += 1;
            if j == end {
                break;
            }
            if !is(file, src, j, ",") {
                return None;
            }
            j += 1;
        }
        if j != end {
            return None;
        }
        Actual::Tuple(args)
    } else {
        let end = close(file, src, start, "{", "}")?;
        if !matches!(expected, Payload::Named(_))
            || end - i > MAX_CONSTRUCTOR_TOKENS
            || !is(file, src, end + 1, ";")
        {
            return None;
        }
        let mut fields = Vec::new();
        let mut j = start + 1;
        while j < end {
            if fields.len() >= MAX_FIELDS
                || j + 2 >= end
                || !identifier(file, src, j)
                || file.roles.get(&(j as u32)) != Some(&Role::Member)
                || !is(file, src, j + 1, ":")
            {
                return None;
            }
            fields.push((j, j + 2, literal(file, src, j + 2)?));
            j += 3;
            if j == end {
                break;
            }
            if !is(file, src, j, ",") {
                return None;
            }
            j += 1;
        }
        if j != end {
            return None;
        }
        Actual::Named(fields)
    };
    Some(Constructor { variant, actual })
}

fn incompatible(expected: Category, actual: Category) -> bool {
    expected != actual && !(expected.numeric() && actual.numeric())
}

fn diagnose(
    file: &File,
    src: &str,
    name: &str,
    e: &Enum<'_>,
    c: Constructor,
    errors: &mut Vec<(Span, String)>,
) {
    let variant = file.text(src, c.variant);
    let full = format!("{name}::{variant}");
    let v = &e.variants[variant];
    let push = |errors: &mut Vec<(Span, String)>, i: usize, msg: String| {
        if errors.len() < super::MAX_DIAGNOSTICS {
            let t = file.tokens[i];
            errors.push(((t.start, t.end), msg));
        }
    };
    match (v, c.actual) {
        (_, Actual::Bare) => {}
        (Payload::Unit, Actual::Tuple(_)) => push(
            errors,
            c.variant,
            format!("Unit variant '{full}' is not callable."),
        ),
        (Payload::Tuple(expected), Actual::Tuple(args)) => {
            if expected.len() != args.len() {
                push(
                    errors,
                    c.variant,
                    format!(
                        "Variant '{full}' expects {} argument(s), but this call supplies {}.",
                        expected.len(),
                        args.len()
                    ),
                );
                return;
            }
            for (i, (ty, (at, actual))) in expected.iter().zip(args).enumerate() {
                if incompatible(ty.kind, actual) {
                    push(errors,at,format!("Variant '{full}' argument {} expects '{}', but has an incompatible {} literal.",i+1,ty.spelling,actual.description()));
                }
            }
        }
        (Payload::Named(expected), Actual::Named(fields)) => {
            let mut seen = HashSet::new();
            for (field, at, actual) in fields {
                let n = file.text(src, field);
                let Some((_, ty)) = expected.iter().find(|(name, _)| *name == n) else {
                    push(
                        errors,
                        field,
                        format!("Variant '{full}' has no field named '{n}'."),
                    );
                    continue;
                };
                if !seen.insert(n) {
                    push(
                        errors,
                        field,
                        format!("Field '{n}' is supplied more than once in variant '{full}'."),
                    );
                } else if incompatible(ty.kind, actual) {
                    push(errors,at,format!("Field '{n}' of variant '{full}' expects '{}', but has an incompatible {} literal.",ty.spelling,actual.description()));
                }
            }
            for (field, _) in expected {
                if !seen.contains(field) {
                    push(
                        errors,
                        c.variant,
                        format!("Variant '{full}' is missing field '{field}'."),
                    );
                }
            }
        }
        _ => {}
    }
}

fn supported(file: &File, src: &str) -> bool {
    file.lang == Lang::Rust
        && src.contains("enum")
        && src.contains("::")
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

struct Candidates<'a> {
    enums: HashMap<&'a str, Enum<'a>>,
    uncertain: HashSet<&'a str>,
    constructors: Vec<(&'a str, Constructor)>,
}

fn candidates<'a>(file: &File, src: &'a str) -> Option<Candidates<'a>> {
    let mut enums = HashMap::new();
    let mut i = 0;
    while i < file.tokens.len() {
        if is(file, src, i, "enum") {
            if let Some(e) = enum_decl(file, src, i) {
                enums.insert(file.text(src, e.token), e);
            }
        }
        if matches!(file.text(src, i), "(" | "[" | "{") {
            let &end = file.mate.get(i)?;
            let end = end as usize;
            if end <= i || file.mate.get(end) != Some(&(i as u32)) {
                return None;
            }
            i = end + 1;
        } else {
            i += 1;
        }
    }
    if enums.is_empty() {
        return None;
    }
    let mut uncertain = HashSet::new();
    let mut constructors = Vec::new();
    // Every enum type-name occurrence must be understood. Variant spellings
    // in distinct enum namespaces are independent.
    for (i, t) in file.tokens.iter().enumerate() {
        if t.kind != Tk::Ident {
            continue;
        }
        let name = file.text(src, i);
        let Some(e) = enums.get(name) else {
            continue;
        };
        if i == e.token || uncertain.contains(name) {
            continue;
        }
        if let Some(c) = construction(file, src, i, e) {
            constructors.push((name, c));
        } else {
            uncertain.insert(name);
        }
    }
    Some(Candidates {
        enums,
        uncertain,
        constructors,
    })
}

pub(super) fn nominal_hints<'a>(file: &File, src: &'a str) -> HashMap<usize, &'a str> {
    let mut hints = HashMap::new();
    if !supported(file, src) || !file.globs.is_empty() {
        return hints;
    }
    let Some(Candidates {
        enums,
        uncertain,
        constructors,
    }) = candidates(file, src)
    else {
        return hints;
    };
    for (name, c) in constructors {
        if hints.len() >= 128 {
            break;
        }
        if uncertain.contains(name) || name.len() > 128 {
            continue;
        }
        let i = c.variant - 2;
        if !is(file, src, i - 3, "let") {
            continue; // plain binder only, not let mut
        }
        let Some(binding_id) = file.declaration(i - 2) else {
            continue;
        };
        let binder = &file.symbols[binding_id];
        if binder.rename_unsafe
            || binder.import.is_some()
            || file.named(&binder.name).any(|other| other != binding_id)
        {
            continue;
        }
        let expected = &enums[name].variants[file.text(src, c.variant)];
        let fits = |ty: &Ty<'_>, at, actual| {
            ty.kind == actual
                && super::typed::rust_nominal_literal_fits(ty.spelling, file.text(src, at))
        };
        let proven = match (expected, &c.actual) {
            (Payload::Unit, Actual::Bare) => true,
            (Payload::Tuple(fields), Actual::Tuple(args)) => {
                fields.len() == args.len()
                    && fields
                        .iter()
                        .zip(args)
                        .all(|(ty, (at, actual))| fits(ty, *at, *actual))
            }
            (Payload::Named(fields), Actual::Named(args)) => {
                let mut seen = HashSet::new();
                fields.len() == args.len()
                    && args.iter().all(|(field, at, actual)| {
                        let field = file.text(src, *field);
                        seen.insert(field)
                            && fields
                                .iter()
                                .find(|(n, _)| *n == field)
                                .is_some_and(|(_, ty)| fits(ty, *at, *actual))
                    })
            }
            _ => false,
        };
        if proven {
            hints.insert(i - 3, name);
        }
    }
    hints
}

pub(super) fn check(file: &File, src: &str, errors: &mut Vec<(Span, String)>) {
    if file.lang == Lang::Rust && src.contains("match") {
        matches::check(file, src, errors);
    }
    if errors.len() >= super::MAX_DIAGNOSTICS || !supported(file, src) {
        return;
    }
    let Some(Candidates {
        enums,
        uncertain,
        constructors,
    }) = candidates(file, src)
    else {
        return;
    };
    for (name, c) in constructors {
        if errors.len() >= super::MAX_DIAGNOSTICS {
            break;
        }
        if !uncertain.contains(name) {
            diagnose(file, src, name, &enums[name], c, errors);
        }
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
    fn nominal_hint_proof() {
        for (src, expected) in [
            ("enum E{A,B(i32,bool),C{flag:bool}}fn f(){let x=E::A;}", "E"),
            (
                "enum E{A,B(i32,bool),C{flag:bool}}fn f(){let x=E::B(1,true);}",
                "E",
            ),
            (
                "enum E{A,B(i32,bool),C{flag:bool}}fn f(){let x=E::C{flag:true};}",
                "E",
            ),
            ("enum E{B(u8,char)}fn f(){let x=E::B(255,'a');}", "E"),
            ("enum E{B()}fn f(){let x=E::B();}", "E"),
        ] {
            let f = crate::code::analyze(Lang::Rust, src).unwrap();
            let token = f
                .tokens
                .iter()
                .enumerate()
                .find(|(i, _)| f.text(src, *i) == "let")
                .unwrap()
                .0;
            assert_eq!(
                nominal_hints(&f, src),
                HashMap::from([(token, expected)]),
                "{src}"
            );
        }
        for src in [
            "enum E{B(i32)}fn f(){let x=E::B;}",
            "enum E{B(i32)}fn f(){let x=E::B{0:1};}",
            "enum E{A}fn f(){let x=E::A();}",
            "enum E{B(i8)}fn f(){let x=E::B(128);}",
            "enum E{B(f32)}fn f(){let x=E::B(1);}",
            "enum E{B(i32,bool)}fn f(){let x=E::B(1);}",
            "enum E{B(i32)}fn f(){let x=E::B(true);}",
            "enum E{C{flag:bool}}fn f(){let x=E::C{flag:1};}",
            "enum E{C{flag:bool}}fn f(){let x=E::C{flag:true,flag:false};}",
            "enum E{A}fn f(){let mut x=E::A;}",
            "enum E<T>{B(T)}fn f(){let x=E::B(1);}",
            "enum E{A}fn f(){let x=E::A;let y:E=x;}",
        ] {
            let f = crate::code::analyze(Lang::Rust, src).unwrap();
            assert!(nominal_hints(&f, src).is_empty(), "{src}");
        }
    }

    #[test]
    fn exact_literal_variant_constructors() {
        bad(
            "enum E{A,B(i32),C{flag:bool}} fn f(){let x=E::B(true);}",
            "true",
            "Variant 'E::B' argument 1",
        );
        bad(
            "enum E{A,B(i32,bool)} fn f(){let x=E::B(1);}",
            "B",
            "expects 2 argument(s)",
        );
        bad(
            "enum E{A} fn f(){let x=E::A();}",
            "A",
            "Unit variant 'E::A' is not callable",
        );
        bad(
            "enum E{B()} fn f(){let x=E::B(1);}",
            "B",
            "expects 0 argument(s)",
        );
        bad(
            "enum E{C{x:i32,y:bool}} fn f(){let x=E::C{x:true,y:false};}",
            "true",
            "Field 'x' of variant 'E::C'",
        );
        bad(
            "enum E{C{x:i32,y:bool}} fn f(){let x=E::C{x:1};}",
            "C",
            "missing field 'y'",
        );
        bad(
            "enum E{C{x:i32}} fn f(){let x=E::C{x:1,z:2};}",
            "z",
            "has no field named 'z'",
        );
        bad(
            "enum E{C{x:i32}} fn f(){let x=E::C{x:1,x:2};}",
            "x",
            "supplied more than once",
        );
        bad(
            "enum E{B(bool)} enum F{B(i32)} fn f(){let x=F::B(true);let y=E::B(true);}",
            "true",
            "Variant 'F::B' argument 1",
        );
    }
    #[test]
    fn valid_unknown_and_pattern_decline() {
        for src in [
            "enum E{A,B(i32),C{flag:bool}} fn f(){let a=E::A;let b=E::B(1);let c=E::C{flag:true};}",
            "enum E{B(i32)} fn f(){let x=E::B;let y=x(1);}",
            "enum E{A,B()} fn f(){let a=E::A;let b=E::B();}",
            "enum E{Unit,Pair(bool,i32),Named{x:bool,y:i32}} fn f(){let x=E::Unit{};}",
            "enum E{Pair(bool,i32)} fn f(){let x=E::Pair{0:true,1:1};}",
            "enum E{B(i64)} fn f(){let x=E::B(1);}",
            "enum E{B(bool)} enum F{B(i32)} fn f(){let x=F::B(1);let y=E::B(true);}",
            "enum E{B(i32)} fn f(){match E::B(1){E::B(1)=>(),_=>()}}",
            "enum E{B(i32)} trait T{fn B(x:bool)->Self;} impl T for E{fn B(x:bool)->Self{E::B(1)}} fn f(){let x=<E as T>::B(true);}",
            "enum E{C{x:i32,y:bool}} fn f(){let x=1;let y=true;let e=E::C{x,y};}",
            "enum E{B(i32)} fn f(){let E::B(x)=E::B(1);}",
            "enum E{B(i32)} fn f(){enum E{B(bool)} let x=E::B(true);}",
            "enum E<T>{B(T)} fn f(){let x=E::B(true);}",
            "enum E{A=1,B=2} fn f(){let x=E::A;}",
            "enum E{B(i32)} fn f(){let x=E::Unknown(true);}",
            "enum E{B(i32)} fn f(){let x=E::B(unknown());}",
            "enum E{B(i32)} fn f(){let x=E::B(1).method();}",
            "enum E{B(i32)} fn f(){let x=E::B(true);let y=E::B(unknown());}",
        ]{assert!(checks(src).is_empty(),"{src}: {:?}",checks(src));}
    }
    #[test]
    fn cap() {
        let mut src = "enum E{B(i32)} fn f(){".to_string();
        for i in 0..64 {
            src.push_str(&format!("let x{i}=E::B(true);"));
        }
        src.push('}');
        assert_eq!(checks(&src).len(), super::super::MAX_DIAGNOSTICS);
    }
}
