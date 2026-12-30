//! Immutable binding reassignment, not general dataflow. Only a plain
//! initialized Rust let or JS/TS const and its immediately following
//! direct assignment to the exact same local binding. Property mutations,
//! destructuring, uninitialized lets, shadows and arbitrary expressions
//! are not approximated.

use super::{annotation, is, literal, one_of, op, Expected, Literal, MAX_DIAGNOSTICS};
use crate::{
    code::model::{File, Kind, ScopeKind, Span, Tk},
    scan::Lang,
};

fn permitted(lang: Lang, kind: Literal) -> bool {
    match lang {
        Lang::Rust => matches!(
            kind,
            Literal::Boolean | Literal::Integer | Literal::Float | Literal::Character
        ),
        Lang::JS | Lang::Jsx => matches!(
            kind,
            Literal::Boolean
                | Literal::Integer
                | Literal::Float
                | Literal::Number
                | Literal::String
                | Literal::BigInt
        ),
        _ => false,
    }
}

fn annotation_matches(expected: Expected, actual: Literal) -> bool {
    match expected {
        Expected::Boolean => actual == Literal::Boolean,
        Expected::Integer => actual == Literal::Integer,
        Expected::Float => actual == Literal::Float,
        Expected::Character => actual == Literal::Character,
        Expected::Number => matches!(actual, Literal::Integer | Literal::Float | Literal::Number),
        Expected::String => actual == Literal::String,
        Expected::BigInt => actual == Literal::BigInt,
    }
}

fn line_break(file: &File, src: &str, next: usize) -> bool {
    let Some(a) = next.checked_sub(1).and_then(|i| file.tokens.get(i)) else {
        return false;
    };
    let Some(b) = file.tokens.get(next) else {
        return false;
    };
    src.get(a.end as usize..b.start as usize)
        .is_some_and(|gap| gap.contains(['\r', '\n', '\u{2028}', '\u{2029}']))
}

/// Next immediately adjacent assignment token. Rust requires semicolons.
/// JS inserts one at a newline before the exact name '=' statement, which
/// the caller checks separately; operators/property access cannot qualify.
fn next_statement(file: &File, src: &str, next: usize) -> Option<usize> {
    if op(file, src, next, ";") {
        return Some(next + 1);
    }
    if matches!(file.lang, Lang::JS | Lang::Jsx) && line_break(file, src, next) {
        return Some(next);
    }
    None
}

fn assignment_end(file: &File, src: &str, next: usize) -> bool {
    if op(file, src, next, ";") {
        return true;
    }
    matches!(file.lang, Lang::JS | Lang::Jsx)
        && (next == file.tokens.len()
            || op(file, src, next, "}")
            || line_break(file, src, next)
                && one_of(
                    file,
                    src,
                    next,
                    &["let", "const", "var", "function", "return"],
                ))
}

fn immutable(file: &File, src: &str, name: usize, id: usize) -> Option<(Span, String)> {
    let s = &file.symbols[id];
    let keyword = if file.lang == Lang::Rust {
        "let"
    } else {
        "const"
    };
    if !is(file, src, name.checked_sub(1)?, keyword)
        || !matches!(s.kind, Kind::Variable | Kind::Constant)
        || s.rename_unsafe
        || s.import.is_some()
        || file.scope_of.get(name).copied() != Some(s.scope)
        || file.named(&s.name).any(|other| other != id)
    {
        return None;
    }
    let scope = file.scopes.get(s.scope as usize)?;
    if !(matches!(scope.kind, ScopeKind::Function | ScopeKind::Block)
        || matches!(file.lang, Lang::JS | Lang::Jsx) && scope.kind == ScopeKind::File)
    {
        return None;
    }
    let (expected, eq) = if op(file, src, name + 1, ":") {
        let a = annotation(file, src, name + 2)?;
        (Some(a.kind), a.next)
    } else {
        (None, name + 1)
    };
    if !op(file, src, eq, "=") {
        return None;
    }
    let (kind, _, end) = literal(file, src, eq + 1)?;
    if !permitted(file.lang, kind) || expected.is_some_and(|e| !annotation_matches(e, kind)) {
        return None;
    }
    let target = next_statement(file, src, end)?;
    let t = file.tokens.get(target)?;
    if t.kind != Tk::Ident
        || !is(file, src, target, &s.name)
        || file.scope_of.get(target).copied() != Some(s.scope)
        || t.start < s.from
        || file.declaration(target).is_some()
        || file.roles.contains_key(&(target as u32))
        || file.aliased.contains_key(&(target as u32))
        || file.lookup(&s.name, s.scope, t.start, |_| true) != Some(id)
        || !op(file, src, target + 1, "=")
    {
        return None;
    }
    let (actual, _, next) = literal(file, src, target + 2)?;
    if !permitted(file.lang, actual) || !assignment_end(file, src, next) {
        return None;
    }
    let label = if file.lang == Lang::Rust {
        "local"
    } else {
        "const"
    };
    Some((
        (t.start, t.end),
        format!("Cannot reassign immutable {label} binding '{}'.", s.name),
    ))
}

