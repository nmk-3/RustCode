//! Explicit inherent path calls only. Rust method sugar can prefer a
//! by-value trait method over a borrowed inherent method; this checker
//! never reasons about dot calls. A concrete known Type::method is accepted
//! only with a complete ordinary inherent declaration and exact receiver.

use super::{
    declared, identifier, literal, pair, primitive, record, signature_tail, unique, Category,
    Method, Record, MAX_ITEMS,
};
use crate::{
    code::model::{File, Kind, Span, Tk},
    scan::Lang,
};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Receiver {
    Associated,
    Owned,
    Shared,
    Mutable,
}

struct ExplicitMethod<'a> {
    method: Method<'a>,
    receiver: Receiver,
}

fn method<'a>(
    file: &File,
    src: &'a str,
    mut k: usize,
    owner: usize,
    outer: usize,
) -> Option<(ExplicitMethod<'a>, usize)> {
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
    let receiver = match file.text(src, i) {
        "self" => {
            i += 1;
            Receiver::Owned
        }
        "&" if file.text(src, i + 1) == "self" => {
            i += 2;
            Receiver::Shared
        }
        "&" if file.text(src, i + 1) == "mut" && file.text(src, i + 2) == "self" => {
            i += 3;
            Receiver::Mutable
        }
        _ => Receiver::Associated,
    };
    if receiver != Receiver::Associated && i < close {
        if file.text(src, i) != "," {
            return None;
        }
        i += 1;
    }
    let mut params = Vec::new();
    let mut names = HashSet::new();
    while i < close {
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
        if i < close {
            if file.text(src, i) != "," {
                return None;
            }
            i += 1;
        }
    }
    if i != close {
        return None;
    }
    let (result, open) = signature_tail(file, src, close)?;
    let body = pair(file, src, open, "{", "}")?;
    if body >= outer {
        return None;
    }
    Some((
        ExplicitMethod {
            method: Method {
                name,
                owner,
                params,
                result,
            },
            receiver,
        },
        body + 1,
    ))
}

