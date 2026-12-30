//! One or two independent plain type parameters shared by the fields of a
//! local named Rust struct. Only complete direct initializers with primitive
//! literal fields are checked. Unknown names or field expressions,
//! references, aliases, updates, patterns and partial constructors never
//! establish a type.

use super::{annotation, closing, is, literal, one_of, op, Expected, Literal, MAX_DIAGNOSTICS};
use crate::code::model::{File, Kind, Role, ScopeKind, Span, Tk};
use std::collections::{HashMap, HashSet};

const MAX_FIELDS: usize = 8;
const MAX_SLOTS: usize = 2;
const MAX_CONSTRUCTOR_TOKENS: usize = 64;

fn identifier(file: &File, src: &str, i: usize) -> bool {
    let name = file.text(src, i);
    let mut bytes = name.bytes();
    file.tokens.get(i).is_some_and(|t| t.kind == Tk::Ident)
        && bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && name != "_"
        && !crate::code::keywords(crate::scan::Lang::Rust).contains(&name)
}

struct Field<'a> {
    name: &'a str,
    slot: usize,
}

struct Record<'a> {
    name: usize,
    id: usize,
    parameters: Vec<&'a str>,
    fields: Vec<Field<'a>>,
}

fn record<'a>(file: &File, src: &'a str, name: usize) -> Option<Record<'a>> {
    if !identifier(file, src, name) || !op(file, src, name + 1, "<") {
        return None;
    }
    let id = file.declaration(name)?;
    let s = &file.symbols[id];
    if s.kind != Kind::Struct
        || s.scope != 0
        || s.rename_unsafe
        || s.import.is_some()
        || file.named(file.text(src, name)).any(|other| other != id)
    {
        return None;
    }
    let mut parameters = Vec::new();
    let mut i = name + 2;
    loop {
        if parameters.len() >= MAX_SLOTS
            || !identifier(file, src, i)
            || file.symbols[file.declaration(i)?].kind != Kind::TypeParam
        {
            return None;
        }
        let p = file.text(src, i);
        if parameters.contains(&p) {
            return None;
        }
        parameters.push(p);
        i += 1;
        if op(file, src, i, ">") {
            break;
        }
        if !op(file, src, i, ",") {
            return None;
        }
        i += 1;
        if op(file, src, i, ">") {
            break;
        }
    }
    let close = closing(file, src, i + 1, "{", "}")?;
    let mut fields = Vec::new();
    let mut i = i + 2;
    while i < close {
        if is(file, src, i, "pub") {
            i += 1;
        }
        if fields.len() >= MAX_FIELDS
            || i + 2 >= close
            || !identifier(file, src, i)
            || !op(file, src, i + 1, ":")
            || file.symbols[file.declaration(i)?].kind != Kind::Field
        {
            return None;
        }
        let field = file.text(src, i);
        if fields.iter().any(|f: &Field<'_>| f.name == field) {
            return None;
        }
        let slot = parameters
            .iter()
            .position(|&p| p == file.text(src, i + 2))?;
        fields.push(Field { name: field, slot });
        i += 3;
        if i == close {
            break;
        }
        if !op(file, src, i, ",") {
            return None;
        }
        i += 1;
    }
    if i != close
        || fields.is_empty()
        || (0..parameters.len()).any(|p| !fields.iter().any(|f| f.slot == p))
    {
        return None;
    }
    Some(Record {
        name,
        id,
        parameters,
        fields,
    })
}

fn root_context(file: &File, src: &str, name: usize, record: &Record<'_>) -> bool {
    let Some(t) = file.tokens.get(name) else {
        return false;
    };
    let Some(&scope) = file.scope_of.get(name) else {
        return false;
    };
    let mut walk = scope;
    for _ in 0..32 {
        if walk == 0 {
            return scope != 0
                && file.lookup(file.text(src, name), scope, t.start, |s| s.kind.is_type())
                    == Some(record.id);
        }
        let Some(s) = file.scopes.get(walk as usize) else {
            return false;
        };
        if !matches!(s.kind, ScopeKind::Function | ScopeKind::Block) {
            return false;
        }
        walk = s.parent;
    }
    false
}

struct Member<'a> {
    name: &'a str,
    slot: usize,
    kind: Literal,
    at: Span,
}

