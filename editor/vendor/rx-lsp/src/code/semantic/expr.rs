//! Bounded category inference over primitive literals, proven local bindings
//! and tightly constrained local Rust calls.
//!
//! No unknown names or calls, user-defined operators, casts, short-circuit unions, or
//! constant evaluation: if we cannot prove a result category, return None.
//! Integer ranges, numeric overflow and exact numeric suffix types are not
//! checked here. The caller still checks the whole expression boundary.

use super::{
    base_prefix, binding_reference, closing, literal, numeric_core, op, rust_generics,
    rust_local_call, Expression, Literal,
};
use crate::{
    code::model::{File, Tk},
    scan::Lang,
};

const MAX_TOKENS: usize = 128;
const MAX_DEPTH: usize = 24;

pub(super) fn infer(file: &File, src: &str, start: usize) -> Option<Expression> {
    let parser = Parser {
        file,
        src,
        limit: start.saturating_add(MAX_TOKENS).min(file.tokens.len()),
    };
    parser.expression(start, 1, 0)
}

struct Parser<'a> {
    file: &'a File,
    src: &'a str,
    limit: usize,
}

#[derive(Clone, Copy)]
struct Binary {
    precedence: u8,
    comparison: bool,
}

// Deliberately omit bitwise/shift/power/nullish/assignment/cast operators.
// Rust groups comparisons at one precedence level, unlike Java/C#/TS.
fn binary(lang: Lang, operator: &str) -> Option<Binary> {
    let comparison = matches!(
        operator,
        "==" | "!=" | "===" | "!==" | "<" | "<=" | ">" | ">="
    );
    let precedence = match operator {
        "||" => 1,
        "&&" => 2,
        "===" | "!==" if !matches!(lang, Lang::JS | Lang::Jsx) => return None,
        "==" | "!=" | "===" | "!==" => 3,
        "<" | "<=" | ">" | ">=" => {
            if lang == Lang::Rust {
                3
            } else {
                4
            }
        }
        "+" | "-" => 5,
        "*" | "/" | "%" => 6,
        _ => return None,
    };
    Some(Binary {
        precedence,
        comparison,
    })
}

impl Parser<'_> {
    fn operator(&self, i: usize) -> Option<&str> {
        let t = self.file.tokens.get(i)?;
        (i < self.limit && t.kind == Tk::Op).then(|| self.file.text(self.src, i))
    }

    fn expression(&self, start: usize, min_precedence: u8, depth: usize) -> Option<Expression> {
        if depth >= MAX_DEPTH {
            return None;
        }
        let mut lhs = self.prefix(start, depth)?;
        let mut compared = false;
        while let Some(operator) = self.operator(lhs.next) {
            let Some(binary) = binary(self.file.lang, operator) else {
                break;
            };
            if binary.precedence < min_precedence {
                break;
            }
            // Rust disallows chained comparisons without parentheses.
            if self.file.lang == Lang::Rust && binary.comparison && compared {
                return None;
            }
            compared |= binary.comparison;
            let rhs = self.expression(lhs.next + 1, binary.precedence + 1, depth + 1)?;
            // In Rust and C# a broad numeric family does not establish
            // compatibility of distinct explicitly suffixed subtypes. A C#
            // string concatenation is the exception: its result category is
            // known independently of the numeric operand's exact subtype.
            if matches!(self.file.lang, Lang::Rust | Lang::CSharp)
                && !(self.file.lang == Lang::CSharp
                    && operator == "+"
                    && (lhs.kind == Literal::String || rhs.kind == Literal::String))
                && (lhs.kind.numeric() && !lhs.exact_ops || rhs.kind.numeric() && !rhs.exact_ops)
            {
                return None;
            }
            let kind = binary_result(self.file.lang, operator, lhs.kind, rhs.kind)?;
            lhs = Expression {
                kind,
                at: (lhs.at.0, rhs.at.1),
                next: rhs.next,
                compound: true,
                exact_ops: true,
            };
        }
        Some(lhs)
    }

    fn prefix(&self, start: usize, depth: usize) -> Option<Expression> {
        if depth >= MAX_DEPTH || start >= self.limit {
            return None;
        }
        if op(self.file, self.src, start, "(") {
            let close = closing(self.file, self.src, start, "(", ")")?;
            if close >= self.limit {
                return None;
            }
            let inner = self.expression(start + 1, 1, depth + 1)?;
            if inner.next != close {
                return None;
            }
            return Some(Expression {
                kind: inner.kind,
                at: (self.file.tokens[start].start, self.file.tokens[close].end),
                next: close + 1,
                compound: true,
                exact_ops: inner.exact_ops,
            });
        }
        let operator = self.operator(start);
        if let Some(operator) = operator.filter(|s| matches!(*s, "+" | "-" | "!" | "~")) {
            // Preserve the existing literal diagnostic for a signed numeric
            // spelling, but still decline a unary form disallowed by dialect.
            if matches!(operator, "+" | "-") {
                if let Some((kind, at, next)) = literal(self.file, self.src, start) {
                    if next <= self.limit {
                        unary_result(self.file.lang, operator, kind)?;
                        return Some(Expression {
                            kind,
                            at,
                            next,
                            compound: false,
                            exact_ops: self.numeric_proof(kind, next),
                        });
                    }
                }
            }
            let inner = self.prefix(start + 1, depth + 1)?;
            if matches!(self.file.lang, Lang::Rust | Lang::CSharp)
                && inner.kind.numeric()
                && !inner.exact_ops
                && matches!(operator, "+" | "-")
            {
                return None;
            }
            return Some(Expression {
                kind: unary_result(self.file.lang, operator, inner.kind)?,
                at: (self.file.tokens[start].start, inner.at.1),
                next: inner.next,
                compound: true,
                exact_ops: inner.exact_ops,
            });
        }
        if let Some(call) = rust_local_call(self.file, self.src, start) {
            return (call.next <= self.limit).then_some(call);
        }
        if let Some(call) = rust_generics::inferred(self.file, self.src, start) {
            return (call.next <= self.limit).then_some(call);
        }
        if let Some(reference) = binding_reference(self.file, self.src, start) {
            return Some(reference);
        }
        let (kind, at, next) = literal(self.file, self.src, start)?;
        if next > self.limit {
            return None;
        }
        Some(Expression {
            kind,
            at,
            next,
            compound: false,
            exact_ops: self.numeric_proof(kind, next),
        })
    }

    /// Closed Rust suffixless numeric operands can unify within their
    /// family; explicit suffix mixes are left to the real type checker.
    /// C# suffixless integral literals above Int32 may have distinct native
    /// types. Only the Int32-range prefix is used for compound promotions.
    fn numeric_proof(&self, kind: Literal, next: usize) -> bool {
        if !kind.numeric() || !matches!(self.file.lang, Lang::Rust | Lang::CSharp) {
            return true;
        }
        let spelling = self.file.text(self.src, next - 1);
        if numeric_core(spelling, true) != Some(kind) {
            return false;
        }
        if self.file.lang == Lang::Rust {
            return true;
        }
        if kind == Literal::Float {
            return spelling.len() <= 64
                && spelling
                    .replace('_', "")
                    .parse::<f64>()
                    .is_ok_and(f64::is_finite);
        }
        let (digits, base) = base_prefix(spelling).unwrap_or((spelling, 10));
        digits
            .chars()
            .filter(|&c| c != '_')
            .try_fold(0u32, |n, c| {
                n.checked_mul(base)?.checked_add(c.to_digit(base)?)
            })
            .is_some_and(|n| n <= i32::MAX as u32)
    }
}

