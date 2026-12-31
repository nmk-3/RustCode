//! Narrow explicit primitive type checks, including bounded category inference
//! for closed literal expressions. This is not a compiler; unknown types and
//! expressions are skipped.
use crate::{
    code::model::{File, Kind, ScopeKind, Span, Tk, NONE},
    scan::Lang,
};

#[path = "expr.rs"]
mod expr;
#[path = "immutable_bindings.rs"]
mod immutable_bindings;
#[path = "rust_generic_structs.rs"]
mod rust_generic_structs;
#[path = "rust_generics.rs"]
mod rust_generics;
#[path = "rust_literal_operators.rs"]
mod rust_literal_operators;
#[path = "rust_reference_literals.rs"]
mod rust_reference_literals;
#[path = "typescript_calls.rs"]
mod typescript_calls;

pub(super) fn typescript_return_hints(
    file: &File,
    src: &str,
) -> std::collections::HashMap<usize, &'static str> {
    typescript_calls::return_hints(file, src)
}

/// Positive literal compatibility used for *hints*, not for diagnostics.
/// No numeric overflow, suffix inference or architecture-dependent width
/// assumptions: pointer-sized integer literals must fit even 16-bit targets.
pub(super) fn rust_nominal_literal_fits(ty: &str, value: &str) -> bool {
    let max = match ty {
        "bool" => return matches!(value, "true" | "false"),
        "char" => {
            return value
                .strip_prefix('\'')
                .and_then(|s| s.strip_suffix('\''))
                .is_some_and(|s| s.chars().count() == 1);
        }
        "i8" => i8::MAX as u128,
        "i16" | "isize" => i16::MAX as u128,
        "i32" => i32::MAX as u128,
        "i64" => i64::MAX as u128,
        "i128" => i128::MAX as u128,
        "u8" => u8::MAX as u128,
        "u16" | "usize" => u16::MAX as u128,
        "u32" => u32::MAX as u128,
        "u64" => u64::MAX as u128,
        "u128" => u128::MAX,
        "f32" => return value.contains('.') && value.parse::<f32>().is_ok_and(f32::is_finite),
        "f64" => return value.contains('.') && value.parse::<f64>().is_ok_and(f64::is_finite),
        _ => return false,
    };
    value.parse::<u128>().is_ok_and(|n| n <= max)
}

const MAX_DIAGNOSTICS: usize = 20;
const MAX_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Literal {
    Boolean,
    Integer,
    Float,
    /// JavaScript compound arithmetic has the Number type regardless of
    /// whether the operands were spelled as integer or fractional literals.
    Number,
    BigInt,
    Character,
    String,
}

impl Literal {
    fn description(self) -> &'static str {
        match self {
            Self::Boolean => "boolean",
            Self::Integer => "integer",
            Self::Float => "floating-point",
            Self::Number => "number",
            Self::BigInt => "bigint",
            Self::Character => "character",
            Self::String => "string",
        }
    }

    fn numeric(self) -> bool {
        matches!(
            self,
            Self::Integer | Self::Float | Self::Number | Self::BigInt
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Expected {
    Boolean,
    Integer,
    Float,
    Number,
    BigInt,
    Character,
    String,
}

struct Annotation<'a> {
    kind: Expected,
    spelling: &'a str,
    next: usize,
}

#[derive(Clone, Copy, Debug)]
struct Expression {
    kind: Literal,
    at: Span,
    next: usize,
    compound: bool,
    // Internal proof bit for dialects whose numeric operators require more
    // than a broad literal category (e.g. Rust's explicit numeric suffixes).
    exact_ops: bool,
}

fn is(file: &File, src: &str, i: usize, value: &str) -> bool {
    file.text(src, i) == value
}

fn one_of(file: &File, src: &str, i: usize, values: &[&str]) -> bool {
    values.contains(&file.text(src, i))
}

fn op(file: &File, src: &str, i: usize, value: &str) -> bool {
    file.tokens.get(i).is_some_and(|t| t.kind == Tk::Op) && is(file, src, i, value)
}

fn closing(file: &File, src: &str, open: usize, left: &str, right: &str) -> Option<usize> {
    if !is(file, src, open, left) {
        return None;
    }
    let close = *file.mate.get(open)?;
    if close == NONE || close as usize <= open || !is(file, src, close as usize, right) {
        return None;
    }
    Some(close as usize)
}

/// Go and Swift are omitted: ordinary type names can be shadowed across
/// files, and Swift permits custom literal protocol conformances. Kotlin
/// qualified names remain parsed below, but local Kotlin diagnostics are
/// deferred until package resolution can prove the standard primitive.
fn primitive(lang: Lang, name: &str) -> Option<Expected> {
    use Expected::*;
    Some(match lang {
        Lang::Rust => match name {
            "bool" => Boolean,
            "char" => Character,
            "i8" | "i16" | "i32" | "i64" | "i128" | "isize" | "u8" | "u16" | "u32" | "u64"
            | "u128" | "usize" => Integer,
            "f32" | "f64" => Float,
            _ => return None,
        },
        Lang::Java => match name {
            "boolean" => Boolean,
            "byte" | "short" | "int" | "long" => Integer,
            "float" | "double" => Float,
            "char" => Character,
            "String" => String,
            _ => return None,
        },
        Lang::CSharp => match name {
            "bool" => Boolean,
            "sbyte" | "byte" | "short" | "ushort" | "int" | "uint" | "long" | "ulong" => Integer,
            "float" | "double" | "decimal" => Float,
            "char" => Character,
            "string" => String,
            _ => return None,
        },
        Lang::C | Lang::Cpp => match name {
            "int" | "short" | "long" | "signed" | "unsigned" => Integer,
            "float" | "double" => Float,
            "char" => Character,
            "bool" | "_Bool" => Boolean,
            _ => return None,
        },
        Lang::JS | Lang::Jsx => match name {
            "boolean" => Boolean,
            "number" => Number,
            "bigint" => BigInt,
            "string" => String,
            _ => return None,
        },
        Lang::Kotlin => match name {
            "Boolean" => Boolean,
            "Byte" | "Short" | "Int" | "Long" | "UByte" | "UShort" | "UInt" | "ULong" => Integer,
            "Float" | "Double" => Float,
            "Char" => Character,
            "String" => String,
            _ => return None,
        },
        _ => return None,
    })
}

/// Read a directly spelled type, not Symbol.ty (which loses punctuation and
/// may be inferred). Callers require the token immediately after the type.
fn annotation<'a>(file: &File, src: &'a str, start: usize) -> Option<Annotation<'a>> {
    let first = file.text(src, start);
    let mut next = start + 1;
    let kind = match file.lang {
        Lang::Rust if first == "&" && is(file, src, start + 1, "str") => {
            if file.named("str").next().is_some() {
                return None;
            }
            next = start + 2;
            Expected::String
        }
        Lang::Rust => {
            if file.named(first).next().is_some() {
                return None;
            }
            primitive(file.lang, first)?
        }
        Lang::Java
            if first == "java"
                && is(file, src, start + 1, ".")
                && is(file, src, start + 2, "lang")
                && is(file, src, start + 3, ".")
                && is(file, src, start + 4, "String") =>
        {
            next = start + 5;
            Expected::String
        }
        Lang::Kotlin => {
            if first != "kotlin"
                || !is(file, src, start + 1, ".")
                || file.named("kotlin").next().is_some()
            {
                return None;
            }
            next = start + 3;
            primitive(file.lang, file.text(src, start + 2))?
        }
        _ => primitive(file.lang, first)?,
    };
    let a = file.tokens.get(start)?.start as usize;
    let b = file.tokens.get(next - 1)?.end as usize;
    Some(Annotation {
        kind,
        spelling: src.get(a..b)?,
        next,
    })
}

fn digits(s: &str, base: u32, underscores: bool) -> bool {
    let mut any = false;
    for c in s.bytes() {
        if underscores && c == b'_' {
            continue;
        }
        if !(c as char).is_digit(base) {
            return false;
        }
        any = true;
    }
    any
}

fn base_prefix(s: &str) -> Option<(&str, u32)> {
    for (prefix, base) in [
        ("0x", 16),
        ("0X", 16),
        ("0b", 2),
        ("0B", 2),
        ("0o", 8),
        ("0O", 8),
    ] {
        if let Some(tail) = s.strip_prefix(prefix) {
            return Some((tail, base));
        }
    }
    None
}

fn numeric_core(s: &str, underscores: bool) -> Option<Literal> {
    if let Some((d, base)) = base_prefix(s) {
        return digits(d, base, underscores).then_some(Literal::Integer);
    }
    if digits(s, 10, underscores) {
        return Some(Literal::Integer);
    }
    let exp = s.find(['e', 'E']);
    let (mantissa, exponent) = exp.map_or((s, None), |i| (&s[..i], Some(&s[i + 1..])));
    if let Some(exp) = exponent {
        let exp = exp.strip_prefix(['+', '-']).unwrap_or(exp);
        if !digits(exp, 10, underscores) {
            return None;
        }
    }
    if let Some((a, b)) = mantissa.split_once('.') {
        if !digits(a, 10, underscores) || !digits(b, 10, underscores) {
            return None;
        }
    } else if exponent.is_none() || !digits(mantissa, 10, underscores) {
        return None;
    }
    Some(Literal::Float)
}

