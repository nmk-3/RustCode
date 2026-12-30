//! Narrow inherent by-value method diagnostics. Borrowed receivers may
//! resolve to a by-value trait method before an inherent borrowed method.
//! Therefore only an explicitly owned, concrete receiver and a proven
//! inherent self method are admitted. Never diagnose absence of a method.
use crate::{
    code::{
        keywords,
        model::{File, Kind, Span, Tk},
    },
    scan::Lang,
};
use std::collections::{HashMap, HashSet};

#[path = "rust_associated.rs"]
mod associated;

const MAX_ITEMS: usize = 128;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Category {
    Bool,
    Char,
    Int,
    Float,
    Str,
}

impl Category {
    fn description(self) -> &'static str {
        match self {
            Self::Bool => "boolean",
            Self::Char => "character",
            Self::Int => "integer",
            Self::Float => "floating-point",
            Self::Str => "string",
        }
    }
}

fn primitive(name: &str) -> Option<Category> {
    Some(match name {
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
    let mut bytes = name.bytes();
    file.tokens.get(i).is_some_and(|t| t.kind == Tk::Ident)
        && bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && name != "_"
        && !keywords(Lang::Rust).contains(&name)
}

fn pair(file: &File, src: &str, open: usize, left: &str, right: &str) -> Option<usize> {
    if file.text(src, open) != left {
        return None;
    }
    let close = *file.mate.get(open)? as usize;
    (close > open && file.text(src, close) == right && file.mate.get(close) == Some(&(open as u32)))
        .then_some(close)
}

fn literal(file: &File, src: &str, i: usize) -> Option<Category> {
    let text = file.text(src, i);
    match file.tokens.get(i).map(|t| t.kind) {
        Some(Tk::Ident) => matches!(text, "true" | "false").then_some(Category::Bool),
        Some(Tk::Number) => {
            let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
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
        Some(Tk::Str) => {
            let quote = text.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
            let body = text.strip_prefix(quote)?.strip_suffix(quote)?;
            ((quote != '\'' || body.chars().count() == 1)
                && !body
                    .chars()
                    .any(|c| c.is_control() || c == '\\' || c == quote))
            .then_some(if quote == '\'' {
                Category::Char
            } else {
                Category::Str
            })
        }
        _ => None,
    }
}

fn declared(file: &File, token: usize, kind: Kind) -> bool {
    file.declaration(token)
        .is_some_and(|id| file.symbols[id].kind == kind)
}

fn unique(file: &File, src: &str, i: usize, kind: Kind) -> bool {
    let Some(id) = file.declaration(i) else {
        return false;
    };
    file.symbols[id].kind == kind && file.named(file.text(src, i)).all(|other| other == id)
}

struct Record<'a> {
    name: usize,
    fields: HashMap<&'a str, Category>,
}

fn record<'a>(file: &File, src: &'a str, start: usize) -> Option<(Record<'a>, usize)> {
    let name = start + 1;
    if !identifier(file, src, name) || !unique(file, src, name, Kind::Struct) {
        return None;
    }
    if file.symbols[file.declaration(name)?].scope != 0 {
        return None;
    }
    let close = pair(file, src, name + 1, "{", "}")?;
    let mut fields = HashMap::new();
    let mut i = name + 2;
    while i < close {
        if file.text(src, i) == "pub" {
            i += 1;
        }
        if i + 2 >= close
            || !identifier(file, src, i)
            || !declared(file, i, Kind::Field)
            || file.text(src, i + 1) != ":"
            || fields.len() >= MAX_ITEMS
        {
            return None;
        }
        let ty = file.text(src, i + 2);
        if file.named(ty).next().is_some() {
            return None;
        }
        let category = primitive(ty)?;
        if fields.insert(file.text(src, i), category).is_some() {
            return None;
        }
        i += 3;
        if i < close {
            if file.text(src, i) != "," {
                return None;
            }
            i += 1;
        }
    }
    Some((Record { name, fields }, close + 1))
}

struct Method<'a> {
    name: usize,
    owner: usize,
    params: Vec<(&'a str, Category)>,
    result: Option<usize>,
}

/// A signature can end immediately in its body or state one exact,
/// unshadowed primitive return type. Do not infer a return from its body.
fn signature_tail(file: &File, src: &str, close: usize) -> Option<(Option<usize>, usize)> {
    if file.text(src, close + 1) == "->" {
        let ty = close + 2;
        let spelling = file.text(src, ty);
        primitive(spelling)?;
        if file.named(spelling).next().is_some() {
            return None;
        }
        Some((Some(ty), ty + 1))
    } else {
        Some((None, close + 1))
    }
}

fn method<'a>(
    file: &File,
    src: &'a str,
    mut k: usize,
    owner: usize,
    outer: usize,
) -> Option<(Method<'a>, usize)> {
    if file.text(src, k) == "pub" {
        k += 1;
    }
    let name = k + 1;
    if file.text(src, k) != "fn"
        || !identifier(file, src, name)
        || !unique(file, src, name, Kind::Method)
    {
        return None;
    }
    let close = pair(file, src, name + 1, "(", ")")?;
    let mut i = name + 2;
    // Exactly self by value: no type annotation, reference, mutability, or
    // arbitrary receiver. This is essential for sound method precedence.
    if i >= close || file.text(src, i) != "self" {
        return None;
    }
    i += 1;
    let mut params = Vec::new();
    let mut names = HashSet::new();
    while i < close {
        if file.text(src, i) != "," {
            return None;
        }
        i += 1;
        if i == close {
            break;
        }
        if i + 2 >= close
            || !identifier(file, src, i)
            || !declared(file, i, Kind::Parameter)
            || !names.insert(file.text(src, i))
            || file.text(src, i + 1) != ":"
            || params.len() >= MAX_ITEMS
        {
            return None;
        }
        let ty = file.text(src, i + 2);
        if file.named(ty).next().is_some() {
            return None;
        }
        params.push((ty, primitive(ty)?));
        i += 3;
    }
    // Ordinary body with optional exact primitive return; no additional
    // signature syntax (where, bounds, references, qualifiers).
    let (result, open) = signature_tail(file, src, close)?;
    let body = pair(file, src, open, "{", "}")?;
    if body >= outer {
        return None;
    }
    Some((
        Method {
            name,
            owner,
            params,
            result,
        },
        body + 1,
    ))
}

