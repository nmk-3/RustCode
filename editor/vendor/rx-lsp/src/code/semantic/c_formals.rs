//! Lexically definite duplicate names in ordinary C/C++ definitions.
//! This is not a declarator, overload or preprocessor analysis. Each
//! supported parameter uses an exact primitive declarator and ordinary name.
use crate::{
    code::{
        keywords,
        model::{File, Kind, ScopeKind, Span, Tk},
    },
    scan::Lang,
};
use std::collections::HashSet;

const MAX_PARAMS: usize = 128;

fn primitive(lang: Lang, word: &str) -> bool {
    matches!(
        word,
        "char" | "short" | "int" | "long" | "signed" | "unsigned" | "float" | "double"
    ) || lang == Lang::C && word == "_Bool"
        || lang == Lang::Cpp && word == "bool"
}

fn identifier(file: &File, src: &str, i: usize) -> bool {
    let name = file.text(src, i);
    let mut bytes = name.bytes();
    file.tokens.get(i).is_some_and(|t| t.kind == Tk::Ident)
        // Decline special underscore spellings, future name-independent
        // declarations, implementation names and extended identifiers.
        && !name.starts_with('_')
        && bytes.next().is_some_and(|b| b.is_ascii_alphabetic())
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !keywords(file.lang).contains(&name)
}

fn is_op(file: &File, src: &str, i: usize, op: &str) -> bool {
    file.tokens.get(i).is_some_and(|t| t.kind == Tk::Op) && file.text(src, i) == op
}

fn pair(file: &File, src: &str, start: usize, left: &str, right: &str) -> Option<usize> {
    if !is_op(file, src, start, left) {
        return None;
    }
    let end = *file.mate.get(start)? as usize;
    (end > start && is_op(file, src, end, right) && file.mate.get(end) == Some(&(start as u32)))
        .then_some(end)
}

// The lexer may discard trivia. For this deliberately small declaration
// grammar only whitespace is permissible between the relevant tokens.
fn plain_gap(file: &File, src: &str, left: usize, right: usize) -> bool {
    let (Some(a), Some(b)) = (file.tokens.get(left), file.tokens.get(right)) else {
        return false;
    };
    src.get(a.end as usize..b.start as usize)
        .is_some_and(|gap| gap.bytes().all(|b| b.is_ascii_whitespace()))
}

/// A bounded, explicitly enumerated primitive spelling. Qualifiers and a
/// single pointer/reference are recognized by the caller, not inferred.
fn base_type(lang: Lang, words: &[&str]) -> bool {
    match words {
        [word] => primitive(lang, word) || *word == "void",
        ["signed" | "unsigned", "char" | "short" | "int" | "long"]
        | ["short" | "long", "int"]
        | ["long", "long" | "double"]
        | ["signed" | "unsigned", "short" | "long", "int"]
        | ["signed" | "unsigned", "long", "long"]
        | ["long", "long", "int"]
        | ["signed" | "unsigned", "long", "long", "int"] => true,
        _ => false,
    }
}

fn qualifiers(words: &mut &[&str]) {
    while let Some(("const" | "volatile", tail)) = words.split_first().map(|(&h, t)| (h, t)) {
        *words = tail;
    }
}

/// Exact ordinary scalar, qualified, one-level pointer/reference or plain
/// array formal. Array bounds are empty or decimal tokens only. Nested and
/// function declarators, defaults, macros and attributes are not interpreted.
fn formal_name(file: &File, src: &str, start: usize, end: usize) -> Option<usize> {
    if end <= start + 1 || end - start > 10 {
        return None;
    }
    let mut n = end - 1;
    if is_op(file, src, n, "]") {
        let open = *file.mate.get(n)? as usize;
        if open <= start || open >= n || pair(file, src, open, "[", "]") != Some(n) {
            return None;
        }
        if open + 1 != n
            && !(open + 2 == n
                && file.tokens[open + 1].kind == Tk::Number
                && file.text(src, open + 1).bytes().all(|b| b.is_ascii_digit()))
        {
            return None;
        }
        n = open - 1;
    }
    let array = n != end - 1;
    if !identifier(file, src, n) {
        return None;
    }
    let types: Vec<_> = (start..n).map(|i| file.text(src, i)).collect();
    let mut words = types.as_slice();
    qualifiers(&mut words);
    let mut e = words.len();
    while e > 0 && matches!(words[e - 1], "const" | "volatile") {
        e -= 1;
    }
    let decorated = words.get(e.checked_sub(1)?)?;
    let indirect = matches!(*decorated, "*" | "&" | "&&");
    if indirect {
        if array || *decorated != "*" && (file.lang != Lang::Cpp || e != words.len()) {
            return None;
        }
        e -= 1;
        while e > 0 && matches!(words[e - 1], "const" | "volatile") {
            e -= 1;
        }
    }
    let base = &words[..e];
    if !base_type(file.lang, base)
        || base == ["void"] && (!indirect || !types.contains(&"*"))
        || !(start..end - 1).all(|i| plain_gap(file, src, i, i + 1))
    {
        return None;
    }
    Some(n)
}

