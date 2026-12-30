//! Definite invalid operators on closed primitive Rust literals. No operand
//! resolution, numeric width inference, value evaluation or custom dispatch.

use super::{is, one_of, op, variable_annotation, Expected, Literal, MAX_DIAGNOSTICS};
use crate::code::model::{File, Kind, ScopeKind, Span, Tk, NONE};

#[derive(Clone, Copy)]
struct Primitive {
    kind: Literal,
    suffix: Option<&'static str>,
}

fn explicit_numeric(text: &str) -> Option<Primitive> {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    for (suffix, max) in [
        ("u8", u8::MAX as u128),
        ("u16", u16::MAX as u128),
        ("u32", u32::MAX as u128),
        ("u64", u64::MAX as u128),
        ("u128", u128::MAX),
        ("usize", u16::MAX as u128),
        ("i8", i8::MAX as u128),
        ("i16", i16::MAX as u128),
        ("i32", i32::MAX as u128),
        ("i64", i64::MAX as u128),
        ("i128", i128::MAX as u128),
        ("isize", i16::MAX as u128),
    ] {
        if let Some(body) = text.strip_suffix(suffix) {
            if digits(body) && body.parse::<u128>().ok()? <= max {
                return Some(Primitive {
                    kind: Literal::Integer,
                    suffix: Some(suffix),
                });
            }
            return None;
        }
    }
    let decimal = |s: &str| {
        digits(s)
            || s.split_once('.')
                .is_some_and(|(a, b)| digits(a) && digits(b))
    };
    for suffix in ["f32", "f64"] {
        if let Some(body) = text.strip_suffix(suffix) {
            let finite = if suffix == "f32" {
                body.parse::<f32>().ok()?.is_finite()
            } else {
                body.parse::<f64>().ok()?.is_finite()
            };
            return (decimal(body) && finite).then_some(Primitive {
                kind: Literal::Float,
                suffix: Some(suffix),
            });
        }
    }
    None
}
fn primitive(file: &File, src: &str, i: usize) -> Option<Primitive> {
    let text = file.text(src, i);
    let kind = match file.tokens.get(i)?.kind {
        Tk::Ident if matches!(text, "true" | "false") => Literal::Boolean,
        Tk::Number if text.len() <= 64 => {
            let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
            if digits(text) {
                Literal::Integer
            } else if text
                .split_once('.')
                .is_some_and(|(a, b)| digits(a) && digits(b))
            {
                Literal::Float
            } else {
                return explicit_numeric(text);
            }
        }
        Tk::Str if text.starts_with('\'') => {
            let body = text.strip_prefix('\'')?.strip_suffix('\'')?;
            if body.chars().count() != 1
                || body
                    .chars()
                    .any(|c| c.is_control() || matches!(c, '\\' | '\''))
            {
                return None;
            }
            Literal::Character
        }
        Tk::Str => {
            let body = text.strip_prefix('"')?.strip_suffix('"')?;
            if body
                .chars()
                .any(|c| c.is_control() || matches!(c, '\\' | '"'))
            {
                return None;
            }
            Literal::String
        }
        _ => return None,
    };
    Some(Primitive { kind, suffix: None })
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

/// Exact simple initializer or direct return statement. The typed initializer
/// is accepted only for a proven primitive annotation (not an alias).
fn statement(file: &File, src: &str, i: usize) -> Option<usize> {
    if i == 0 || !one_of(file, src, i - 1, &["{", ";", "}"]) || !function_context(file, i) {
        return None;
    }
    if is(file, src, i, "return") {
        return Some(i + 1);
    }
    if !is(file, src, i, "let") {
        return None;
    }
    let name = i + 1 + usize::from(is(file, src, i + 1, "mut"));
    let id = file.declaration(name)?;
    let s = &file.symbols[id];
    if s.kind != Kind::Variable
        || s.name.as_ref() != file.text(src, name)
        || s.rename_unsafe
        || s.import.is_some()
        || file.scope_of.get(name).copied() != Some(s.scope)
    {
        return None;
    }
    let eq = if op(file, src, name + 1, "=") {
        name + 1
    } else {
        let a = variable_annotation(file, src, name)?;
        if a.kind == Expected::String {
            return None;
        }
        a.next
    };
    op(file, src, eq, "=").then_some(eq + 1)
}

/// Primitive literal categories have no user-defined operator dispatch.
/// Unsuffixed integer and fractional floating literals belong to distinct
/// categories; widths and value-dependent errors remain unknown.
fn invalid(operator: &str, lhs: Literal, rhs: Literal) -> bool {
    use Literal::*;
    if matches!(operator, "&&" | "||") {
        return lhs != Boolean || rhs != Boolean;
    }
    if matches!(operator, "==" | "!=" | "<" | "<=" | ">" | ">=") {
        return lhs != rhs;
    }
    if matches!(operator, "&" | "|" | "^") {
        return !matches!((lhs, rhs), (Boolean, Boolean) | (Integer, Integer));
    }
    if matches!(operator, "<<" | ">>") {
        return lhs != Integer || rhs != Integer;
    }
    if matches!(operator, "+" | "-" | "*" | "/" | "%") {
        return !matches!((lhs, rhs), (Integer, Integer) | (Float, Float));
    }
    false
}

fn invalid_unary(operator: &str, operand: Literal) -> bool {
    match operator {
        "-" => matches!(
            operand,
            Literal::Boolean | Literal::Character | Literal::String
        ),
        "!" => matches!(
            operand,
            Literal::Float | Literal::Character | Literal::String
        ),
        _ => false,
    }
}

// In some ordinary Rust expressions the lexer leaves adjacent shift
// glyphs separate (e.g. to preserve nested generic closers). Join only
// exact contiguous operators between two closed primitive literal tokens.
fn binary_operator<'a>(file: &File, src: &'a str, i: usize) -> Option<(&'a str, usize, Span)> {
    let t = file.tokens.get(i)?;
    let spelling = file.text(src, i);
    if t.kind != Tk::Op {
        return None;
    }
    if matches!(spelling, "<" | ">") {
        if let Some(next) = file.tokens.get(i + 1) {
            if next.kind == Tk::Op && t.end == next.start && file.text(src, i + 1) == spelling {
                let joined = src.get(t.start as usize..next.end as usize)?;
                return Some((joined, i + 2, (t.start, next.end)));
            }
        }
    }
    Some((spelling, i + 1, (t.start, t.end)))
}