/// Numeric suffixes are recognized by dialect, never guessed. In C++ an
/// unknown suffix may be a user-defined literal returning an arbitrary type.
fn number(lang: Lang, spelling: &str) -> Option<Literal> {
    let underscores = !matches!(lang, Lang::C | Lang::Cpp);
    if let Some(k) = numeric_core(spelling, underscores) {
        return Some(k);
    }
    use Literal::*;
    let suffixes: &[(&str, Literal)] = match lang {
        Lang::Rust => &[
            ("i128", Integer),
            ("u128", Integer),
            ("isize", Integer),
            ("usize", Integer),
            ("i16", Integer),
            ("u16", Integer),
            ("i32", Integer),
            ("u32", Integer),
            ("i64", Integer),
            ("u64", Integer),
            ("i8", Integer),
            ("u8", Integer),
            ("f32", Float),
            ("f64", Float),
        ],
        Lang::Java => &[
            ("L", Integer),
            ("l", Integer),
            ("F", Float),
            ("f", Float),
            ("D", Float),
            ("d", Float),
        ],
        Lang::CSharp => &[
            ("UL", Integer),
            ("Ul", Integer),
            ("uL", Integer),
            ("ul", Integer),
            ("LU", Integer),
            ("Lu", Integer),
            ("lU", Integer),
            ("lu", Integer),
            ("U", Integer),
            ("u", Integer),
            ("L", Integer),
            ("l", Integer),
            ("F", Float),
            ("f", Float),
            ("D", Float),
            ("d", Float),
            ("M", Float),
            ("m", Float),
        ],
        Lang::C | Lang::Cpp => &[
            ("ULL", Integer),
            ("ull", Integer),
            ("UL", Integer),
            ("ul", Integer),
            ("LL", Integer),
            ("ll", Integer),
            ("U", Integer),
            ("u", Integer),
            ("L", Integer),
            ("l", Integer),
            ("F", Float),
            ("f", Float),
        ],
        Lang::JS | Lang::Jsx => &[("n", BigInt)],
        Lang::Kotlin => &[
            ("UL", Integer),
            ("uL", Integer),
            ("U", Integer),
            ("u", Integer),
            ("L", Integer),
            ("F", Float),
            ("f", Float),
        ],
        _ => &[],
    };
    suffixes.iter().find_map(|&(suffix, kind)| {
        let body = spelling.strip_suffix(suffix)?;
        let core = numeric_core(body, underscores)?;
        // Hex integer digits may themselves end in f/d; do not reinterpret
        // them as floating suffixes without a supported hex-float exponent.
        if kind == Float && base_prefix(body).is_some() {
            return None;
        }
        (kind == Float || core == Integer).then_some(kind)
    })
}

fn literal(file: &File, src: &str, start: usize) -> Option<(Literal, Span, usize)> {
    let i = start + usize::from(one_of(file, src, start, &["-", "+"]));
    let t = file.tokens.get(i)?;
    let s = file.text(src, i);
    let k = match t.kind {
        Tk::Number => number(file.lang, s)?,
        Tk::Ident if matches!(s, "true" | "false") && file.lang != Lang::C => Literal::Boolean,
        Tk::Str if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') => Literal::String,
        Tk::Str if s.len() >= 2 && s.starts_with('\'') && s.ends_with('\'') => {
            if matches!(file.lang, Lang::JS | Lang::Jsx) {
                Literal::String
            } else {
                Literal::Character
            }
        }
        // Regex, interpolated pieces, raw/prefixed literals, null, calls and
        // arbitrary names are deliberately outside these checks.
        _ => return None,
    };
    if i != start && !k.numeric() {
        return None;
    }
    Some((k, (file.tokens[start].start, t.end), i + 1))
}

fn expression(file: &File, src: &str, start: usize) -> Option<Expression> {
    if matches!(
        file.lang,
        Lang::Rust | Lang::Java | Lang::CSharp | Lang::JS | Lang::Jsx
    ) {
        expr::infer(file, src, start)
    } else {
        // No promotion/operator reasoning yet for these dialects.
        let (kind, at, next) = literal(file, src, start)?;
        Some(Expression {
            kind,
            at,
            next,
            compound: false,
            exact_ops: false,
        })
    }
}

/// Bounded flat structure of a proven generic return. Tuple elements may
/// use either of two independent primitive type slots. Fixed arrays keep
/// one element category rather than allocating by length.
#[derive(Debug)]
pub(super) enum GenericShape {
    Tuple(Vec<&'static str>),
    Array { element: &'static str, len: usize },
}

/// The caller enforces the one-time Rust file guards before asking for the
/// shape, which avoids repeated linear scans for nested structural operands.
pub(super) fn rust_generic_shape(
    file: &File,
    src: &str,
    start: usize,
) -> Option<(GenericShape, usize)> {
    rust_generics::inferred_shape(file, src, start)
}

/// Read-only exact generic result label. The caller applies the existing
/// whole-file Rust guard once and provides the strict literal-width proof.
pub(super) fn rust_exact_generic_result(
    file: &File,
    src: &str,
    start: usize,
    exact_literal: impl FnMut(usize) -> Option<&'static str>,
) -> Option<(String, usize)> {
    rust_generics::exact_result_label(file, src, start, exact_literal)
}

/// Share the bounded proof with Rust call-argument diagnostics. Callers
/// still enforce whole-file guards (including raw/non-ASCII identifier
/// conservatism) once, not recursively for each argument, and the exact
/// argument boundary.
pub(super) fn rust_argument_expression(
    file: &File,
    src: &str,
    start: usize,
) -> Option<(&'static str, usize, bool)> {
    if file.lang != Lang::Rust {
        return None;
    }
    let found = expression(file, src, start)?;
    Some((found.kind.description(), found.next, found.compound))
}

/// Same whole-file guard as the existing structural diagnostic caller.
/// Only a direct, proven scalar binding. Do not admit references or
/// compound expressions, nor infer a numeric width from a category.
pub(super) fn rust_scalar_binding(file: &File, src: &str, at: usize) -> Option<&'static str> {
    if file.lang != Lang::Rust {
        return None;
    }
    let value = binding_reference(file, src, at)?;
    if value.next != at + 1 || value.at != (file.tokens[at].start, file.tokens[at].end) {
        return None;
    }
    match value.kind {
        Literal::Boolean | Literal::Character | Literal::Integer | Literal::Float => {
            Some(value.kind.description())
        }
        _ => None,
    }
}

/// Only report conversions that are categorically invalid. Numeric narrowing,
/// overload resolution and context-dependent literal typing are left alone.
fn incompatible(lang: Lang, expected: Expected, actual: Literal) -> bool {
    use Expected as E;
    use Literal as L;
    match lang {
        Lang::C => expected == E::Float && actual == L::String,
        Lang::Cpp => {
            actual == L::String && matches!(expected, E::Integer | E::Float | E::Character)
        }
        Lang::Java | Lang::CSharp => match expected {
            E::Boolean => actual != L::Boolean,
            E::String => actual != L::String,
            E::Integer | E::Float | E::Character => {
                matches!(actual, L::String | L::Boolean | L::BigInt)
            }
            _ => false,
        },
        Lang::Rust | Lang::Kotlin => match expected {
            E::Boolean => actual != L::Boolean,
            E::String => actual != L::String,
            E::Character => actual != L::Character,
            E::Integer => actual != L::Integer,
            E::Float => !matches!(actual, L::Float | L::Integer),
            _ => false,
        },
        Lang::JS | Lang::Jsx => match expected {
            E::Boolean => actual != L::Boolean,
            E::String => actual != L::String,
            E::Number => !matches!(actual, L::Integer | L::Float | L::Number),
            E::BigInt => actual != L::BigInt,
            _ => false,
        },
        _ => false,
    }
}

/// A single directly named ordinary nonconstant numeric primitive. Reuse
/// the existing parsed binding/scope proof, then recover its exact spelling.
/// Literal constants (including Java final and C# const) may narrow through
/// assignment conversions; never classify them as ordinary typed values.
fn ordinary_numeric_binding<'a>(file: &File, src: &'a str, value: Expression) -> Option<&'a str> {
    if !matches!(file.lang, Lang::Java | Lang::CSharp) || !value.kind.numeric() || !value.compound {
        return None;
    }
    let use_token = file
        .tokens
        .binary_search_by_key(&value.at.0, |t| t.start)
        .ok()?;
    if value.next != use_token + 1 || file.tokens.get(use_token)?.end != value.at.1 {
        return None;
    }
    let checked = binding_reference(file, src, use_token)?;
    if checked.at != value.at || checked.next != value.next {
        return None;
    }
    let mut ids = file.named(file.text(src, use_token));
    let id = ids.next()?;
    if ids.next().is_some() {
        return None;
    }
    let symbol = file.symbols.get(id)?;
    let declaration = file
        .tokens
        .binary_search_by_key(&symbol.at.0, |t| t.start)
        .ok()?;
    let a = prefix_annotation(file, src, declaration)?;
    let preceding = declaration.checked_sub(2)?;
    match symbol.kind {
        Kind::Parameter if one_of(file, src, preceding, &["(", ","]) => (),
        Kind::Variable
            if one_of(file, src, preceding, &["{", ";"])
                && op(file, src, declaration + 1, "=")
                && declaration_end(file, src, declaration + 1)
                    .is_some_and(|end| end < use_token) => {}
        _ => return None,
    }
    // A true built-in numeric keyword, not a merely comparable category.
    // The shared widening table refuses aliases/native integers.
    super::managed_calls::numeric_widening(file.lang, a.spelling, a.spelling)?;
    Some(a.spelling)
}

const RUST_NUMERIC_TYPES: &[&str] = &[
    "i128", "u128", "isize", "usize", "i16", "u16", "i32", "u32", "i64", "u64", "i8", "u8", "f32",
    "f64",
];

/// Exact explicitly suffixed numeric literal or explicitly typed ordinary
/// local/parameter. Never assign a width to an unsuffixed literal, an
/// inferred binding, a cast, arbitrary operation or coercion-sensitive
/// reference. The caller has already checked Rust's whole-file guard.
fn rust_exact_numeric<'a>(file: &File, src: &'a str, value: Expression) -> Option<&'a str> {
    if file.lang != Lang::Rust || !value.kind.numeric() {
        return None;
    }
    let token = file
        .tokens
        .binary_search_by_key(&value.at.0, |t| t.start)
        .ok()?;
    if value.next != token + 1 || file.tokens.get(token)?.end != value.at.1 {
        return None;
    }
    let t = &file.tokens[token];
    if t.kind == Tk::Number && !value.compound {
        let text = file.text(src, token);
        // A bare hexadecimal integer like 0xf32 has no type suffix.
        if numeric_core(text, true).is_some() {
            return None;
        }
        return RUST_NUMERIC_TYPES.iter().copied().find(|&suffix| {
            let Some(body) = text.strip_suffix(suffix) else {
                return false;
            };
            let Some(core) = numeric_core(body, true) else {
                return false;
            };
            file.named(suffix).next().is_none()
                && number(Lang::Rust, text) == Some(value.kind)
                && if suffix.starts_with('f') {
                    base_prefix(body).is_none() && value.kind == Literal::Float
                } else {
                    core == Literal::Integer && value.kind == Literal::Integer
                }
        });
    }
    if t.kind != Tk::Ident || !value.compound {
        return None;
    }
    let checked = binding_reference(file, src, token)?;
    if checked.at != value.at || checked.next != value.next {
        return None;
    }
    let mut named = file.named(file.text(src, token));
    let id = named.next()?;
    if named.next().is_some() {
        return None;
    }
    let sym = file.symbols.get(id)?;
    let name = file
        .tokens
        .binary_search_by_key(&sym.at.0, |t| t.start)
        .ok()?;
    // Re-read an explicit source annotation; inferred locals have no ':'.
    let a = match sym.kind {
        Kind::Variable => variable_annotation(file, src, name)?,
        Kind::Parameter if is(file, src, name + 1, ":") => annotation(file, src, name + 2)?,
        _ => return None,
    };
    RUST_NUMERIC_TYPES
        .contains(&a.spelling)
        .then_some(a.spelling)
}

