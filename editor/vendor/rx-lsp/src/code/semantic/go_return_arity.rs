//! Count direct literal and proven scalar-parameter return values in ordinary Go free functions
//! with an exact primitive result list. Bare returns from named results
//! are not diagnosed. Exact parameter/result references count as one value; no type inference, multi-valued expressions, or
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
const MAX_GROUPS: usize = 8;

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

fn grouped_parameters(file: &File, src: &str, open: usize, close: usize, span: Span) -> bool {
    // Every name in an ordinary named parameter group must be an actual
    // declaration in the same function. The final one-word type is not a
    // declaration. Do not reinterpret unnamed, generic or variadic syntax.
    let mut names = Vec::new();
    let mut i = open + 1;
    while i < close {
        loop {
            if i >= close || names.len() >= MAX_RESULTS || !ident(file, src, i) {
                return false;
            }
            let Some(id) = file.declaration(i) else {
                return false;
            };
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
                    .is_some_and(|sc| sc.kind == ScopeKind::Function && sc.span == span)
                || names.contains(&name)
            {
                return false;
            }
            names.push(name);
            i += 1;
            if i >= close || !is(file, src, i, ",") {
                break;
            }
            i += 1;
        }
        if i >= close || !primitive(file, src, i) || file.declaration(i).is_some() {
            return false;
        }
        i += 1;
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
    scalar_bindings: Vec<usize>,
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
        || !grouped_parameters(file, src, params, params_end, s.full)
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
    // The two header proofs have already accepted only ordinary scalar
    // named parameters and named results, with exact declaration identities.
    // Keep those identities, not their text or the parser's shortened type.
    let scalar_bindings = (params + 1..open)
        .filter_map(|i| file.declaration(i))
        .filter(|&id| {
            let binding = &file.symbols[id];
            binding.kind == Kind::Parameter
                && file.scopes[binding.scope as usize].kind == ScopeKind::Function
                && file.scopes[binding.scope as usize].span == s.full
        })
        .collect::<Vec<_>>();
    Some(Function {
        name: n,
        results,
        named,
        open,
        close,
        span: s.full,
        scalar_bindings,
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

/// A single direct occurrence of a scalar binding already proved by the
/// enclosing function header. The nearest lexical hit must be that exact
/// declaration, and no second visible declaration in the function scope
/// may share its name. No aliases, member access, calls or expressions.
fn scalar_reference(file: &File, src: &str, at: usize, f: &Function<'_>) -> Option<usize> {
    if !ident(file, src, at)
        || file.declaration(at).is_some()
        || file.roles.contains_key(&(at as u32))
        || file.aliased.contains_key(&(at as u32))
    {
        return None;
    }
    let token = file.tokens.get(at)?;
    let scope = *file.scope_of.get(at)?;
    let context = file.scopes.get(scope as usize)?;
    if context.kind != ScopeKind::Function || context.span != f.span {
        return None;
    }
    let name = file.text(src, at);
    // Bound the ordinary name lookup before it allocates all occurrences.
    if file.named(name).take(65).count() > 64 {
        return None;
    }
    let id = file.lookup(name, scope, token.start, |_| true)?;
    let binding = file.symbols.get(id)?;
    if !f.scalar_bindings.contains(&id)
        || binding.scope != scope
        || binding.kind != Kind::Parameter
        || binding.rename_unsafe
        || binding.import.is_some()
        || binding.from > token.start
        || binding.name.as_ref() != name
    {
        return None;
    }
    let mut same = file.named(name).filter(|&other| {
        file.symbols[other].scope == scope && file.visible(other, token.start, true)
    });
    if same.next() != Some(id) || same.next().is_some() {
        return None;
    }
    Some(at + 1)
}

/// Peel a bounded reciprocal chain of parentheses around exactly one
/// previously proven literal/scalar reference. A grouped call may still
/// supply multiple return values in Go, so never flatten arbitrary
/// expressions or infer one value from the presence of parentheses.
fn return_value(file: &File, src: &str, at: usize, f: &Function<'_>) -> Option<usize> {
    let atom = |i| literal(file, src, i).or_else(|| scalar_reference(file, src, i, f));
    if !is(file, src, at, "(") {
        return atom(at);
    }
    let outer = pair(file, src, at, "(", ")")?;
    let mut first = at;
    let mut last = outer;
    for _ in 0..MAX_GROUPS {
        if pair(file, src, first, "(", ")")? != last
            || last <= first + 1
            // Go inserts a semicolon after an atom or a closing
            // parenthesis at newline, including a multiline comment.
            || newline(file, src, last - 1, last)
        {
            return None;
        }
        first += 1;
        last -= 1;
        if !is(file, src, first, "(") {
            return (atom(first)? == last + 1).then_some(outer + 1);
        }
    }
    None
}

fn return_count(file: &File, src: &str, at: usize, f: &Function<'_>) -> Option<usize> {
    let close = f.close;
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
        i = return_value(file, src, i, f)?;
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
            if let Some(actual) = return_count(file, src, i, f) {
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

fn eligible(file: &File, src: &str) -> bool {
    file.lang == Lang::Go
        && file.errors.is_empty()
        && !file.rename_incomplete
        && !file.rename_member_incomplete
        && is(file, src, 0, "package")
        && !src.contains("//go:")
        && !src.contains("// +build")
        && !src.contains("//+build")
        && !file.tokens.iter().enumerate().any(|(i, t)| {
            t.kind == Tk::Ident && (!file.text(src, i).is_ascii() || is(file, src, i, "import"))
        })
}

pub(super) fn check(file: &File, src: &str, errors: &mut Vec<(Span, String)>) {
    if !eligible(file, src) {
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

/// A bounded ordinary single-result function whose entire body is one
/// direct literal return. This is only a syntactic candidate, not proof
/// of the predeclared spellings; the workspace caller must independently
/// prove every package member before using the evidence.
pub(super) struct LiteralReturnSite {
    pub(super) ty: usize,
    pub(super) start: usize,
    pub(super) next: usize,
}

pub(super) fn literal_sites(file: &File, src: &str, limit: usize) -> Vec<LiteralReturnSite> {
    let mut sites = Vec::new();
    if limit == 0 || file.tokens.len() > 32 * 1024 || src.len() > 256 * 1024 || !eligible(file, src)
    {
        return sites;
    }
    let mut i = 0;
    while i < file.tokens.len() && sites.len() < limit {
        if !is(file, src, i, "func") {
            i += 1;
            continue;
        }
        let Some(f) = function(file, src, i) else {
            i += 1;
            continue;
        };
        i = f.close + 1;
        // Only simple written single unnamed type immediately before the
        // body; named or parenthesized result lists are outside this proof.
        let ty = f.open - 1;
        let name = file.text(src, ty);
        if f.results != 1
            || f.named
            || !primitive(file, src, ty)
            || matches!(name, "any" | "error")
            || !is(file, src, f.open + 1, "return")
        {
            continue;
        }
        let ret = f.open + 1;
        let start = ret + 1;
        if newline(file, src, ret, start) {
            continue;
        }
        let next = if matches!(file.text(src, start), "true" | "false")
            && file.tokens.get(start).is_some_and(|t| t.kind == Tk::Ident)
        {
            start + 1
        } else if let Some(next) = literal(file, src, start) {
            next
        } else {
            continue;
        };
        // Either exact closing brace, or one optional explicit semicolon.
        // No trailing statements, multiple returns or operators.
        if !(next == f.close || next + 1 == f.close && is(file, src, next, ";")) {
            continue;
        }
        // Avoid an inventory proof just to confirm obviously compatible
        // categories. The actual mismatch is independently decided later
        // by the existing workspace type and literal-category proof.
        let actual = if matches!(file.text(src, start), "true" | "false") {
            "bool"
        } else if file.tokens[start].kind == Tk::Str {
            "string"
        } else {
            "numeric"
        };
        let expected = match name {
            "bool" => "bool",
            "string" => "string",
            _ => "numeric",
        };
        if expected != actual {
            sites.push(LiteralReturnSite { ty, start, next });
        }
    }
    sites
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
            ("func f(x,y int)int{return}", 1, 0),
            ("func f(x,y int,z string,)(int,int){return 1}", 2, 1),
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
    fn exact_scalar_parameter_and_named_result_return_counts_only() {
        for (body, expected, actual) in [
            ("func f(a int)(int,int){return a}", 2, 1),
            ("func f(a,b int)int{return a,b}", 1, 2),
            ("func f(a,b int,c string)(int,string){return a,b,c}", 2, 3),
            ("func f(a int)(x int,y string){return a}", 2, 1),
            ("func f()(x,y int){return x}", 2, 1),
            ("func f()(x int,y string){return x,y,1}", 2, 3),
            ("func f(a int){return a}", 0, 1),
            ("func f(a int)(int,int){return a,1,2}", 2, 3),
        ] {
            let src = format!("package p\n{body}");
            let found = checks(&src);
            assert_eq!(found.len(), 1, "{src}: {found:?}");
            let (a, b) = found[0].0;
            assert_eq!(&src[a as usize..b as usize], "return");
            assert_eq!(found[0].1,format!("Function 'f' expects {expected} return value(s), but this return supplies {actual}."));
        }
        for body in [
            "func f(a,b int)(int,int){return a,b}",
            "func f(a int)(x int,y string){return a,\"s\"}",
            "func f()(x,y int){return}",
            "func f()(x,y int){return x,y}",
            "func f(a int)(int,int){return a,\n1}",
            "func f(a int)(int,int){return a+1}",
            "func f(a int)(int,int){return (a+1)}",
            "func f(a int)(int,int){return a.field}",
            "func f(a int)(int,int){return a()}",
            "func f(a int)(int,int){return a[0]}",
            "func f(a int)(int,int){return unknown}",
            "func f(a int)(int,int){if true {a:=1;return a};return a,1}",
            "func pair()(int,int){return 1,2};func f(a int)(int,int){return pair()}",
            "func f(a []int)(int,int){return a}",
            "func f(a int)(x,y int){return}",
        ] {
            let src = format!("package p\n{body}");
            assert!(checks(&src).is_empty(), "{src}: {:?}", checks(&src));
        }
    }

    #[test]
    fn exact_bounded_parenthesized_scalar_return_counts() {
        for (body, expected, actual) in [
            ("func f(a int)(int,int){return (a)}", 2, 1),
            ("func f()(int,int){return (1)}", 2, 1),
            ("func f(a int)int{return ((a)),1}", 1, 2),
            ("func f()(x,y int){return (((x)))}", 2, 1),
            ("func f()(int,string){return (1),(\"s\"),(3)}", 2, 3),
            ("func f()(int,int){return (+1)}", 2, 1),
            ("func f()(int,int){return (\n1)}", 2, 1),
            ("func f()(int,int){return ((((((((1))))))))}", 2, 1),
        ] {
            let src = format!("package p\n{body}");
            let found = checks(&src);
            assert_eq!(found.len(), 1, "{src}: {found:?}");
            let (a, b) = found[0].0;
            assert_eq!(&src[a as usize..b as usize], "return");
            assert_eq!(found[0].1,format!("Function 'f' expects {expected} return value(s), but this return supplies {actual}."));
        }
        for body in [
            "func f()(int,string){return (1),(\"s\")}",
            "func f(a int)(int,int){return ((a)), (1)}",
            "func f()(x,y int){return (x),(y)}",
            "func f()(int,int){return (\n1), (\n2)}",
            "func f()(int,int){return (1 /*inline*/ ), (2)}",
            "func pair()(int,int){return 1,2};func f()(int,int){return (pair())}",
            "func pair()(int,int){return 1,2};func f()int{return ((pair()))}",
            "func f(a int)(int,int){return (a+1)}",
            "func f(a int)(int,int){return (a)+1}",
            "func f(a int)(int,int){return (unknown)}",
            "func f(a int)(int,int){return (a,1)}",
            "func f(a int)(int,int){return (a;)}",
            "func f(a int)(int,int){return (a\n)}",
            "func f(a int)(int,int){return ((a)\n)}",
            "func f(a int)(int,int){return (a /* comment\n */)}",
            "func f(a int)(int,int){return (((((((((a)))))))))}",
            "func f(a int)(int,int){return ((a).field)}",
            "func f(a int)(int,int){return (a[0])}",
            "func f(a any)(int,int){return (a.(int))}",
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
            "func f(x,y int,z string)(int,int){return 1,2}",
            "func f(x,x int)int{return}",
            "func f(x int,string)int{return}",
            "func f(x,y []int)int{return}",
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