struct Instance<'a> {
    expected: [Option<Literal>; MAX_SLOTS],
    annotation_name: Option<usize>,
    members: Vec<Member<'a>>,
}

fn exact_types(
    file: &File,
    src: &str,
    open: usize,
    record: &Record<'_>,
) -> Option<([Option<Literal>; MAX_SLOTS], usize)> {
    if !op(file, src, open, "<") {
        return None;
    }
    let mut expected = [None; MAX_SLOTS];
    let mut i = open + 1;
    for (slot, e) in expected
        .iter_mut()
        .enumerate()
        .take(record.parameters.len())
    {
        let a = annotation(file, src, i)?;
        *e = Some(match a.kind {
            Expected::Boolean => Literal::Boolean,
            Expected::Integer => Literal::Integer,
            Expected::Float => Literal::Float,
            Expected::Character => Literal::Character,
            _ => return None,
        });
        i = a.next;
        if slot + 1 < record.parameters.len() {
            if !op(file, src, i, ",") {
                return None;
            }
            i += 1;
        }
    }
    if op(file, src, i, ",") {
        i += 1;
    }
    if !op(file, src, i, ">") {
        return None;
    }
    Some((expected, i + 1))
}

fn direct_binding(file: &File, src: &str, binding: usize, scope: u32) -> bool {
    let Some(mut prior) = binding.checked_sub(1) else {
        return false;
    };
    if is(file, src, prior, "mut") {
        let Some(p) = prior.checked_sub(1) else {
            return false;
        };
        prior = p;
    }
    is(file, src, prior, "let")
        && identifier(file, src, binding)
        && file.declaration(binding).is_some_and(|id| {
            file.symbols[id].kind == Kind::Variable && file.symbols[id].scope == scope
        })
        && file.scope_of.get(binding).copied() == Some(scope)
}

fn exact_record_ref(file: &File, src: &str, name: usize, record: &Record<'_>) -> bool {
    file.declaration(name).is_none()
        && !file.aliased.contains_key(&(name as u32))
        && !file
            .roles
            .get(&(name as u32))
            .is_some_and(|role| *role != Role::Type)
        && is(file, src, name, file.text(src, record.name))
        && root_context(file, src, name, record)
}

/// Bounded backward recognition of either a bare let binding or an explicit
/// same-record primitive annotation. The annotation's occurrence is counted
/// as understood only after its whole constructor is proved.
fn binding_expected(
    file: &File,
    src: &str,
    eq: usize,
    record: &Record<'_>,
    scope: u32,
) -> Option<([Option<Literal>; MAX_SLOTS], Option<usize>)> {
    if !op(file, src, eq, "=") {
        return None;
    }
    if eq
        .checked_sub(1)
        .is_some_and(|binding| direct_binding(file, src, binding, scope))
    {
        return Some(([None; MAX_SLOTS], None));
    }
    // Name < primitive[, primitive][,] > =  (at most eight tokens).
    for distance in 4..=8 {
        let Some(annotation_name) = eq.checked_sub(distance) else {
            continue;
        };
        if !exact_record_ref(file, src, annotation_name, record)
            || file.scope_of.get(annotation_name).copied() != Some(scope)
            || !annotation_name
                .checked_sub(1)
                .is_some_and(|i| op(file, src, i, ":"))
            || !annotation_name
                .checked_sub(2)
                .is_some_and(|i| direct_binding(file, src, i, scope))
        {
            continue;
        }
        if let Some((expected, next)) = exact_types(file, src, annotation_name + 1, record) {
            if next == eq {
                return Some((expected, Some(annotation_name)));
            }
        }
    }
    None
}