fn report(
    file: &File,
    src: &str,
    a: &Annotation<'_>,
    found: Expression,
    errors: &mut Vec<(Span, String)>,
    managed_numeric: bool,
) {
    if incompatible(file.lang, a.kind, found.kind) && a.spelling.len() <= 128 {
        let expected = a.spelling.split_whitespace().collect::<String>();
        let form = if found.compound {
            "expression"
        } else {
            "literal"
        };
        errors.push((
            found.at,
            format!(
                "Expected `{expected}`, found an incompatible {} {form}.",
                found.kind.description()
            ),
        ));
    } else if let Some(source) = rust_exact_numeric(file, src, found)
        .filter(|source| RUST_NUMERIC_TYPES.contains(&a.spelling) && *source != a.spelling)
    {
        errors.push((
            found.at,
            format!(
                "Expected `{}`, but `{source}` is a different numeric primitive type.",
                a.spelling
            ),
        ));
    } else if let Some(source) = managed_numeric
        .then(|| ordinary_numeric_binding(file, src, found))
        .flatten()
        .filter(|source| {
            super::managed_calls::numeric_widening(file.lang, source, a.spelling) == Some(false)
        })
    {
        errors.push((
            found.at,
            format!(
                "Expected `{}`, but `{source}` has no implicit numeric conversion to it.",
                a.spelling
            ),
        ));
    }
}

fn prefix_annotation<'a>(file: &File, src: &'a str, name: usize) -> Option<Annotation<'a>> {
    let start = name.checked_sub(1)?;
    let start = if file.lang == Lang::Java
        && name >= 5
        && is(file, src, name - 1, "String")
        && is(file, src, name - 2, ".")
        && is(file, src, name - 3, "lang")
        && is(file, src, name - 4, ".")
        && is(file, src, name - 5, "java")
    {
        name - 5
    } else {
        if start > 0 && one_of(file, src, start - 1, &[".", "::", "->"]) {
            return None;
        }
        start
    };
    let a = annotation(file, src, start)?;
    (a.next == name).then_some(a)
}

fn variable_annotation<'a>(file: &File, src: &'a str, name: usize) -> Option<Annotation<'a>> {
    match file.lang {
        Lang::Rust => {
            let mut prior = name.checked_sub(1)?;
            if is(file, src, prior, "mut") {
                prior = prior.checked_sub(1)?;
            }
            if !one_of(file, src, prior, &["let", "const", "static"])
                || !is(file, src, name + 1, ":")
            {
                return None;
            }
            annotation(file, src, name + 2)
        }
        Lang::JS | Lang::Jsx | Lang::Kotlin => {
            let prior = name.checked_sub(1)?;
            let words = if file.lang == Lang::Kotlin {
                &["val", "var"][..]
            } else {
                &["let", "const", "var"][..]
            };
            if !one_of(file, src, prior, words) || !is(file, src, name + 1, ":") {
                return None;
            }
            annotation(file, src, name + 2)
        }
        Lang::Java | Lang::CSharp | Lang::C | Lang::Cpp => {
            let mut a = prefix_annotation(file, src, name)?;
            a.next = name + 1;
            Some(a)
        }
        _ => None,
    }
}

/// Go inserts a semicolon at a line break after a literal, and permits
/// omission before a closing brace. Rust always requires the literal's
/// semicolon in the statement forms checked here.
fn inferred_statement_end(file: &File, src: &str, next: usize) -> Option<usize> {
    if op(file, src, next, ";") {
        return Some(next + 1);
    }
    if file.lang != Lang::Go {
        return None;
    }
    if op(file, src, next, "}") {
        return Some(next);
    }
    let end = file.tokens.get(next.checked_sub(1)?)?.end as usize;
    let start = file.tokens.get(next)?.start as usize;
    src.get(end..start)
        .is_some_and(|gap| gap.contains('\n'))
        .then_some(next)
}

/// Only a closed literal with a known primitive category determines these
/// inferred locals. Rust references/strings have contextual coercions, and
/// Go true/false can be shadowed. Managed `var` can name a user type (C#)
/// or depend on language version (Java), so those contexts remain unknown.
fn inferred_local(file: &File, src: &str, name: usize) -> Option<(Literal, usize)> {
    let prior = name.checked_sub(1)?;
    let start = match file.lang {
        Lang::Rust => {
            let prior = if is(file, src, prior, "mut") {
                prior.checked_sub(1)?
            } else {
                prior
            };
            if !is(file, src, prior, "let") || !op(file, src, name + 1, "=") {
                return None;
            }
            name + 2
        }
        Lang::Go => {
            let var = is(file, src, prior, "var") && op(file, src, name + 1, "=");
            let short = op(file, src, name + 1, ":=");
            let begin = if var {
                prior
            } else if short {
                name
            } else {
                return None;
            };
            if begin == 0 || !one_of(file, src, begin - 1, &["{", ";"]) {
                return None;
            }
            name + 2
        }
        _ => return None,
    };
    let (kind, _, end) = literal(file, src, start)?;
    let end = inferred_statement_end(file, src, end)?;
    if match file.lang {
        Lang::Rust => !matches!(
            kind,
            Literal::Boolean | Literal::Character | Literal::Integer | Literal::Float
        ),
        Lang::Go => !matches!(
            kind,
            Literal::Character | Literal::String | Literal::Integer | Literal::Float
        ),
        _ => true,
    } {
        return None;
    }
    Some((kind, end))
}

/// Check only immediate assignment of a literal to the same uniquely named
/// inferred local binding. No control-flow scanning, narrowing or type width
/// claims. Go untyped numeric/rune constants can convert between categories.
fn check_inferred_assignment(
    file: &File,
    src: &str,
    name: usize,
    id: usize,
    errors: &mut Vec<(Span, String)>,
) {
    let s = &file.symbols[id];
    if s.kind != Kind::Variable
        || s.rename_unsafe
        || s.import.is_some()
        || file.scope_of.get(name).copied() != Some(s.scope)
        || !file
            .scopes
            .get(s.scope as usize)
            .is_some_and(|scope| matches!(scope.kind, ScopeKind::Function | ScopeKind::Block))
        || file.rename_incomplete
        || file.rename_member_incomplete
    {
        return;
    }
    let mut names = file.named(&s.name);
    if names.next() != Some(id) || names.next().is_some() {
        return;
    }
    let Some((kind, end)) = inferred_local(file, src, name) else {
        return;
    };
    let i = end;
    let Some(t) = file.tokens.get(i) else {
        return;
    };
    if t.kind != Tk::Ident
        || !is(file, src, i, &s.name)
        || t.start < s.from
        || file.scope_of.get(i).copied() != Some(s.scope)
        || file.declaration(i).is_some()
        || file.roles.contains_key(&(i as u32))
        || file.aliased.contains_key(&(i as u32))
        || !op(file, src, i + 1, "=")
    {
        return;
    }
    let Some((actual, at, next)) = literal(file, src, i + 2) else {
        return;
    };
    if inferred_statement_end(file, src, next).is_none() {
        return;
    }
    let bad = match file.lang {
        Lang::Rust => kind != actual && !(kind.numeric() && actual.numeric()),
        Lang::Go => matches!(
            (kind, actual),
            (
                Literal::String,
                Literal::Integer | Literal::Float | Literal::Character
            ) | (
                Literal::Integer | Literal::Float | Literal::Character,
                Literal::String
            )
        ),
        _ => false,
    };
    if bad {
        errors.push((
            at,
            format!(
                "Inferred {} binding cannot accept {} {} literal.",
                kind.description(),
                if actual == Literal::Integer {
                    "an"
                } else {
                    "a"
                },
                actual.description()
            ),
        ));
    }
}

