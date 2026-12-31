//! Diagnostic-only structural checks for a deliberately closed Rust subset.
//! No attempt is made to resolve aliases, modules, generics, patterns,
//! macro expansion, or arbitrary field expressions.
use crate::{
    code::{
        keywords,
        model::{File, Kind, Role, ScopeKind, Span, Tk, NONE},
    },
    scan::Lang,
};
use std::collections::{HashMap, HashSet};

const MAX_FIELDS: usize = 128;

fn identifier(file: &File, src: &str, i: usize) -> bool {
    let name = file.text(src, i);
    let mut bytes = name.bytes();
    file.tokens.get(i).is_some_and(|t| t.kind == Tk::Ident)
        && bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && name != "_"
        && !keywords(Lang::Rust).contains(&name)
}

fn pair(file: &File, src: &str, open: usize) -> Option<usize> {
    if file.text(src, open) != "{" {
        return None;
    }
    let close = *file.mate.get(open)? as usize;
    (close > open && file.text(src, close) == "}" && file.mate.get(close) == Some(&(open as u32)))
        .then_some(close)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Literal {
    Boolean,
    Character,
    Integer,
    Float,
    String,
}

impl Literal {
    fn description(self) -> &'static str {
        match self {
            Self::Boolean => "boolean",
            Self::Character => "character",
            Self::Integer => "integer",
            Self::Float => "floating-point",
            Self::String => "string",
        }
    }
}

fn primitive(name: &str) -> Option<Literal> {
    Some(match name {
        "bool" => Literal::Boolean,
        "char" => Literal::Character,
        "i8" | "i16" | "i32" | "i64" | "i128" | "isize" | "u8" | "u16" | "u32" | "u64" | "u128"
        | "usize" => Literal::Integer,
        "f32" | "f64" => Literal::Float,
        _ => return None,
    })
}

struct Record<'a> {
    name: usize,
    fields: Vec<&'a str>,
    field_types: HashMap<&'a str, (&'a str, Literal)>,
}

fn record<'a>(file: &File, src: &'a str, i: usize) -> Option<Record<'a>> {
    if !identifier(file, src, i) || i == 0 || file.text(src, i - 1) != "struct" {
        return None;
    }
    let name = file.text(src, i);
    let declaration = file.declaration(i)?;
    if file.symbols[declaration].kind != Kind::Struct
        || file.symbols[declaration].scope != 0
        || file.named(name).any(|id| id != declaration)
    {
        return None;
    }
    let close = pair(file, src, i + 1)?;
    let mut fields = Vec::new();
    let mut field_types = HashMap::new();
    let mut n = i + 2;
    while n < close {
        if file.text(src, n) == "pub" {
            n += 1; // no restricted visibility or attributes
        }
        if n + 2 >= close
            || !identifier(file, src, n)
            || file.text(src, n + 1) != ":"
            || !file
                .declaration(n)
                .is_some_and(|id| file.symbols[id].kind == Kind::Field)
            || fields.len() >= MAX_FIELDS
        {
            return None;
        }
        let field = file.text(src, n);
        let spelling = file.text(src, n + 2);
        let expected = primitive(spelling)?;
        if field_types.insert(field, (spelling, expected)).is_some() {
            return None;
        }
        fields.push(field);
        n += 3;
        if n < close {
            if file.text(src, n) != "," {
                return None;
            }
            n += 1;
        }
    }
    Some(Record {
        name: i,
        fields,
        field_types,
    })
}

fn literal(file: &File, src: &str, i: usize) -> Option<Literal> {
    let text = file.text(src, i);
    match file.tokens.get(i).map(|t| t.kind) {
        Some(Tk::Ident) => matches!(text, "true" | "false").then_some(Literal::Boolean),
        Some(Tk::Number) => {
            let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
            if digits(text) {
                Some(Literal::Integer)
            } else if text
                .split_once('.')
                .is_some_and(|(a, b)| digits(a) && digits(b))
            {
                Some(Literal::Float)
            } else {
                None
            }
        }
        Some(Tk::Str) => {
            let quote = text.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
            let body = text
                .strip_prefix(quote)
                .and_then(|s| s.strip_suffix(quote))?;
            ((quote != '\'' || body.chars().count() == 1)
                && !body
                    .chars()
                    .any(|c| c.is_control() || c == '\\' || c == quote))
            .then_some(if quote == '\'' {
                Literal::Character
            } else {
                Literal::String
            })
        }
        _ => None,
    }
}