fn implementation<'a>(file: &File, src: &'a str, start: usize) -> Option<(Vec<Method<'a>>, usize)> {
    let owner = start + 1;
    if !identifier(file, src, owner) {
        return None;
    }
    let outer = pair(file, src, owner + 1, "{", "}")?;
    let mut i = owner + 2;
    let mut methods = Vec::new();
    while i < outer {
        if methods.len() >= MAX_ITEMS {
            return None;
        }
        let (m, next) = method(file, src, i, owner, outer)?;
        methods.push(m);
        i = next;
    }
    Some((methods, outer + 1))
}

struct Call {
    binder: usize,
    ty: usize,
    initializer: usize,
    receiver: usize,
    name: usize,
    args: Vec<(usize, Category)>,
    expected_result: Option<usize>,
}

/// A deliberately small ordinary statement pair. The receiver
/// declaration is immediately followed by the direct call, so no
/// assignment, borrow, dereference, alias, shadowing or moved value is
/// inferred from a parser's approximate lexical scope.
fn caller(
    file: &File,
    src: &str,
    start: usize,
    end: usize,
    record: &Record<'_>,
    caller_result: Option<usize>,
) -> Option<(Call, usize)> {
    let binder = start + 1;
    let ty = binder + 2;
    let initializer = binder + 4;
    if file.text(src, start) != "let"
        || !identifier(file, src, binder)
        || !unique(file, src, binder, Kind::Variable)
        || file.text(src, binder + 1) != ":"
        || file.text(src, ty) != file.text(src, record.name)
        || file.text(src, binder + 3) != "="
        || file.text(src, initializer) != file.text(src, record.name)
    {
        return None;
    }
    let init_end = pair(file, src, initializer + 1, "{", "}")?;
    let mut seen = HashSet::new();
    let mut i = initializer + 2;
    while i < init_end {
        if i + 2 >= init_end
            || !identifier(file, src, i)
            || file.text(src, i + 1) != ":"
            || !seen.insert(file.text(src, i))
            || record.fields.get(file.text(src, i)).copied() != literal(file, src, i + 2)
            || !record.fields.contains_key(file.text(src, i))
        {
            return None;
        }
        i += 3;
        if i < init_end {
            if file.text(src, i) != "," {
                return None;
            }
            i += 1;
        }
    }
    let next_statement = init_end + 2;
    let (receiver, expected_result, explicit_return) = match file.text(src, next_statement) {
        "let" => {
            let binding = next_statement + 1;
            let ty = binding + 2;
            let spelling = file.text(src, ty);
            if !identifier(file, src, binding)
                || !unique(file, src, binding, Kind::Variable)
                || file.text(src, binding + 1) != ":"
                || file.text(src, binding + 3) != "="
                || file.named(spelling).next().is_some()
            {
                return None;
            }
            primitive(spelling)?;
            (binding + 4, Some(ty), false)
        }
        "return" => (next_statement + 1, Some(caller_result?), true),
        _ => (next_statement, None, false),
    };
    let name = receiver + 2;
    if seen.len() != record.fields.len()
        || file.text(src, init_end + 1) != ";"
        || file.text(src, receiver) != file.text(src, binder)
        || file.text(src, receiver + 1) != "."
        || !identifier(file, src, name)
    {
        return None;
    }
    let call_end = pair(file, src, name + 1, "(", ")")?;
    if call_end + 2 > end
        || file.text(src, call_end + 1) != ";"
        || file.scope_of.get(binder) != file.scope_of.get(receiver)
        || explicit_return && call_end + 2 != end
    {
        return None;
    }
    let mut args = Vec::new();
    i = name + 2;
    while i < call_end {
        if args.len() >= MAX_ITEMS {
            return None;
        }
        args.push((i, literal(file, src, i)?));
        i += 1;
        if i < call_end {
            if file.text(src, i) != "," {
                return None;
            }
            i += 1;
        }
    }
    Some((
        Call {
            binder,
            ty,
            initializer,
            receiver,
            name,
            args,
            expected_result,
        },
        call_end + 2,
    ))
}