/// Resolve only one exact, directly annotated binding in the same parsed
/// local scope. A name lookup costs constant expected time, and locating
/// the declaration token takes logarithmic time. No scope-tree or file scans.
/// TypeScript flow narrowing (including never) and the other dialects are
/// intentionally not inferred through names yet.
fn binding_reference(file: &File, src: &str, i: usize) -> Option<Expression> {
    use Expected as E;
    use Literal as L;
    if !matches!(file.lang, Lang::Rust | Lang::Java | Lang::CSharp)
        || file.rename_incomplete
        || file.rename_member_incomplete
    {
        return None;
    }
    let t = file.tokens.get(i)?;
    if t.kind != Tk::Ident
        || file.declaration(i).is_some()
        || file.roles.contains_key(&(i as u32))
        || file.aliased.contains_key(&(i as u32))
    {
        return None;
    }
    let mut named = file.named(file.text(src, i));
    let id = named.next()?;
    if named.next().is_some() {
        return None;
    }
    let s = &file.symbols[id];
    if s.rename_unsafe
        || s.import.is_some()
        || s.at.0 >= t.start
        || s.from > t.start
        || file.scope_of.get(i).copied() != Some(s.scope)
        || !matches!(
            file.scopes.get(s.scope as usize)?.kind,
            ScopeKind::Function | ScopeKind::Block
        )
    {
        return None;
    }
    let name = file
        .tokens
        .binary_search_by_key(&s.at.0, |token| token.start)
        .ok()?;
    if file.declaration(name) != Some(id) {
        return None;
    }
    if file.lang == Lang::Rust
        && s.kind == Kind::Variable
        && file.scope_of.get(name).copied() == Some(s.scope)
    {
        if let Some((kind, _)) = inferred_local(file, src, name) {
            return Some(Expression {
                kind,
                at: (t.start, t.end),
                next: i + 1,
                compound: true,
                exact_ops: !kind.numeric(),
            });
        }
    }
    let a = match s.kind {
        Kind::Variable | Kind::Constant => {
            let a = variable_annotation(file, src, name)?;
            if file.scope_of.get(name).copied() != Some(s.scope)
                || !one_of(file, src, a.next, &["=", ";"])
            {
                return None;
            }
            if file.lang == Lang::Rust {
                let prior = name.checked_sub(1)?;
                let prior = if is(file, src, prior, "mut") {
                    prior.checked_sub(1)?
                } else {
                    prior
                };
                if !is(file, src, prior, "let") {
                    return None;
                }
            }
            a
        }
        Kind::Parameter => {
            let a = if file.lang == Lang::Rust {
                let prior = name.checked_sub(1)?;
                let prior = if is(file, src, prior, "mut") {
                    prior.checked_sub(1)?
                } else {
                    prior
                };
                if !one_of(file, src, prior, &["(", ","]) || !is(file, src, name + 1, ":") {
                    return None;
                }
                annotation(file, src, name + 2)?
            } else {
                let mut a = prefix_annotation(file, src, name)?;
                // Require a plain primitive parameter (no ref, varargs,
                // attributes, array dimensions or other modifiers).
                let start = name.checked_sub(if a.spelling == "java.lang.String" {
                    5
                } else {
                    1
                })?;
                if !one_of(file, src, start.checked_sub(1)?, &["(", ","]) {
                    return None;
                }
                a.next = name + 1;
                a
            };
            if !one_of(file, src, a.next, &[",", ")"]) {
                return None;
            }
            a
        }
        _ => return None,
    };
    // Java String can name an unrelated user type, even in another file.
    if file.lang == Lang::Java && a.kind == E::String && a.spelling != "java.lang.String" {
        return None;
    }
    let kind = match a.kind {
        E::Boolean => L::Boolean,
        E::Integer => L::Integer,
        E::Float => L::Float,
        E::Character => L::Character,
        E::String => L::String,
        E::Number | E::BigInt => return None,
    };
    Some(Expression {
        kind,
        at: (t.start, t.end),
        next: i + 1,
        compound: true,
        // Rust/C# numeric operations may require exact primitive widths
        // and promotions. A category by itself cannot prove those.
        exact_ops: !kind.numeric() || file.lang == Lang::Java,
    })
}

/// Direct known bool binding for the bounded match checker. Its caller
/// enforces Rust whole-file guards once, just as the other expression users.
pub(super) fn rust_bool_binding(file: &File, src: &str, i: usize) -> bool {
    file.lang == Lang::Rust
        && binding_reference(file, src, i).is_some_and(|e| e.kind == Literal::Boolean)
}

/// Resolve an unqualified direct call to one exact ordinary root Rust free
/// function declaration. The callers separately validate signature and arity.
fn proven_rust_free_fn(file: &File, src: &str, i: usize) -> Option<usize> {
    if file.lang != Lang::Rust || file.rename_incomplete || file.rename_member_incomplete {
        return None;
    }
    let t = file.tokens.get(i)?;
    if t.kind != Tk::Ident
        || file.declaration(i).is_some()
        || file.roles.contains_key(&(i as u32))
        || file.aliased.contains_key(&(i as u32))
        || !op(file, src, i + 1, "(")
        || i.checked_sub(1)
            .is_some_and(|prior| one_of(file, src, prior, &[".", "::", "->"]))
        || closing(file, src, i + 1, "(", ")").is_none()
    {
        return None;
    }
    let mut named = file.named(file.text(src, i));
    let id = named.next()?;
    if named.next().is_some() {
        return None;
    }
    let s = &file.symbols[id];
    if s.kind != Kind::Function
        || s.import.is_some()
        || s.rename_unsafe
        || s.scope != 0
        || file.scopes.get(s.scope as usize)?.kind != ScopeKind::File
    {
        return None;
    }
    // Do not assume a child module or associated item sees root functions.
    let scope = *file.scope_of.get(i)?;
    let mut walk = scope;
    let mut remaining = 32;
    while walk != s.scope {
        if remaining == 0 {
            return None;
        }
        remaining -= 1;
        let current = file.scopes.get(walk as usize)?;
        if !matches!(current.kind, ScopeKind::Function | ScopeKind::Block) {
            return None;
        }
        walk = current.parent;
    }
    if scope == s.scope || file.lookup(file.text(src, i), scope, t.start, |_| true) != Some(id) {
        return None;
    }
    let name = file
        .tokens
        .binary_search_by_key(&s.at.0, |token| token.start)
        .ok()?;
    if file.declaration(name) != Some(id) || !is(file, src, name.checked_sub(1)?, "fn") {
        return None;
    }
    let fn_token = name - 1;
    let start = if fn_token > 0 && is(file, src, fn_token - 1, "pub") {
        fn_token - 1
    } else {
        fn_token
    };
    if start != 0 && !one_of(file, src, start - 1, &["}", ";"]) {
        return None;
    }
    Some(name)
}

/// Infer a return category only from a uniquely named ordinary zero-argument
/// Rust free function in this file. Unknown signatures remain outside proof.
fn rust_local_call_annotation<'a>(file: &File, src: &'a str, i: usize) -> Option<Annotation<'a>> {
    if file.lang != Lang::Rust || closing(file, src, i + 1, "(", ")") != Some(i + 2) {
        return None;
    }
    let name = proven_rust_free_fn(file, src, i)?;
    if closing(file, src, name + 1, "(", ")") != Some(name + 2) || !op(file, src, name + 3, "->") {
        return None;
    }
    let a = annotation(file, src, name + 4)?;
    closing(file, src, a.next, "{", "}")?;
    Some(a)
}

/// Exact return spelling for the caller's inlay-hint proof. The caller
/// must establish rust_type_guards once per buffer before any lookups;
/// this helper never scans all source tokens for each call.
pub(super) fn rust_exact_zero_arg_return_type(
    file: &File,
    src: &str,
    i: usize,
) -> Option<&'static str> {
    let a = rust_local_call_annotation(file, src, i)?;
    Some(match a.spelling {
        "bool" => "bool",
        "char" => "char",
        "i8" => "i8",
        "i16" => "i16",
        "i32" => "i32",
        "i64" => "i64",
        "i128" => "i128",
        "isize" => "isize",
        "u8" => "u8",
        "u16" => "u16",
        "u32" => "u32",
        "u64" => "u64",
        "u128" => "u128",
        "usize" => "usize",
        "f32" => "f32",
        "f64" => "f64",
        _ => return None,
    })
}

fn rust_local_call(file: &File, src: &str, i: usize) -> Option<Expression> {
    let t = file.tokens.get(i)?;
    let a = rust_local_call_annotation(file, src, i)?;
    let kind = match a.kind {
        Expected::Boolean => Literal::Boolean,
        Expected::Integer => Literal::Integer,
        Expected::Float => Literal::Float,
        Expected::Character => Literal::Character,
        // References (including &str) and other return shapes are deferred.
        _ => return None,
    };
    Some(Expression {
        kind,
        at: (t.start, file.tokens[i + 2].end),
        next: i + 3,
        compound: true,
        exact_ops: !kind.numeric(),
    })
}

fn variable_end(file: &File, src: &str, next: usize) -> bool {
    if op(file, src, next, ";") {
        return true;
    }
    if !matches!(file.lang, Lang::JS | Lang::Jsx | Lang::Kotlin) {
        return false;
    }
    let Some(t) = file.tokens.get(next) else {
        return true;
    };
    if op(file, src, next, "}") {
        return true;
    }
    // ASI/newline syntax: only a clearly separate statement, not arbitrary
    // newline (operator/member access can continue on a later line).
    let end = file.tokens[next - 1].end as usize;
    src.get(end..t.start as usize)
        .is_some_and(|s| s.contains(['\r', '\n']))
        && one_of(
            file,
            src,
            next,
            &["let", "const", "var", "val", "return", "function", "fun"],
        )
}

/// End of a single, explicitly terminated declarator. An initializer may be
/// absent, a direct literal, a simple named value, or a direct call with
/// matched parentheses. Do not scan arbitrarily for a semicolon: in ASI
/// languages that can skip over a shadowing declaration.
fn declaration_end(file: &File, src: &str, after_type: usize) -> Option<usize> {
    if op(file, src, after_type, ";") {
        return Some(after_type);
    }
    if !op(file, src, after_type, "=") {
        return None;
    }
    let start = after_type + 1;
    if let Some(found) = expression(file, src, start) {
        if op(file, src, found.next, ";") {
            return Some(found.next);
        }
    }
    if file.tokens.get(start)?.kind != Tk::Ident {
        return None;
    }
    if op(file, src, start + 1, ";") {
        return Some(start + 1);
    }
    let end = closing(file, src, start + 1, "(", ")")? + 1;
    // Keeping this grammar small avoids interpreting a multi-variable
    // declaration, nested assignment, cast or compound expression as one
    // known declarator.
    op(file, src, end, ";").then_some(end)
}