fn implementation<'a>(
    file: &File,
    src: &'a str,
    start: usize,
) -> Option<(Vec<ExplicitMethod<'a>>, usize)> {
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

struct Binding {
    name: usize,
    ty: usize,
    initializer: usize,
    mutable: bool,
}

fn binding(
    file: &File,
    src: &str,
    start: usize,
    records: &HashMap<&str, Record<'_>>,
) -> Option<(Binding, usize)> {
    if file.text(src, start) != "let" {
        return None;
    }
    let mutable = file.text(src, start + 1) == "mut";
    let name = start + 1 + usize::from(mutable);
    let ty = name + 2;
    let initializer = name + 4;
    if !identifier(file, src, name)
        || !unique(file, src, name, Kind::Variable)
        || file.text(src, name + 1) != ":"
        || file.text(src, name + 3) != "="
        || file.text(src, initializer) != file.text(src, ty)
    {
        return None;
    }
    let r = records.get(file.text(src, ty))?;
    let end = pair(file, src, initializer + 1, "{", "}")?;
    let mut i = initializer + 2;
    let mut seen = HashSet::new();
    while i < end {
        let field = file.text(src, i);
        if i + 2 >= end
            || !identifier(file, src, i)
            || file.text(src, i + 1) != ":"
            || !seen.insert(field)
            || r.fields.get(field).copied() != literal(file, src, i + 2)
            || !r.fields.contains_key(field)
        {
            return None;
        }
        i += 3;
        if i < end {
            if file.text(src, i) != "," {
                return None;
            }
            i += 1;
        }
    }
    if seen.len() != r.fields.len() || file.text(src, end + 1) != ";" {
        return None;
    }
    Some((
        Binding {
            name,
            ty,
            initializer,
            mutable,
        },
        end + 2,
    ))
}

fn type_ref(file: &File, src: &str, token: usize, r: &Record<'_>) -> bool {
    let Some(t) = file.tokens.get(token) else {
        return false;
    };
    let Some(&scope) = file.scope_of.get(token) else {
        return false;
    };
    let Some(id) = file.declaration(r.name) else {
        return false;
    };
    file.text(src, token) == file.text(src, r.name)
        && file.declaration(token).is_none()
        && !file.aliased.contains_key(&(token as u32))
        && file.lookup(file.text(src, token), scope, t.start, |s| s.kind.is_type()) == Some(id)
}

struct ExplicitCall {
    owner: usize,
    name: usize,
    binder: Option<Binding>,
    receiver: Option<usize>,
    args: Vec<(usize, Category)>,
    expected: Option<usize>,
}

fn receiver_argument(
    file: &File,
    src: &str,
    i: usize,
    end: usize,
    b: &Binding,
    receiver: Receiver,
) -> Option<(usize, usize)> {
    let r = match receiver {
        Receiver::Owned => i,
        Receiver::Shared if file.text(src, i) == "&" => i + 1,
        Receiver::Mutable
            if b.mutable && file.text(src, i) == "&" && file.text(src, i + 1) == "mut" =>
        {
            i + 2
        }
        _ => return None,
    };
    if r >= end
        || file.text(src, r) != file.text(src, b.name)
        || file.declaration(r).is_some()
        || file.roles.contains_key(&(r as u32))
        || file.aliased.contains_key(&(r as u32))
        || file.scope_of.get(r) != file.scope_of.get(b.name)
    {
        return None;
    }
    let id = file.declaration(b.name)?;
    let scope = *file.scope_of.get(r)?;
    let t = file.tokens.get(r)?;
    if file.symbols[id].from > t.start
        || file.lookup(file.text(src, r), scope, t.start, |_| true) != Some(id)
    {
        return None;
    }
    let mut next = r + 1;
    if next < end {
        if file.text(src, next) != "," {
            return None;
        }
        next += 1;
    }
    Some((r, next))
}

/// A direct statement or simple typed result. For receiver methods the
/// immediately preceding complete record binding is obligatory.
fn call(
    file: &File,
    src: &str,
    start: usize,
    end: usize,
    caller_result: Option<usize>,
    binder: Option<Binding>,
    known: (
        &HashMap<&str, Record<'_>>,
        &HashMap<&str, ExplicitMethod<'_>>,
    ),
) -> Option<(ExplicitCall, usize)> {
    let (records, methods) = known;
    let (owner, expected, explicit_return) = match file.text(src, start) {
        "let" => {
            let target = start + 1;
            let ty = target + 2;
            let spelling = file.text(src, ty);
            // This binding supplies only its own explicitly spelled result
            // annotation; it is never dereferenced as a receiver. A same
            // name in another function (e.g. the callee parameter) cannot
            // change the exact declaration's type.
            let target_id = file.declaration(target)?;
            let binding = &file.symbols[target_id];
            if !identifier(file, src, target)
                || binding.kind != Kind::Variable
                || binding.rename_unsafe
                || binding.import.is_some()
                || file.scope_of.get(target).copied() != Some(binding.scope)
                || file.scope_of.get(target + 4).copied() != Some(binding.scope)
                || file.text(src, target + 1) != ":"
                || file.text(src, target + 3) != "="
                || file.named(spelling).next().is_some()
            {
                return None;
            }
            primitive(spelling)?;
            (target + 4, Some(ty), false)
        }
        "return" => (start + 1, Some(caller_result?), true),
        _ => (start, None, false),
    };
    let name = owner + 2;
    if !identifier(file, src, owner)
        || file.text(src, owner + 1) != "::"
        || !identifier(file, src, name)
    {
        return None;
    }
    let r = records.get(file.text(src, owner))?;
    if !type_ref(file, src, owner, r) {
        return None;
    }
    let m = methods.get(file.text(src, name))?;
    if file.text(src, m.method.owner) != file.text(src, r.name) {
        return None;
    }
    let close = pair(file, src, name + 1, "(", ")")?;
    if close + 2 > end || file.text(src, close + 1) != ";" || explicit_return && close + 2 != end {
        return None;
    }
    let mut i = name + 2;
    let receiver = match (&binder, m.receiver) {
        (None, Receiver::Associated) => None,
        (Some(b), receiver) if receiver != Receiver::Associated => {
            if file.text(src, b.ty) != file.text(src, owner)
                || !type_ref(file, src, b.ty, r)
                || !type_ref(file, src, b.initializer, r)
            {
                return None;
            }
            let (token, next) = receiver_argument(file, src, i, close, b, receiver)?;
            i = next;
            Some(token)
        }
        _ => return None,
    };
    let mut args = Vec::new();
    while i < close {
        if args.len() >= MAX_ITEMS {
            return None;
        }
        args.push((i, literal(file, src, i)?));
        i += 1;
        if i < close {
            if file.text(src, i) != "," {
                return None;
            }
            i += 1;
        }
    }
    Some((
        ExplicitCall {
            owner,
            name,
            binder,
            receiver,
            args,
            expected,
        },
        close + 2,
    ))
}

fn body(
    file: &File,
    src: &str,
    open: usize,
    caller_result: Option<usize>,
    records: &HashMap<&str, Record<'_>>,
    methods: &HashMap<&str, ExplicitMethod<'_>>,
) -> Option<Vec<ExplicitCall>> {
    let end = pair(file, src, open, "{", "}")?;
    let mut out = Vec::new();
    let mut i = open + 1;
    while i < end {
        if file.text(src, i) == "let"
            && identifier(file, src, i + 1)
            && unique(file, src, i + 1, Kind::Variable)
            && file.text(src, i + 2) == "="
            && literal(file, src, i + 3).is_some()
            && file.text(src, i + 4) == ";"
            && i + 5 <= end
        {
            i += 5;
            continue;
        }
        if let Some((b, next)) = binding(file, src, i, records) {
            let (c, next) = call(
                file,
                src,
                next,
                end,
                caller_result,
                Some(b),
                (records, methods),
            )?;
            out.push(c);
            i = next;
        } else {
            let (c, next) = call(file, src, i, end, caller_result, None, (records, methods))?;
            out.push(c);
            i = next;
        }
    }
    Some(out)
}

fn supported(file: &File, src: &str) -> bool {
    file.lang == Lang::Rust
        && src.contains("struct")
        && src.contains("impl")
        && src.contains("::")
        && src.len() <= super::super::MAX_TEXT_BYTES
        && file.tokens.len() <= super::super::MAX_TOKENS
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
                )
        })
}