fn supported(file: &File, src: &str) -> bool {
    file.lang == Lang::Rust
        // Every supported declaration contains these exact source spellings.
        && src.contains("struct")
        && src.contains("impl")
        && src.len() <= super::MAX_TEXT_BYTES
        && file.tokens.len() <= super::MAX_TOKENS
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
                        | "trait"
                        | "enum"
                        | "union"
                        | "extern"
                        | "macro"
                        | "macro_rules"
                        | "<"
                        | ">"
                        | "::"
                )
        })
}

struct Proof<'a> {
    methods: HashMap<&'a str, Method<'a>>,
    calls: Vec<Call>,
    uncertain: HashSet<&'a str>,
}

/// Whole ordinary function body: independent simple literal bindings or
/// complete owned binding+call pairs. Never cross an unrecognized statement.
fn body(
    file: &File,
    src: &str,
    open: usize,
    caller_result: Option<usize>,
    records: &HashMap<&str, Record<'_>>,
    methods: &HashMap<&str, Method<'_>>,
) -> Option<Vec<Call>> {
    let end = pair(file, src, open, "{", "}")?;
    let mut calls = Vec::new();
    let mut i = open + 1;
    while i < end {
        if file.text(src, i) != "let"
            || !identifier(file, src, i + 1)
            || !unique(file, src, i + 1, Kind::Variable)
        {
            return None;
        }
        if file.text(src, i + 2) == "="
            && literal(file, src, i + 3).is_some()
            && file.text(src, i + 4) == ";"
            && i + 5 <= end
        {
            i += 5;
            continue;
        }
        let record = records.get(file.text(src, i + 3))?;
        let (call, next) = caller(file, src, i, end, record, caller_result)?;
        let method = methods.get(file.text(src, call.name))?;
        if file.text(src, method.owner) != file.text(src, record.name) {
            return None;
        }
        calls.push(call);
        i = next;
    }
    Some(calls)
}

