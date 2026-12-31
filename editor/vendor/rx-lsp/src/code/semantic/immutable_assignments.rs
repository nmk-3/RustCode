//! Exact immediately adjacent reassignment of an initialized ordinary
//! local Swift let, Kotlin val, Java primitive final, or C/C++/C# scalar const. No general flow/type
//! inference, property/receiver, capture, compound assignment or alias
//! resolution. A local immutable name remains immutable independent of
//! other files' overloads or the meaning of a Kotlin type spelling.
use crate::{
    code::{
        keywords,
        model::{File, Kind, ScopeKind, Span, Tk, NONE},
    },
    scan::Lang,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Literal {
    Boolean,
    Integer(u32),
    Double,
    Character,
    String,
}

fn literal(file: &File, src: &str, i: usize) -> Option<Literal> {
    let text = file.text(src, i);
    match file.tokens.get(i)?.kind {
        Tk::Ident if matches!(text, "true" | "false") => Some(Literal::Boolean),
        Tk::Number => {
            // Unsuffixed positive ordinary decimal literals, conservatively
            // limited to signed 32-bit integers; no radix/octal/width guess.
            let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
            let ordinary = |s: &str| digits(s) && (s.len() == 1 || !s.starts_with('0'));
            if ordinary(text) {
                let n = text.parse::<u32>().ok()?;
                (n <= i32::MAX as u32).then_some(Literal::Integer(n))
            } else if text
                .split_once('.')
                .is_some_and(|(a, b)| ordinary(a) && digits(b))
            {
                let n = text.parse::<f64>().ok()?;
                // Avoid overflowing/underflowing nonzero decimal values.
                (n.is_finite() && (n != 0.0 || text.bytes().all(|b| matches!(b, b'0' | b'.'))))
                    .then_some(Literal::Double)
            } else {
                None
            }
        }
        Tk::Str => {
            let quote = text.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
            let body = text.strip_prefix(quote)?.strip_suffix(quote)?;
            if body.chars().any(|c| {
                c.is_control() || c == '\\' || c == quote || file.lang == Lang::Kotlin && c == '$'
            }) {
                return None;
            }
            if quote == '\'' {
                let mut chars = body.chars();
                let c = chars.next()?;
                (chars.next().is_none() && c.len_utf16() == 1).then_some(Literal::Character)
            } else {
                Some(Literal::String)
            }
        }
        _ => None,
    }
}

fn same_literal_category(a: Literal, b: Literal) -> bool {
    matches!((a, b), (Literal::Integer(_), Literal::Integer(_))) || a == b
}

fn java_fits(ty: &str, value: Literal) -> bool {
    // Only conversions that are certain for this simple literal subset.
    // Do not emit extra reassignment diagnostics for a mismatched initializer.
    match (ty, value) {
        ("boolean", Literal::Boolean)
        | ("char", Literal::Character)
        | ("double", Literal::Double) => true,
        ("byte", Literal::Integer(n)) => n <= i8::MAX as u32,
        ("short", Literal::Integer(n)) => n <= i16::MAX as u32,
        ("char", Literal::Integer(n)) => n <= u16::MAX as u32,
        ("int" | "long" | "float" | "double", Literal::Integer(_)) => true,
        _ => false,
    }
}

fn const_fits(lang: Lang, ty: &str, value: Literal) -> bool {
    // Portable minimum C/C++ scalar widths; no typedef, pointer, reference,
    // compound specifier, or target-specific narrowing assumptions.
    match (lang, ty, value) {
        (Lang::C | Lang::Cpp, "int" | "short" | "signed", Literal::Integer(n)) => {
            n <= i16::MAX as u32
        }
        (Lang::C | Lang::Cpp, "unsigned", Literal::Integer(n)) => n <= u16::MAX as u32,
        (Lang::C | Lang::Cpp, "long", Literal::Integer(_)) => true,
        (Lang::C | Lang::Cpp, "char", Literal::Integer(n)) => n <= i8::MAX as u32,
        (Lang::C | Lang::Cpp, "char", Literal::Character) => true,
        (Lang::C | Lang::Cpp, "float" | "double", Literal::Integer(n)) => n <= i16::MAX as u32,
        (Lang::C, "_Bool", Literal::Integer(n)) => n <= 1,
        (Lang::Cpp | Lang::CSharp, "bool", Literal::Boolean) => true,
        (Lang::CSharp, "char", Literal::Character)
        | (Lang::CSharp, "string", Literal::String)
        | (Lang::CSharp, "double", Literal::Double) => true,
        (Lang::CSharp, "byte", Literal::Integer(n)) => n <= u8::MAX as u32,
        (Lang::CSharp, "sbyte", Literal::Integer(n)) => n <= i8::MAX as u32,
        (Lang::CSharp, "short", Literal::Integer(n)) => n <= i16::MAX as u32,
        (Lang::CSharp, "ushort", Literal::Integer(n)) => n <= u16::MAX as u32,
        (
            Lang::CSharp,
            "int" | "uint" | "long" | "ulong" | "float" | "double" | "decimal",
            Literal::Integer(_),
        ) => true,
        _ => false,
    }
}

fn plain_name(file: &File, src: &str, i: usize) -> bool {
    let Some(token) = file.tokens.get(i) else {
        return false;
    };
    let word = file.text(src, i);
    let mut bytes = word.bytes();
    token.kind==Tk::Ident
        && bytes.next().is_some_and(|b|b.is_ascii_alphabetic()||b==b'_')
        && bytes.all(|b|b.is_ascii_alphanumeric()||b==b'_')
        && !word.bytes().all(|b|b==b'_')
        && !keywords(file.lang).contains(&word)
        // The Kotlin lexer omits simple backticks from some token spans.
        // They are not part of this exact ordinary spelling proof.
        && token.start.checked_sub(1).is_none_or(|at| !matches!(src.as_bytes().get(at as usize), Some(b'`' | b'@')))
        && src.as_bytes().get(token.end as usize)!=Some(&b'`')
}

fn gap<'a>(file: &File, src: &'a str, a: usize, b: usize) -> Option<&'a str> {
    let a = file.tokens.get(a)?.end as usize;
    let b = file.tokens.get(b)?.start as usize;
    let gap = src.get(a..b)?;
    gap.bytes()
        .all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
        .then_some(gap)
}