fn diagnose(
    file: &File,
    src: &str,
    m: &ExplicitMethod<'_>,
    call: ExplicitCall,
    errors: &mut Vec<(Span, String)>,
) {
    let name = file.text(src, m.method.name);
    let label = if m.receiver == Receiver::Associated {
        "Associated function"
    } else {
        "Method"
    };
    if m.method.params.len() != call.args.len() {
        let t = file.tokens[call.name];
        errors.push((
            (t.start, t.end),
            format!(
                "{label} '{name}' expects {} argument(s), but this call supplies {}.",
                m.method.params.len(),
                call.args.len()
            ),
        ));
        return;
    }
    let mut exact = true;
    for (i, ((ty, expected), (at, actual))) in m.method.params.iter().zip(call.args).enumerate() {
        if errors.len() >= super::super::MAX_DIAGNOSTICS {
            return;
        }
        if *expected == actual {
            continue;
        }
        exact = false;
        if *expected == Category::Float && actual == Category::Int {
            continue;
        }
        let t = file.tokens[at];
        errors.push((
            (t.start, t.end),
            format!(
                "{label} '{name}' argument {} expects '{ty}', but has an incompatible {} literal.",
                i + 1,
                actual.description()
            ),
        ));
    }
    if !exact || errors.len() >= super::super::MAX_DIAGNOSTICS {
        return;
    }
    if let (Some(result), Some(expected)) = (m.method.result, call.expected) {
        let result = file.text(src, result);
        let expected = file.text(src, expected);
        if result != expected {
            let t = file.tokens[call.name];
            errors.push(((t.start,t.end),format!("{label} '{name}' returns '{result}', but this expression expects '{expected}'.")));
        }
    }
}