fn proof<'a>(file: &File, src: &'a str) -> Option<Proof<'a>> {
    // Recognize independent ordinary root items; unexpected item kinds can
    // introduce unseen type/method identities and remain unsupported.
    let mut records = HashMap::new();
    let mut methods = HashMap::new();
    let mut callers = Vec::new();
    let mut i = 0;
    while i < file.tokens.len() {
        let public = file.text(src, i) == "pub";
        if public {
            i += 1;
        }
        match file.text(src, i) {
            "struct" => {
                let (r, next) = record(file, src, i)?;
                if records.insert(file.text(src, r.name), r).is_some() {
                    return None;
                }
                i = next;
            }
            "impl" if !public => {
                let (found, next) = implementation(file, src, i)?;
                for m in found {
                    if methods.insert(file.text(src, m.name), m).is_some() {
                        return None;
                    }
                }
                i = next;
            }
            "fn" => {
                if !identifier(file, src, i + 1) || !declared(file, i + 1, Kind::Function) {
                    return None;
                }
                let close = pair(file, src, i + 2, "(", ")")?;
                let (result, open) = signature_tail(file, src, close)?;
                callers.push((open, result));
                i = pair(file, src, open, "{", "}")? + 1;
            }
            _ => return None,
        }
    }
    if records.is_empty() || methods.is_empty() {
        return None;
    }
    // Each method's owner must correspond to a proven root declaration.
    if methods
        .values()
        .any(|m| !records.contains_key(file.text(src, m.owner)))
    {
        return None;
    }
    let mut calls = Vec::new();
    for (open, result) in callers {
        if let Some(found) = body(file, src, open, result, &records, &methods) {
            calls.extend(found);
        }
    }
    // Account for each same-spelling identity token. Shadowing declarations,
    // additional uses, or an unrelated same-name member invalidate only the
    // affected identity. Use sets to avoid quadratic scans across calls.
    let mut accounted: HashMap<&str, HashSet<usize>> = HashMap::new();
    let mut account = |index: usize| {
        accounted
            .entry(file.text(src, index))
            .or_default()
            .insert(index);
    };
    for r in records.values() {
        account(r.name);
    }
    for m in methods.values() {
        account(m.name);
        account(m.owner);
    }
    for call in &calls {
        for index in [
            call.binder,
            call.ty,
            call.initializer,
            call.receiver,
            call.name,
        ] {
            account(index);
        }
    }
    let mut uncertain = HashSet::new();
    for (i, t) in file.tokens.iter().enumerate() {
        if t.kind != Tk::Ident {
            continue;
        }
        let text = file.text(src, i);
        if accounted
            .get(text)
            .is_some_and(|tokens| !tokens.contains(&i))
        {
            uncertain.insert(text);
        }
    }
    Some(Proof {
        methods,
        calls,
        uncertain,
    })
}

pub(super) fn check(file: &File, src: &str, errors: &mut Vec<(Span, String)>) {
    if file.lang != Lang::Rust {
        return;
    }
    // Keep the old dot proof's whole-file guard unchanged. Explicit path
    // calls use a separate proof that never analyzes borrowed dot sugar.
    if src.contains("::") {
        associated::check(file, src, errors);
    }
    if errors.len() >= super::MAX_DIAGNOSTICS || !supported(file, src) {
        return;
    }
    let Some(proof) = proof(file, src) else {
        return;
    };
    for call in proof.calls {
        if errors.len() >= super::MAX_DIAGNOSTICS {
            return;
        }
        let method = &proof.methods[file.text(src, call.name)];
        if [call.ty, call.binder, call.name]
            .into_iter()
            .any(|i| proof.uncertain.contains(file.text(src, i)))
        {
            continue;
        }
        diagnose(file, src, method, call, errors);
    }
}