fn instance<'a>(
    file: &File,
    src: &'a str,
    name: usize,
    record: &Record<'_>,
) -> Option<Instance<'a>> {
    let eq = name.checked_sub(1)?;
    let scope = *file.scope_of.get(name)?;
    if !exact_record_ref(file, src, name, record) {
        return None;
    }
    let (mut expected, annotation_name) = binding_expected(file, src, eq, record, scope)?;
    let mut open = name + 1;
    if op(file, src, open, "::") {
        // Do not compare two competing explicit annotations or infer a
        // partial list of generic arguments from context.
        if annotation_name.is_some() {
            return None;
        }
        let (types, next) = exact_types(file, src, open + 1, record)?;
        expected = types;
        open = next;
    }
    let close = closing(file, src, open, "{", "}")?;
    if close - name > MAX_CONSTRUCTOR_TOKENS || !op(file, src, close + 1, ";") {
        return None;
    }
    let mut members = Vec::new();
    let mut i = open + 1;
    while i < close {
        if members.len() >= record.fields.len()
            || i + 2 >= close
            || !identifier(file, src, i)
            || file.roles.get(&(i as u32)) != Some(&Role::Member)
            || !op(file, src, i + 1, ":")
        {
            return None;
        }
        let field = file.text(src, i);
        let field_slot = record.fields.iter().find(|f| f.name == field)?.slot;
        if members.iter().any(|m: &Member<'_>| m.name == field) {
            return None;
        }
        let (kind, at, next) = literal(file, src, i + 2)?;
        if !matches!(
            kind,
            Literal::Boolean | Literal::Integer | Literal::Float | Literal::Character
        ) || next > close
        {
            return None;
        }
        members.push(Member {
            name: field,
            slot: field_slot,
            kind,
            at,
        });
        i = next;
        if i == close {
            break;
        }
        if !op(file, src, i, ",") {
            return None;
        }
        i += 1;
    }
    if i != close || members.len() != record.fields.len() {
        return None;
    }
    Some(Instance {
        expected,
        annotation_name,
        members,
    })
}

/// One report per fully proved constructor, in source field order. The
/// slots are independent. Exact numeric widths and contextual conversion
/// remain outside this category proof.
fn conflict(name: &str, record: &Record<'_>, instance: &Instance<'_>) -> Option<(Span, String)> {
    let mut expected = instance.expected;
    for member in &instance.members {
        let Some(first) = expected[member.slot] else {
            expected[member.slot] = Some(member.kind);
            continue;
        };
        if member.kind != first && !(member.kind.numeric() && first.numeric()) {
            return Some((member.at,format!(
                "Generic parameter `{}` of struct `{name}` cannot unify {} and {} fields (`{}`).",
                record.parameters[member.slot],first.description(),member.kind.description(),member.name
            )));
        }
    }
    None
}

