//! Definite intrinsic JavaScript/TypeScript numeric operator mismatches.
//! Restrict diagnostics to complete ordinary direct variable initializers
//! containing only decimal numeric atoms and one explicit operator.
use super::MAX_DIAGNOSTICS;
use crate::{
    code::{
        keywords,
        model::{File, Kind, ScopeKind, Span, Tk},
    },
    scan::Lang,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Numeric {
    Number,
    BigInt,
}

fn text<'a>(file: &File, src: &'a str, i: usize) -> &'a str {
    file.text(src, i)
}

fn number(file: &File, src: &str, i: usize) -> Option<Numeric> {
    if file.tokens.get(i)?.kind != Tk::Number {
        return None;
    }
    let word = text(file, src, i);
    let decimal = |value: &str| {
        !value.is_empty()
            && value.len() <= 32
            && value.bytes().all(|b| b.is_ascii_digit())
            && (value == "0" || !value.starts_with('0'))
    };
    if let Some(body) = word.strip_suffix('n') {
        return decimal(body).then_some(Numeric::BigInt);
    }
    (decimal(word)
        || word.split_once('.').is_some_and(|(a, b)| {
            decimal(a) && !b.is_empty() && b.len() <= 32 && b.bytes().all(|c| c.is_ascii_digit())
        }))
    .then_some(Numeric::Number)
}

fn name(file: &File, src: &str, i: usize) -> bool {
    let value = text(file, src, i);
    let mut bytes = value.bytes();
    file.tokens
        .get(i)
        .is_some_and(|token| token.kind == Tk::Ident)
        && value.len() <= 128
        && bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || matches!(b, b'_' | b'$'))
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$'))
        && !keywords(Lang::JS).contains(&value)
}

fn spaces_between(file: &File, src: &str, left: usize, right: usize) -> bool {
    file.tokens
        .get(left)
        .zip(file.tokens.get(right))
        .and_then(|(a, b)| src.get(a.end as usize..b.start as usize))
        .is_some_and(|gap| gap.bytes().all(|b| matches!(b, b' ' | b'\t')))
}

fn finding(file: &File, src: &str, at: usize) -> Option<(Span, String)> {
    let t = |i| text(file, src, i);
    if !matches!(t(at), "let" | "const" | "var")
        || at > 0 && !matches!(t(at - 1), "{" | ";" | "}")
        || !name(file, src, at + 1)
    {
        return None;
    }
    let variable = &file.symbols[file.declaration(at + 1)?];
    if !matches!(variable.kind, Kind::Variable | Kind::Constant)
        || variable.import.is_some()
        || variable.rename_unsafe
        || file.scope_of.get(at + 1) != Some(&variable.scope)
    {
        return None;
    }
    let scope = file.scopes.get(variable.scope as usize)?;
    if !matches!(
        scope.kind,
        ScopeKind::File | ScopeKind::Function | ScopeKind::Block
    ) {
        return None;
    }
    // An optional exact primitive TS annotation does not alter the
    // operator's intrinsic operand semantics. No generic/union/type alias.
    let equals = if t(at + 2) == ":" && matches!(t(at + 3), "number" | "bigint") {
        at + 4
    } else {
        at + 2
    };
    if t(equals) != "=" {
        return None;
    }
    let start = equals + 1;
    let first = file.tokens.get(start)?;
    let (end, span, message) = if t(start) == "+" && first.kind == Tk::Op {
        if number(file, src, start + 1)? != Numeric::BigInt {
            return None;
        }
        (
            start + 2,
            (first.start, first.end),
            "Unary '+' is not defined for a bigint literal.".to_string(),
        )
    } else {
        let left = number(file, src, start)?;
        let op = start + 1;
        let first_op = file.tokens.get(op)?;
        if first_op.kind != Tk::Op {
            return None;
        }
        // The JS lexer deliberately leaves > glyphs separate for generic
        // syntax. Combine only directly adjacent glyphs inside this exact
        // numeric initializer, not whitespace-separated comparisons.
        let mut last_op = op;
        if t(op) == ">" {
            while last_op - op < 2
                && t(last_op + 1) == ">"
                && file.tokens[last_op].end == file.tokens[last_op + 1].start
            {
                last_op += 1;
            }
        }
        let span = (first_op.start, file.tokens[last_op].end);
        let spelling = src.get(span.0 as usize..span.1 as usize)?;
        if !matches!(
            spelling,
            "+" | "-" | "*" | "/" | "%" | "**" | "<<" | ">>" | ">>>" | "&" | "|" | "^"
        ) {
            return None;
        }
        let right = number(file, src, last_op + 1)?;
        let message = if left != right {
            format!("Operator '{spelling}' cannot combine number and bigint literals.")
        } else if left == Numeric::BigInt && spelling == ">>>" {
            "Operator '>>>' is not defined for bigint literals.".to_string()
        } else {
            return None;
        };
        (last_op + 2, span, message)
    };
    // Explicit full initializer terminator, no ASI or comma/declaration
    // lists, calls, casts, assertions, conditional, chained or grouping
    // ambiguity. Gaps reject comments and all multiline expressions.
    if t(end) != ";" || !(at..end).all(|i| spaces_between(file, src, i, i + 1)) {
        return None;
    }
    Some((span, message))
}

pub(super) fn check(file: &File, src: &str, errors: &mut Vec<(Span, String)>) {
    // JSX and embedded HTML do not use this first standalone grammar.
    if file.lang != Lang::JS
        || !src
            .match_indices('n')
            .any(|(i, _)| i > 0 && src.as_bytes()[i - 1].is_ascii_digit())
        || src.contains("\\u")
    {
        return;
    }
    for (i, token) in file.tokens.iter().enumerate() {
        if errors.len() >= MAX_DIAGNOSTICS {
            break;
        }
        if token.kind == Tk::Ident {
            if let Some(problem) = finding(file, src, i) {
                errors.push(problem);
            }
        }
    }
}
