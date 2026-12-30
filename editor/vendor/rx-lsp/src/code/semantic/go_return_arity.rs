//! Count direct literal return values only in ordinary Go free functions
//! with an exact primitive result list. Bare returns from named results
//! are not diagnosed. No type inference, multi-valued expressions, or
//! missing-return/control-flow analysis.
use crate::{
    code::{
        keywords,
        model::{File, Kind, ScopeKind, Span, Tk, NONE},
    },
    scan::Lang,
};

const MAX_RESULTS: usize = 16;
const MAX_HEADER: usize = 128;

fn is(file: &File, src: &str, i: usize, word: &str) -> bool {
    file.tokens.get(i).is_some_and(|t| t.kind != Tk::Str) && file.text(src, i) == word
}

fn ident(file: &File, src: &str, i: usize) -> bool {
    let word = file.text(src, i);
    let mut bytes = word.bytes();
    file.tokens.get(i).is_some_and(|t| t.kind == Tk::Ident)
        && word.len() <= 128
        && word != "_"
        && bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !keywords(Lang::Go).contains(&word)
}

fn pair(file: &File, src: &str, open: usize, left: &str, right: &str) -> Option<usize> {
    if !is(file, src, open, left) {
        return None;
    }
    let end = *file.mate.get(open)?;
    if end == NONE {
        return None;
    }
    let end = end as usize;
    (end > open && is(file, src, end, right) && file.mate.get(end) == Some(&(open as u32)))
        .then_some(end)
}

fn primitive(file: &File, src: &str, i: usize) -> bool {
    file.tokens.get(i).is_some_and(|t| t.kind == Tk::Ident)
        && matches!(
            file.text(src, i),
            "bool"
                | "byte"
                | "rune"
                | "string"
                | "int"
                | "int8"
                | "int16"
                | "int32"
                | "int64"
                | "uint"
                | "uint8"
                | "uint16"
                | "uint32"
                | "uint64"
                | "uintptr"
                | "float32"
                | "float64"
                | "complex64"
                | "complex128"
                | "error"
                | "any"
        )
}

fn ordinary_parameters(file: &File, src: &str, open: usize, close: usize) -> bool {
    // Empty or explicitly named primitive parameters only. No grouped or
    // receiver/generic/variadic/complex signature inference.
    let mut i = open + 1;
    let mut count = 0;
    while i < close {
        if count >= MAX_RESULTS
            || !ident(file, src, i)
            || !primitive(file, src, i + 1)
            || i + 1 >= close
            || !file
                .declaration(i)
                .is_some_and(|id| file.symbols[id].kind == Kind::Parameter)
        {
            return false;
        }
        count += 1;
        i += 2;
        if i == close {
            break;
        }
        if !is(file, src, i, ",") {
            return false;
        }
        i += 1;
    }
    i == close
}

fn unnamed_results(file: &File, src: &str, start: usize) -> Option<(usize, usize)> {
    if is(file, src, start, "{") {
        return Some((0, start));
    }
    if primitive(file, src, start) && is(file, src, start + 1, "{") {
        return Some((1, start + 1));
    }
    let close = pair(file, src, start, "(", ")")?;
    if close - start > MAX_HEADER || !is(file, src, close + 1, "{") {
        return None;
    }
    let mut i = start + 1;
    let mut count = 0;
    while i < close {
        if count >= MAX_RESULTS || !primitive(file, src, i) || file.declaration(i).is_some() {
            return None;
        }
        count += 1;
        i += 1;
        if i == close {
            break;
        }
        if !is(file, src, i, ",") {
            return None;
        }
        i += 1;
    }
    (i == close).then_some((count, close + 1))
}

/// Named result lists can have multiple individually named or grouped
/// results. Every written name must be an actual parser Parameter
/// declaration in this exact function's scope, not a type expression.
fn named_results(file: &File, src: &str, start: usize, span: Span) -> Option<(usize, usize)> {
    let close = pair(file, src, start, "(", ")")?;
    if close - start > MAX_HEADER || close == start + 1 || !is(file, src, close + 1, "{") {
        return None;
    }
    let mut names = Vec::new();
    let mut i = start + 1;
    while i < close {
        loop {
            if i >= close || names.len() >= MAX_RESULTS || !ident(file, src, i) {
                return None;
            }
            let id = file.declaration(i)?;
            let s = &file.symbols[id];
            let t = &file.tokens[i];
            let name = file.text(src, i);
            if s.kind != Kind::Parameter
                || s.at != (t.start, t.end)
                || s.name.as_ref() != name
                || s.import.is_some()
                || s.rename_unsafe
                || file.scope_of.get(i).copied() != Some(s.scope)
                || !file
                    .scopes
                    .get(s.scope as usize)
                    .is_some_and(|scope| scope.kind == ScopeKind::Function && scope.span == span)
                || names.contains(&name)
            {
                return None;
            }
            names.push(name);
            i += 1;
            if i == close || !is(file, src, i, ",") {
                break;
            }
            i += 1;
        }
        // The named group ends in one exact primitive spelling that is
        // not itself a declaration. Named/unnamed mixtures and complex
        // type grammar are not guessed.
        if i >= close || !primitive(file, src, i) || file.declaration(i).is_some() {
            return None;
        }
        i += 1;
        if i == close {
            break;
        }
        if !is(file, src, i, ",") {
            return None;
        }
        i += 1;
    }
    (i == close && !names.is_empty()).then_some((names.len(), close + 1))
}

