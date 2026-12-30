//! Exact, direct borrowed primitive literal initializer checks. Not a borrow
//! checker: no lifetime, alias, dereference, trait object or wider coercion
//! inference. Only unrelated primitive categories and mutability upgrade.

use super::{is, one_of, op, primitive, Expected, Literal, MAX_DIAGNOSTICS};
use crate::{
    code::model::{File, Kind, ScopeKind, Span, Tk, NONE},
    scan::Lang,
};

fn literal(file: &File, src: &str, i: usize) -> Option<Literal> {
    let word = file.text(src, i);
    match file.tokens.get(i)?.kind {
        Tk::Ident if matches!(word, "true" | "false") => Some(Literal::Boolean),
        Tk::Number if word.len() <= 64 => {
            let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
            if digits(word) {
                Some(Literal::Integer)
            } else if word
                .split_once('.')
                .is_some_and(|(a, b)| digits(a) && digits(b))
            {
                Some(Literal::Float)
            } else {
                None
            }
        }
        Tk::Str => {
            let body = word.strip_prefix('\'')?.strip_suffix('\'')?;
            (body.chars().count() == 1
                && !body
                    .chars()
                    .any(|c| c.is_control() || matches!(c, '\\' | '\'')))
            .then_some(Literal::Character)
        }
        _ => None,
    }
}

fn function_context(file: &File, i: usize) -> bool {
    let Some(&scope) = file.scope_of.get(i) else {
        return false;
    };
    let mut scope = scope;
    for _ in 0..32 {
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

fn mismatch(expected: Expected, actual: Literal) -> bool {
    match expected {
        Expected::Boolean => actual != Literal::Boolean,
        Expected::Character => actual != Literal::Character,
        Expected::Integer | Expected::Float => !matches!(actual, Literal::Integer | Literal::Float),
        _ => false,
    }
}

fn check_initializer(file: &File, src: &str, i: usize) -> Option<(Span, String)> {
    if i == 0 || !one_of(file, src, i - 1, &["{", ";", "}"]) || !function_context(file, i) {
        return None;
    }
    let name = i + 1 + usize::from(is(file, src, i + 1, "mut"));
    let id = file.declaration(name)?;
    let binder = &file.symbols[id];
    if binder.kind != Kind::Variable
        || binder.rename_unsafe
        || binder.import.is_some()
        || binder.name.as_ref() != file.text(src, name)
        || file.scope_of.get(name).copied() != Some(binder.scope)
        || !op(file, src, name + 1, ":")
        || !op(file, src, name + 2, "&")
    {
        return None;
    }
    let want_mut = is(file, src, name + 3, "mut");
    let ty = name + 3 + usize::from(want_mut);
    let spelling = file.text(src, ty);
    let expected = primitive(Lang::Rust, spelling)?;
    if file.named(spelling).next().is_some()
        || !op(file, src, ty + 1, "=")
        || !op(file, src, ty + 2, "&")
    {
        return None;
    }
    let actual_mut = is(file, src, ty + 3, "mut");
    let value = ty + 3 + usize::from(actual_mut);
    let actual = literal(file, src, value)?;
    if !op(file, src, value + 1, ";") {
        return None;
    }
    let at = (file.tokens[ty + 2].start, file.tokens[value].end);
    if mismatch(expected, actual) {
        Some((
            at,
            format!(
                "Expected '{}{spelling}', but this reference borrows an incompatible {} literal.",
                if want_mut { "&mut " } else { "&" },
                actual.description()
            ),
        ))
    } else if want_mut && !actual_mut {
        Some((at,format!(
            "Expected a mutable reference '&mut {spelling}', but this literal is borrowed immutably."
        )))
    } else {
        None
    }
}

pub(super) fn check(file: &File, src: &str, errors: &mut Vec<(Span, String)>) {
    // Only plain local code; do not attempt to account for type namespaces,
    // imports, conditional compilation or custom operator implementations.
    if !src.contains("let")
        || !src.contains(':')
        || !src.contains('&')
        || file.rename_incomplete
        || file.rename_member_incomplete
        || file.tokens.iter().enumerate().any(|(i, t)| {
            t.kind != Tk::Str && one_of(file, src, i, &["mod", "type", "trait", "impl", "<", ">"])
        })
    {
        return;
    }
    for (i, t) in file.tokens.iter().enumerate() {
        if errors.len() >= MAX_DIAGNOSTICS {
            break;
        }
        if t.kind == Tk::Ident && is(file, src, i, "let") {
            if let Some(d) = check_initializer(file, src, i) {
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
        let mut errors = vec![];
        super::super::check(&file, src, &mut errors);
        errors
    }
    #[test]
    fn definite_borrowed_primitive_mismatches() {
        for (ty, value, compatible) in [
            ("bool", "true", true),
            ("bool", "1", false),
            ("char", "true", false),
            ("i32", "true", false),
            ("char", "'a'", true),
            ("u64", "1", true),
            ("f32", "1.5", true),
            ("i32", "'a'", false),
            ("f64", "true", false),
            ("bool", "'a'", false),
        ] {
            for (lhs, rhs) in [("", ""), ("", "mut "), ("mut ", "mut "), ("mut ", "")] {
                let src = format!("fn f(){{let x:&{lhs}{ty}=&{rhs}{value};}}");
                let d = checks(&src);
                let bad = !compatible || !lhs.is_empty() && rhs.is_empty();
                assert_eq!(d.len(), usize::from(bad), "{src}: {d:?}");
                if let Some((at, msg)) = d.first() {
                    assert_eq!(&src[at.0 as usize..at.1 as usize], format!("&{rhs}{value}"));
                    assert!(msg.contains(if compatible {
                        "borrowed immutably"
                    } else {
                        "incompatible"
                    }));
                }
            }
        }
    }
    #[test]
    fn valid_coercion_and_uncertain_reference_contexts() {
        for src in [
            "fn f(){let x:&str=&\"x\";}",
            "fn f(){let x:&[i32]=&[1,2];}",
            "fn f(){let x:&dyn std::fmt::Debug=&1;}",
            "fn f(){let x:&u64=&(1+2);}",
            "fn f(){let x:&&bool=&&true;}",
            "type B=bool;fn f(){let x:&B=&true;}",
            "struct bool;fn f(){let x:&bool=&bool;}",
            "fn f(){let x:&'static bool=&true;}",
            "fn f(){let x:&bool=&*Box::new(true);}",
            "fn f(){let x:&mut bool=&mut true;}",
            "fn f(){let x:&i32=&1.0;}",
            "fn f(){let x:&f64=&1;}",
            "fn f(){let x:&bool=&1u8;}",
            "fn f(){let x:&bool=&false||true;}",
            "fn f(){let x:&bool=some(&1);}",
            "fn f(){let x:&bool=&-1;}",
            "fn f(){let x:&bool=&x;}",
            "fn f(){let x:&bool=&(1 as u8);}",
        ] {
            let d = checks(src);
            assert!(
                d.iter().all(|(_, m)| !m.contains("this reference borrows")
                    && !m.contains("borrowed immutably")),
                "{src}: {d:?}"
            );
        }
    }
}