pub(super) fn check(file: &File, src: &str, errors: &mut Vec<(Span, String)>) {
    if errors.len() >= super::super::MAX_DIAGNOSTICS || !supported(file, src) {
        return;
    }
    let mut records = HashMap::new();
    let mut methods = HashMap::new();
    let mut callers = Vec::new();
    let mut i = 0;
    // All root declarations must be recognized, preserving the original
    // closed nominal identity proof without consulting external sources.
    while i < file.tokens.len() {
        let public = file.text(src, i) == "pub";
        if public {
            i += 1;
        }
        match file.text(src, i) {
            "struct" => {
                let Some((r, next)) = record(file, src, i) else {
                    return;
                };
                if records.insert(file.text(src, r.name), r).is_some() {
                    return;
                }
                i = next;
            }
            "impl" if !public => {
                let Some((found, next)) = implementation(file, src, i) else {
                    return;
                };
                for m in found {
                    if methods.insert(file.text(src, m.method.name), m).is_some() {
                        return;
                    }
                }
                i = next;
            }
            "fn" => {
                if !identifier(file, src, i + 1) || !declared(file, i + 1, Kind::Function) {
                    return;
                }
                let Some(close) = pair(file, src, i + 2, "(", ")") else {
                    return;
                };
                let Some((result, open)) = signature_tail(file, src, close) else {
                    return;
                };
                let Some(end) = pair(file, src, open, "{", "}") else {
                    return;
                };
                callers.push((open, result));
                i = end + 1;
            }
            _ => return,
        }
    }
    if records.is_empty()
        || methods.is_empty()
        || methods
            .values()
            .any(|m| !records.contains_key(file.text(src, m.method.owner)))
    {
        return;
    }
    let mut calls = Vec::new();
    for (open, result) in callers {
        if let Some(found) = body(file, src, open, result, &records, &methods) {
            calls.extend(found);
        }
    }
    let mut accounted: HashMap<&str, HashSet<usize>> = HashMap::new();
    let mut account = |i: usize| {
        accounted.entry(file.text(src, i)).or_default().insert(i);
    };
    for r in records.values() {
        account(r.name);
    }
    for m in methods.values() {
        account(m.method.name);
        account(m.method.owner);
    }
    for c in &calls {
        account(c.owner);
        account(c.name);
        if let Some(b) = &c.binder {
            account(b.name);
            account(b.ty);
            account(b.initializer);
        }
        if let Some(r) = c.receiver {
            account(r);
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
    for c in calls {
        if errors.len() >= super::super::MAX_DIAGNOSTICS {
            break;
        }
        if uncertain.contains(file.text(src, c.owner))
            || uncertain.contains(file.text(src, c.name))
            || c.binder
                .as_ref()
                .is_some_and(|b| uncertain.contains(file.text(src, b.name)))
        {
            continue;
        }
        let m = &methods[file.text(src, c.name)];
        diagnose(file, src, m, c, errors);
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
    fn explicit_associated_and_receiver_calls() {
        bad(
            "struct S{} impl S{fn create(x:bool)->i32{1}} fn f(){S::create(1);}",
            "1",
            "Associated function 'create' argument 1",
        );
        bad(
            "struct S{} impl S{fn create(x:bool)->i32{1}} fn f(){S::create();}",
            "create",
            "expects 1 argument(s)",
        );
        bad(
            "struct S{} impl S{fn create(x:bool)->i32{1}} fn f(){let x:bool=S::create(true);}",
            "create",
            "returns 'i32'",
        );
        bad(
            "struct S{} impl S{fn create(x:bool)->i32{1}} fn f()->bool{return S::create(true);}",
            "create",
            "returns 'i32'",
        );
        bad(
            "struct S{} impl S{fn m(&self,x:bool){}} fn f(){let s:S=S{};S::m(&s,1);}",
            "1",
            "Method 'm' argument 1",
        );
        bad(
            "struct S{} impl S{fn m(&mut self,x:bool){}} fn f(){let mut s:S=S{};S::m(&mut s,1);}",
            "1",
            "Method 'm' argument 1",
        );
        bad(
            "struct S{} impl S{fn m(self,x:bool){}} fn f(){let s:S=S{};S::m(s,1);}",
            "1",
            "Method 'm' argument 1",
        );
        bad(
            "struct S{} impl S{fn m(&self)->i32{1}} fn f(){let s:S=S{};let x:bool=S::m(&s);}",
            "m",
            "returns 'i32'",
        );
    }
    #[test]
    fn valid_coercions_and_unproved_paths_decline() {
        for src in [
            "struct S{} impl S{fn create(x:bool)->i32{1}} fn f(){let x:i32=S::create(true);}",
            "struct S{} impl S{fn create(x:bool)->i32{1}} fn f()->i32{return S::create(true);}",
            "struct S{} impl S{fn m(&self,x:bool){}} fn f(){let s:S=S{};S::m(&s,true);}",
            "struct S{} impl S{fn m(&mut self,x:bool){}} fn f(){let mut s:S=S{};S::m(&mut s,true);}",
            "struct S{} impl S{fn m(self,x:bool){}} fn f(){let s:S=S{};S::m(s,true);}",
            "struct S{} impl S{fn m(&self,x:bool){}}trait T{fn m(self,x:i32);}impl T for S{fn m(self,x:i32){}}fn f(){let s:S=S{};s.m(1);}",
            "struct S{} impl S{fn into(&self,x:bool){}}fn f(){let s:S=S{};let _:S=s.into();}",
            "struct S{} impl S{fn m(&self,x:bool){}} fn f(){let mut s:S=S{};S::m(&mut s,true);}",
            "struct S{} impl S{fn m(&self,x:bool){}} fn f(){let s:S=S{};s.m(true);}",
            "struct S{} impl S{fn m(&self,x:bool){}} fn f(){let s:S=S{};let r=&s;S::m(r,1);}",
            "struct S{} impl S{fn m(&mut self,x:bool){}} fn f(){let s:S=S{};S::m(&mut s,1);}",
            "struct S{} impl S{fn m(&self,x:bool){}} fn f(){let s:S=S{};other::S::m(&s,1);}",
            "struct S{} impl S{fn m<T>(x:T){}} fn f(){S::m(true);}",
            "struct S{} impl S{fn m(x:bool){}} fn f(){S::m(unknown());}",
        ]{assert!(checks(src).is_empty(),"{src}: {:?}",checks(src));}
    }
}