fn parameters(file: &File, src: &str, name: usize) -> Option<Vec<usize>> {
    let symbol = file.symbols.get(file.declaration(name)?)?;
    if symbol.kind != Kind::Function
        || symbol.scope != 0
        || !symbol.container.is_empty()
        || symbol.import.is_some()
        || symbol.rename_unsafe
        || !identifier(file, src, name)
    {
        return None;
    }
    let ty = name.checked_sub(1)?;
    if file.tokens[ty].kind != Tk::Ident
        || !(file.text(src, ty) == "void" || primitive(file.lang, file.text(src, ty)))
    {
        return None;
    }
    let start = if ty > 0 && file.text(src, ty - 1) == "static" {
        ty - 1
    } else {
        ty
    };
    let open = name + 1;
    let close = pair(file, src, open, "(", ")")?;
    let body = close + 1;
    let end = pair(file, src, body, "{", "}")?;
    let full = (file.tokens[start].start, file.tokens[end].end);
    let head = (file.tokens[start].start, file.tokens[close].end);
    if symbol.at != (file.tokens[name].start, file.tokens[name].end)
        || symbol.full != full
        || symbol.head != head
        || symbol.args != Some((file.tokens[open].end, file.tokens[close].start))
        || !plain_gap(file, src, close, body)
        || !(start..open).all(|i| plain_gap(file, src, i, i + 1))
    {
        return None;
    }
    // Definitions only, not prototypes, constructors, methods or function
    // declarators hidden under a parent group. The parser's formal scope
    // must be the complete same definition.
    let mut params = Vec::new();
    let mut scope_id = None;
    let mut i = open + 1;
    while i < close {
        if params.len() >= MAX_PARAMS || !plain_gap(file, src, i - 1, i) {
            return None;
        }
        // Stop at the first comma. Nested declarators deliberately fail the
        // exact formal grammar rather than being split into guessed names.
        let z = (i..close)
            .find(|&j| is_op(file, src, j, ","))
            .unwrap_or(close);
        let n = formal_name(file, src, i, z)?;
        let s = file.symbols.get(file.declaration(n)?)?;
        let scope = file.scopes.get(s.scope as usize)?;
        let name_span = (file.tokens[n].start, file.tokens[n].end);
        let param_span = (file.tokens[i].start, file.tokens[z - 1].end);
        if s.kind != Kind::Parameter
            || s.at != name_span
            || s.full != param_span
            || s.head != param_span
            || s.import.is_some()
            || s.rename_unsafe
            || scope.kind != ScopeKind::Function
            || scope.parent != 0
            || scope.span != full
            || scope_id.is_some_and(|old| old != s.scope)
            || file.scope_of.get(n).copied() != Some(s.scope)
            || !plain_gap(file, src, z - 1, z)
        {
            return None;
        }
        scope_id = Some(s.scope);
        params.push(n);
        i = z;
        if i < close {
            if !is_op(file, src, i, ",") || i + 1 == close {
                return None;
            }
            i += 1;
        }
    }
    Some(params)
}