struct Function<'a> {
    name: &'a str,
    results: usize,
    named: bool,
    open: usize,
    close: usize,
    span: Span,
}

fn function<'a>(file: &File, src: &'a str, at: usize) -> Option<Function<'a>> {
    let name = at + 1;
    if !ident(file, src, name) {
        return None;
    }
    let n = file.text(src, name);
    let id = file.declaration(name)?;
    let s = &file.symbols[id];
    let t = file.tokens.get(name)?;
    if s.kind != Kind::Function
        || s.scope != 0
        || !s.container.is_empty()
        || s.import.is_some()
        || s.rename_unsafe
        || s.at != (t.start, t.end)
        || s.full.0 != file.tokens[at].start
    {
        return None;
    }
    let mut names = file.named(n);
    if names.next() != Some(id) || names.next().is_some() {
        return None;
    }
    let params = name + 1;
    let params_end = pair(file, src, params, "(", ")")?;
    if params_end - params > MAX_HEADER
        || s.args != Some((file.tokens[params].end, file.tokens[params_end].start))
        || !ordinary_parameters(file, src, params, params_end)
    {
        return None;
    }
    let (results, open, named) =
        if let Some((count, body)) = unnamed_results(file, src, params_end + 1) {
            (count, body, false)
        } else {
            let (count, body) = named_results(file, src, params_end + 1, s.full)?;
            (count, body, true)
        };
    let close = pair(file, src, open, "{", "}")?;
    if s.full.1 != file.tokens[close].end || s.head != (s.full.0, file.tokens[open - 1].end) {
        return None;
    }
    Some(Function {
        name: n,
        results,
        named,
        open,
        close,
        span: s.full,
    })
}

fn newline(file: &File, src: &str, a: usize, b: usize) -> bool {
    let Some(left) = file.tokens.get(a) else {
        return false;
    };
    let Some(right) = file.tokens.get(b) else {
        return false;
    };
    src.get(left.end as usize..right.start as usize)
        .is_some_and(|gap| gap.contains('\n'))
}

fn stmt_start(file: &File, src: &str, prev: usize, at: usize) -> bool {
    if ["{", ";", "}"].iter().any(|w| is(file, src, prev, w)) {
        return true;
    }
    let word = file.text(src, prev);
    let terminates = match file.tokens[prev].kind {
        Tk::Number | Tk::Str => true,
        Tk::Ident => {
            !keywords(Lang::Go).contains(&word)
                || matches!(word, "return" | "break" | "continue" | "fallthrough")
        }
        _ => matches!(word, ")" | "]" | "}" | "++" | "--"),
    };
    terminates && newline(file, src, prev, at)
}

fn literal(file: &File, src: &str, start: usize) -> Option<usize> {
    let signed = is(file, src, start, "-") || is(file, src, start, "+");
    let i = start + usize::from(signed);
    let t = file.tokens.get(i)?;
    let text = file.text(src, i);
    match t.kind {
        Tk::Number => {
            let digits =
                |s: &str| !s.is_empty() && s.len() <= 18 && s.bytes().all(|b| b.is_ascii_digit());
            let integer = |s: &str| digits(s) && (s.len() == 1 || !s.starts_with('0'));
            if !integer(text)
                && !text
                    .split_once('.')
                    .is_some_and(|(a, b)| integer(a) && digits(b))
            {
                return None;
            }
        }
        Tk::Str if !signed => {
            let body = text.strip_prefix('"')?.strip_suffix('"')?;
            if body
                .chars()
                .any(|c| c.is_control() || matches!(c, '\\' | '"'))
            {
                return None;
            }
        }
        _ => return None,
    }
    Some(i + 1)
}

fn return_count(file: &File, src: &str, at: usize, close: usize) -> Option<usize> {
    let mut i = at + 1;
    // Go inserts a semicolon after the return keyword itself at newline.
    if i == close || is(file, src, i, ";") || newline(file, src, at, i) {
        return Some(0);
    }
    let mut count = 0;
    loop {
        if count >= MAX_RESULTS || i >= close {
            return None;
        }
        i = literal(file, src, i)?;
        count += 1;
        if i == close || is(file, src, i, ";") {
            return Some(count);
        }
        if i > close {
            return None;
        }
        if newline(file, src, i - 1, i) {
            return (!is(file, src, i, ",")).then_some(count);
        }
        if !is(file, src, i, ",") {
            return None;
        }
        i += 1;
    }
}

