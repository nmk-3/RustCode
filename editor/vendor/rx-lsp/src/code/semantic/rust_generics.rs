//! One or two plain Rust type parameters shared by direct, known primitive
//! arguments. Independent equality constraints only, not trait solving or
//! general generic inference. No references, coercions, nested calls,
//! arbitrary expressions, explicit generic arguments or ambiguous symbols.

use super::{
    binding_reference, closing, literal, op, proven_rust_free_fn, Expression, GenericShape, Literal,
};
use crate::code::model::{File, Kind, Span, Tk};

const MAX_ARGS: usize = 8;
const MAX_SLOTS: usize = 2;
const MAX_CALL_TOKENS: usize = 32;
const MAX_ARRAY_LENGTH: usize = 1_000_000;

enum ReturnSpec {
    Unit,
    Scalar(usize),
    Tuple(Vec<usize>),
    Array { slot: usize, len: usize },
}

struct Signature<'a> {
    parameters: Vec<&'a str>,
    slots: Vec<usize>,
    returns: ReturnSpec,
}

fn slot(file: &File, src: &str, i: usize, parameters: &[&str]) -> Option<usize> {
    let text = file.text(src, i);
    parameters.iter().position(|&p| p == text)
}

fn signature_return(
    file: &File,
    src: &str,
    start: usize,
    parameters: &[&str],
) -> Option<(ReturnSpec, usize)> {
    if !op(file, src, start, "->") {
        return Some((ReturnSpec::Unit, start));
    }
    let i = start + 1;
    if let Some(p) = slot(file, src, i, parameters) {
        return Some((ReturnSpec::Scalar(p), i + 1));
    }
    if let Some(end) = closing(file, src, i, "(", ")") {
        let mut j = i + 1;
        let mut items = Vec::new();
        let mut comma = false;
        while j < end {
            if items.len() >= MAX_ARGS {
                return None;
            }
            items.push(slot(file, src, j, parameters)?);
            j += 1;
            if j == end {
                break;
            }
            if !op(file, src, j, ",") {
                return None;
            }
            comma = true;
            j += 1;
        }
        if j != end || items.is_empty() || !comma {
            return None;
        }
        return Some((ReturnSpec::Tuple(items), end + 1));
    }
    if let Some(end) = closing(file, src, i, "[", "]") {
        if end != i + 4 || !op(file, src, i + 2, ";") || file.tokens.get(i + 3)?.kind != Tk::Number
        {
            return None;
        }
        let p = slot(file, src, i + 1, parameters)?;
        let len = file.text(src, i + 3);
        if len.is_empty() || !len.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let len = len
            .parse::<usize>()
            .ok()
            .filter(|&n| n <= MAX_ARRAY_LENGTH)?;
        return Some((ReturnSpec::Array { slot: p, len }, end + 1));
    }
    None
}

fn signature<'a>(file: &File, src: &'a str, name: usize) -> Option<Signature<'a>> {
    if !op(file, src, name + 1, "<") {
        return None;
    }
    let mut parameters = Vec::new();
    let mut i = name + 2;
    loop {
        if parameters.len() >= MAX_SLOTS
            || file.tokens.get(i)?.kind != Tk::Ident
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
    let open = i + 1;
    let end = closing(file, src, open, "(", ")")?;
    let mut i = open + 1;
    let mut slots = Vec::new();
    while i < end {
        if slots.len() >= MAX_ARGS
            || file.tokens.get(i)?.kind != Tk::Ident
            || file.symbols[file.declaration(i)?].kind != Kind::Parameter
            || !op(file, src, i + 1, ":")
        {
            return None;
        }
        slots.push(slot(file, src, i + 2, &parameters)?);
        i += 3;
        if i == end {
            break;
        }
        if !op(file, src, i, ",") {
            return None;
        }
        i += 1;
    }
    // No unconstrained type parameter inferred only from a result context.
    if i != end || slots.is_empty() || (0..parameters.len()).any(|p| !slots.contains(&p)) {
        return None;
    }
    let (returns, body) = signature_return(file, src, end + 1, &parameters)?;
    // No trait bounds, const/lifetime parameters, where clauses, other return
    // types, or declaration without a body.
    closing(file, src, body, "{", "}")?;
    Some(Signature {
        parameters,
        slots,
        returns,
    })
}

