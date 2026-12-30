//! Definite Go intrinsic literal operator errors in ordinary local
//! declarations. Go has no user-defined operator overloading, and the
//! untyped numeric and string literal categories do not depend on
//! predeclared-name spelling or package membership.
use crate::{
    code::{
        keywords,
        model::{File, Kind, ScopeKind, Span, Tk},
    },
    scan::Lang,
};

fn is(file: &File, src: &str, i: usize, word: &str) -> bool {
    file.tokens.get(i).is_some_and(|t| t.kind != Tk::Str) && file.text(src, i) == word
}

fn ident(file: &File, src: &str, i: usize) -> bool {
    let word = file.text(src, i);
    let mut bytes = word.bytes();
    file.tokens.get(i).is_some_and(|t| t.kind == Tk::Ident)
        && word != "_"
        && word.len() <= 128
        && bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !keywords(Lang::Go).contains(&word)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Literal {
    Integer,
    Float,
    String,
}

fn literal(file: &File, src: &str, i: usize) -> Option<Literal> {
    let t = file.tokens.get(i)?;
    let word = file.text(src, i);
    match t.kind {
        Tk::Number => {
            let decimal_int = |s: &str| {
                !s.is_empty()
                    && s.len() <= 18
                    && s.bytes().all(|b| b.is_ascii_digit())
                    && (s.len() == 1 || !s.starts_with('0'))
            };
            let integer = decimal_int(word);
            let plain = integer
                || word.split_once('.').is_some_and(|(a, b)| {
                    decimal_int(a)
                        && !b.is_empty()
                        && b.len() <= 18
                        && b.bytes().all(|c| c.is_ascii_digit())
                });
            (plain && word.parse::<f64>().ok()?.is_finite()).then_some(if integer {
                Literal::Integer
            } else {
                Literal::Float
            })
        }
        Tk::Str => {
            let body = word.strip_prefix('"')?.strip_suffix('"')?;
            (!body
                .chars()
                .any(|c| c.is_control() || matches!(c, '"' | '\\')))
            .then_some(Literal::String)
        }
        _ => None,
    }
}

fn newline(file: &File, src: &str, left: usize, right: usize) -> bool {
    let Some(a) = file.tokens.get(left) else {
        return false;
    };
    let Some(b) = file.tokens.get(right) else {
        return false;
    };
    src.get(a.end as usize..b.start as usize)
        .is_some_and(|gap| gap.contains('\n'))
}

fn end(file: &File, src: &str, next: usize) -> bool {
    is(file, src, next, ";") || is(file, src, next, "}") || newline(file, src, next - 1, next)
}

fn function_scope(file: &File, mut scope: u32) -> bool {
    let mut found = false;
    for _ in 0..64 {
        if scope == 0 {
            return found;
        }
        let Some(s) = file.scopes.get(scope as usize) else {
            return false;
        };
        match s.kind {
            ScopeKind::Function => found = true,
            ScopeKind::Block => {}
            _ => return false,
        }
        scope = s.parent;
    }
    false
}

fn finding(file: &File, src: &str, at: usize) -> Option<(Span, String)> {
    // Restrict to a local statement immediately following an explicit
    // statement/block delimiter, never a for/if initializer, assignment
    // to an existing binding, member or declaration list.
    let prev = at.checked_sub(1)?;
    if !is(file, src, prev, "{") && !is(file, src, prev, ";") {
        return None;
    }
    let var = is(file, src, at, "var");
    let name = at + usize::from(var);
    if !ident(file, src, name) || !is(file, src, name + 1, if var { "=" } else { ":=" }) {
        return None;
    }
    let start = name + 2;
    let token = file.tokens.get(start)?;
    let operator_word = file.text(src, start);
    let (last, span, message) =
        if token.kind == Tk::Op && matches!(operator_word, "+" | "-" | "!" | "^") {
            let operand = literal(file, src, start + 1)?;
            if !(operator_word == "!"
                || operand == Literal::String
                || operator_word == "^" && operand == Literal::Float)
                || newline(file, src, start, start + 1)
                || !end(file, src, start + 2)
            {
                return None;
            }
            let category = match operand {
                Literal::String => "string",
                Literal::Integer => "integer",
                Literal::Float => "floating-point",
            };
            (
                start + 1,
                (token.start, token.end),
                format!("Operator '{operator_word}' is not defined for a {category} literal."),
            )
        } else {
            let left = start;
            let operator = start + 1;
            let op = file.tokens.get(operator)?;
            let spelling = file.text(src, operator);
            if op.kind != Tk::Op || newline(file, src, left, operator) {
                return None;
            }
            // Only adjacent operator glyphs may combine; no whitespace or
            // comment-spanning join. Most Go operator tokens need no join.
            let (spelling, right, span) = if matches!(spelling, "<" | ">" | "&") {
                match file.tokens.get(operator + 1) {
                    Some(next)
                        if next.kind == Tk::Op
                            && op.end == next.start
                            && matches!(
                                (spelling, file.text(src, operator + 1)),
                                ("<", "<") | (">", ">") | ("&", "^")
                            ) =>
                    {
                        (
                            src.get(op.start as usize..next.end as usize)?,
                            operator + 2,
                            (op.start, next.end),
                        )
                    }
                    _ => (spelling, operator + 1, (op.start, op.end)),
                }
            } else {
                (spelling, operator + 1, (op.start, op.end))
            };
            let lhs = literal(file, src, left)?;
            let rhs = literal(file, src, right)?;
            if !end(file, src, right + 1) {
                return None;
            }
            let arithmetic = matches!(spelling, "+" | "-" | "*" | "/" | "%");
            let comparison = matches!(spelling, "==" | "!=" | "<" | "<=" | ">" | ">=");
            let bitwise = matches!(spelling, "<<" | ">>" | "&" | "|" | "^" | "&^");
            let logical = matches!(spelling, "&&" | "||");
            let message = if logical {
                format!("Operator '{spelling}' requires boolean operands.")
            } else if (arithmetic || comparison || bitwise)
                && (lhs == Literal::String) != (rhs == Literal::String)
            {
                format!("Operator '{spelling}' cannot combine numeric and string literals.")
            } else if lhs == Literal::String
                && rhs == Literal::String
                && (bitwise || arithmetic && spelling != "+")
            {
                format!("Operator '{spelling}' is not defined for string literals.")
            } else if matches!(spelling, "%" | "&" | "|" | "^" | "&^")
                && (lhs == Literal::Float || rhs == Literal::Float)
            {
                format!("Operator '{spelling}' requires integer operands.")
            } else {
                return None;
            };
            (right, span, message)
        };
    let id = file.declaration(name)?;
    let s = &file.symbols[id];
    let tok = file.tokens.get(name)?;
    if s.kind != Kind::Variable
        || s.at != (tok.start, tok.end)
        || s.full != (tok.start, file.tokens[last].end)
        || s.from != file.tokens[last].end
        || s.import.is_some()
        || s.rename_unsafe
        || !function_scope(file, s.scope)
        || file.scope_of.get(name).copied() != Some(s.scope)
        || file.roles.contains_key(&(name as u32))
        || file.aliased.contains_key(&(name as u32))
    {
        return None;
    }
    let mut names = file.named(&s.name);
    if names.next() != Some(id) || names.next().is_some() {
        return None;
    }
    Some((span, message))
}

pub(super) fn check(file: &File, src: &str, errors: &mut Vec<(Span, String)>) {
    if file.lang != Lang::Go
        || !file.errors.is_empty()
        || file.rename_incomplete
        || file.rename_member_incomplete
        || !is(file, src, 0, "package")
        || src.contains("//go:")
        || src.contains("// +build")
        || src.contains("//+build")
        || file.tokens.iter().enumerate().any(|(i, t)| {
            t.kind == Tk::Ident && (!file.text(src, i).is_ascii() || is(file, src, i, "import"))
        })
    {
        return;
    }
    for (i, t) in file.tokens.iter().enumerate() {
        if errors.len() >= super::MAX_DIAGNOSTICS {
            break;
        }
        if t.kind == Tk::Ident {
            if let Some(d) = finding(file, src, i) {
                errors.push(d);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn checks(src: &str) -> Vec<(Span, String)> {
        let f = crate::code::analyze(Lang::Go, src).unwrap();
        let mut d = vec![];
        check(&f, src, &mut d);
        d
    }
    #[test]
    fn exact_intrinsic_lit_operator() {
        for (body, op, part) in [
            ("var x=1+\"s\";", "+", "cannot combine"),
            ("x:=\"s\"-1;", "-", "cannot combine"),
            ("var x=1.5*\"s\";", "*", "cannot combine"),
            ("x:=\"a\"/\"b\";", "/", "is not defined"),
            ("var x=\"a\"%\"b\";", "%", "is not defined"),
            ("x:=1+\"s\"", "+", "cannot combine"),
        ] {
            let src = format!("package p\nfunc f(){{{body}}}");
            let d = checks(&src);
            assert_eq!(d.len(), 1, "{src}: {d:?}");
            let (a, b) = d[0].0;
            assert_eq!(&src[a as usize..b as usize], op);
            assert!(d[0].1.contains(part), "{d:?}");
        }
    }
    #[test]
    fn exact_mixed_intrinsic_comparison() {
        for op in ["==", "!=", "<", "<=", ">", ">="] {
            for (left, right) in [("1", "\"s\""), ("\"s\"", "1.5")] {
                let src = format!("package p\nfunc f(){{x:={left}{op}{right};}}");
                let d = checks(&src);
                assert_eq!(d.len(), 1, "{src}: {d:?}");
                let (a, b) = d[0].0;
                assert_eq!(&src[a as usize..b as usize], op);
                assert_eq!(
                    d[0].1,
                    format!("Operator '{op}' cannot combine numeric and string literals.")
                );
            }
            for (left, right) in [
                ("\"a\"", "\"b\""),
                ("1", "1.5"),
                ("true", "1"),
                ("'a'", "\"b\""),
                ("1", "g()"),
            ] {
                let src = format!("package p\nfunc f(){{x:={left}{op}{right};}}");
                assert!(checks(&src).is_empty(), "{src}: {:?}", checks(&src));
            }
        }
        let src = "package p\ntype string int\nfunc f(){var x=1==\"a\";}";
        assert_eq!(checks(src).len(), 1);
    }

    #[test]
    fn definite_string_unary_bitwise_shift_and_nonboolean_logical() {
        for (expression, operator) in [
            ("+\"a\"", "+"),
            ("-\"a\"", "-"),
            ("^\"a\"", "^"),
            ("!\"a\"", "!"),
            ("!1", "!"),
            ("^1.0", "^"),
            ("1.2%2", "%"),
            ("1.0&2.0", "&"),
            ("1|2.0", "|"),
            ("1&&2", "&&"),
            ("1||\"a\"", "||"),
            ("\"a\"&&\"b\"", "&&"),
            ("\"a\"<<1", "<<"),
            ("1>>\"a\"", ">>"),
            ("\"a\"&\"b\"", "&"),
            ("\"a\"&^1", "&^"),
            ("1|\"a\"", "|"),
            ("1^\"a\"", "^"),
        ] {
            let src = format!("package p\nfunc f(){{x:={expression};}}");
            let d = checks(&src);
            assert_eq!(d.len(), 1, "{src}: {d:?}");
            assert_eq!(&src[d[0].0 .0 as usize..d[0].0 .1 as usize], operator);
        }
        for expression in [
            "+1",
            "-1",
            "^1",
            "!true",
            "true&&false",
            "1<<2",
            "1&^2",
            "1^2",
            "1<<2.0",
            "1&&foo",
            "!x",
            "!g()",
            "0x10|1",
            "\"a\"+\"b\"",
            "\"a\"<\"b\"",
        ] {
            let src = format!("package p\nfunc f(){{x:={expression};}}");
            assert!(checks(&src).is_empty(), "{src}: {:?}", checks(&src));
        }
    }

    #[test]
    fn unsupported_or_valid_decline() {
        for body in [
            "x:=1+2;",
            "x:=\"a\"+\"b\";",
            "x:=true+\"a\";",
            "x:='a'+\"b\";",
            "x:=1+\"b\"+2;",
            "x:=1+g();",
            "x:=1+(\"b\");",
            "var x string=1+\"b\";",
            "x,y:=1+\"b\",2;",
            "var x=1; x=1+\"b\";",
            "x:=1; x:=1+\"b\";",
            "x:=1\n+\"b\";",
            "x:=0xA+\"b\";",
            "x:=1e3+\"b\";",
            "x:=1+`b`;",
        ] {
            let src = format!("package p\nfunc f(){{{body}}}");
            assert!(checks(&src).is_empty(), "{src}: {:?}", checks(&src));
        }
        assert!(checks("package p\nvar x=1+\"b\"").is_empty());
    }
}