/// Diagnose only a chain of direct, adjacent assignment statements following
/// an explicit primitive annotation. Both parsed declaration identity and
/// lexical scope are verified; a same-spelled symbol elsewhere, member role,
/// inferred type, unknown expression or rebinding ends the proof.
fn check_adjacent_assignments(
    file: &File,
    src: &str,
    decl: usize,
    id: usize,
    a: &Annotation<'_>,
    errors: &mut Vec<(Span, String)>,
    managed_numeric: bool,
) {
    let s = &file.symbols[id];
    let Some(scope) = file.scopes.get(s.scope as usize) else {
        return;
    };
    let local = matches!(scope.kind, ScopeKind::Function | ScopeKind::Block)
        || (scope.kind == ScopeKind::File
            && matches!(file.lang, Lang::JS | Lang::Jsx)
            && decl.checked_sub(1).is_some_and(|i| is(file, src, i, "let")));
    if !local
        || s.kind != Kind::Variable
        || s.rename_unsafe
        || file.scope_of.get(decl).copied() != Some(s.scope)
    {
        return;
    }
    let mut named = file.named(&s.name);
    if named.next() != Some(id) || named.next().is_some() {
        return;
    }
    let Some(end) = declaration_end(file, src, a.next) else {
        return;
    };
    let mut i = end + 1;
    while errors.len() < MAX_DIAGNOSTICS {
        let Some(target) = file.tokens.get(i) else {
            break;
        };
        if target.kind != Tk::Ident
            || !is(file, src, i, &s.name)
            || file.scope_of.get(i).copied() != Some(s.scope)
            || target.start < s.from
            || file.declaration(i).is_some()
            || file.roles.contains_key(&(i as u32))
            || file
                .aliased
                .get(&(i as u32))
                .is_some_and(|&other| other as usize != id)
            || !op(file, src, i + 1, "=")
        {
            break;
        }
        let Some(found) = expression(file, src, i + 2) else {
            break;
        };
        let next = found.next;
        if !variable_end(file, src, next) {
            break;
        }
        report(file, src, a, found, errors, managed_numeric);
        if !op(file, src, next, ";") {
            break;
        }
        i = next + 1;
    }
}

fn function_annotation<'a>(
    file: &File,
    src: &'a str,
    name: usize,
    params_end: usize,
) -> Option<Annotation<'a>> {
    let next = params_end + 1;
    match file.lang {
        Lang::Rust if is(file, src, next, "->") => annotation(file, src, next + 1),
        Lang::JS | Lang::Jsx | Lang::Kotlin if is(file, src, next, ":") => {
            annotation(file, src, next + 1)
        }
        Lang::Java | Lang::CSharp | Lang::C | Lang::Cpp => {
            let mut a = prefix_annotation(file, src, name)?;
            a.next = next;
            Some(a)
        }
        _ => None,
    }
}

/// Check direct returns in the function's own statement list plus simple
/// expression bodies. Nested delimiter groups are intentionally skipped,
/// including lambdas, closures, nested functions, and conditional bodies.
fn check_function(
    file: &File,
    src: &str,
    name: usize,
    errors: &mut Vec<(Span, String)>,
    managed_numeric: bool,
) {
    let Some(params_end) = closing(file, src, name + 1, "(", ")") else {
        return;
    };
    let Some(a) = function_annotation(file, src, name, params_end) else {
        return;
    };
    let body = a.next;
    if (file.lang == Lang::CSharp && op(file, src, body, "=>"))
        || (file.lang == Lang::Kotlin && op(file, src, body, "="))
    {
        if let Some(found) = expression(file, src, body + 1) {
            if variable_end(file, src, found.next) {
                report(file, src, &a, found, errors, managed_numeric);
            }
        }
        return;
    }
    let Some(end) = closing(file, src, body, "{", "}") else {
        return;
    };
    if file.lang == Lang::Rust {
        if let Some(found) = expression(file, src, body + 1) {
            if found.next == end {
                report(file, src, &a, found, errors, managed_numeric);
                return;
            }
        }
    }
    let mut i = body + 1;
    let mut remaining = 2048;
    while i < end && remaining > 0 && errors.len() < MAX_DIAGNOSTICS {
        remaining -= 1;
        if file.tokens[i].kind == Tk::Op {
            // Jump matched nested groups, so a return in a lambda or
            // argument expression is never attributed to this function.
            let right = match file.text(src, i) {
                "(" => ")",
                "[" => "]",
                "{" => "}",
                _ => "",
            };
            if !right.is_empty() {
                let Some(close) = closing(file, src, i, file.text(src, i), right) else {
                    break;
                };
                if close >= end {
                    break;
                }
                i = close + 1;
                continue;
            }
        }
        if file.tokens[i].kind == Tk::Ident
            && is(file, src, i, "return")
            && (i == body + 1 || op(file, src, i - 1, ";"))
        {
            let start = i + 1;
            if let Some(found) = expression(file, src, start) {
                let next = found.next;
                let valid_end = (next < end && op(file, src, next, ";"))
                    || (next == end
                        && matches!(file.lang, Lang::Rust | Lang::JS | Lang::Jsx | Lang::Kotlin));
                let lo = file.tokens[i].end as usize;
                let hi = file.tokens[start].start as usize;
                // JS restricted return production: newline after return
                // inserts a semicolon. The following literal is unrelated.
                let same_line = !matches!(file.lang, Lang::JS | Lang::Jsx)
                    || src
                        .get(lo..hi)
                        .is_some_and(|s| !s.contains(['\r', '\n', '\u{2028}', '\u{2029}']));
                if valid_end && same_line {
                    report(file, src, &a, found, errors, managed_numeric);
                    i = next;
                    continue;
                }
            }
        }
        i += 1;
    }
}

/// Pure diagnostics only. Existing parser errors, edit safety and index
/// completeness remain separate and unchanged.
/// Whole-buffer proof precondition shared with the exact call-type hints.
/// Raw identifier spellings, Unicode aliases, attributes, macros and imports
/// may change a primitive or callable identity. Do not infer through them.
pub(super) fn rust_type_guards(file: &File, src: &str) -> bool {
    file.lang == Lang::Rust
        && !file.tokens.iter().enumerate().any(|(i, t)| {
            let s = file.text(src, i);
            (t.kind == Tk::Ident && (!s.is_ascii() || s.starts_with("r#")))
                || t.kind != Tk::Str
                    && (matches!(s, "#" | "use" | "macro_rules" | "macro" | "extern")
                        || s == "!"
                            && i > 0
                            && file.tokens[i - 1].kind == Tk::Ident
                            && one_of(file, src, i + 1, &["(", "[", "{"]))
        })
}

#[cfg(test)]
pub(super) fn check(file: &File, src: &str, errors: &mut Vec<(Span, String)>) {
    check_with_rust_guard(file, src, errors, rust_type_guards(file, src));
}