fn primitive_argument(file: &File, src: &str, start: usize) -> Option<(Literal, Span, usize)> {
    let (kind, at, next) = if let Some((kind, at, next)) = literal(file, src, start) {
        (kind, at, next)
    } else {
        let e = binding_reference(file, src, start)?;
        (e.kind, e.at, e.next)
    };
    // No references (including string literals), trait coercions or subtype
    // guessing. The remaining primitives are nominal value categories.
    matches!(
        kind,
        Literal::Boolean | Literal::Integer | Literal::Float | Literal::Character
    )
    .then_some((kind, at, next))
}

struct Proof<'a> {
    result: [Option<Literal>; MAX_SLOTS],
    returns: ReturnSpec,
    conflict: Option<(&'a str, Span, Literal, Literal)>,
    next: usize,
}

fn proof<'a>(file: &File, src: &'a str, start: usize) -> Option<Proof<'a>> {
    let close = closing(file, src, start + 1, "(", ")")?;
    if close == start + 2 || close - start > MAX_CALL_TOKENS {
        return None;
    }
    let name = proven_rust_free_fn(file, src, start)?;
    let sig = signature(file, src, name)?;
    let mut i = start + 2;
    let mut count = 0;
    let mut first: [Option<Literal>; MAX_SLOTS] = [None; MAX_SLOTS];
    let mut conflict = None;
    let mut numeric_ambiguous = false;
    while i < close {
        let p = *sig.slots.get(count)?;
        let (kind, span, next) = primitive_argument(file, src, i)?;
        if next > close {
            return None;
        }
        match first[p] {
            None => first[p] = Some(kind),
            Some(initial) if initial != kind => {
                if initial.numeric() && kind.numeric() {
                    numeric_ambiguous = true;
                } else if conflict.is_none() {
                    conflict = Some((sig.parameters[p], span, initial, kind));
                }
            }
            _ => {}
        }
        count += 1;
        i = next;
        if i == close {
            break;
        }
        if !op(file, src, i, ",") {
            return None;
        }
        i += 1;
    }
    if i != close || count != sig.slots.len() {
        return None;
    }
    let result = if conflict.is_none() && !numeric_ambiguous {
        first
    } else {
        [None; MAX_SLOTS]
    };
    Some(Proof {
        result,
        returns: sig.returns,
        conflict,
        next: close + 1,
    })
}

/// Called only after the scalar checker's existing whole-file guards.
pub(super) fn diagnostic(file: &File, src: &str, start: usize) -> Option<(Span, String)> {
    let p = proof(file, src, start)?;
    let (parameter, span, expected, actual) = p.conflict?;
    Some((
        span,
        format!(
            "Generic parameter `{parameter}` cannot unify {} and {} arguments.",
            expected.description(),
            actual.description()
        ),
    ))
}

/// The caller already checked raw identifiers, macros and imports once.
/// No recursive expression parser call occurs while collecting arguments.
pub(super) fn inferred(file: &File, src: &str, start: usize) -> Option<Expression> {
    let p = proof(file, src, start)?;
    let ReturnSpec::Scalar(slot) = p.returns else {
        return None;
    };
    let kind = p.result[slot]?;
    Some(Expression {
        kind,
        at: (file.tokens[start].start, file.tokens[p.next - 1].end),
        next: p.next,
        compound: true,
        exact_ops: !kind.numeric(),
    })
}

/// Export a flat, bounded shape. Tuple slots may differ; fixed arrays are
/// represented by one repeated element category, never expanded by length.
pub(super) fn inferred_shape(
    file: &File,
    src: &str,
    start: usize,
) -> Option<(GenericShape, usize)> {
    let p = proof(file, src, start)?;
    let shape = match p.returns {
        ReturnSpec::Tuple(slots) => {
            let items = slots
                .into_iter()
                .map(|slot| p.result[slot].map(Literal::description))
                .collect::<Option<Vec<_>>>()?;
            GenericShape::Tuple(items)
        }
        ReturnSpec::Array { slot, len } => GenericShape::Array {
            element: p.result[slot]?.description(),
            len,
        },
        _ => return None,
    };
    Some((shape, p.next))
}