/// An exact explicit primitive numeric suffix, restricted to ordinary
/// nonnegative decimal values known to fit every supported width even on
/// narrower targets. No range diagnostics or suffix inference.
fn exact_numeric_suffix(file: &File, src: &str, i: usize) -> Option<&'static str> {
    if file.tokens.get(i)?.kind != Tk::Number {
        return None;
    }
    let text = file.text(src, i);
    if text.len() > 21 || !text.bytes().any(|b| matches!(b, b'i' | b'u' | b'f')) {
        return None;
    }
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    [
        "i128", "u128", "isize", "usize", "i64", "u64", "i32", "u32", "i16", "u16", "i8", "u8",
        "f32", "f64",
    ]
    .into_iter()
    .find(|ty| {
        let Some(body) = text.strip_suffix(*ty) else {
            return false;
        };
        if matches!(*ty, "f32" | "f64") {
            body.len() <= 16
                && (digits(body)
                    || body
                        .split_once('.')
                        .is_some_and(|(a, b)| digits(a) && digits(b)))
                && body.parse::<f32>().is_ok_and(f32::is_finite)
        } else {
            body.len() <= 3 && digits(body) && body.parse::<u8>().is_ok_and(|value| value <= 127)
        }
    })
}

fn function_context(file: &File, i: usize) -> bool {
    let Some(&initial_scope) = file.scope_of.get(i) else {
        return false;
    };
    let mut scope = initial_scope;
    for _ in 0..128 {
        let Some(s) = file.scopes.get(scope as usize) else {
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

/// Accept only a complete direct initializer: let binding = Name { field:
/// literal, ... };. Patterns, updates, shorthand, calls and expressions are
/// not approximated. Every field must be marked as a literal member by the
/// Rust parser independently of this lexical recognition.
fn construction(file: &File, src: &str, i: usize, numeric_suffix: bool) -> Option<Vec<usize>> {
    if i < 3
        || file.text(src, i - 3) != "let"
        || !identifier(file, src, i - 2)
        || file.text(src, i - 1) != "="
        || file.declaration(i).is_some()
        || !function_context(file, i)
    {
        return None;
    }
    let close = pair(file, src, i + 1)?;
    if file.text(src, close + 1) != ";" {
        return None;
    }
    let mut members = Vec::new();
    let mut n = i + 2;
    while n < close {
        if n + 2 >= close
            || !identifier(file, src, n)
            || file.roles.get(&(n as u32)) != Some(&Role::Member)
            || file.text(src, n + 1) != ":"
            || !(literal(file, src, n + 2).is_some()
                || numeric_suffix && exact_numeric_suffix(file, src, n + 2).is_some())
            || members.len() >= MAX_FIELDS
        {
            return None;
        }
        members.push(n);
        n += 3;
        if n < close {
            if file.text(src, n) != "," {
                return None;
            }
            n += 1;
        }
    }
    Some(members)
}

fn supported_file(file: &File, src: &str) -> bool {
    file.lang == Lang::Rust
        // Every supported declaration contains these exact source spellings.
        && src.contains("struct")
        && src.len() <= super::MAX_TEXT_BYTES
        && file.tokens.len() <= super::MAX_TOKENS
        && file.errors.is_empty()
        && !file.rename_incomplete
        && !file.rename_member_incomplete
        // Global fail-closed gate: these constructs can introduce a
        // different type with the same spelling, or conditional fields.
        && !file.tokens.iter().enumerate().any(|(i, t)| {
            if matches!(t.kind, Tk::Str | Tk::Comment) {
                return false;
            }
            let text = file.text(src, i);
            t.kind == Tk::Ident && (!text.is_ascii() || text.starts_with("r#"))
                || matches!(
                    text,
                    "#" | "!" | "use" | "mod" | "type" | "enum" | "union" | "trait" | "impl"
                        | "extern" | "macro" | "macro_rules" | "<" | ">" | "::"
                )
        })
}

struct Candidates<'a> {
    records: HashMap<&'a str, Record<'a>>,
    uncertain: HashSet<&'a str>,
    instances: Vec<(usize, &'a str, Vec<usize>)>,
}

fn candidates<'a>(file: &File, src: &'a str, numeric_suffix: bool) -> Option<Candidates<'a>> {
    let mut records = HashMap::new();
    // Walk only lexical top-level tokens as a second check on the parser's
    // symbol scope. A record inside a function/anonymous const/block is not
    // a module-level type even if that scope was recovered imprecisely.
    let mut i = 0;
    while i < file.tokens.len() {
        let text = file.text(src, i);
        if file.tokens[i].kind == Tk::Ident && text == "struct" {
            if let Some(r) = record(file, src, i + 1) {
                records.insert(file.text(src, i + 1), r);
            }
        }
        if matches!(text, "(" | "[" | "{") {
            let &mate = file.mate.get(i)?;
            let close = mate as usize;
            if close <= i || file.mate.get(close) != Some(&(i as u32)) {
                return None;
            }
            i = close + 1;
        } else {
            i += 1;
        }
    }
    if records.is_empty() {
        return None;
    }
    // Every occurrence of a candidate name must be accounted for. Even one
    // unfamiliar use or shadowing declaration invalidates the candidate.
    let mut uncertain = HashSet::new();
    let mut instances = Vec::new();
    for (i, t) in file.tokens.iter().enumerate() {
        if t.kind != Tk::Ident {
            continue;
        }
        let name = file.text(src, i);
        let Some(r) = records.get(name) else {
            continue;
        };
        if i == r.name || uncertain.contains(name) {
            continue;
        }
        if let Some(members) = construction(file, src, i, numeric_suffix) {
            instances.push((i, name, members));
        } else {
            uncertain.insert(name);
        }
    }
    Some(Candidates {
        records,
        uncertain,
        instances,
    })
}

pub(super) fn nominal_hints<'a>(file: &File, src: &'a str) -> HashMap<usize, &'a str> {
    let mut hints = HashMap::new();
    if !supported_file(file, src) {
        return hints;
    }
    let Some(Candidates {
        records,
        uncertain,
        instances,
    }) = candidates(file, src, false)
    else {
        return hints;
    };
    for (i, name, members) in instances {
        if hints.len() >= 128 {
            break;
        }
        if uncertain.contains(name) || name.len() > 128 || !file.globs.is_empty() {
            continue;
        }
        let r = &records[name];
        let Some(id) = file.declaration(r.name) else {
            continue;
        };
        let Some(binding_id) = file.declaration(i - 2) else {
            continue;
        };
        let binder = &file.symbols[binding_id];
        let scope = file.scope_of[i];
        if binder.kind != Kind::Variable
            || binder.scope != scope
            || file.scope_of.get(i - 2).copied() != Some(scope)
            || binder.rename_unsafe
            || binder.import.is_some()
            || file.named(&binder.name).any(|other| other != binding_id)
            || file.aliased.contains_key(&(i as u32))
            || file
                .roles
                .get(&(i as u32))
                .is_some_and(|role| *role != Role::Type)
            || file.lookup(name, scope, file.tokens[i].start, |s| s.kind.is_type()) != Some(id)
            || members.len() != r.fields.len()
        {
            continue;
        }
        let mut seen = HashSet::new();
        if members.iter().all(|member| {
            let field = file.text(src, *member);
            let Some(&(spelling, kind)) = r.field_types.get(field) else {
                return false;
            };
            seen.insert(field)
                && file.named(spelling).next().is_none()
                && literal(file, src, *member + 2) == Some(kind)
                && super::typed::rust_nominal_literal_fits(spelling, file.text(src, *member + 2))
        }) {
            hints.insert(i - 3, name);
        }
    }
    hints
}