fn ordinary_number(k: Literal) -> bool {
    matches!(k, Literal::Integer | Literal::Float | Literal::Number)
}

fn managed_numeric(k: Literal) -> bool {
    ordinary_number(k) || k == Literal::Character
}

fn managed_arithmetic(a: Literal, b: Literal) -> Option<Literal> {
    if !managed_numeric(a) || !managed_numeric(b) {
        return None;
    }
    Some(if a == Literal::Float || b == Literal::Float {
        Literal::Float
    } else {
        // Java/C# promote character literals in arithmetic.
        Literal::Integer
    })
}

fn unary_result(lang: Lang, operator: &str, inner: Literal) -> Option<Literal> {
    use Literal::*;
    Some(match lang {
        Lang::Rust => match (operator, inner) {
            ("!", Boolean) => Boolean,
            ("!", Integer) => Integer,
            ("-", Integer | Float) => inner,
            _ => return None,
        },
        Lang::Java | Lang::CSharp => match (operator, inner) {
            ("!", Boolean) => Boolean,
            ("+" | "-", Integer | Float) => inner,
            ("+" | "-", Character) | ("~", Character | Integer) => Integer,
            _ => return None,
        },
        Lang::JS | Lang::Jsx => match operator {
            "!" => Boolean, // all of our closed primitive values have truthiness
            "+" | "-" | "~" if ordinary_number(inner) => Number,
            "-" | "~" if inner == BigInt => BigInt,
            _ => return None,
        },
        _ => return None,
    })
}

fn binary_result(lang: Lang, operator: &str, a: Literal, b: Literal) -> Option<Literal> {
    use Literal::*;
    let arithmetic = matches!(operator, "+" | "-" | "*" | "/" | "%");
    let equality = matches!(operator, "==" | "!=" | "===" | "!==");
    let ordering = matches!(operator, "<" | "<=" | ">" | ">=");
    let logical = matches!(operator, "&&" | "||");
    Some(match lang {
        Lang::Rust => {
            if arithmetic && a == b && matches!(a, Integer | Float) {
                a
            } else if ((equality || ordering)
                && a == b
                && matches!(a, Integer | Float | Boolean | Character | String))
                || (logical && a == Boolean && b == Boolean)
            {
                Boolean
            } else {
                return None;
            }
        }
        Lang::Java | Lang::CSharp => {
            if operator == "+" && (a == String || b == String) {
                // String concatenation of these primitive literals is
                // permitted; do not infer arbitrary object conversions.
                String
            } else if arithmetic {
                managed_arithmetic(a, b)?
            } else if (equality
                && (managed_numeric(a) && managed_numeric(b)
                    || a == b && matches!(a, Boolean | String)))
                || (ordering && managed_numeric(a) && managed_numeric(b))
                || (logical && a == Boolean && b == Boolean)
            {
                Boolean
            } else {
                return None;
            }
        }
        Lang::JS | Lang::Jsx => {
            if operator == "+" && (a == String || b == String) {
                String
            } else if arithmetic && ordinary_number(a) && ordinary_number(b) {
                Number
            } else if arithmetic && a == BigInt && b == BigInt {
                BigInt
            } else if (equality || ordering)
                && (ordinary_number(a) && ordinary_number(b)
                    || a == b && (matches!(a, String | BigInt) || equality && a == Boolean))
            {
                Boolean
            } else if logical {
                // JS logical operators return an operand, not necessarily a
                // boolean. A heterogeneous result would need union analysis
                // or constant evaluation; decline it.
                if ordinary_number(a) && ordinary_number(b) {
                    Number
                } else if a == b && matches!(a, Boolean | String | BigInt) {
                    a
                } else {
                    return None;
                }
            } else {
                return None;
            }
        }
        _ => return None,
    })
}