/// Resolve the same bounded independent generic slots to exact intrinsic
/// primitive spellings for a read-only editor hint. Unlike the diagnostic
/// categories, a numeric argument must have an explicitly proven width.
/// The callback accepts exactly one ordinary literal token; no default
/// numeric inference, coercion, subtype guessing or arbitrary expression.
pub(super) fn exact_result_label(
    file: &File,
    src: &str,
    start: usize,
    mut exact_literal: impl FnMut(usize) -> Option<&'static str>,
) -> Option<(String, usize)> {
    let close = closing(file, src, start + 1, "(", ")")?;
    if close == start + 2 || close - start > MAX_CALL_TOKENS {
        return None;
    }
    let name = proven_rust_free_fn(file, src, start)?;
    let sig = signature(file, src, name)?;
    let mut args: [Option<&str>; MAX_SLOTS] = [None; MAX_SLOTS];
    let mut i = start + 2;
    let mut count = 0;
    while i < close {
        let slot = *sig.slots.get(count)?;
        let exact = exact_literal(i)?;
        match args[slot] {
            None => args[slot] = Some(exact),
            Some(previous) if previous != exact => return None,
            _ => {}
        }
        i += 1;
        count += 1;
        if i == close {
            break;
        }
        if !op(file, src, i, ",") {
            return None;
        }
        i += 1;
    }
    if i != close || count != sig.slots.len() {
        return None;
    }
    let label = match sig.returns {
        ReturnSpec::Scalar(slot) => args[slot]?.to_owned(),
        ReturnSpec::Tuple(slots) => {
            let items = slots
                .into_iter()
                .map(|slot| args[slot])
                .collect::<Option<Vec<_>>>()?;
            if items.len() == 1 {
                format!("({},)", items[0])
            } else {
                format!("({})", items.join(", "))
            }
        }
        ReturnSpec::Array { slot, len } => format!("[{}; {len}]", args[slot]?),
        ReturnSpec::Unit => return None,
    };
    (label.len() <= 128).then_some((label, close + 1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::Lang;
    fn checks(src: &str) -> Vec<(Span, String)> {
        let f = crate::code::analyze(Lang::Rust, src).unwrap();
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
    fn exact_generic_argument_and_return_categories() {
        bad(
            "fn same<T>(a:T,b:T)->T{a} fn f(){let x=same(1,true);}",
            "true",
            "cannot unify integer and boolean",
        );
        bad(
            "fn same<T>(a:T,b:T){let _=(a,b);} fn f(){same(true,'x');}",
            "'x'",
            "cannot unify boolean and character",
        );
        bad(
            "fn ident<T>(a:T)->T{a} fn f(){let x:bool=ident(1);}",
            "ident(1)",
            "incompatible integer expression",
        );
        bad(
            "fn ident<T>(a:T)->T{a} fn f(x:bool){let y:i32=ident(x);}",
            "ident(x)",
            "incompatible boolean expression",
        );
        bad(
            "fn same<T>(a:T,b:T)->T{a} fn f(x:i32,y:bool){let z=same(x,y);}",
            "y",
            "cannot unify integer and boolean",
        );
        bad(
            "fn same<T>(a:T,b:T)->T{a} fn f(){let x:i32=same(true,false);}",
            "same(true,false)",
            "incompatible boolean expression",
        );
        bad(
            "fn f(){let x:bool=id(1,);} pub fn id<T>(a:T,)->T{a}",
            "id(1,)",
            "incompatible integer expression",
        );
    }
    #[test]
    fn independent_generic_slots() {
        bad(
            "fn first<T,U>(a:T,b:U)->T{a} fn f(){let x:bool=first(1,true);}",
            "first(1,true)",
            "incompatible integer expression",
        );
        bad(
            "fn second<T,U>(a:T,b:U)->U{b} fn f(){let x:i32=second(1,true);}",
            "second(1,true)",
            "incompatible boolean expression",
        );
        bad(
            "fn same<T,U>(a:T,b:T,c:U,d:U)->(T,U){(a,c)} fn f(){let x=same(1,true,false,false);}",
            "true",
            "parameter `T` cannot unify integer and boolean",
        );
        bad(
            "fn same<T,U>(a:T,b:T,c:U,d:U)->(T,U){(a,c)} fn f(){let x=same(1,2,true,'a');}",
            "'a'",
            "parameter `U` cannot unify boolean and character",
        );
        bad(
            "fn first<T,U>(a:T,b:U)->T{a} fn f(x:i32,y:bool){let z:bool=first(x,y);}",
            "first(x,y)",
            "incompatible integer expression",
        );
        for src in [
            "fn pair<T,U>(a:T,b:U)->(T,U){(a,b)} fn f(){let x:(u64,bool)=pair(1,true);}",
            "fn first<T,U>(a:T,b:U)->T{a} fn f(){let x:u8=first(1,true);}",
            "fn second<T,U>(a:T,b:U)->U{b} fn f(){let x:bool=second(1,true);}",
            "fn same<T,U>(a:T,b:T,c:U,d:U)->(T,U){(a,c)} fn f(){let x:(u64,bool)=same(1,2u64,true,false);}",
            "fn pair<T,U>(a:T,b:U)->(T,U){(a,b)} fn f(){let x:(&str,i32)=pair(\"a\",1);}",
            "fn pair<T,U>(a:T,b:U)->(T,U){(a,b)} fn f(){let x:(i32,bool)=pair(1,return);}",
            "fn pair<T,U>(a:T,b:U)->(T,U){(a,b)} fn f(){let x=pair::<i32,bool>(1,true);}",
            "fn pair<T:Copy,U>(a:T,b:U)->(T,U){(a,b)} fn f(){let x=pair(1,true);}",
            "fn triple<T,U,V>(a:T,b:U,c:V)->(T,U,V){(a,b,c)} fn f(){let x=triple(1,true,\"x\");}",
            "fn default_second<T,U:Default>(a:T)->(T,U){(a,U::default())} fn f(){let x:(i32,bool)=default_second(1);}",
            "fn first<T,U>(a:T,b:U)->T{a} fn f(x:i32,y:bool){let z:i32=first(x,y);}",
        ]{assert!(checks(src).is_empty(),"{src}: {:?}",checks(src));}
    }

    #[test]
    fn valid_unknown_and_bounded_calls() {
        for src in [
            "fn same<T>(a:T,b:T)->T{a} fn f(){let x:u64=same(1,2u64);}",
            "fn ident<T>(a:T)->T{a} fn f(){let x:u64=ident(1);}",
            "fn same<T>(a:T,b:T)->T{a} fn f(){let x:bool=same(true,false);}",
            "fn same<T>(a:T,b:T)->T{a} fn f(){let x:char=same('a','b');}",
            "fn same<T>(a:T,b:T)->T{a} fn f(x:i32,y:i32){let z=same(x,y);}",
            "fn same<T>(a:T,b:T)->T{a} fn f(){let x=same(\"a\",\"b\");}",
            "fn same<T>(a:T,b:T)->T{a} fn f(){let x=same(1,return);}",
            "fn ident<T>(a:T)->T{a} fn f(){let ident=|_:i32| true; let x:bool=ident(1);}",
            "fn same<T,U>(a:T,b:U)->T{a} fn f(){let x=same(1,true);}",
            "fn identical<T:Copy>(a:T)->T{a} fn f(){let x=identical(true);}",
            "fn same<T>(a:T,b:T)->T{a} fn f(){let x=same(1,1.5);}",
            "fn same<T>(a:T,b:T)->T{a} fn f(){let x=same(1,unknown());}",
            "fn same<T>(a:T,b:T)->T{a} fn f(){let x=same(1,true,unknown());}",
            "fn same<T>(a:T,b:T)->T{a} fn f(){let x=same::<bool>(true,false);}",
            "fn same<T>(a:T,b:T)->T where T:Copy {a} fn f(){let x=same(1,true);}",
            "async fn same<T>(a:T,b:T)->T{a} fn f(){let x=same(1,true);}",
            "fn same<T>(a:T,b:T)->T{a} mod m{fn f(){let x=same(1,true);}}",
            "fn same<T>(a:T,b:T)->T{a} fn f(){let x=other::same(1,true);}",
            "fn same<T>(a:T,b:T)->T{a} fn f(){let x=same(1 as i32,true);}",
            "fn many<T>(a:T,b:T,c:T,d:T,e:T,f:T,g:T,h:T,i:T)->T{a} fn f(){many(1,true,1,1,1,1,1,1,1);}",
        ] {
            assert!(checks(src).is_empty(), "{src}: {:?}", checks(src));
        }
    }
    #[test]
    fn diagnostic_budget_respected() {
        let mut s = "fn same<T>(a:T,b:T){let _=(a,b);} fn f(){".to_string();
        for _ in 0..64 {
            s.push_str("same(1,true);");
        }
        s.push('}');
        assert_eq!(checks(&s).len(), super::super::MAX_DIAGNOSTICS);
    }
}