fn returns(file: &File, src: &str, f: &Function<'_>, errors: &mut Vec<(Span, String)>) {
    // Walk only direct body tokens, skip every nested bracketed region
    // with reciprocal parser mates. Function/flow/block returns are not
    // flattened into the enclosing result list.
    let mut i = f.open + 1;
    while i < f.close && errors.len() < super::MAX_DIAGNOSTICS {
        let nested = match file.text(src, i) {
            "(" => pair(file, src, i, "(", ")"),
            "[" => pair(file, src, i, "[", "]"),
            "{" => pair(file, src, i, "{", "}"),
            _ => None,
        };
        if let Some(end) = nested {
            if end >= f.close {
                return;
            }
            i = end + 1;
            continue;
        }
        if is(file, src, i, "return")
            && stmt_start(file, src, i - 1, i)
            && file
                .scope_of
                .get(i)
                .and_then(|&s| file.scopes.get(s as usize))
                .is_some_and(|s| s.kind == ScopeKind::Function && s.span == f.span)
        {
            if let Some(actual) = return_count(file, src, i, f.close) {
                if actual != f.results && !(f.named && actual == 0) {
                    let t = &file.tokens[i];
                    errors.push(((t.start,t.end),format!(
                        "Function '{}' expects {} return value(s), but this return supplies {actual}.",
                        f.name, f.results
                    )));
                }
            }
        }
        i += 1;
    }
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
    let mut i = 0;
    while i < file.tokens.len() && errors.len() < super::MAX_DIAGNOSTICS {
        if is(file, src, i, "func") {
            if let Some(f) = function(file, src, i) {
                returns(file, src, &f, errors);
                i = f.close + 1;
                continue;
            }
        }
        i += 1;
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
    fn exact_direct_return_counts() {
        for (body, expected, actual) in [
            ("func f()int{return}", 1, 0),
            ("func f()int{return 1,2}", 1, 2),
            ("func f(){return 1}", 0, 1),
            ("func f()(int,int){return 1}", 2, 1),
            ("func f()(int,string){return 1,\"a\",3}", 2, 3),
            ("func f(x int)int{return}", 1, 0),
            ("func f()int{return\nprintln(1)}", 1, 0),
            ("func f()(int,int){return -1,+2,3}", 2, 3),
            ("type int string;func f()int{return}", 1, 0),
        ] {
            let src = format!("package p\n{body}");
            let d = checks(&src);
            assert_eq!(d.len(), 1, "{src}: {d:?}");
            let (a, b) = d[0].0;
            assert_eq!(&src[a as usize..b as usize], "return");
            assert_eq!(d[0].1,format!("Function 'f' expects {expected} return value(s), but this return supplies {actual}."));
        }
    }

    #[test]
    fn named_results_explicit_return_counts_only() {
        for (body, expected, actual) in [
            ("func f()(x int){return 1,2}", 1, 2),
            ("func f()(x,y int){return 1}", 2, 1),
            ("func f()(x int,y string){return 1}", 2, 1),
            ("func f()(x,y int,z string){return 1,2}", 3, 2),
            ("func f(a int)(x int,y string){return 1,\"s\",2}", 2, 3),
            ("func f()(x int,){return 1,2}", 1, 2),
        ] {
            let src = format!("package p\n{body}");
            let d = checks(&src);
            assert_eq!(d.len(), 1, "{src}: {d:?}");
            let (a, b) = d[0].0;
            assert_eq!(&src[a as usize..b as usize], "return");
            assert_eq!(d[0].1,format!("Function 'f' expects {expected} return value(s), but this return supplies {actual}."));
        }
        for body in [
            "func f()(x int){return}",
            "func f()(x,y int){return}",
            "func f()(x int,y string){return 1,\"s\"}",
            "func f()(x,y int,z string){return 1,2,\"s\"}",
            "func f()(x,y int){return 1,2}",
            "func f()(x int){return 1}",
            "func f()(x int){if true{return};return 1}",
            "func f()(x int){if true{return 1,2};return}",
            "func p()(int,int){return 1,2};func f()(x,y int){return p()}",
            "func f()(x int,string){return 1}",
            "func f()(x,x int){return 1}",
            "func f()(_ int){return 1,2}",
            "func f()(x []int){return 1}",
            "func f()(x int){return unknown}",
        ] {
            let src = format!("package p\n{body}");
            assert!(checks(&src).is_empty(), "{src}: {:?}", checks(&src));
        }
    }

    #[test]
    fn valid_and_unsupported_decline() {
        for body in [
            "func f()int{return 1}",
            "func f(){return}",
            "func f()(int,int){return 1,2}",
            "func f()(int,string){return 1,\"a\"}",
            "func f()(x int){return}",
            "func f()(x,y int){return}",
            "func pair()(int,int){return 1,2};func f()(int,int){return pair()}",
            "func pair()(int,int){return 1,2};func f()int{return pair()}",
            "func f()(int,int){return 1,\n2}",
            "func f()(int,int){return 1\n,2}",
            "func f()int{if true{return};return 1}",
            "func f()int{g:=func()(int,int){return 1};_=g;return 1}",
            "func f(x ...int)int{return}",
            "func f[T any](x T)T{return}",
            "func f()(int,){return 1}",
            "func f()(){return}",
            "func f()int{return 1+2,3}",
            "func f()int{return true,1}",
        ] {
            let src = format!("package p\n{body}");
            assert!(checks(&src).is_empty(), "{src}: {:?}", checks(&src));
        }
    }
}