fn diagnose(
    file: &File,
    src: &str,
    method: &Method<'_>,
    call: Call,
    errors: &mut Vec<(Span, String)>,
) {
    let name = file.text(src, method.name);
    if method.params.len() != call.args.len() {
        let t = file.tokens[call.name];
        errors.push((
            (t.start, t.end),
            format!(
                "Method '{name}' expects {} argument(s), but this call supplies {}.",
                method.params.len(),
                call.args.len()
            ),
        ));
        return;
    }
    let mut exact_args = true;
    for (i, ((ty, expected), (at, actual))) in method.params.iter().zip(call.args).enumerate() {
        if errors.len() >= super::MAX_DIAGNOSTICS {
            return;
        }
        if *expected == actual {
            continue;
        }
        exact_args = false;
        if *expected == Category::Float && actual == Category::Int {
            continue; // no inferred integer-to-float literal conversion
        }
        let t = file.tokens[at];
        errors.push((
            (t.start, t.end),
            format!(
                "Method '{name}' argument {} expects '{ty}', but has an incompatible {} literal.",
                i + 1,
                actual.description()
            ),
        ));
    }
    // This comparison is of explicit static primitive results/targets, not
    // numeric literals. Rust does not implicitly convert e.g. a method's
    // declared u8 result into i32. Only direct typed initialization or
    // explicit final return is recognized, and argument categories must
    // all have been established as matching before considering the result.
    if !exact_args || errors.len() >= super::MAX_DIAGNOSTICS {
        return;
    }
    if let (Some(result), Some(expected)) = (method.result, call.expected_result) {
        let result = file.text(src, result);
        let expected = file.text(src, expected);
        if result != expected {
            let t = file.tokens[call.name];
            errors.push((
                (t.start, t.end),
                format!(
                    "Method '{name}' returns '{result}', but this expression expects '{expected}'."
                ),
            ));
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
    fn exact_owned_inherent_call() {
        for (src, target, message) in [
            (
                "struct S{} impl S{fn m(self,x:i32){}} fn f(){let s:S=S{};s.m();}",
                "m",
                "expects 1 argument(s)",
            ),
            (
                "struct S{} impl S{fn m(self,x:bool){}} fn f(){let s:S=S{};s.m(1);}",
                "1",
                "incompatible integer literal",
            ),
            (
                "struct S{x:u8} impl S{fn m(self,x:bool){}} fn f(){let s:S=S{x:1};s.m('a');}",
                "'a'",
                "incompatible character literal",
            ),
        ] {
            let result = diagnostics(src);
            assert_eq!(result.len(), 1, "{src:?}: {result:?}");
            let ((a, b), text) = &result[0];
            assert_eq!(&src[*a as usize..*b as usize], target);
            assert!(text.contains(message), "{text}");
        }
    }
    #[test]
    fn several_independent_items_and_adjacent_receiver_pairs() {
        let src = "struct S{} struct T{x:u8} impl S{fn m(self,x:bool){}} impl T{fn n(self,y:u8){}} fn unrelated(){} fn f(){let q=1;let s:S=S{};s.m(1);let t:T=T{x:1};t.n(true);} fn g(){let u:S=S{};u.m();}";
        let result = diagnostics(src);
        assert_eq!(result.len(), 3, "{result:?}");
        for expected in [
            "Method 'm' argument 1",
            "Method 'n' argument 1",
            "Method 'm' expects 1 argument(s)",
        ] {
            assert!(
                result.iter().any(|(_, message)| message.contains(expected)),
                "{result:?}"
            );
        }
        let src = "struct S{} struct T{} impl S{fn m(self,x:bool){}} impl T{fn n(self,x:bool){}} fn f(){let a=1;let s:S=S{};s.m(true);let t:T=T{};t.n(false);}";
        assert!(diagnostics(src).is_empty());
        // A separate unfamiliar use of S taints S; the independent T
        // candidate can still be proven without guessing.
        let src="struct S{} struct T{} impl S{fn m(self,x:bool){}} impl T{fn n(self,x:bool){}} fn f(){let s:S=S{};s.m(1);} fn g(){let t:T=T{};t.n(1);} fn h(){let p=S{};}";
        let result = diagnostics(src);
        assert_eq!(result.len(), 1, "{result:?}");
        assert!(result[0].1.contains("Method 'n'"));
    }

    #[test]
    fn multiple_inherent_methods_same_impl_and_explicit_results() {
        let src = "struct S{} impl S{fn m(self,x:bool){} fn n(self){}} fn f(){let s:S=S{};s.m(1);let t:S=S{};t.n(2);}";
        let result = diagnostics(src);
        assert_eq!(result.len(), 2, "{result:?}");
        assert!(result
            .iter()
            .any(|(_, m)| m.contains("Method 'm' argument 1")));
        assert!(result
            .iter()
            .any(|(_, m)| m.contains("Method 'n' expects 0 argument(s)")));
        for (src, expected) in [
            (
                "struct S{} impl S{fn m(self)->bool{true}} fn f(){let s:S=S{};let value:u8=s.m();}",
                "returns 'bool', but this expression expects 'u8'",
            ),
            (
                "struct S{} impl S{fn m(self)->u8{1}} fn f(){let s:S=S{};let value:i32=s.m();}",
                "returns 'u8', but this expression expects 'i32'",
            ),
            (
                "struct S{} impl S{fn m(self)->bool{true}} fn f()->u8{let s:S=S{};return s.m();}",
                "returns 'bool', but this expression expects 'u8'",
            ),
        ] {
            let found = diagnostics(src);
            assert_eq!(found.len(), 1, "{src:?}: {found:?}");
            let ((a, b), message) = &found[0];
            assert_eq!(&src[*a as usize..*b as usize], "m");
            assert!(message.contains(expected), "{message}");
        }
        for src in [
            "struct S{} impl S{fn m(self)->u8{1}} fn f(){let s:S=S{};let value:u8=s.m();}",
            "struct S{} impl S{fn m(self)->u8{1}} fn f()->u8{let s:S=S{};return s.m();}",
            "struct S{} impl S{fn m(self)->u8{1}} fn f(){let s:S=S{};let value:i32=s.m() as i32;}",
            "struct S{} impl S{fn m(self)->u8{1}} fn f(){let s:S=S{};let value:i32=1+s.m() as i32;}",
            "struct S{} impl S{fn m(&self)->bool{true}} trait T{fn m(self)->u8;} impl T for S{fn m(self)->u8{1}} fn f(){let s:S=S{};let value:u8=s.m();}",
            "struct S{} impl S{fn m(self,x:f32)->u8{1}} fn f(){let s:S=S{};let value:i32=s.m(1);}",
            "struct S{} impl S{fn m(self)->u8{1}} fn f(){let s:S=S{};let value=s.m();}",
        ] {
            assert!(diagnostics(src).is_empty(),"{src:?}");
        }
        let src =
            "struct S{} impl S{fn m(self,x:bool)->u8{1}} fn f(){let s:S=S{};let value:i32=s.m(1);}";
        let found = diagnostics(src);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].1.contains("argument 1"));
    }

    #[test]
    fn valid_and_uncertain_calls_are_not_diagnosed() {
        for src in [
            "struct S{} impl S{fn m(self,x:bool){}} fn f(){let s:S=S{};s.m(true);}",
            "struct S{} impl S{fn m(&self,x:bool){}} fn f(){let s:S=S{};s.m(1);}",
            "struct S{} impl S{fn m(&mut self,x:bool){}} fn f(){let mut s:S=S{};s.m(1);}",
            "struct S{} impl S{fn m(self,x:bool){}} fn f(){let s:S=S{};s.other(1);}",
            "struct S{} impl S{fn m(self,x:bool){}} fn f(){let s=S{};s.m(1);}",
            "struct S{} impl S{fn m(self,x:bool){}} fn f(){let s:S=S{};let s=3;s.m(1);}",
            "struct S{} impl S{fn m(&self,x:bool){}} trait T{fn m(self,x:i32);} impl T for S{fn m(self,x:i32){}} fn f(){let s:S=S{};s.m(1);}",
            "struct S{x:bool} impl S{fn m(self,x:bool){}} fn f(){let s:S=S{x:1};s.m(1);}",
            "struct S{} impl S{fn m(self,x:bool){}} fn f(){let s:S=S{};s.m(1+2);}",
            "struct S{} impl S{fn m(self,x:bool){}} fn f(){let s:S=S{};(&s).m(1);}",
            "struct S{} impl S{fn m(self,x:bool){}} fn f(){let s:S=S{};s.m(1);s.m(2);}",
            "struct S{} #[cfg(feature=\"a\")] impl S{fn m(self,x:bool){}} fn f(){let s:S=S{};s.m(1);}",
        ] {
            assert!(diagnostics(src).is_empty(),"{src:?}");
        }
    }
}