fn local_function(file: &File, start: u32) -> bool {
    let mut scope = start;
    for _ in 0..128 {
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

fn reassignment(file: &File, src: &str, i: usize) -> Option<usize> {
    if i == 0 || !matches!(file.text(src, i - 1), "{" | ";" | "}") {
        return None;
    }
    let (name, ty) = match (file.lang, file.text(src, i)) {
        (Lang::Kotlin, "val") | (Lang::Swift, "let") => (i + 1, None),
        (Lang::Java, "final") => (i + 2, Some(file.text(src, i + 1))),
        (Lang::C | Lang::Cpp | Lang::CSharp, "const") => (i + 2, Some(file.text(src, i + 1))),
        _ => return None,
    };
    if !plain_name(file, src, name) || file.text(src, name + 1) != "=" {
        return None;
    }
    let initial = name + 2;
    let initial_value = literal(file, src, initial)?;
    let next = initial + 1;
    let assignment = if file.text(src, next) == ";" {
        gap(file, src, initial, next)?;
        gap(file, src, next, next + 1)?;
        next + 1
    } else if matches!(file.lang, Lang::Kotlin | Lang::Swift)
        && gap(file, src, initial, next)?.contains(['\r', '\n'])
    {
        // Swift/Kotlin ordinary line-separated statements, no comments or
        // intervening tokens in this immediate adjacency proof.
        next
    } else {
        return None;
    };
    if !plain_name(file, src, assignment)
        || file.text(src, assignment) != file.text(src, name)
        || file.text(src, assignment + 1) != "="
    {
        return None;
    }
    let rhs = assignment + 2;
    let assigned_value = literal(file, src, rhs)?;
    let terminator = file.text(src, rhs + 1);
    if terminator != ";" && !(matches!(file.lang, Lang::Kotlin | Lang::Swift) && terminator == "}")
    {
        return None;
    }
    gap(file, src, rhs, rhs + 1)?;
    // Do not stack a value type error onto this independent immutability
    // check. Kotlin never resolves a type annotation or overload here.
    if let Some(ty) = ty {
        if file.lang == Lang::Java {
            if !java_fits(ty, initial_value) || !java_fits(ty, assigned_value) {
                return None;
            }
        } else if !const_fits(file.lang, ty, initial_value)
            || !const_fits(file.lang, ty, assigned_value)
            || matches!(file.lang, Lang::C | Lang::Cpp)
                && (!file.text(src, initial).is_ascii() || !file.text(src, rhs).is_ascii())
        {
            return None;
        }
    } else if !same_literal_category(initial_value, assigned_value) {
        return None;
    }
    let id = file.declaration(name)?;
    let symbol = &file.symbols[id];
    let declaration = file.tokens[name];
    let target = file.tokens[assignment];
    // The C-family parser represents block-local const scalars as Variable.
    // This allowance is confined to the exact primitive const grammar above.
    if !(symbol.kind == Kind::Constant
        || matches!(file.lang, Lang::C | Lang::Cpp) && symbol.kind == Kind::Variable)
        || symbol.at != (declaration.start, declaration.end)
        || symbol.name.as_ref() != file.text(src, name)
        || symbol.rename_unsafe
        || symbol.import.is_some()
        || symbol.from > target.start
        || file.named(file.text(src, name)).any(|other| other != id)
        || file.scope_of.get(name) != Some(&symbol.scope)
        || file.scope_of.get(assignment) != Some(&symbol.scope)
        || !local_function(file, symbol.scope)
        || file.declaration(assignment).is_some()
        || file.roles.contains_key(&(assignment as u32))
        || file.aliased.contains_key(&(assignment as u32))
    {
        return None;
    }
    Some(assignment)
}

/// Two adjacent, explicitly initialized lexical declarations using the same
/// ordinary name in a single function/block. Unlike var, duplicate lexical
/// bindings are a JS/TS early error. Do not infer that arbitrary duplicate
/// names (which can occur in disjoint scopes or overloads) are invalid.
fn duplicate_js_lexical_binding(file: &File, src: &str, i: usize) -> Option<usize> {
    if !matches!(file.lang, Lang::JS | Lang::Jsx)
        || i == 0
        || !matches!(file.text(src, i - 1), "{" | ";")
        || !matches!(file.text(src, i), "const" | "let")
        || !plain_name(file, src, i + 1)
        || file.text(src, i + 2) != "="
        || file.text(src, i + 4) != ";"
        || !matches!(file.text(src, i + 5), "const" | "let")
        || !plain_name(file, src, i + 6)
        || file.text(src, i + 6) != file.text(src, i + 1)
        || file.text(src, i + 7) != "="
        || !matches!(file.text(src, i + 9), ";" | "}")
    {
        return None;
    }
    literal(file, src, i + 3)?;
    literal(file, src, i + 8)?;
    for n in i..i + 9 {
        gap(file, src, n, n + 1)?;
    }
    let id = file.declaration(i + 1)?;
    let symbol = &file.symbols[id];
    let expected = if file.text(src, i) == "const" {
        Kind::Constant
    } else {
        Kind::Variable
    };
    if symbol.kind != expected
        || symbol.rename_unsafe
        || symbol.import.is_some()
        || !local_function(file, symbol.scope)
        || file.scope_of.get(i + 1) != Some(&symbol.scope)
        || file.scope_of.get(i + 6) != Some(&symbol.scope)
        || file.declaration(i + 6).is_some()
        || file.roles.contains_key(&((i + 6) as u32))
        || file.aliased.contains_key(&((i + 6) as u32))
    {
        return None;
    }
    Some(i + 6)
}

/// A plain const statement in an actual local function must initialize its
/// binding. The semicolon is explicit: ambient declarations, for-in/of
/// headers, incomplete input, destructuring and TS annotations are omitted.
fn missing_js_const_initializer(file: &File, src: &str, i: usize) -> Option<usize> {
    if !matches!(file.lang, Lang::JS | Lang::Jsx)
        || i == 0
        || !matches!(file.text(src, i - 1), "{" | ";")
        || file.text(src, i) != "const"
        || !plain_name(file, src, i + 1)
        || file.text(src, i + 2) != ";"
    {
        return None;
    }
    gap(file, src, i, i + 1)?;
    gap(file, src, i + 1, i + 2)?;
    let symbol = &file.symbols[file.declaration(i + 1)?];
    if symbol.kind != Kind::Constant
        || symbol.rename_unsafe
        || symbol.import.is_some()
        || !local_function(file, symbol.scope)
        || file.scope_of.get(i + 1) != Some(&symbol.scope)
    {
        return None;
    }
    Some(i + 1)
}

/// Exact ordinary Swift function/initializer parameter list with plain
/// internal names and single-token type annotations. External labels may
/// repeat; only internal names share the lexical scope. Underscores and
/// escaped names are deliberately omitted rather than guessing bindings.
/// The ordinary return annotation (if present) is syntax only; its type
/// meaning cannot affect duplicate local parameter names.
fn duplicate_swift_formals(file: &File, src: &str, i: usize) -> Option<Vec<usize>> {
    if file.lang != Lang::Swift {
        return None;
    }
    let ctor = file.text(src, i) == "init";
    let (name, open) = if ctor {
        // Only the exact ordinary initializer and failable initializer.
        let open = i + 1 + usize::from(file.text(src, i + 1) == "?");
        (i, open)
    } else {
        if file.text(src, i) != "func" || !plain_name(file, src, i + 1) {
            return None;
        }
        (i + 1, i + 2)
    };
    if file.text(src, open) != "(" {
        return None;
    }
    let symbol = &file.symbols[file.declaration(name)?];
    let token = file.tokens.get(name)?;
    if symbol.at != (token.start, token.end) {
        return None;
    }
    if ctor {
        let owner = file.scopes.get(symbol.scope as usize)?;
        if symbol.kind != Kind::Constructor
            || owner.kind != ScopeKind::Type
            || owner.owner.is_empty()
            || symbol.container != owner.owner
        {
            return None;
        }
    } else if !matches!(symbol.kind, Kind::Function | Kind::Method) {
        return None;
    }
    let close = *file.mate.get(open)? as usize;
    if close <= open
        || close - open > 90
        || file.text(src, close) != ")"
        || file.mate.get(close) != Some(&(open as u32))
        || symbol.args != Some((file.tokens[open].end, file.tokens[close].start))
    {
        return None;
    }
    // Actual complete body, not a protocol/overload-like signature.
    let body = if !ctor && file.text(src, close + 1) == "->" && plain_name(file, src, close + 2) {
        close + 3
    } else {
        close + 1
    };
    if file.text(src, body) != "{" || symbol.head.1 != file.tokens[body].start {
        return None;
    }
    let end = *file.mate.get(body)? as usize;
    if end <= body
        || file.text(src, end) != "}"
        || file.mate.get(end) != Some(&(body as u32))
        || symbol.full.1 != file.tokens[end].end
    {
        return None;
    }
    let mut k = open + 1;
    let mut names = Vec::new();
    let mut duplicates = Vec::new();
    let mut scope = None;
    while k < close {
        if names.len() >= 16 {
            return None;
        }
        let name = if file.text(src, k + 1) == ":" {
            k
        } else if (plain_name(file, src, k) || file.text(src, k) == "_")
            && file.text(src, k + 2) == ":"
        {
            k + 1
        } else {
            return None;
        };
        if !plain_name(file, src, name)
            || !plain_name(file, src, name + 2)
            || !matches!(file.text(src, name + 3), "," | ")")
        {
            return None;
        }
        let p = &file.symbols[file.declaration(name)?];
        let local = file.scopes.get(p.scope as usize)?;
        if p.kind != Kind::Parameter
            || local.kind != ScopeKind::Function
            || local.parent != symbol.scope
            || local.span != symbol.full
            || scope.is_some_and(|s| p.scope != s)
        {
            return None;
        }
        scope = Some(p.scope);
        let spelling = file.text(src, name);
        if names.contains(&spelling) {
            duplicates.push(name);
        }
        names.push(spelling);
        k = name + 3;
        if k == close {
            break;
        }
        k += 1;
        if k == close {
            return None;
        }
    }
    (k == close).then_some(duplicates)
}

pub(super) fn check(file: &File, src: &str, errors: &mut Vec<(Span, String)>) {
    if !matches!(file.lang,Lang::JS|Lang::Jsx|Lang::Swift|Lang::Kotlin|Lang::Java|Lang::C|Lang::Cpp|Lang::CSharp)
        || src.len()>super::MAX_TEXT_BYTES||file.tokens.len()>super::MAX_TOKENS
        || !file.errors.is_empty()||file.rename_incomplete||file.rename_member_incomplete
        // Java processes Unicode escapes before tokenization.
        || file.lang==Lang::Java&&src.contains("\\u")
        // Preprocessing or escaped identifiers invalidate the lexical proof.
        || matches!(file.lang, Lang::C | Lang::Cpp)
            && (src.contains(['#', '\\']) || src.contains("%:") || src.contains("??"))
        || file.lang == Lang::Swift && src.contains('#')
        || file.lang == Lang::CSharp && (src.contains('#') || src.contains("\\u") || src.contains("\\U"))
        || errors.len()>=super::MAX_DIAGNOSTICS
    {
        return;
    }
    for (i, t) in file.tokens.iter().enumerate() {
        if errors.len() >= super::MAX_DIAGNOSTICS {
            break;
        }
        if t.kind != Tk::Ident {
            continue;
        }
        if let Some(at) = missing_js_const_initializer(file, src, i) {
            let token = file.tokens[at];
            errors.push((
                (token.start, token.end),
                "A const binding requires an initializer.".into(),
            ));
            continue;
        }
        if let Some(duplicates) = duplicate_swift_formals(file, src, i) {
            for at in duplicates
                .into_iter()
                .take(super::MAX_DIAGNOSTICS - errors.len())
            {
                let token = file.tokens[at];
                errors.push((
                    (token.start, token.end),
                    format!("Duplicate parameter name '{}'.", file.text(src, at)),
                ));
            }
            continue;
        }
        if let Some(at) = duplicate_js_lexical_binding(file, src, i) {
            let token = file.tokens[at];
            errors.push((
                (token.start, token.end),
                format!("Duplicate lexical binding '{}'.", file.text(src, at)),
            ));
            continue;
        }
        let Some(at) = reassignment(file, src, i) else {
            continue;
        };
        let t = file.tokens[at];
        let name = file.text(src, at);
        let keyword = file.text(src, i);
        errors.push((
            (t.start, t.end),
            format!("Initialized local '{keyword}' binding '{name}' cannot be reassigned."),
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn diagnostics(lang: Lang, src: &str) -> Vec<(Span, String)> {
        let file = crate::code::analyze(lang, src).unwrap();
        let mut errors = Vec::new();
        check(&file, src, &mut errors);
        errors
    }
    #[test]
    fn javascript_duplicate_initialized_lexical_bindings() {
        for src in [
            "function f(){ const x=1;const x=2; }",
            "function f(){ let x=1;let x=true; }",
            "function f(){ const x=1;let x=2 }",
            "function f(){ let x=1;const x=2; }",
        ] {
            let found = diagnostics(Lang::JS, src);
            assert_eq!(found.len(), 1, "{src:?}: {found:?}");
            assert!(found[0].1.contains("Duplicate lexical binding"));
            let (a, b) = found[0].0;
            assert_eq!(&src[a as usize..b as usize], "x");
            assert_eq!(a as usize, src.rfind("x=").unwrap());
        }
        for src in [
            "function f(){var x=1;var x=2;}",
            "function f(){let x=1;{let x=2;}}",
            "function f(){let x=1;let y=2;}",
            "function f(){let x=1;let y=x;}",
            "function f(){let x=1; /* ambiguous */let x=2;}",
            "function f(){let x=1;function g(){let x=2;}}",
        ] {
            assert!(diagnostics(Lang::JS, src).is_empty(), "{src:?}");
        }
    }

    #[test]
    fn javascript_missing_plain_const_initializer() {
        for src in ["function f(){const x;}", "function f(){let y=1;const x;}"] {
            let found = diagnostics(Lang::JS, src);
            assert_eq!(found.len(), 1, "{src:?}: {found:?}");
            assert!(found[0].1.contains("requires an initializer"));
        }
        for src in [
            "function f(){const x=1;}",
            "function f(){for (const x of xs) {}}",
            "function f(){for (const x in xs) {}}",
            "declare const x: number;",
            "function f(){const x}",
            "function f(){let x;}",
        ] {
            assert!(diagnostics(Lang::JS, src).is_empty(), "{src:?}");
        }
    }
    #[test]
    fn swift_duplicate_internal_formals() {
        for src in [
            "func f(x:Int, x:Int) {}",
            "func f(_ x:Int, _ x:Int) {}",
            "func f(first x:Int, second x:String) {}",
            "func f(_ x:Int, _ x:Int) -> Int {0}",
            "func f(first x:Int, second x:String) -> String { \"x\" }",
            "func f(x:Int, x:Int) -> Int {0}",
            "struct A { func f(label x:Int, label x:Int) -> Int {0} }",
            "struct A { init(_ x:Int, _ x:Int) {} }",
            "struct A { init?(first x:Int, second x:Int) {} }",
        ] {
            let found = diagnostics(Lang::Swift, src);
            assert_eq!(found.len(), 1, "{src:?}: {found:?}");
            assert!(found[0].1.contains("Duplicate parameter name"));
            let (a, b) = found[0].0;
            assert_eq!(&src[a as usize..b as usize], "x");
            assert_eq!(a as usize, src.rfind("x:").unwrap());
        }
        for src in [
            "func f(label a:Int, label b:Int) {}",
            "func f(_ a:Int, _ b:Int) {}",
            "func f(x:Int) {} func g(x:Int) {}",
            "func f(_ _:Int, _ _:Int) {}",
            "func f(x:Int, y:[Int]) {}",
            "protocol P {func f(x:Int, y:Int)}",
            "func f(label a:Int, label b:Int) -> Int { a+b }",
            "func g(_ _:Int, _ _:Int) -> Int {0}",
            "func f(_ x:Int) -> Int {x}; func f(_ x:String) -> String {x}",
            "func f(_ x:Int) -> Int {x}; func g(_ x:Int) -> Int {x}",
            "struct A { init(_ x:Int, _ y:Int) {} }",
            "struct A { init?(first x:Int, second y:Int) {} }",
            "struct A { init(label a:Int, label b:Int) {} }",
            "struct A { init(_ _:Int, _ _:Int) {} }",
            "struct A { func f(_ x:Int) -> Int {x}; func g(_ x:Int) -> Int {x} }",
            // Do not broaden to async/throws, complex/generic return or
            // parameter types, default bodies, or escaped/conditional names.
            "func f(_ x:Int, _ x:Int) async throws -> Int {0}",
            "func f(_ x:Int, _ x:Int) -> [Int] {[]}",
            "func f(_ x:Int, _ x:Int) -> Int? {nil}",
            "func f<T>(_ x:T, _ x:T) -> T {x}",
            "func f(_ x:Int, _ x:[Int]) -> Int {0}",
            "func f(_ x:Int=1, _ x:Int) -> Int {0}",
            "func f(_ `x`:Int, _ x:Int) -> Int {0}",
            "protocol P {func f(_ x:Int, _ x:Int) -> Int}",
            "struct A { init!(_ x:Int, _ x:Int) {} }",
            "struct A { init?(_ x:Int, _ x:[Int]) {} }",
            "#if DEBUG\nfunc f(_ x:Int, _ x:Int) -> Int {0}\n#endif",
        ] {
            assert!(diagnostics(Lang::Swift, src).is_empty(), "{src:?}");
        }
    }

    #[test]
    fn swift_adjacent_let_reassignment() {
        for src in [
            "func f(){let x=1;x=2;}",
            "func f(){\n let x=1\n x=2\n}",
            "func f(){let x=true;x=false}",
            "func f(){let x=\"a\";x=\"b\";}",
        ] {
            let found = diagnostics(Lang::Swift, src);
            assert_eq!(found.len(), 1, "{src:?}: {found:?}");
            assert!(found[0].1.contains("'let'"));
            let (a, b) = found[0].0;
            assert_eq!(&src[a as usize..b as usize], "x");
        }
        for src in [
            "func f(){var x=1;x=2;}",
            "func f(){let x=1; do {var x=2;x=3;} print(x)}",
            "func f(){let x: Int; x=2;}",
            "func f(){let x=1;print(x);}",
            "func f(){let x=1; /* comment */ x=2;}",
            "#if DEBUG\nfunc f(){let x=1;x=2;}\n#endif",
            "func f(){let x=1;let y=x;}",
        ] {
            assert!(diagnostics(Lang::Swift, src).is_empty(), "{src:?}");
        }
    }

    #[test]
    fn direct_initialized_local_reassignment() {
        for (lang, src, name, keyword) in [
            (Lang::Kotlin, "fun f(){\n val x=1\n x=2\n}", "x", "val"),
            (
                Lang::Kotlin,
                "fun f(){val flag=true;flag=false;}",
                "flag",
                "val",
            ),
            (
                Lang::Kotlin,
                "fun f(){if(true){val value=\"a\";value=\"b\"}}",
                "value",
                "val",
            ),
            (
                Lang::Java,
                "class C{void f(){final int x=1;x=2;}}",
                "x",
                "final",
            ),
            (
                Lang::Java,
                "class C{void f(){final boolean flag=true;flag=false;}}",
                "flag",
                "final",
            ),
            (Lang::C, "void f(void){const int x=1;x=2;}", "x", "const"),
            (
                Lang::Cpp,
                "void f(){const bool flag=true;flag=false;}",
                "flag",
                "const",
            ),
            (
                Lang::CSharp,
                "class C{void F(){const int x=1;x=2;}}",
                "x",
                "const",
            ),
        ] {
            let found = diagnostics(lang, src);
            assert_eq!(found.len(), 1, "{lang:?} {src:?}: {found:?}");
            let ((a, b), m) = &found[0];
            assert_eq!(&src[*a as usize..*b as usize], name);
            assert!(
                m.contains(&format!(
                    "Initialized local '{keyword}' binding '{name}' cannot be reassigned."
                )),
                "{m}"
            );
        }
    }

    #[test]
    fn mutable_deferred_property_shadow_and_uncertain_context_are_not_guessed() {
        for (lang, src) in [
            (Lang::Kotlin, "fun f(){var x=1;x=2;}"),
            (Lang::Kotlin, "fun f(){val x:Int;x=1;}"),
            (Lang::Kotlin, "class C{var x=0;fun f(){val x=1;this.x=2;}}"),
            (Lang::Kotlin, "fun f(){val x=1;run{var x=2;x=3;}}"),
            (Lang::Kotlin, "fun f(){val xs=mutableListOf(1);xs+=2;}"),
            (Lang::Kotlin, "fun f(){val x=1;x+=2;}"),
            (Lang::Kotlin, "fun f(){val x=1;run{x=2;}}"),
            (Lang::Kotlin, "fun f(){val (x,y)=Pair(1,2);x=2;}"),
            (Lang::Kotlin, "fun f(){val x=1; x=\"a\";}"),
            (Lang::Kotlin, "fun f(){val `x`=1; x=2;}"),
            (Lang::Kotlin, "fun f(){val x=1 /* gap */; x=2;}"),
            (Lang::Kotlin, "class C{val x=1; x=2;}"),
            (Lang::Java, "class C{void f(){int x=1;x=2;}}"),
            (Lang::Java, "class C{void f(){final int x;x=1;}}"),
            (
                Lang::Java,
                "class C{int x;void f(){final int x=1;this.x=2;}}",
            ),
            (Lang::Java, "class C{final int x=1;void f(){x=2;}}"),
            (Lang::Java, "class C{void f(){final int x=1;x+=2;}}"),
            (Lang::Java, "class C{void f(){final int x=1;x=2+3;}}"),
            (Lang::Java, "class C{void f(){final int x=1;x=true;}}"),
            (Lang::Java, "class C{void f(){final byte x=200;x=1;}}"),
            (Lang::Java, "class C{void f(){final Integer x=1;x=2;}}"),
            (Lang::C, "void f(void){int x=1;x=2;}"),
            (Lang::C, "void f(void){volatile int x=1;x=2;}"),
            (Lang::C, "void f(void){int x=1,y=2;const int *p=&x;p=&y;}"),
            (Lang::C, "void f(void){int x=1;int *const p=&x;*p=2;}"),
            (Lang::C, "typedef int T;void f(void){const T x=1;x=2;}"),
            (Lang::C, "void f(void){const int x;x=2;}"),
            (Lang::C, "void f(void){const int x=1;x+=2;}"),
            (Lang::C, "void f(void){const short x=40000;x=2;}"),
            (Lang::Cpp, "void f(){int y=1;const int &x=y;y=2;}"),
            (Lang::Cpp, "void f(){const int x=1;{int x=2;x=3;}}"),
            (Lang::Cpp, "#define const\nvoid f(){const int x=1;x=2;}"),
            (Lang::CSharp, "class C{void F(){int x=1;x=2;}}"),
            (Lang::CSharp, "class C{readonly int x;C(){x=1;x=2;}}"),
            (Lang::CSharp, "class C{const int x=1;void F(){x=2;}}"),
            (Lang::CSharp, "class C{void F(){const byte x=256;x=2;}}"),
            (Lang::CSharp, "class C{void F(){const int x=1;x+=2;}}"),
            (Lang::CSharp, "class C{void F(){const int @x=1;@x=2;}}"),
        ] {
            assert!(diagnostics(lang, src).is_empty(), "{lang:?}: {src:?}");
        }
    }
}