pub(super) fn check(file: &File, src: &str, errors: &mut Vec<(Span, String)>) {
    if errors.len() >= super::MAX_DIAGNOSTICS || !supported_file(file, src) {
        return;
    }
    let Some(Candidates {
        records,
        uncertain,
        instances,
    }) = candidates(file, src, false)
    else {
        return;
    };
    for (i, name, members) in instances {
        if uncertain.contains(name) {
            continue;
        }
        let r = &records[name];
        let mut seen = HashSet::new();
        for member in members {
            if errors.len() >= super::MAX_DIAGNOSTICS {
                return;
            }
            let field = file.text(src, member);
            let novel = seen.insert(field);
            let (at, message) = match r.field_types.get(field) {
                None => (
                    member,
                    format!("Struct '{name}' has no field named '{field}'."),
                ),
                Some(_) if !novel => (
                    member,
                    format!("Field '{field}' is supplied more than once in struct '{name}'."),
                ),
                Some(&(spelling, expected)) => {
                    let Some(actual) = literal(file, src, member + 2) else {
                        continue;
                    };
                    // Primitive spellings may be shadowed by declarations.
                    // No numeric width/range or integer-to-float inference.
                    if expected == actual
                        || expected == Literal::Float && actual == Literal::Integer
                        || file.named(spelling).next().is_some()
                    {
                        continue;
                    }
                    (
                        member + 2,
                        format!(
                            "Field '{field}' of struct '{name}' expects '{spelling}', but has an incompatible {} literal.",
                            actual.description()
                        ),
                    )
                }
            };
            let t = file.tokens[at];
            errors.push(((t.start, t.end), message));
        }
        for field in &r.fields {
            if errors.len() >= super::MAX_DIAGNOSTICS {
                return;
            }
            if !seen.contains(field) {
                let t = file.tokens[i];
                errors.push((
                    (t.start, t.end),
                    format!("Struct '{name}' is missing field '{field}'."),
                ));
            }
        }
    }
    check_numeric_suffix_fields(file, src, errors);
}