/// Called after the scalar Rust checker excludes macro/import/raw/Unicode
/// contexts. Additional nominal-type constructs are conservatively omitted.
pub(super) fn check(file: &File, src: &str, errors: &mut Vec<(Span, String)>) {
    if errors.len() >= MAX_DIAGNOSTICS
        // A supported record always contains a literal struct declaration.
        || !src.contains("struct")
        || file.rename_incomplete
        || file.rename_member_incomplete
        || file.tokens.iter().enumerate().any(|(i, t)| {
            t.kind == Tk::Ident
                && one_of(
                    file,
                    src,
                    i,
                    &["mod", "type", "impl", "trait", "enum", "union", "extern"],
                )
        })
    {
        return;
    }
    let mut records = HashMap::new();
    // Verify lexical top-level position as well as parser scope.
    let mut i = 0;
    while i < file.tokens.len() {
        let text = file.text(src, i);
        if text == "struct" {
            if let Some(r) = record(file, src, i + 1) {
                records.insert(file.text(src, r.name), r);
            }
        }
        if matches!(text, "(" | "[" | "{") {
            let Some(&mate) = file.mate.get(i) else {
                return;
            };
            let close = mate as usize;
            if close <= i || file.mate.get(close) != Some(&(i as u32)) {
                return;
            }
            i = close + 1;
        } else {
            i += 1;
        }
    }
    if records.is_empty() {
        return;
    }
    // First collect complete constructors and any exact associated type
    // annotations. Then enforce the all-occurrences rule; the type
    // annotation appears before its constructor in source order.
    let mut accounted = HashSet::new();
    let mut instances = Vec::new();
    for (i, t) in file.tokens.iter().enumerate() {
        if t.kind != Tk::Ident {
            continue;
        }
        let name = file.text(src, i);
        let Some(r) = records.get(name) else {
            continue;
        };
        if i == r.name {
            accounted.insert(i);
        } else if let Some(value) = instance(file, src, i, r) {
            accounted.insert(i);
            if let Some(a) = value.annotation_name {
                accounted.insert(a);
            }
            instances.push((name, value));
        }
    }
    let mut uncertain = HashSet::new();
    for (i, t) in file.tokens.iter().enumerate() {
        if t.kind != Tk::Ident || accounted.contains(&i) {
            continue;
        }
        let name = file.text(src, i);
        if records.contains_key(name) {
            uncertain.insert(name);
        }
    }
    for (name, value) in instances {
        if errors.len() >= MAX_DIAGNOSTICS {
            break;
        }
        if !uncertain.contains(name) {
            if let Some(d) = conflict(name, &records[name], &value) {
                errors.push(d);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn checks(src: &str) -> Vec<(Span, String)> {
        let f = crate::code::analyze(crate::scan::Lang::Rust, src).unwrap();
        let mut errors = vec![];
        super::super::check(&f, src, &mut errors);
        errors
    }
    fn bad(src: &str, span: &str, part: &str) {
        let d = checks(src);
        assert_eq!(d.len(), 1, "{src}: {d:?}");
        let (a, b) = d[0].0;
        assert_eq!(&src[a as usize..b as usize], span);
        assert!(d[0].1.contains(part), "{d:?}");
    }
    #[test]
    fn exact_generic_record_field_constraints() {
        bad(
            "struct Pair<T>{a:T,b:T} fn f(){let x=Pair{a:1,b:true};}",
            "true",
            "cannot unify integer and boolean",
        );
        bad(
            "struct Pair<T>{a:T,b:T} fn f(){let x=Pair{b:'a',a:false};}",
            "false",
            "cannot unify character and boolean",
        );
        bad(
            "struct Pair<T>{a:T,b:T} fn f(){let x=Pair::<bool>{a:1,b:true};}",
            "1",
            "cannot unify boolean and integer",
        );
        bad(
            "struct Pair<T>{a:T,b:T} fn f(){let x=Pair::<char>{a:true,b:'b'};}",
            "true",
            "cannot unify character and boolean",
        );
        bad(
            "pub struct Pair<T>{pub a:T,b:T} fn f(){let mut x=Pair{a:false,b:1,};}",
            "1",
            "cannot unify boolean and integer",
        );
    }
    #[test]
    fn two_independent_record_slots() {
        bad(
            "struct Pair<T,U>{a:T,b:U,c:T} fn f(){let x=Pair{a:1,b:true,c:false};}",
            "false",
            "parameter `T` of struct",
        );
        bad(
            "struct Pair<T,U>{a:T,b:U,c:U} fn f(){let x=Pair{a:1,b:true,c:2};}",
            "2",
            "parameter `U` of struct",
        );
        bad(
            "struct Pair<T,U>{a:T,b:U} fn f(){let x=Pair::<bool,i32>{a:1,b:2};}",
            "1",
            "parameter `T` of struct",
        );
        bad(
            "struct Pair<T,U>{a:T,b:U} fn f(){let x=Pair::<i32,bool>{a:1,b:2};}",
            "2",
            "parameter `U` of struct",
        );
        bad(
            "struct Pair<T,U>{a:T,b:U} fn f(){let x: Pair<bool,i32> = Pair{a:1,b:2};}",
            "1",
            "parameter `T` of struct",
        );
        bad(
            "struct Pair<T,U>{a:T,b:U} fn f(){let x: Pair<i32,bool> = Pair{a:1,b:2};}",
            "2",
            "parameter `U` of struct",
        );
        for src in [
            "struct Pair<T,U>{a:T,b:U} fn f(){let x=Pair{a:1,b:true};}",
            "struct Pair<T,U>{a:T,b:U,c:T} fn f(){let x=Pair{a:1,b:'a',c:2u64};}",
            "struct Pair<T,U>{a:T,b:U} fn f(){let x=Pair::<u64,bool>{a:1,b:true};}",
            "struct Pair<T,U>{a:T,b:U} fn f(){let x: Pair<u64,bool> = Pair{a:1,b:true};}",
            "struct Pair<T,U>{a:T,b:U} fn f(){let x: Pair<&str,bool> = Pair{a:\"s\",b:true};}",
            "struct Pair<T:Copy,U>{a:T,b:U} fn f(){let x=Pair{a:1,b:true};}",
            "struct Pair<T,U=T>{a:T,b:U} fn f(){let x=Pair{a:1,b:true};}",
            "struct Triple<T,U,V>{a:T,b:U,c:V} fn f(){let x=Triple{a:1,b:true,c:\"s\"};}",
            "struct Pair<T,U>{a:T,b:U} fn f(){let a=1;let b=true;let x=Pair{a,b};}",
            "struct Pair<T,U>{a:T,b:U} fn f(){let x=Pair{a:1,b:true};let y=Pair{a:2,..x};}",
            "struct Pair<T,U>{a:T,b:U} fn f(){let x: Pair<u64,bool> = Pair::<u64,bool>{a:1,b:true};}",
            "struct Pair<T,U>{a:T,b:U} fn f(){let x:Pair<i32,bool>=Pair{a:1,b:return};}",
            "struct Pair<T,U>{a:T,b:U} fn f(){struct Pair{a:i32,b:bool}let x=Pair{a:1,b:true};}",
        ]{assert!(checks(src).is_empty(),"{src}: {:?}",checks(src));}
    }

    #[test]
    fn unknown_and_valid_records_decline() {
        for src in [
            "struct Pair<T>{a:T,b:T} fn f(){let x=Pair{a:1,b:2u64};}",
            "struct Pair<T>{a:T,b:T} fn f(){let x=Pair{a:true,b:false};}",
            "struct Pair<T>{a:T,b:T} fn f(){let x=Pair{b:'a',a:'b'};}",
            "struct Pair<T>{a:T,b:T} fn f(){let x=Pair::<u64>{a:1,b:2};}",
            "struct Pair<T>{a:T,b:T} fn f(){let x=Pair::<bool>{a:true,b:false};}",
            "struct Pair<T>{a:T,b:T} fn f(){let x=Pair{a:\"x\",b:\"y\"};}",
            "struct Pair<T>{a:T,b:T} fn f(){let x=Pair{a:1,b:return};}",
            "struct Pair<T,U>{a:T,b:U} fn f(){let x=Pair{a:1,b:true};}",
            "struct Pair<T>{a:T,b:T} fn f(){struct Pair {a:i32,b:bool} let x=Pair{a:1,b:true};}",
            "struct Pair<T>{a:T,b:T} fn f(){let a=1; let b=2; let x=Pair{a,b};}",
            "struct Pair<T>{a:T,b:T} fn f(){let x=Pair{a:1,b:2}; let y=Pair{a:3,..x};}",
            "struct Pair<T>{a:T,b:T} fn f(){let x=Pair{a:1,b:2}; let Pair {a,b}=x;}",
            "struct Pair<T>{a:T,b:T} fn f(){let s=String::from(\"s\"); let x:Pair<&str>=Pair{a:\"x\",b:&s};}",
            "struct Pair<T>{a:T,b:T} fn f(){let x=Pair{a:1,b:1.5};}",
            "struct Pair<T>{a:T,b:T} fn f(){let x=Pair{a:1};}",
            "struct Pair<T>{a:T,b:T} fn f(){let x=Pair{a:1,a:true};}",
            "struct Pair<T>{a:T,b:T} fn f(){let x=Pair{a:1,b:true,c:0};}",
            "struct Pair<T:Copy>{a:T,b:T} fn f(){let x=Pair{a:1,b:true};}",
            "struct Pair<T>{a:T,b:T} fn f(){let x=Pair{a:1,b:unknown()};}",
            "struct Pair<T>{a:T,b:T} mod m{fn f(){let x=Pair{a:1,b:true};}}",
            "struct Pair<T>{a:T,b:T} fn f(){let x=Pair{a:1,b:true}; let y=Pair{a:1,b:unknown()};}",
        ]{assert!(checks(src).is_empty(),"{src}: {:?}",checks(src));}
    }
    #[test]
    fn cap_and_max_fields() {
        let mut src = "struct Pair<T>{a:T,b:T} fn f(){".to_owned();
        for i in 0..64 {
            src.push_str(&format!("let x{i}=Pair{{a:1,b:true}};"));
        }
        src.push('}');
        assert_eq!(checks(&src).len(), MAX_DIAGNOSTICS);
        assert!(checks("struct Many<T>{a:T,b:T,c:T,d:T,e:T,f:T,g:T,h:T,i:T} fn f(){let x=Many{a:1,b:true,c:1,d:1,e:1,f:1,g:1,h:1,i:1};}").is_empty());
    }
}