pub(super) fn check(file: &File, src: &str, errors: &mut Vec<(Span, String)>) {
    if !matches!(file.lang, Lang::C | Lang::Cpp)
        || src.len() > super::MAX_TEXT_BYTES
        || file.tokens.len() > super::MAX_TOKENS
        || !file.errors.is_empty()
        || file.rename_incomplete
        || file.rename_member_incomplete
        || errors.len() >= super::MAX_DIAGNOSTICS
        // C preprocessing may happen before tokenization. Do not attempt
        // directives, digraph/trigraph spellings or physical line splices.
        || src.contains(['#', '\\'])
        || src.contains("%:")
        || src.contains("??")
        || file.tokens.iter().enumerate().any(|(i, token)| {
            if matches!(token.kind, Tk::Str | Tk::Comment) {
                return false;
            }
            let word = file.text(src, i);
            (token.kind == Tk::Ident && (!word.is_ascii() || word.starts_with("__")))
                || matches!(
                    word,
                    "_Pragma" | "pragma" | "template" | "namespace" | "class" | "struct"
                        | "union" | "enum" | "typedef" | "using" | "extern" | "operator"
                        | "constexpr" | "consteval" | "concept" | "requires" | "decltype"
                        | "auto" | "asm" | "..." | "::" | "<" | ">"
                )
        })
    {
        return;
    }
    for (name, token) in file.tokens.iter().enumerate() {
        if errors.len() >= super::MAX_DIAGNOSTICS {
            break;
        }
        if token.kind != Tk::Ident || name == 0 || !is_op(file, src, name + 1, "(") {
            continue;
        }
        let Some(params) = parameters(file, src, name) else {
            continue;
        };
        let mut seen = HashSet::new();
        for n in params {
            if errors.len() >= super::MAX_DIAGNOSTICS {
                return;
            }
            let name = file.text(src, n);
            if !seen.insert(name) {
                let at = file.tokens[n];
                errors.push((
                    (at.start, at.end),
                    format!("Duplicate formal parameter '{name}'."),
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diagnostics(lang: Lang, src: &str) -> Vec<(&str, String)> {
        let file = crate::code::analyze(lang, src).unwrap();
        let mut errors = Vec::new();
        check(&file, src, &mut errors);
        errors
            .into_iter()
            .map(|((a, b), m)| (&src[a as usize..b as usize], m))
            .collect()
    }

    #[test]
    fn duplicate_ordinary_definition_parameters_are_local_to_each_list() {
        for lang in [Lang::C, Lang::Cpp] {
            for src in [
                "int f(int x, double x) {return 0;}",
                "static void f(char x, int x) {}",
                "void f(float x, long y, short x) {}",
                "void f(int x, int y) {}\nvoid g(int x, int x) {}",
                "int f(int a);\nint f(int x, int x) {return 0;}",
            ] {
                assert_eq!(
                    diagnostics(lang, src),
                    vec![("x", "Duplicate formal parameter 'x'.".into())],
                    "{lang:?} {src}"
                );
            }
            assert_eq!(diagnostics(lang, "void f(int a, int a, int a) {}").len(), 2);
        }
        assert_eq!(diagnostics(Lang::C, "void f(_Bool x, int x) {}").len(), 1);
        assert_eq!(diagnostics(Lang::Cpp, "void f(bool x, int x) {}").len(), 1);
    }

    #[test]
    fn qualified_primitive_indirect_and_array_duplicates() {
        for lang in [Lang::C, Lang::Cpp] {
            for src in [
                "void f(int *x, int x) {}",
                "void f(int x[], int x) {}",
                "void f(int x[3], int x) {}",
                "void f(const int x, volatile int x) {}",
                "void f(unsigned int x, long double x) {}",
                "void f(const char *x, void *x) {}",
                "void f(unsigned long long int x, int const x) {}",
                "void f(const int * const x, int x) {}",
            ] {
                assert_eq!(
                    diagnostics(lang, src),
                    vec![("x", "Duplicate formal parameter 'x'.".into())],
                    "{lang:?} {src}"
                );
            }
            for src in [
                "void f(int *x, int y) {}",
                "void f(int x[], int y[3]) {}",
                "void f(const int x, volatile unsigned long y) {}",
                "void f(void *x, char const * const y) {}",
                "void f(int **x, int x) {}",
                "void f(int (*x)(int), int x) {}",
                "void f(int x[1+1], int x) {}",
                "void f(int x[sizeof(int)], int x) {}",
                "void f(int x[2][3], int x) {}",
                "void f(int (*x)[2], int x) {}",
            ] {
                assert!(diagnostics(lang, src).is_empty(), "{lang:?} {src}");
            }
        }
        assert_eq!(diagnostics(Lang::Cpp, "void f(int &x,int x) {}").len(), 1);
        assert_eq!(diagnostics(Lang::Cpp, "void f(int &&x,int x) {}").len(), 1);
        assert!(diagnostics(Lang::Cpp, "void f(int &x, int &&y) {}").is_empty());
    }

    #[test]
    fn valid_and_unproven_declarators_are_unchanged() {
        for lang in [Lang::C, Lang::Cpp] {
            for src in [
                "void f(int x, double y) {}",
                "void f(int x) {}\nvoid g(int x) {}",
                "void f(int x);\nvoid f(int y) {}",
                "void f(int x, int x);",
                "void f(int, int x) {}",
                "void f(int _,int _) {}",
                "void f(int a, int a, ...) {}",
                "void f(int x, int x=1) {}",
                "void f(int x, int /* comment */ x) {}",
                "void f(int x, int x) /* comment */ {}",
                "void f(int x, int x)\n{",
                "#define x y\nvoid f(int x, int x) {}",
                "void f(int x, int x) {} /* \\ */",
                "void f(int a, int a) {} /* %: */",
                "void f(int a, int a) {} /* ?? */",
                "struct S { void f(int x, int x) {} };",
                "void f() {}",
                "void f(void) {}",
            ] {
                assert!(diagnostics(lang, src).is_empty(), "{lang:?} {src}");
            }
        }
        for src in [
            "namespace X { void f(int x,int x) {} }",
            "template <class T> void f(int x,int x) {}",
            "void f(int x) {}\nvoid f(double x) {}",
            "void f() {auto g=[](int x,int x) {};}",
            "void f(int x, int x) noexcept {}",
        ] {
            assert!(diagnostics(Lang::Cpp, src).is_empty(), "{src}");
        }
    }
}