/// Separate proof for explicit numeric suffixes. Do not make the existing
/// structural diagnostics or nominal hints treat previously unknown
/// suffix forms as ordinary literal initializers. A complete named record
/// (no missing/duplicate/unknown fields) is required before reporting.
fn check_numeric_suffix_fields(file: &File, src: &str, errors: &mut Vec<(Span, String)>) {
    if errors.len() >= super::MAX_DIAGNOSTICS
        || !file
            .tokens
            .iter()
            .enumerate()
            .any(|(i, _)| exact_numeric_suffix(file, src, i).is_some())
    {
        return;
    }
    let Some(Candidates {
        records,
        uncertain,
        instances,
    }) = candidates(file, src, true)
    else {
        return;
    };
    for (_, name, members) in instances {
        if uncertain.contains(name) {
            continue;
        }
        let r = &records[name];
        if members.len() != r.fields.len() {
            continue;
        }
        let mut seen = HashSet::new();
        if !members.iter().all(|&member| {
            let field = file.text(src, member);
            r.field_types.contains_key(field) && seen.insert(field)
        }) {
            continue;
        }
        for member in members {
            if errors.len() >= super::MAX_DIAGNOSTICS {
                return;
            }
            let at = member + 2;
            let Some(actual) = exact_numeric_suffix(file, src, at) else {
                continue;
            };
            let field = file.text(src, member);
            let (expected, _) = r.field_types[field];
            if actual != expected && file.named(expected).next().is_none() {
                let t = file.tokens[at];
                errors.push((
                    (t.start, t.end),
                    format!("Field '{field}' of struct '{name}' expects '{expected}', but this literal has the explicitly different primitive type '{actual}'."),
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diagnostics(src: &str) -> Vec<(Span, String)> {
        let file = crate::code::analyze(Lang::Rust, src).unwrap();
        let mut errors = Vec::new();
        check(&file, src, &mut errors);
        errors
    }

    #[test]
    fn nominal_hint_proof() {
        for (src, expected) in [
            (
                "struct Point{x:i32,y:bool}fn f(){let p=Point{x:1,y:true};}",
                "Point",
            ),
            ("struct S{x:f32}fn f(){let p=S{x:1.25};}", "S"),
            ("struct S{}fn f(){let p=S{};}", "S"),
            ("struct S{x:u8,y:char}fn f(){let p=S{y:'a',x:255};}", "S"),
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
            "struct S{x:i32}fn f(){let p=S{x:true};}",
            "struct S{x:i8}fn f(){let p=S{x:128};}",
            "struct S{x:f32}fn f(){let p=S{x:1};}",
            "struct S{x:i32,y:bool}fn f(){let p=S{x:1};}",
            "struct S{x:i32}fn f(){let p=S{x:1,x:2};}",
            "struct S{x:i32}fn f(){let p=S{z:1};}",
            "struct S{x:i32}fn f(){let x=1;let p=S{x};}",
            "struct S<T>{x:T}fn f(){let p=S{x:1};}",
            "struct S{x:i32}fn f(){let p=S{x:1};let q:S=p;}",
            "struct S{x:i32}fn f(){let mut p=S{x:1};}",
            "struct S{x:i32}fn f(){let p=S{x:1};let p=2;}",
            "struct S{x:f32}fn f(){let p=S{x:99999999999999999999999999999999999999999999999.0};}",
        ] {
            let f = crate::code::analyze(Lang::Rust, src).unwrap();
            assert!(nominal_hints(&f, src).is_empty(), "{src}");
        }
    }

    #[test]
    fn exact_struct_members() {
        let src = "struct Point { x: u8, y: u8 } fn f(){let p=Point { x: 1, x: 2, z: 3 };}";
        let result = diagnostics(src);
        assert_eq!(result.len(), 3, "{result:?}");
        for (target, message) in [
            ("x", "supplied more than once"),
            ("z", "no field named"),
            ("Point", "missing field 'y'"),
        ] {
            assert!(
                result
                    .iter()
                    .any(|((a, b), m)| &src[*a as usize..*b as usize] == target
                        && m.contains(message)),
                "{result:?}"
            );
        }
        for src in [
            "struct Point { x: u8, y: bool } fn f(){let p=Point { y: true, x: 1, };}",
            "struct Empty {} fn f(){let p=Empty {};}",
            "struct P { pub x: u8 } fn f(){let p=P{x:1};}",
        ] {
            assert!(diagnostics(src).is_empty(), "{src:?}");
        }
    }

    #[test]
    fn exact_primitive_field_literal_types() {
        for (src, at, expected, actual) in [
            (
                "struct S { x: bool } fn f(){let p=S{x:1};}",
                "1",
                "bool",
                "integer",
            ),
            (
                "struct S { x: u8 } fn f(){let p=S{x:true};}",
                "true",
                "u8",
                "boolean",
            ),
            (
                "struct S { x: char } fn f(){let p=S{x:\"a\"};}",
                "\"a\"",
                "char",
                "string",
            ),
            (
                "struct S { x: f32 } fn f(){let p=S{x:'a'};}",
                "'a'",
                "f32",
                "character",
            ),
            (
                "struct S { x: u8 } fn f(){let p=S{x:1.5};}",
                "1.5",
                "u8",
                "floating-point",
            ),
        ] {
            let result = diagnostics(src);
            assert_eq!(result.len(), 1, "{src:?}: {result:?}");
            let ((a, b), message) = &result[0];
            assert_eq!(&src[*a as usize..*b as usize], at);
            assert!(
                message.contains(&format!("expects '{expected}'")),
                "{message}"
            );
            assert!(
                message.contains(&format!("incompatible {actual} literal")),
                "{message}"
            );
        }
        for src in [
            "struct S { x: bool, y: char, z: f32, w:u64 } fn f(){let p=S{x:true,y:'x',z:1.5,w:12};}",
            "struct S { x: f32 } fn f(){let p=S{x:1};}", // numeric conversion intentionally unproven
            "struct S { x: u8 } fn f(){let p=S{x:128i8};}", // unproved literal range
            "struct S { x: u8 } fn f(){let p=S{x:1+2};}",
            "struct S { x: bool } fn f(){let p=S{x:false}; let z=p.x;}",
            "struct S { x: bool } fn f(){let p=S{x:false}; let z=p.other;}", // could deref via an impl in another file
            "struct bool { a:u8 } struct S { x:bool } fn f(){let p=S{x:true};}",
        ] {
            assert!(diagnostics(src).is_empty(), "{src:?}");
        }
    }

    #[test]
    fn exact_explicit_numeric_suffix_field_types() {
        for (ty, value, actual) in [
            ("u8", "1u16", "u16"),
            ("i32", "127u8", "u8"),
            ("f32", "1.5f64", "f64"),
            ("f64", "1f32", "f32"),
            ("bool", "1u8", "u8"),
            ("char", "1i8", "i8"),
            ("usize", "1u32", "u32"),
            ("isize", "1i16", "i16"),
            ("i128", "1u128", "u128"),
            ("u64", "1i64", "i64"),
        ] {
            let src = format!("struct S{{x:{ty}}} fn f(){{let p=S{{x:{value}}};}}");
            let found = diagnostics(&src);
            assert_eq!(found.len(), 1, "{src}: {found:?}");
            let ((a, b), message) = &found[0];
            assert_eq!(&src[*a as usize..*b as usize], value);
            assert!(message.contains(&format!("expects '{ty}'")), "{message}");
            assert!(
                message.contains(&format!("explicitly different primitive type '{actual}'")),
                "{message}"
            );
        }
        for src in [
            "struct S{x:u8} fn f(){let p=S{x:1u8};}",
            "struct S{x:i8} fn f(){let p=S{x:127i8};}",
            "struct S{x:f32} fn f(){let p=S{x:1.5f32};}",
            "struct S{x:f64} fn f(){let p=S{x:1f64};}",
            "struct S{x:usize} fn f(){let p=S{x:1usize};}",
            "struct S{x:u8} fn f(){let p=S{x:1u16 as u8};}",
            "struct S{x:i8} fn f(){let p=S{x:128i8};}",
            "struct S{x:u8} fn f(){let p=S{x:128u16};}",
            "struct S{x:u8} fn f(){let p=S{x:0xffu16};}",
            "struct S{x:i32} fn f(){let p=S{x:-1i16};}",
            "struct S{x:f32} fn f(){let p=S{x:1e2f64};}",
            "struct S{x:u8} fn f(){let p=S{x:1_0u16};}",
            "struct S{x:u8} fn f(){let p=S{x:1u16+1};}",
            "struct S{x:u8} fn f(){let p=S{x:1u16}; m!();}",
            "struct S{x:u8,y:bool} fn f(){let p=S{x:1u16};}",
            "struct S{x:u8,y:bool} fn f(){let p=S{x:1u16,x:2u8};}",
            "type T=u8; struct S{x:T} fn f(){let p=S{x:1u16};}",
            "struct u8{} struct S{x:u8} fn f(){let p=S{x:1u16};}",
            "struct S{x:u8} fn f(){let x=1u16;let p=S{x};}",
        ] {
            assert!(diagnostics(src).is_empty(), "{src}");
        }
        // Existing nominal hint behavior is unchanged for suffix forms.
        let src = "struct S{x:u8} fn f(){let p=S{x:1u8};}";
        let file = crate::code::analyze(Lang::Rust, src).unwrap();
        assert!(nominal_hints(&file, src).is_empty());
    }

    #[test]
    fn uncertain_struct_literals_are_not_guessed() {
        for src in [
            "struct S { x: u8 } fn f(){let x=1;let p=S{x};}",
            "struct S { x: u8, y:u8 } fn f(){let p=S{x:1,y:2};let q=S{x:3,..p};}",
            "struct S { x: u8 } fn f(){let p=S{x:1+2};}",
            "struct S<T> { x:T } fn f(){let p=S{x:1};}",
            "struct S { #[cfg(feature=\"x\")] x:u8 } fn f(){let p=S{};}",
            "struct S { x: u8 } fn f(){let p=other::S{};}",
            "struct S { x: u8 } fn f(){struct S{y:u8}let p=S{y:1};}",
            "struct S { x: u8 } fn f(){let p=S{x:1};let S{x}=p;}",
            "struct S(u8); fn f(){let p=S(1);}",
            "struct S; fn f(){let p=S;}",
            "struct S { x:u8 } fn f(){let p=S{x:1};m!();}",
            "struct S { x:u8 } fn f(){let p=S{x:1};let q=S{x:;}",
            "struct S { x:u8 } fn f(){struct r#S{y:u8}let p=S{y:1};}",
            "struct K { x:u8 } fn f(){struct K{y:u8}let p=K{y:1};}",
            "struct S { x:u8 } fn f(){let p=S{x:1};} type T=S;",
        ] {
            assert!(diagnostics(src).is_empty(), "{src:?}");
        }
    }
}