/// Caller has already proved the ordinary Rust source guard.
pub(super) fn check(file: &File, src: &str, errors: &mut Vec<(Span, String)>) {
    if file.rename_incomplete
        || file.rename_member_incomplete
        || file.tokens.iter().enumerate().any(|(i, t)| {
            t.kind != Tk::Str && one_of(file, src, i, &["mod", "type", "trait", "impl"])
        })
    {
        return;
    }
    for (i, t) in file.tokens.iter().enumerate() {
        if errors.len() >= MAX_DIAGNOSTICS {
            break;
        }
        if t.kind != Tk::Ident || !one_of(file, src, i, &["let", "return"]) {
            continue;
        }
        let Some(start) = statement(file, src, i) else {
            continue;
        };
        let unary = file.text(src, start);
        if op(file, src, start, unary) && op(file, src, start + 2, ";") {
            if let Some(operand) = primitive(file, src, start + 1) {
                if invalid_unary(unary, operand.kind) {
                    let t = file.tokens[start];
                    errors.push((
                        (t.start, t.end),
                        format!(
                            "Operator '{unary}' is not defined for this primitive {} literal.",
                            operand.kind.description()
                        ),
                    ));
                }
            }
            continue;
        }
        let Some(lhs) = primitive(file, src, start) else {
            continue;
        };
        let Some((spelling, right, span)) = binary_operator(file, src, start + 1) else {
            continue;
        };
        let Some(rhs) = primitive(file, src, right) else {
            continue;
        };
        if !op(file, src, right + 1, ";") {
            continue;
        }
        let message = if invalid(spelling, lhs.kind, rhs.kind) {
            format!(
                "Operator '{spelling}' is not defined for these primitive {} and {} literals.",
                lhs.kind.description(),
                rhs.kind.description()
            )
        } else if matches!(
            spelling,
            "+" | "-" | "*" | "/" | "%" | "==" | "!=" | "<" | "<=" | ">" | ">=" | "&" | "|" | "^"
        ) {
            let (Some(a), Some(b)) = (lhs.suffix, rhs.suffix) else {
                continue;
            };
            if a == b {
                continue;
            }
            format!("Operator '{spelling}' cannot combine explicitly different primitive numeric types '{a}' and '{b}'.")
        } else {
            continue;
        };
        errors.push((span, message));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::Lang;
    fn diagnostics(src: &str) -> Vec<(Span, String)> {
        let file = crate::code::analyze(Lang::Rust, src).unwrap();
        let mut errors = vec![];
        super::super::check(&file, src, &mut errors);
        errors
    }
    #[test]
    fn definite_primitive_arithmetic_errors() {
        for (lhs, rhs) in [
            ("true", "1"),
            ("1", "false"),
            ("'a'", "2"),
            ("2", "'a'"),
            ("true", "false"),
            ("'a'", "'b'"),
            ("true", "'a'"),
            ("1.0", "true"),
        ] {
            for operator in ["+", "-", "*", "/", "%"] {
                let src = format!("fn f(){{let x={lhs} {operator} {rhs};}}");
                let d = diagnostics(&src);
                assert_eq!(d.len(), 1, "{src}: {d:?}");
                let (a, b) = d[0].0;
                assert_eq!(&src[a as usize..b as usize], operator);
                assert!(d[0].1.contains("is not defined"));
            }
        }
        for src in [
            "fn f()->i32{return true+1;}",
            "fn f(){let x:i32='a'*2;}",
            "fn f(){let mut x=true-1;}",
        ] {
            let d = diagnostics(src);
            assert_eq!(d.len(), 1, "{src}: {d:?}");
        }
        for operator in ["<<", ">>"] {
            let src = format!("fn f(){{let x=true {operator} 2;}}");
            let d = diagnostics(&src);
            assert_eq!(d.len(), 1, "{src}: {d:?}");
            assert_eq!(&src[d[0].0 .0 as usize..d[0].0 .1 as usize], operator);
        }
    }
    #[test]
    fn comparison_logical_and_bitwise_matrix() {
        for (lhs, rhs, same, both_bool) in [
            ("true", "1", false, false),
            ("1", "false", false, false),
            ("'a'", "2", false, false),
            ("2", "'a'", false, false),
            ("true", "false", true, true),
            ("'a'", "'b'", true, false),
            ("true", "'a'", false, false),
            ("'a'", "false", false, false),
            ("1.0", "true", false, false),
            ("'a'", "1.0", false, false),
        ] {
            for operator in ["==", "!=", "<", "<=", ">", ">=", "&", "|", "^", "&&", "||"] {
                let src = format!("fn f(){{let x={lhs} {operator} {rhs};}}");
                let file = crate::code::analyze(Lang::Rust, &src).unwrap();
                let exact = file
                    .tokens
                    .iter()
                    .enumerate()
                    .any(|(i, _)| op(&file, &src, i, operator));
                // Some comparison closers are lexed as separate tokens:
                // preserve that grammar and never infer from split tokens.
                let expected = if matches!(operator, "==" | "!=" | "<" | "<=" | ">" | ">=") {
                    !same
                } else {
                    !both_bool
                };
                let d = diagnostics(&src);
                assert_eq!(d.len(), usize::from(exact && expected), "{src}: {d:?}");
                if let Some((at, m)) = d.first() {
                    assert_eq!(&src[at.0 as usize..at.1 as usize], operator);
                    assert!(m.contains("is not defined"));
                }
            }
        }
        for src in [
            "fn f(){let x:bool=true==1;}",
            "fn f()->bool{return 'a'<false;}",
            "fn f(){let x='a'&'b';}",
            "fn f(){let x=true&&1;}",
        ] {
            let d = diagnostics(src);
            assert_eq!(d.len(), 1, "{src}: {d:?}");
        }
        for src in [
            "fn f(){let x=1==2;}",
            "fn f(){let x=1&2;}",
            "fn f(){let x=1|2;}",
            "fn f(){let x=1^2;}",
            "fn f(){let x=true == (1 as bool);}",
            "fn f(){let x=true == 1 && false;}",
        ] {
            assert!(
                diagnostics(src)
                    .iter()
                    .all(|d| !d.1.contains("is not defined")),
                "{src}"
            );
        }
    }

    #[test]
    fn intrinsic_numeric_and_unary_operator_categories() {
        for (expr, operator) in [
            ("1+2.0", "+"),
            ("1<2.0", "<"),
            ("1.0&2.0", "&"),
            ("1&&2", "&&"),
            ("1.0<<2", "<<"),
            ("1>>2.0", ">>"),
            ("1.0|2", "|"),
            ("!1.0", "!"),
            ("!'a'", "!"),
            ("-true", "-"),
            ("-'a'", "-"),
        ] {
            let src = format!("fn f(){{let x={expr};}}");
            let findings = diagnostics(&src);
            assert_eq!(findings.len(), 1, "{src}: {findings:?}");
            let ((a, b), message) = &findings[0];
            assert_eq!(&src[*a as usize..*b as usize], operator);
            assert!(message.contains("is not defined"));
        }
        for expr in [
            "1+2", "1.0+2.0", "1<<2", "1>>2", "1&2", "1.0<2.0", "!true", "!1", "-1", "-1.0",
            "!foo", "-some()", "1u8+2u8", "(1+2.0)",
        ] {
            let src = format!("fn f(){{let x={expr};}}");
            assert!(
                diagnostics(&src)
                    .iter()
                    .all(|d| !d.1.contains("is not defined")),
                "{src}"
            );
        }
    }

    #[test]
    fn exact_numeric_suffixes_and_plain_strings() {
        for (expr, operator) in [
            ("1u8+2u16", "+"),
            ("1i32-2u32", "-"),
            ("1f32<2f64", "<"),
            ("1u8==2u16", "=="),
            ("true+1u8", "+"),
            ("1f32+2", "+"),
            ("\"a\"+\"b\"", "+"),
            ("true+\"a\"", "+"),
            ("!1f32", "!"),
            ("!\"a\"", "!"),
        ] {
            let src = format!("fn f(){{let x={expr};}}");
            let d = diagnostics(&src);
            assert_eq!(d.len(), 1, "{src}: {d:?}");
            let ((a, b), m) = &d[0];
            assert_eq!(&src[*a as usize..*b as usize], operator);
            assert!(m.starts_with("Operator"));
        }
        for expr in [
            "1u8+2",
            "1u8<<2u16",
            "1u8>>2i64",
            "1f32+2.0",
            "1u8==2u8",
            "\"a\"<\"b\"",
            "\"a\"==\"b\"",
            "1u8+2u8",
            "(\"a\".to_string())+\"b\"",
            "true+256u8",
        ] {
            let src = format!("fn f(){{let x={expr};}}");
            assert!(
                diagnostics(&src)
                    .iter()
                    .all(|d| !d.1.starts_with("Operator")),
                "{src}"
            );
        }
    }

    #[test]
    fn valid_or_uncertain_operator_contexts() {
        for src in [
            "fn f(){let x=true&false;}",
            "fn f(){let x=true|false;}",
            "fn f(){let x=true^false;}",
            "fn f(){let x=true&&false;}",
            "fn f(){let x=true||false;}",
            "fn f(){let x='a'<'b';}",
            "fn f(){let x='a'=='b';}",
            "fn f(){let x=1+2;}",
            "fn f(){let x=1u8<<2;}",
            "fn f(){let x=1.5*2.;}",
            "fn f(){let x=(true as u8)+1;}",
            "fn f(){let x=(('a') as u32)+1;}",
            "struct X;impl std::ops::Add<bool> for X{type Output=bool;fn add(self,r:bool)->bool{r}}fn f(){let x=X+true;}",
            "fn f(){let x=some(true+1);}",
            "fn f(){let x=true+1+2;}",
            "fn f(){let x=true+foo;}",
            "fn f(){let x=&true+1;}",
            "fn f(){let x=(true+1);}",
            "fn f(){let x=true+-1;}",
            "macro_rules! m{()=>{true+1}}fn f(){let x=m!();}",
        ] {
            assert!(diagnostics(src).iter().all(|d| !d.1.contains("is not defined")), "{src}");
        }
    }
}