/// File-level Rust guards are already enforced by the typed checker. JS/TS
/// const immutability is a language rule, independent of type annotations;
/// respect compiler suppression directives and dynamic/aliased contexts.
pub(super) fn check(file: &File, src: &str, errors: &mut Vec<(Span, String)>) {
    if errors.len() >= MAX_DIAGNOSTICS
        || file.rename_incomplete
        || file.rename_member_incomplete
        || !matches!(file.lang, Lang::Rust | Lang::JS | Lang::Jsx)
    {
        return;
    }
    if file.lang == Lang::Rust && !src.contains("let") {
        return;
    }
    if matches!(file.lang, Lang::JS | Lang::Jsx)
        && (!src.contains("const")
            || src.contains("\\u")
            || ["@ts-nocheck", "@ts-ignore", "@ts-expect-error"]
                .iter()
                .any(|s| src.contains(s))
            || file.tokens.iter().enumerate().any(|(i, t)| {
                t.kind == Tk::Ident
                    && (!file.text(src, i).is_ascii()
                        || one_of(
                            file,
                            src,
                            i,
                            &[
                                "import",
                                "export",
                                "declare",
                                "namespace",
                                "module",
                                "with",
                                "eval",
                                "type",
                                "interface",
                            ],
                        ))
            }))
    {
        return;
    }
    for (i, t) in file.tokens.iter().enumerate() {
        if errors.len() >= MAX_DIAGNOSTICS {
            break;
        }
        if t.kind != Tk::Ident {
            continue;
        }
        let Some(id) = file.declaration(i) else {
            continue;
        };
        if let Some(d) = immutable(file, src, i, id) {
            errors.push(d);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn checks(lang: Lang, src: &str) -> Vec<(Span, String)> {
        let file = crate::code::analyze(lang, src).unwrap();
        let mut errors = vec![];
        super::super::check(&file, src, &mut errors);
        errors
    }
    fn bad(lang: Lang, src: &str, name: &str, label: &str) {
        let d = checks(lang, src);
        assert_eq!(d.len(), 1, "{src}: {d:?}");
        let (a, b) = d[0].0;
        assert_eq!(&src[a as usize..b as usize], name);
        assert_eq!(
            d[0].1,
            format!("Cannot reassign immutable {label} binding '{name}'.")
        );
        assert_eq!(a as usize, src.rfind(name).unwrap());
    }
    #[test]
    fn exact_initialized_immutable_binding() {
        for src in [
            "fn f(){let x=1;x=2;}",
            "fn f(){let x:bool=true;x=false;}",
            "fn f(){let x='a';x='b';}",
            "fn f(){let x=1.5;x=2.0;}",
            "fn f(){let x=1;x=1;}",
        ] {
            bad(Lang::Rust, src, "x", "local");
        }
        for src in [
            "const x=1; x=2;",
            "const x:boolean=true; x=false;",
            "const x='a'; x='b';",
            "const x=1; x=1;",
            "const x=1\u{2028}x=2;",
            "const x=1\u{2029}x=2;",
            "function f(){const x=1; x=2;}",
        ] {
            bad(Lang::JS, src, "x", "const");
        }
    }
    #[test]
    fn mutation_shadow_and_uncertain_contexts_decline() {
        for src in [
            "fn f(){let mut x=1;x=2;}",
            "fn f(){let x;x=1;}",
            "fn f(){let x=1;let x=2;}",
            "fn f(){let x=1;{let mut x=2;x=3;}}",
            "fn f(){let x=1;let y=x;}",
            "fn f(){let x=1;let mut y=2;y=x;}",
            "fn f(){let mut x=1;x+=2;}",
            "fn f(){let x; if true{x=1;}else{x=2;}let _=x;}",
            "fn f(){let x=1;other();x=2;}",
            "fn f(){let x=unknown();x=2;}",
            "fn f(){let x=1;x=unknown();}",
        ] {
            assert!(
                checks(Lang::Rust, src).is_empty(),
                "{src}: {:?}",
                checks(Lang::Rust, src)
            );
        }
        for src in [
            "let x=1;x=2;",
            "const x=1;{let x=2;x=3;}",
            "const x={v:1};x.v=2;",
            "const x=[1];x[0]=2;",
            "const x=1;let y=x;y=2;",
            "function f(){const x=1;{let x=2;x=3;}}",
            "const x=1;\n// @ts-ignore\nx=2;",
            "const x=1;\n// @ts-expect-error\nx=2;",
            "// @ts-nocheck\nconst x=1;x=2;",
            "const x=1;other();x=2;",
            "const x=unknown();x=2;",
            "const x=1;x=unknown();",
            "const x=1;[x]=[2];",
            "const x=1;x+=2;",
            "const x=1;const y=2;",
            "const x=1\nx.toString();",
        ] {
            assert!(
                checks(Lang::JS, src).is_empty(),
                "{src}: {:?}",
                checks(Lang::JS, src)
            );
        }
    }
    #[test]
    fn bounded_immutability_diagnostics() {
        let mut src = String::new();
        for i in 0..64 {
            src.push_str(&format!("const x{i}=1;x{i}=2;"));
        }
        assert_eq!(checks(Lang::JS, &src).len(), MAX_DIAGNOSTICS);
    }
}