/// The caller computed the identical pure Rust token guard for this exact
/// immutable buffer once. Other language checks ignore this flag.
pub(super) fn check_with_rust_guard(
    file: &File,
    src: &str,
    errors: &mut Vec<(Span, String)>,
    rust_guard: bool,
) {
    let lang = file.lang;
    if src.len() > MAX_BYTES
        || !file.errors.is_empty()
        || !matches!(
            lang,
            Lang::Rust
                | Lang::Java
                | Lang::CSharp
                | Lang::C
                | Lang::Cpp
                | Lang::JS
                | Lang::Jsx
                | Lang::Go
        )
    {
        return;
    }
    // Kotlin qualified names can resolve to external same-package types
    // rather than standard primitives. Without complete package resolution
    // this local checker deliberately emits no Kotlin typed diagnostics.
    // Cannot know the active preprocessor branch or macro expansion. Even a
    // directive preceded by a comment can be active. Raw marker detection
    // deliberately also suppresses harmless comments and literals: this is
    // a conservative partial checker, not a preprocessor.
    if matches!(lang, Lang::C | Lang::Cpp | Lang::CSharp)
        && (src.contains('#') || src.contains("%:") || src.contains("??="))
    {
        return;
    }
    // Java processes Unicode escapes before lexical analysis (including in
    // comments). We do not run that preprocessing stage.
    if lang == Lang::Java && src.contains("\\u") {
        return;
    }
    if lang == Lang::Rust && !rust_guard {
        return;
    }
    // Compute the managed escape guard once, not at every numeric value.
    let managed_numeric =
        matches!(lang, Lang::Java | Lang::CSharp) && !src.contains("\\u") && !src.contains("\\U");
    for (i, t) in file.tokens.iter().enumerate() {
        if errors.len() >= MAX_DIAGNOSTICS {
            break;
        }
        if t.kind != Tk::Ident {
            continue;
        }
        if lang == Lang::Rust {
            if let Some(problem) = rust_generics::diagnostic(file, src, i) {
                errors.push(problem);
                if errors.len() >= MAX_DIAGNOSTICS {
                    break;
                }
            }
        }
        let Some(id) = file.declaration(i) else {
            continue;
        };
        match file.symbols[id].kind {
            Kind::Variable | Kind::Constant | Kind::Field => {
                let Some(a) = variable_annotation(file, src, i) else {
                    check_inferred_assignment(file, src, i, id, errors);
                    continue;
                };
                if op(file, src, a.next, "=") {
                    if let Some(found) = expression(file, src, a.next + 1) {
                        if variable_end(file, src, found.next) {
                            report(file, src, &a, found, errors, managed_numeric);
                        }
                    }
                }
                check_adjacent_assignments(file, src, i, id, &a, errors, managed_numeric);
            }
            Kind::Function | Kind::Method => check_function(file, src, i, errors, managed_numeric),
            _ => {}
        }
    }
    if lang == Lang::Rust && errors.len() < MAX_DIAGNOSTICS {
        rust_reference_literals::check(file, src, errors);
        rust_literal_operators::check(file, src, errors);
        rust_generic_structs::check(file, src, errors);
    }
    if matches!(lang, Lang::JS | Lang::Jsx) && errors.len() < MAX_DIAGNOSTICS {
        typescript_calls::check(file, src, errors);
    }
    if matches!(lang, Lang::Rust | Lang::JS | Lang::Jsx) && errors.len() < MAX_DIAGNOSTICS {
        immutable_bindings::check(file, src, errors);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diagnostics(lang: Lang, src: &str) -> Vec<(Span, String)> {
        let f = crate::code::analyze(lang, src).unwrap();
        let mut out = Vec::new();
        check(&f, src, &mut out);
        out
    }

    fn bad(lang: Lang, src: &str, spelling: &str) {
        let got = diagnostics(lang, src);
        assert_eq!(got.len(), 1, "{src:?}: {got:?}");
        let (a, b) = got[0].0;
        assert_eq!(&src[a as usize..b as usize], spelling);
        assert!(got[0].1.contains("incompatible"));
    }

    fn good(lang: Lang, src: &str) {
        let got = diagnostics(lang, src);
        assert!(got.is_empty(), "{src:?}: {got:?}");
    }

    fn bad_expr(lang: Lang, src: &str, spelling: &str, category: &str) {
        let got = diagnostics(lang, src);
        assert_eq!(got.len(), 1, "{src:?}: {got:?}");
        let (a, b) = got[0].0;
        assert_eq!(&src[a as usize..b as usize], spelling);
        assert!(
            got[0]
                .1
                .ends_with(&format!("incompatible {category} expression.")),
            "{src:?}: {got:?}"
        );
    }

    #[test]
    fn shared_rust_guard_matches_previous_structural_predicate() {
        for src in [
            "",
            "fn f(){let x=1;}",
            "fn f(){let x:bool=1;}",
            "fn f(){let a: (u8,bool)=(1,2);}",
            "// use macro_rules extern # r#i32 日本語\nfn f(){let a:i32=true;}",
            "fn f(){let a=\"use macro_rules extern # r#i32 日本語\";}",
            "fn f(){let 日本語=1;}",
            "fn f(){let r#type=1;}",
            "use foo::bar; fn f(){let a:i32=true;}",
            "extern crate foo; fn f(){}",
            "#[allow(dead_code)]fn f(){}",
            "fn f(){m!();}",
            "fn f(){m![];}",
            "fn f(){m!{};}",
            "macro_rules! m{()=>{1}}",
            "fn f(){let v=!true;}",
            "fn f(){let v=1!=2;}",
            "fn f()->(i32,){(true,)}",
        ] {
            let f = crate::code::analyze(Lang::Rust, src).unwrap();
            // The exact pre-Stage26 Rust structural checker's guard.
            let old = !f.tokens.iter().enumerate().any(|(i, t)| {
                let s = f.text(src, i);
                (t.kind == Tk::Ident && (!s.is_ascii() || s.starts_with("r#")))
                    || t.kind != Tk::Str
                        && (matches!(s, "#" | "use" | "macro_rules" | "macro" | "extern")
                            || s == "!"
                                && i > 0
                                && f.tokens[i - 1].kind == Tk::Ident
                                && matches!(f.text(src, i + 1), "(" | "[" | "{"))
            });
            assert_eq!(rust_type_guards(&f, src), old, "{src}");
            let mut a = vec![];
            let mut b = vec![];
            check(&f, src, &mut a);
            check_with_rust_guard(&f, src, &mut b, old);
            assert_eq!(a, b, "{src}");
        }
    }

    #[test]
    fn presence_filters_keep_exact_diagnostics_with_marker_decoys() {
        for (lang, src, marker) in [
            (
                Lang::Rust,
                "fn f(){let x:&bool=&1;}",
                "incompatible integer literal",
            ),
            (Lang::Rust, "fn f(){let x=true+1;}", "is not defined"),
            (
                Lang::Rust,
                "fn f(){let x=1;x=2;}",
                "Cannot reassign immutable",
            ),
            (Lang::JS, "function f(a:number){} f(true);", "expects"),
        ] {
            let f = crate::code::analyze(lang, src).unwrap();
            let mut before = vec![];
            check(&f, src, &mut before);
            assert_eq!(before.len(), 1, "{src}: {before:?}");
            assert!(before[0].1.contains(marker));
            // Words in comments are allowed to cause extra work, never
            // suppress an actual finding or alter its original byte range.
            let decorated = format!("{src} // let : & true false ' function 日本語");
            let f = crate::code::analyze(lang, &decorated).unwrap();
            let mut after = vec![];
            check(&f, &decorated, &mut after);
            assert_eq!(before, after, "{decorated}");
        }
        for (lang, src) in [
            (Lang::Rust, ""),
            (Lang::Rust, "// let : & true false ' fn 日本語"),
            (Lang::Rust, "const N:i32=1;"),
            (Lang::Rust, "fn f(){let value=12;let a=34;}"),
            (Lang::Rust, "fn f(){let s=\"let : & true false ' fn\";}"),
            (Lang::JS, "let x=1;"),
            (Lang::JS, "let x='function f(a:number){} f(true);';"),
            (Lang::JS, "// function f(a:number){} f(true);"),
        ] {
            let f = crate::code::analyze(lang, src).unwrap();
            let mut errors = vec![];
            check(&f, src, &mut errors);
            assert!(errors.is_empty(), "{src}: {errors:?}");
        }
    }

    #[test]
    fn proven_primitive_expression_categories() {
        bad_expr(
            Lang::Rust,
            "fn f(){ let x: bool = 1 + 2 * 3; }",
            "1 + 2 * 3",
            "integer",
        );
        bad_expr(
            Lang::Rust,
            "fn f(){ let x: i32 = !(true && false); }",
            "!(true && false)",
            "boolean",
        );
        bad_expr(
            Lang::Rust,
            "fn f(){ let x: bool = -(1.5 + 2.0); }",
            "-(1.5 + 2.0)",
            "floating-point",
        );
        bad_expr(
            Lang::Rust,
            "fn f(){ let mut x: i32 = 1 + 2; x = (1 < 2); }",
            "(1 < 2)",
            "boolean",
        );
        bad_expr(
            Lang::Rust,
            "fn f()->i32{ let other = 1; return 2 < 3; }",
            "2 < 3",
            "boolean",
        );
        bad_expr(Lang::JS, "const x: number = 2 < 3;", "2 < 3", "boolean");
        bad_expr(Lang::JS, "const x: string = 1 + 2;", "1 + 2", "number");
        bad_expr(Lang::JS, "const x: boolean = 'x' + 1;", "'x' + 1", "string");
        bad_expr(Lang::JS, "const x: number = 1n + 2n;", "1n + 2n", "bigint");
        bad_expr(Lang::JS, "const x: bigint = 1 + 2;", "1 + 2", "number");
        bad_expr(
            Lang::JS,
            "function f(): number { return !('x'); }",
            "!('x')",
            "boolean",
        );
        bad_expr(
            Lang::Java,
            "class C { boolean x = \"a\" + 2; }",
            "\"a\" + 2",
            "string",
        );
        bad_expr(
            Lang::Java,
            "class C { int x = (1 < 2) && true; }",
            "(1 < 2) && true",
            "boolean",
        );
        bad_expr(
            Lang::Java,
            "class C { String x = 'a' + 'b'; }",
            "'a' + 'b'",
            "integer",
        );
        bad_expr(
            Lang::CSharp,
            "class C { bool x = 1 + 2; }",
            "1 + 2",
            "integer",
        );
        bad_expr(
            Lang::CSharp,
            "class C { string F() => ~(1 + 2); }",
            "~(1 + 2)",
            "integer",
        );
        bad_expr(
            Lang::CSharp,
            "class C { void F() { int x = 1; x = (2 > 1); } }",
            "(2 > 1)",
            "boolean",
        );
    }

    #[test]
    fn expression_checks_preserve_valid_conversions_and_unknowns() {
        good(
            Lang::Rust,
            "fn f(){ let b: bool = !(true); let n:i32=(1+2)*3; let s: bool = 1u8 == 1u8; }",
        );
        good(Lang::Rust, "fn f(){ let x:i32 = (1u8 + 2u8) as i32; }");
        good(Lang::Rust, "fn f(){ let x:bool = left + right; }");
        let mixed = "fn f(){ let x:bool = 1i8 + 2u8; }";
        let findings = diagnostics(Lang::Rust, mixed);
        assert_eq!(findings.len(), 1, "{findings:?}");
        let ((start, end), message) = &findings[0];
        assert_eq!(&mixed[*start as usize..*end as usize], "+");
        assert_eq!(message, "Operator '+' cannot combine explicitly different primitive numeric types 'i8' and 'u8'.");
        good(Lang::Rust, "fn f(){ let x:i8 = 1i8 + 2; }");
        good(
            Lang::Rust,
            "macro_rules! m { () => { let x:i32 = !(true); } }",
        );
        good(
            Lang::Java,
            "class C { byte x=1+2; char y='a'+1; double d=1+2.0; String s=1+'a'+\"x\"; }",
        );
        good(
            Lang::Java,
            "class C { String s=true+\"x\"; boolean b=1<2 && !(false); }",
        );
        good(Lang::Java, "class C { String s = \"\\u0061\" + 'b'; }");
        good(
            Lang::CSharp,
            "class C { byte x=1+2; char y=(char)(1+2); decimal d=1+2; string s=1+'a'+\"x\"; }",
        );
        good(Lang::CSharp, "class C { long n=1L+2; decimal d=1m+2m; }");
        good(
            Lang::CSharp,
            "class C { bool b=1<2 && !false; string s=\"x\"+1m; }",
        );
        good(Lang::CSharp, "class C { bool b=1m+2f; }"); // unknown subtype mix
        good(
            Lang::JS,
            "let s:string='a'+1; let n:number=1&&2; let b:boolean=!1; const u:number|string=1||'x';",
        );
        good(Lang::JS, "let x:number=1\n +2;");
        good(Lang::JS, "let x:string=('x' as any)+1;");
        good(Lang::JS, "let x:number=1n+2n as any;");
        good(Lang::JS, "let x:string=1||'x';"); // unknown heterogeneous operand result
        good(Lang::JS, "let x:boolean=1+call();"); // unknown operand
        good(Lang::JS, "function f():number{return\u{2028}(1<2);}");
        good(Lang::Cpp, "int x = 1 + 2;"); // other dialects remain direct-only
        good(Lang::Kotlin, "val x: kotlin.Int = 1 + 2");
    }

    #[test]
    fn compound_analysis_declines_depth_or_token_budget_exhaustion() {
        let nested = "(".repeat(48) + "1" + &")".repeat(48);
        good(Lang::JS, &format!("const x:boolean={nested};"));
        let wide = "1+".repeat(100) + "1";
        good(Lang::JS, &format!("const x:boolean={wide};"));
        // Unknown operator combinations do not get diagnosed from their
        // recognized prefix alone.
        good(Lang::JS, "const x:boolean=1 ** 2;");
        good(Lang::Rust, "fn f(){ let x:bool=1 << 2; }");
    }

    #[test]
    fn explicit_literal_initializers() {
        bad(Lang::Rust, "fn f() { let x: bool = 1; }", "1");
        bad(Lang::Rust, "fn f() { let x: i32 = \"語\"; }", "\"語\"");
        bad(Lang::Rust, "fn f() { let x: &str = -1; }", "-1");
        bad(Lang::Java, "class C { boolean x = 1; }", "1");
        bad(Lang::Java, "class C { int x = false; }", "false");
        bad(Lang::Java, "class C { java.lang.String x = 1; }", "1");
        bad(Lang::CSharp, "class C { bool x = 1; }", "1");
        bad(Lang::CSharp, "class C { string x = true; }", "true");
        bad(Lang::JS, "const x: number = 'a';", "'a'");
        bad(Lang::JS, "const x: bigint = 1;", "1");
        bad(Lang::JS, "const x: boolean = 0n;", "0n");
        bad(Lang::JS, "let x: number = \"bad\"\nlet y = 1", "\"bad\"");
        bad(Lang::Cpp, "int x = \"str\";", "\"str\"");
        bad(Lang::C, "double x = \"str\";", "\"str\"");
        good(Lang::Kotlin, "val x: kotlin.Int = \"bad\"");
    }

    #[test]
    fn complete_one_literal_returns() {
        bad(Lang::Rust, "fn f() -> bool { 1 }", "1");
        bad(Lang::Rust, "fn f() -> i32 { return true; }", "true");
        bad(Lang::Java, "class C { boolean f() { return 1; } }", "1");
        bad(
            Lang::CSharp,
            "class C { string F() { return true; } }",
            "true",
        );
        bad(
            Lang::JS,
            "function f(): number { return \"bad\"; }",
            "\"bad\"",
        );
        bad(Lang::Cpp, "int f() { return \"bad\"; }", "\"bad\"");
        good(Lang::JS, "function f(): number { return\n'not returned'; }");
        good(
            Lang::JS,
            "function f(): number { return\u{2028}'not returned'; }",
        );
        good(
            Lang::JS,
            "function f(): number { return\u{2029}'not returned'; }",
        );
    }

    #[test]
    fn adjacent_direct_assignments_have_a_proven_binding() {
        bad(Lang::Rust, "fn f(){ let mut x: bool = false; x = 1; }", "1");
        bad(Lang::Rust, "fn f(){ let x: bool; x = 1; }", "1");
        bad(
            Lang::Rust,
            "fn f(){ let mut x: bool = predicate(); x = 1; }",
            "1",
        );
        bad(
            Lang::Java,
            "class C { void f(){ boolean x = false; x = 1; } }",
            "1",
        );
        bad(Lang::CSharp, "class C { void F(){ bool x; x = 1; } }", "1");
        bad(Lang::JS, "let x: number = 1; x = 'bad';", "'bad'");
        bad(
            Lang::JS,
            "function f(){ let x: number = get(); x = 2; x = 'bad'; }",
            "'bad'",
        );
        bad(Lang::Cpp, "void f(){ int x = 1; x = \"bad\"; }", "\"bad\"");
        bad(Lang::C, "void f(){ double x = 1; x = \"bad\"; }", "\"bad\"");
        good(
            Lang::Kotlin,
            "fun f(){ var x: kotlin.Boolean = false; x = 1; }",
        );
    }

    #[test]
    fn assignment_diagnostics_do_not_cross_rebinding_or_members() {
        good(Lang::Rust, "fn f(){ let mut x: bool = false; x = true; }");
        good(
            Lang::Rust,
            "fn f(){ let mut x: bool = false; let mut x = 1; x = 2; }",
        );
        good(
            Lang::Rust,
            "fn f(){ let mut x: bool = false; { let mut x = \"a\"; x = \"b\"; } x = true; }",
        );
        good(
            Lang::Rust,
            "fn f(){ let mut x: bool = false; x = predicate(); }",
        );
        good(
            Lang::Rust,
            "fn f(){ let mut x: bool = false; let g = |mut x: i32| { x = 2; }; }",
        );
        good(
            Lang::Java,
            "class C { String x; void f(){ int x = 1; this.x = \"field\"; } }",
        );
        good(Lang::CSharp, "class C { void F(){ int x = 1; x = 2; } }");
        good(Lang::JS, "let x: string | number = 1; x = 'allowed';");
        good(Lang::JS, "let x: number = 1; x = '2'.length;");
        good(Lang::JS, "let x: number = 1; x += 2;");
        good(
            Lang::JS,
            "function f(){ let x: number = 1; { let x: string = ''; x = 'allowed'; } x = 2; }",
        );
        good(
            Lang::JS,
            "let x: number = 1\n{ let x: string = ''; x = 'local'; }",
        );
        good(
            Lang::Cpp,
            "void f(){ int x = 1; { const char* x = \"a\"; x = \"b\"; } }",
        );
        good(
            Lang::Kotlin,
            "fun f(){ var x: kotlin.Boolean = false; x = true; }",
        );
    }

    #[test]
    fn direct_returns_in_nontrivial_functions_and_expression_bodies() {
        bad(Lang::Rust, "fn f() -> bool { let x = 1; return 1; }", "1");
        bad(
            Lang::Java,
            "class C { boolean f(){ int x = 0; return 1; } }",
            "1",
        );
        bad(
            Lang::CSharp,
            "class C { bool F(){ int x = 0; return 1; } }",
            "1",
        );
        bad(Lang::CSharp, "class C { bool F() => 1; }", "1");
        bad(
            Lang::JS,
            "function f(): number { const x = 1; return 'bad'; }",
            "'bad'",
        );
        bad(
            Lang::Cpp,
            "int f(){ int x = 0; return \"bad\"; }",
            "\"bad\"",
        );
        good(Lang::Kotlin, "fun f(): kotlin.Boolean = 1");
        good(
            Lang::Rust,
            "fn f() -> bool { let g = || { return 1; }; return true; }",
        );
        good(
            Lang::JS,
            "function f(): number { const g = () => { return 's'; }; return 1; }",
        );
        good(
            Lang::JS,
            "function f(): number { const x = 1; return\n'not returned'; }",
        );
        good(
            Lang::Java,
            "class C { int f(){ Runnable g = () -> { return; }; return 1; } }",
        );
        good(
            Lang::CSharp,
            "class C { string F(){ var g = () => { return 1; }; return \"\"; } }",
        );
    }

    #[test]
    fn valid_coercions_and_unknown_contexts_are_not_guessed() {
        good(
            Lang::Rust,
            "fn f() { let x: i8 = -128; let y: &str = \"語\"; }",
        );
        good(
            Lang::Rust,
            "fn f() { let x: i32 = \"1\".parse().unwrap(); }",
        );
        good(Lang::Rust, "type bool = i32; fn f() { let x: bool = 1; }");
        good(
            Lang::Rust,
            "type r#i32 = &'static str; fn f() { let x: i32 = \"x\"; }",
        );
        good(Lang::Rust, "use other::bool; fn f() { let x: bool = 1; }");
        good(Lang::Rust, "macro_rules! m { () => { let x: bool = 1; } }");
        good(Lang::Rust, "m! { let x: bool = 1; }");
        good(Lang::Rust, "#[rewrites_types] fn f() { let x: bool = 1; }");
        good(Lang::Rust, "fn f(){ let x: u8 = b'a'; }");
        good(
            Lang::Java,
            "class C { byte x = 42; char c = 65; double d = 1; }",
        );
        good(
            Lang::CSharp,
            "class C { int x = 'a'; decimal d = 1; string s = null; }",
        );
        good(Lang::Cpp, "int x = true; bool b = \"str\"; int c = 'a';");
        good(Lang::Cpp, "int x = 1_custom; int y = \"text\"_custom;");
        good(Lang::Cpp, "#define int T\nint x = \"valid via macro\";");
        good(
            Lang::Cpp,
            "/*leading comment*/ #define int T\nint x = \"valid via macro\";",
        );
        good(
            Lang::Cpp,
            "/*leading comment*/ %:define int T\nint x = \"valid via macro\";",
        );
        good(
            Lang::Cpp,
            "wchar_t x = \"conversion under non-native wchar_t mode\";",
        );
        good(Lang::CSharp, "#if TEST\nbool x = 1;\n#endif");
        good(
            Lang::JS,
            "let x = 'a'; let y: number | string = 'a'; let z: bigint = 0x10n;",
        );
        good(Lang::JS, "let x: number = \"5\"\n.length;");
        good(Lang::JS, "let x: string = 1 + 'a';");
        good(Lang::JS, "let x: number = 1; let y: string = 'a';");
        good(Lang::Kotlin, "typealias Int = String\nval x: Int = \"ok\"");
        // A separate file can define a different root kotlin namespace/type.
        good(Lang::Kotlin, "package example\nval x: kotlin.Int = \"ok\"");
        good(Lang::Go, "package p\ntype int = string\nvar x int = \"ok\"");
        good(Lang::Swift, "typealias Int = String\nlet x: Int = \"ok\"");
    }

    #[test]
    fn proven_local_binding_categories() {
        bad_expr(
            Lang::Rust,
            "fn f(){ let x: i32 = 1; let y: bool = x; }",
            "x",
            "integer",
        );
        bad_expr(
            Lang::Rust,
            "fn f(x: bool) -> i32 { return x; }",
            "x",
            "boolean",
        );
        bad_expr(
            Lang::Rust,
            "fn f(x: bool){ let y: i32 = !x; }",
            "!x",
            "boolean",
        );
        bad_expr(
            Lang::Rust,
            "fn f(x: bool){ let mut y: i32 = 1; y = x; }",
            "x",
            "boolean",
        );
        bad_expr(
            Lang::Java,
            "class C { boolean f(int x) { return x + 1; } }",
            "x + 1",
            "integer",
        );
        bad_expr(
            Lang::Java,
            "class C { void f(){ boolean x = true; int y = x; } }",
            "x",
            "boolean",
        );
        bad_expr(
            Lang::CSharp,
            "class C { int F(bool x) { return x; } }",
            "x",
            "boolean",
        );
        bad_expr(
            Lang::CSharp,
            "class C { void F(){ bool x = true; int y = !x; } }",
            "!x",
            "boolean",
        );
    }

    #[test]
    fn exact_nonconstant_managed_numeric_binding_conversion() {
        for lang in [Lang::Java, Lang::CSharp] {
            for (from, to) in [
                ("int", "byte"),
                ("long", "int"),
                ("double", "float"),
                ("short", "char"),
            ] {
                for src in [
                    format!("class C{{{to} f({from} n){{return n;}}}}"),
                    format!("class C{{void f({from} n){{{to} value=n;}}}}"),
                    format!("class C{{void f(){{{from} n=1;{to} value=n;}}}}"),
                    format!(
                        "class C{{void f({from} n){{{to} value={};value=n;}}}}",
                        if to == "char" { "'a'" } else { "1" }
                    ),
                ] {
                    let got = diagnostics(lang, &src);
                    assert_eq!(got.len(), 1, "{lang:?} {src}: {got:?}");
                    let ((a, b), message) = &got[0];
                    assert_eq!(&src[*a as usize..*b as usize], "n");
                    assert!(
                        message.contains("no implicit numeric conversion"),
                        "{message}"
                    );
                }
            }
            for src in [
                "class C{long f(int n){return n;}}",
                "class C{void f(byte n){short value=n;}}",
                "class C{void f(){char n='x';int value=n;}}",
                "class C{void f(int n){byte value=(byte)n;}}",
                "class C{void f(int n){byte value=unknown(n);}}",
                "class C{void f(){int n=1;{byte n=1; byte value=n;}}}",
            ] {
                good(lang, src);
            }
        }
        good(Lang::Java, "class C{byte f(){final int n=1;return n;}}");
        good(Lang::CSharp, "class C{byte f(){const int n=1;return n;}}");
        good(Lang::CSharp, "class C{void f(dynamic n){byte b=n;}}");
        good(Lang::CSharp, "class C{void f(ref int n){byte b=(byte)n;}}");
        good(Lang::CSharp, "class C{void f(char c){ushort n=c;}}");
    }

    #[test]
    fn uncertain_binding_references_are_not_guessed() {
        good(
            Lang::Rust,
            "fn f(){ let x: i32 = 1; let x: bool = true; let y: bool = x; }",
        );
        good(
            Lang::Rust,
            "fn f(){ let x: i32 = 1; { let x: bool = true; let y: bool = x; } }",
        );
        good(
            Lang::Rust,
            "fn f(){ let x: i32 = 1; let y: bool = (x == 1); }",
        );
        good(Lang::Rust, "fn f(x: i32){ let y: bool = x != 0; }");
        good(Lang::Rust, "fn f(ref x: i32) { let y: &i32 = x; }");
        good(
            Lang::Rust,
            "fn f(){ let x: i32 = 1; let y: bool = x as i32 == 0; }",
        );
        good(
            Lang::Rust,
            "fn f(){ let x: i32 = 1; let y: bool = unknown(x); }",
        );
        good(
            Lang::Java,
            "class C { int x; void f(boolean x){ boolean y = x; } }",
        );
        good(Lang::Java, "class C { double f(int x) { return x; } }");
        good(Lang::Java, "class C { int f(char x) { return x + 1; } }");
        good(Lang::CSharp, "class C { long F(int x) { return x; } }");
        good(Lang::CSharp, "class C { int F(char x) { return x; } }");
        good(
            Lang::JS,
            "function f(x: number): string { if (typeof x === 'string') { return x; } return ''; }",
        );
    }

    #[test]
    fn inferred_primitive_local_assignments() {
        for (lang, src, span) in [
            (Lang::Rust, "fn f(){ let mut x = 1; x = true; }", "true"),
            (Lang::Rust, "fn f(){ let mut x = false; x = 1; }", "1"),
            (
                Lang::Go,
                "package p\nfunc f(){ var x = 1; x = \"s\"; }",
                "\"s\"",
            ),
            (Lang::Go, "package p\nfunc f(){ x := \"s\"; x = 1; }", "1"),
            (
                Lang::Go,
                "package p\nfunc f(){\n x := \"s\"\n x = 1\n}",
                "1",
            ),
        ] {
            let got = diagnostics(lang, src);
            assert_eq!(got.len(), 1, "{src}: {got:?}");
            let (a, b) = got[0].0;
            assert_eq!(&src[a as usize..b as usize], span);
            assert!(got[0].1.starts_with("Inferred "));
        }
        bad_expr(
            Lang::Rust,
            "fn f(){ let x = 1; let y: bool = x; }",
            "x",
            "integer",
        );
        bad_expr(
            Lang::Rust,
            "fn f(){ let x = true; let y: i32 = !x; }",
            "!x",
            "boolean",
        );
        good(Lang::Rust, "fn f(){ let mut x = 1; x = 2u64; }");
        good(
            Lang::Rust,
            "fn f(){ let x = 1; let x = true; let y: bool = x; }",
        );
        good(Lang::Rust, "fn f(){ let x = 1; let y: bool = x == 0; }");
        good(Lang::Rust, "fn f(){ let x = \"s\"; let y: &str = x; }");
        good(Lang::Go, "package p\nfunc f(){ x := 1; x = 2.0; }");
        good(
            Lang::Go,
            "package p\nfunc f(){ true := 1; x := true; x = 2; }",
        );
        good(
            Lang::Go,
            "package p\nfunc f(){ x := 1; { x := \"s\"; x = \"t\"; } }",
        );
        good(
            Lang::Go,
            "package p\nfunc f(){ x := 1; x, y := 2, 3; _ = y; }",
        );
        good(Lang::CSharp, "class var { public static implicit operator var(int n) => new var(); public static implicit operator var(bool b) => new var(); } class C { void F(){ var x = 1; x = true; } }");
    }

    #[test]
    fn exact_local_rust_call_return_categories() {
        bad_expr(
            Lang::Rust,
            "fn n()->i32{1} fn f(){let b:bool=n();}",
            "n()",
            "integer",
        );
        bad_expr(
            Lang::Rust,
            "fn flag()->bool{true} fn f()->i32{return flag();}",
            "flag()",
            "boolean",
        );
        bad_expr(
            Lang::Rust,
            "fn flag()->bool{true} fn f(){let mut x:i32=1; x=flag();}",
            "flag()",
            "boolean",
        );
        bad_expr(
            Lang::Rust,
            "fn flag()->bool{true} fn f(){let x:i32=!flag();}",
            "!flag()",
            "boolean",
        );
        bad_expr(
            Lang::Rust,
            "fn f(){let b:bool=n();} pub fn n()->i32{1}",
            "n()",
            "integer",
        );
        good(Lang::Rust, "fn n()->i32{1} fn f(){let x:i32=n();}");
        good(Lang::Rust, "fn n()->i32{1} fn f(){let x:bool=n()==1;}");
        good(
            Lang::Rust,
            "fn n()->i32{1} fn f(){let n=||true; let x:bool=n();}",
        );
        good(
            Lang::Rust,
            "fn n<T>()->i32{1} fn f(){let x:i32=n::<bool>();}",
        );
        good(
            Lang::Rust,
            "async fn n()->i32{1} async fn f(){let x:i32=n().await;}",
        );
        good(Lang::Rust, "fn n()->i32{1} mod m{fn f(){let x:bool=n();}}"); // unresolved, not guessed
        good(Lang::Rust, "fn n()->i32{1} fn f(){let x:bool=other::n();}");
        good(Lang::Rust, "fn n()->i32{1} fn f(){let x:bool=unknown();}");
        good(Lang::Rust, "fn n(x:i32)->i32{x} fn f(){let x:i32=n(1);}");
        good(Lang::Rust, "fn n()->i32{1} fn f(){let x:i32=n() as i32;}");
        good(
            Lang::Rust,
            "fn n()->&'static str{\"x\"} fn f(){let x:&str=n();}",
        );
    }

    #[test]
    fn exact_return_hint_spelling_is_not_category_inference() {
        for (src, want) in [
            ("fn n()->u64{1} fn f(){let x=n();}", Some("u64")),
            ("fn n()->f32{1.0} fn f(){let x=n();}", Some("f32")),
            ("fn n()->bool{true} fn f(){let x=n();}", Some("bool")),
            ("fn n()->&'static str{\"x\"} fn f(){let x=n();}", None),
            ("async fn n()->i32{1} fn f(){let x=n();}", None),
            ("fn n<T>()->i32{1} fn f(){let x=n();}", None),
        ] {
            let file = crate::code::analyze(Lang::Rust, src).unwrap();
            let token = file
                .tokens
                .iter()
                .enumerate()
                .find_map(|(i, _)| {
                    (file.text(src, i) == "n" && file.declaration(i).is_none()).then_some(i)
                })
                .unwrap();
            assert!(rust_type_guards(&file, src));
            assert_eq!(
                rust_exact_zero_arg_return_type(&file, src, token),
                want,
                "{src}"
            );
        }
        let src = "type r#i32=&'static str; fn n()->i32{\"x\"} fn f(){let x=n();}";
        let file = crate::code::analyze(Lang::Rust, src).unwrap();
        assert!(!rust_type_guards(&file, src));
    }

    #[test]
    fn numeric_spelling_is_not_a_guess() {
        assert_eq!(number(Lang::Rust, "10_f32"), Some(Literal::Float));
        assert_eq!(number(Lang::Rust, "0xDEAD_BEEF"), Some(Literal::Integer));
        assert_eq!(number(Lang::Rust, "1e+2"), Some(Literal::Float));
        assert_eq!(number(Lang::Java, "0xff"), Some(Literal::Integer));
        assert_eq!(number(Lang::Java, "1.0f"), Some(Literal::Float));
        assert_eq!(number(Lang::JS, "0x10n"), Some(Literal::BigInt));
        assert_eq!(number(Lang::JS, "1.2n"), None);
        assert_eq!(number(Lang::Cpp, "123_custom"), None);
    }

    #[test]
    fn diagnostics_are_bounded_and_do_not_change_parser_errors() {
        let src = (0..100)
            .map(|i| format!("const x{i}: boolean = 1;\n"))
            .collect::<String>();
        let f = crate::code::analyze(Lang::JS, &src).unwrap();
        let parser_errors = f.errors.clone();
        let mut out = Vec::new();
        check(&f, &src, &mut out);
        assert!(out.len() <= MAX_DIAGNOSTICS);
        assert_eq!(f.errors, parser_errors);
    }
}
