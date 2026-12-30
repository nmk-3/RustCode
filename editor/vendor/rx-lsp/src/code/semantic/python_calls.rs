//! Python is dynamic; this is not general runtime arity analysis. Diagnose
//! only the first direct literal-argument call following the definition
//! of an ordinary, undecorated local function. Plain positional-only (/)
//! and keyword-only (*) separators and ordinary named variadics are
//! supported; parameter annotations and arbitrary defaults are not. There is no
//! intervening statement, dynamic argument evaluation, or body execution
//! that could rebind the function or alter its defaults/code object.

use crate::{
    code::{
        keywords,
        model::{File, Kind, ScopeKind, Span, Tk, NONE},
    },
    scan::Lang,
};

const MAX_ARGS: usize = 16;
const MAX_CALL_TOKENS: usize = 64;

fn is(file: &File, src: &str, i: usize, s: &str) -> bool {
    file.tokens.get(i).is_some_and(|t| t.kind != Tk::Str) && file.text(src, i) == s
}

fn close(file: &File, src: &str, open: usize) -> Option<usize> {
    if !is(file, src, open, "(") {
        return None;
    }
    let end = *file.mate.get(open)?;
    if end == NONE {
        return None;
    }
    let end = end as usize;
    (end > open && is(file, src, end, ")") && file.mate.get(end) == Some(&(open as u32)))
        .then_some(end)
}

fn name(file: &File, src: &str, i: usize) -> bool {
    let text = file.text(src, i);
    let mut bytes = text.bytes();
    file.tokens.get(i).is_some_and(|t| t.kind == Tk::Ident)
        && bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !keywords(Lang::Python).contains(&text)
}

/// Accept only spaces as indentation. Tab/form-feed indentation is not
/// approximated, nor are identifiers after another token on the same line.
fn indentation(src: &str, at: u32) -> Option<usize> {
    let prefix = src.get(..at as usize)?;
    let line = prefix.rfind(['\r', '\n']).map_or(0, |i| i + 1);
    let indent = &prefix[line..];
    indent.bytes().all(|b| b == b' ').then_some(indent.len())
}

struct Params<'a> {
    names: Vec<&'a str>,
    required: [bool; MAX_ARGS],
    positional_only: usize,
    positional: usize,
    varargs: bool,
    kwargs: bool,
    end: usize,
}

fn params<'a>(file: &File, src: &'a str, open: usize) -> Option<Params<'a>> {
    let end = close(file, src, open)?;
    if end - open > MAX_CALL_TOKENS {
        return None;
    }
    let mut names = Vec::new();
    let mut variadic_names = Vec::new();
    let mut varargs = false;
    let mut kwargs = false;
    let mut bare_star = false;
    let mut required = [false; MAX_ARGS];
    let mut positional_only = 0;
    let mut keyword_start = None;
    let mut saw_default = false;
    let mut i = open + 1;
    while i < end {
        if is(file, src, i, "/") {
            // Exactly one positional-only separator, following at least one
            // ordinary positional parameter and preceding any keyword-only
            // section. The comma/end check below requires a bare marker.
            if positional_only != 0 || names.is_empty() || keyword_start.is_some() {
                return None;
            }
            positional_only = names.len();
            i += 1;
        } else if is(file, src, i, "*") || is(file, src, i, "**") {
            let double = is(file, src, i, "**");
            if kwargs || (!double && keyword_start.is_some()) {
                return None;
            }
            if keyword_start.is_none() {
                keyword_start = Some(names.len());
            }
            i += 1;
            if !double && is(file, src, i, ",") {
                bare_star = true;
            } else {
                // An ordinary named variadic is not a bindable formal slot.
                // Its name can be accepted as an extra keyword only by a
                // distinct **kwargs parameter.
                if names.len() + variadic_names.len() >= MAX_ARGS
                    || !name(file, src, i)
                    || file.symbols[file.declaration(i)?].kind != Kind::Parameter
                {
                    return None;
                }
                let p = file.text(src, i);
                if names.contains(&p) || variadic_names.contains(&p) {
                    return None;
                }
                variadic_names.push(p);
                i += 1;
                if double {
                    kwargs = true;
                    if i < end && !(i + 1 == end && is(file, src, i, ",")) {
                        return None;
                    }
                } else {
                    varargs = true;
                }
            }
        } else {
            if kwargs
                || names.len() + variadic_names.len() >= MAX_ARGS
                || !name(file, src, i)
                || file.symbols[file.declaration(i)?].kind != Kind::Parameter
            {
                return None;
            }
            let p = file.text(src, i);
            if names.contains(&p) || variadic_names.contains(&p) {
                return None;
            }
            let slot = names.len();
            names.push(p);
            i += 1;
            if is(file, src, i, "=") {
                if keyword_start.is_none() {
                    saw_default = true;
                }
                i = literal_end(file, src, i + 1)?;
                if i > end {
                    return None;
                }
            } else {
                // The ordinary positional non-default-after-default
                // restriction spans the slash. Keyword-only parameters may
                // be required even after a defaulted keyword-only parameter.
                if keyword_start.is_none() && saw_default {
                    return None;
                }
                required[slot] = true;
            }
        }
        if i == end {
            break;
        }
        if !is(file, src, i, ",") {
            return None;
        }
        i += 1;
    }
    let positional = keyword_start.unwrap_or(names.len());
    (i == end && !(bare_star && keyword_start == Some(names.len()))).then_some(Params {
        names,
        required,
        positional_only,
        positional,
        varargs,
        kwargs,
        end,
    })
}

/// Closed atoms only; notably no f-strings, calls, comprehensions,
/// attribute lookups, starred arguments or arbitrary
/// expressions whose evaluation could mutate the function itself.
fn literal_end(file: &File, src: &str, i: usize) -> Option<usize> {
    let t = file.tokens.get(i)?;
    match t.kind {
        Tk::Number => Some(i + 1),
        Tk::Ident if matches!(file.text(src, i), "True" | "False" | "None") => Some(i + 1),
        Tk::Str => {
            let text = file.text(src, i);
            let quote = text.chars().next()?;
            (matches!(quote, '\'' | '"') && text.len() >= 2 && text.ends_with(quote))
                .then_some(i + 1)
        }
        Tk::Op
            if matches!(file.text(src, i), "+" | "-")
                && file.tokens.get(i + 1)?.kind == Tk::Number =>
        {
            Some(i + 2)
        }
        _ => None,
    }
}

struct Args<'a> {
    positional: usize,
    keywords: Vec<(usize, &'a str)>,
    end: usize,
}

fn args<'a>(file: &File, src: &'a str, open: usize) -> Option<Args<'a>> {
    let end = close(file, src, open)?;
    if end - open > MAX_CALL_TOKENS {
        return None;
    }
    let mut positional = 0;
    let mut keywords = Vec::new();
    let mut i = open + 1;
    while i < end {
        if positional + keywords.len() >= MAX_ARGS {
            return None;
        }
        if name(file, src, i) && is(file, src, i + 1, "=") {
            keywords.push((i, file.text(src, i)));
            i += 2;
        } else {
            if !keywords.is_empty() {
                return None;
            }
            positional += 1;
        }
        i = literal_end(file, src, i)?;
        if i > end {
            return None;
        }
        if i == end {
            break;
        }
        if !is(file, src, i, ",") {
            return None;
        }
        i += 1;
    }
    (i == end).then_some(Args {
        positional,
        keywords,
        end,
    })
}

fn binding_error(
    file: &File,
    call: usize,
    function: &str,
    params: &Params<'_>,
    args: &Args<'_>,
) -> Option<(Span, String)> {
    let at = |i: usize, message| {
        let t = file.tokens.get(i)?;
        Some(((t.start, t.end), message))
    };
    let actual = args.positional;
    let expected = params.positional;
    // Preserve the existing diagnostic for the original supported grammar.
    if !params.varargs
        && !params.kwargs
        && args.keywords.is_empty()
        && params.names.len() == expected
        && params.required[..expected].iter().all(|&required| required)
    {
        if expected == actual {
            return None;
        }
        return {
            at(call, format!(
                "Function `{function}` expects {expected} positional argument{}, but received {actual}.",
                if expected == 1 { "" } else { "s" }
            ))
        };
    }
    if actual > expected && !params.varargs {
        return at(call, format!(
            "Function `{function}` expects at most {expected} positional argument{}, but received {actual}.",
            if expected == 1 { "" } else { "s" }
        ));
    }
    // All inputs were parsed before selecting an error. This avoids
    // drawing a conclusion before a later dynamic argument is evaluated.
    let mut filled = [false; MAX_ARGS];
    filled[..actual.min(expected)].fill(true);
    for (j, &(token, keyword)) in args.keywords.iter().enumerate() {
        if args.keywords[..j].iter().any(|&(_, k)| k == keyword) {
            return at(
                token,
                format!("Function `{function}` received repeated keyword argument `{keyword}`."),
            );
        }
        let Some(slot) = params.names.iter().position(|&p| p == keyword) else {
            if params.kwargs {
                continue;
            }
            return at(
                token,
                format!("Function `{function}` has no parameter named `{keyword}`."),
            );
        };
        if slot < params.positional_only {
            // A positional-only spelling belongs to **kwargs when it
            // exists, not to the positional formal itself.
            if params.kwargs {
                continue;
            }
            return at(
                token,
                format!(
                    "Function `{function}` received positional-only parameter `{keyword}` as a keyword argument."
                ),
            );
        }
        if filled[slot] {
            return at(
                token,
                format!(
                    "Function `{function}` received multiple values for parameter `{keyword}`."
                ),
            );
        }
        filled[slot] = true;
    }
    let missing = filled[..params.names.len()]
        .iter()
        .zip(&params.required)
        .position(|(&present, &required)| required && !present)?;
    at(
        call,
        format!(
            "Function `{function}` is missing required argument `{}`.",
            params.names[missing]
        ),
    )
}

fn first_call(file: &File, src: &str, def: usize) -> Option<(Span, String)> {
    let def_t = file.tokens.get(def)?;
    let col = indentation(src, def_t.start)?;
    let n = def + 1;
    if !name(file, src, n) {
        return None;
    }
    let id = file.declaration(n)?;
    let s = &file.symbols[id];
    if s.kind!=Kind::Function || s.rename_unsafe || s.import.is_some()
        || s.full.0!=def_t.start // no async/decorator recovery
        || file.named(&s.name).any(|other|other!=id)
    {
        return None;
    }
    let scope = file.scopes.get(s.scope as usize)?;
    match scope.kind {
        ScopeKind::File if col == 0 => {}
        ScopeKind::Function if col > 0 => {}
        _ => return None,
    }
    let params = params(file, src, n + 1)?;
    let param_end = params.end;
    if !is(file, src, param_end + 1, ":") {
        return None;
    }
    let body = file.tokens.get(param_end + 2)?;
    if body.end > s.full.1 {
        return None;
    }
    // The parser records the final token of the suite in Symbol.full.
    // Find its immediate successor, not an arbitrary later occurrence.
    let call = file.tokens.partition_point(|t| t.end <= s.full.1);
    let t = file.tokens.get(call)?;
    if call <= param_end + 2
        || file.tokens.get(call - 1)?.end != s.full.1
        || indentation(src, t.start) != Some(col)
        || !src
            .get(s.full.1 as usize..t.start as usize)?
            .contains(['\r', '\n'])
        || !is(file, src, call, &s.name)
        || file.scope_of.get(call).copied() != Some(s.scope)
        || file.declaration(call).is_some()
        || file.roles.contains_key(&(call as u32))
        || file.aliased.contains_key(&(call as u32))
        || file.lookup(&s.name, s.scope, t.start, |_| true) != Some(id)
    {
        return None;
    }
    let args = args(file, src, call + 1)?;
    let end = args.end;
    // Whole direct statement only, never a following attribute, subscript,
    // semicolon expression or explicit line continuation.
    if let Some(next) = file.tokens.get(end + 1) {
        let gap = src.get(file.tokens[end].end as usize..next.start as usize)?;
        if !gap.contains(['\r', '\n']) || gap.contains('\\') {
            return None;
        }
    }
    binding_error(file, call, &s.name, &params, &args)
}

pub(super) fn check(file: &File, src: &str, errors: &mut Vec<(Span, String)>) {
    if file.lang != Lang::Python
        || errors.len() >= super::MAX_DIAGNOSTICS
        || file.rename_incomplete
        || file.rename_member_incomplete
        || [
            "type: ignore",
            "pyright: ignore",
            "mypy: ignore-errors",
            "noqa",
            "pylint: disable",
        ]
        .iter()
        .any(|d| src.contains(d))
        || file.tokens.iter().enumerate().any(|(i, t)| {
            t.kind != Tk::Str
                && (file.text(src, i) == "@"
                    || t.kind == Tk::Ident
                        && (!file.text(src, i).is_ascii()
                            || matches!(
                                file.text(src, i),
                                "import"
                                    | "from"
                                    | "global"
                                    | "nonlocal"
                                    | "class"
                                    | "async"
                                    | "await"
                                    | "yield"
                                    | "eval"
                                    | "exec"
                                    | "globals"
                                    | "locals"
                                    | "vars"
                                    | "getattr"
                                    | "setattr"
                                    | "delattr"
                                    | "compile"
                                    | "__import__"
                                    | "__builtins__"
                                    | "__code__"
                                    | "__defaults__"
                            )))
        })
    {
        return;
    }
    for (i, t) in file.tokens.iter().enumerate() {
        if errors.len() >= super::MAX_DIAGNOSTICS {
            break;
        }
        if t.kind != Tk::Ident || !is(file, src, i, "def") {
            continue;
        }
        if let Some(d) = first_call(file, src, i) {
            errors.push(d);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn checks(src: &str) -> Vec<(Span, String)> {
        let f = crate::code::analyze(Lang::Python, src).unwrap();
        let mut out = vec![];
        check(&f, src, &mut out);
        out
    }
    fn bad(src: &str, span: &str, part: &str) {
        let d = checks(src);
        assert_eq!(d.len(), 1, "{src}: {d:?}");
        let (a, b) = d[0].0;
        assert_eq!(&src[a as usize..b as usize], span);
        assert!(d[0].1.contains(part), "{d:?}");
    }
    #[test]
    fn direct_fixed_arity() {
        bad(
            "def take(a,b):\n    pass\ntake(1)\n",
            "take",
            "expects 2 positional arguments, but received 1",
        );
        bad(
            "def f(a):\n    pass\nf(1,2)\n",
            "f",
            "expects 1 positional argument, but received 2",
        );
        bad(
            "def f():\n    pass\nf(True)\n",
            "f",
            "expects 0 positional arguments, but received 1",
        );
        bad("def f(a,b,):\n    return a\nf()\n", "f", "received 0");
        bad(
            "def outer():\n    def f(a,b):\n        pass\n    f(-1)\n",
            "f",
            "received 1",
        );
        bad("def f(a): pass\nf('x', None)\n", "f", "received 2");
    }
    #[test]
    fn unsupported_and_valid_calls_decline() {
        for src in [
            "def f(a,b):\n    pass\nf(1,2)\n",
            "def f(a=1):\n    pass\nf()\n",
            "def f(*args):\n    pass\nf(1,2,3)\n",
            "def f(**kwargs):\n    pass\nf(a=1)\n",
            "def f(a,/,b):\n    pass\nf(1,2)\n",
            "def f(*,a):\n    pass\nf(a=1)\n",
            "def f(a:int):\n    pass\nf()\n",
            "def f(a):\n    pass\nf(a=1)\n",
            "def f(a):\n    pass\nf(*args)\n",
            "def f(a):\n    pass\nf(g(),1)\n",
            "def f(a):\n    pass\nf(f'{g()}',1)\n",
            "def f(a):\n    pass\nf('a' 'b')\n",
            "def f(a):\n    pass\nf=lambda:None\nf()\n",
            "def f(a):\n    pass\nother()\nf()\n",
            "def f(a):\n    pass\nf(1)\nf()\n",
            "@decorator\ndef f(a):\n    pass\nf()\n",
            "async def f(a):\n    pass\nf()\n",
            "def f(a):\n    yield a\nf()\n",
            "def f(a):\n    pass\nfrom m import f\nf()\n",
            "def outer():\n    global f\n    def f(a):\n        pass\n    f()\n",
            "class C:\n    def f(self,a):\n        pass\nC.f()\n",
            "def f(a):\n    pass\nf() # type: ignore\n",
            "def f(a):\n    pass\nf() # pyright: ignore\n",
            "def f(a):\n    pass\nf() #type: ignore\n",
            "def f(a):\n    pass\nf().attr\n",
            "if condition:\n    def f(a):\n        pass\nf()\n",
        ] {
            assert!(checks(src).is_empty(), "{src}: {:?}", checks(src));
        }
    }
    #[test]
    fn literal_defaults_and_keywords() {
        for (src, span, message) in [
            (
                "def f(a,b=1):\n    pass\nf()\n",
                "f",
                "missing required argument `a`",
            ),
            (
                "def f(a=1):\n    pass\nf(1,2)\n",
                "f",
                "at most 1 positional argument",
            ),
            (
                "def f(a,b=1):\n    pass\nf(b=2)\n",
                "f",
                "missing required argument `a`",
            ),
            (
                "def f(a=1):\n    pass\nf(b=2)\n",
                "b",
                "no parameter named `b`",
            ),
            (
                "def f(a,b=1):\n    pass\nf(1,a=2)\n",
                "a",
                "multiple values for parameter `a`",
            ),
            (
                "def f(a=1):\n    pass\nf(a=1,a=2)\n",
                "a",
                "repeated keyword argument `a`",
            ),
            (
                "def f(a,b):\n    pass\nf(a=1)\n",
                "f",
                "missing required argument `b`",
            ),
            (
                "def outer():\n    def f(a,b=-1):\n        pass\n    f(z=2)\n",
                "z",
                "no parameter named `z`",
            ),
        ] {
            bad(src, span, message);
        }
        for src in [
            "def f(a,b=1):\n    pass\nf(2)\n",
            "def f(a,b=1):\n    pass\nf(b=2,a=-1)\n",
            "def f(a,b='x',c=None):\n    pass\nf(1,c=True,)\n",
            "def f(a=False,b=-2):\n    pass\nf()\n",
            "def f(a=1):\n    pass\nf(a=2)\n",
            "def f(a=g()):\n    pass\nf(b=2)\n",
            "def f(a=1,b):\n    pass\nf()\n",
            "def f(a,a=1):\n    pass\nf()\n",
            "def f(a=1):\n    pass\nf(b=1,a=g())\n",
            "def f(a=1):\n    pass\nf(b=1,**m)\n",
            "def f(a=1):\n    pass\nf(a=1,2)\n",
            "def f(a=1):\n    pass\nf(b=f'{g()}')\n",
            "def f(a=1):\n    pass\nf(b=1,a='x' 'y')\n",
            "def f(a=1):\n    pass\nf=factory()\nf(b=1)\n",
        ] {
            assert!(checks(src).is_empty(), "{src}: {:?}", checks(src));
        }
    }
    #[test]
    fn exact_positional_only_and_keyword_only_binding() {
        for (src, span, message) in [
            (
                "def f(a,/):\n    pass\nf(a=1)\n",
                "a",
                "positional-only parameter `a`",
            ),
            (
                "def f(a,/,b=2):\n    pass\nf(b=3)\n",
                "f",
                "missing required argument `a`",
            ),
            (
                "def f(a=1,/,b=2):\n    pass\nf(a=3)\n",
                "a",
                "positional-only parameter `a`",
            ),
            (
                "def f(a,/,b):\n    pass\nf(1,2,3)\n",
                "f",
                "expects 2 positional arguments, but received 3",
            ),
            (
                "def f(*,a):\n    pass\nf()\n",
                "f",
                "missing required argument `a`",
            ),
            (
                "def f(*,a):\n    pass\nf(1)\n",
                "f",
                "at most 0 positional arguments",
            ),
            (
                "def f(*,a=1,b):\n    pass\nf()\n",
                "f",
                "missing required argument `b`",
            ),
            (
                "def f(a=1,/,b=2,*,k,l=3):\n    pass\nf(1,2,3,k=4)\n",
                "f",
                "at most 2 positional arguments",
            ),
            (
                "def f(a=1,/,b=2,*,k,l=3):\n    pass\nf(1,2)\n",
                "f",
                "missing required argument `k`",
            ),
            (
                "def f(a=1,/,b=2,*,k,l=3):\n    pass\nf(a=1,k=2)\n",
                "a",
                "positional-only parameter `a`",
            ),
            (
                "def f(a,/,b,*,c):\n    pass\nf(1,2,b=3,c=4)\n",
                "b",
                "multiple values for parameter `b`",
            ),
            (
                "def f(a,/,b,*,c):\n    pass\nf(1,2,d=3,c=4)\n",
                "d",
                "no parameter named `d`",
            ),
            (
                "def f(a,/,b,*,c):\n    pass\nf(1,2,c=3,c=4)\n",
                "c",
                "repeated keyword argument `c`",
            ),
            (
                "def f(a,/,*,b):\n    pass\nf(a=1,b=2)\n",
                "a",
                "positional-only parameter `a`",
            ),
            (
                "def outer():\n    def f(a,/,*,b):\n        pass\n    f(1)\n",
                "f",
                "missing required argument `b`",
            ),
        ] {
            bad(src, span, message);
        }
        for src in [
            "def f(a,/):\n    pass\nf(1)\n",
            "def f(a,/,):\n    pass\nf(1,)\n",
            "def f(a,/,b=2):\n    pass\nf(1,b=3)\n",
            "def f(a=1,/,b=2):\n    pass\nf(b=3)\n",
            "def f(*,a=1,b):\n    pass\nf(b=2)\n",
            "def f(*,a=1,b):\n    pass\nf(a=2,b=3)\n",
            "def f(a=1,/,b=2,*,k,l=3):\n    pass\nf(k=1)\n",
            "def f(a=1,/,b=2,*,k,l=3):\n    pass\nf(1,2,k=3)\n",
            "def f(a,/,b,*,c):\n    pass\nf(1,b=2,c=3)\n",
            "def f(a,/,*,b=2):\n    pass\nf(1)\n",
            // Named variadics with correct bindings, or unsupported
            // dynamic argument expansions and computed defaults.
            "def f(a,/,**kwargs):\n    pass\nf(1,a=2)\n",
            "def f(a,/,*args,b):\n    pass\nf(1,2,3,b=4)\n",
            "def f(a,/,*,b):\n    pass\nf(*seq,b=4)\n",
            "def f(a,/,*,b):\n    pass\nf(1,**opts)\n",
            "def f(a,/,*,b=make()):\n    pass\nf()\n",
            "def f(a,/,*,b):\n    pass\nf(1,b=g())\n",
            // Invalid parameter separator positions cannot serve as a
            // proof of the runtime function signature.
            "def f(/,a):\n    pass\nf()\n",
            "def f(a,/,/):\n    pass\nf()\n",
            "def f(a,*,b,/):\n    pass\nf()\n",
            "def f(a,*):\n    pass\nf()\n",
            "def f(a,*,):\n    pass\nf()\n",
            "def f(a=1,/,b):\n    pass\nf()\n",
            "def f(a,/,a):\n    pass\nf()\n",
            "def f(a,/,*,a):\n    pass\nf()\n",
            "def f(a,/,*,*,b):\n    pass\nf()\n",
        ] {
            assert!(checks(src).is_empty(), "{src}: {:?}", checks(src));
        }
    }
    #[test]
    fn ordinary_named_variadics_keep_exact_required_and_duplicate_bindings() {
        for (src, span, part) in [
            (
                "def f(a,*args):\n    pass\nf()\n",
                "f",
                "missing required argument `a`",
            ),
            (
                "def f(a,*args):\n    pass\nf(1,a=2)\n",
                "a",
                "multiple values for parameter `a`",
            ),
            (
                "def f(a,*args):\n    pass\nf(1,args=2)\n",
                "args",
                "no parameter named `args`",
            ),
            (
                "def f(a,*args,b):\n    pass\nf(1,2,3)\n",
                "f",
                "missing required argument `b`",
            ),
            (
                "def f(a,**kwargs):\n    pass\nf()\n",
                "f",
                "missing required argument `a`",
            ),
            (
                "def f(a,**kwargs):\n    pass\nf(1,2)\n",
                "f",
                "at most 1 positional argument",
            ),
            (
                "def f(a,/,**kwargs):\n    pass\nf(a=2)\n",
                "f",
                "missing required argument `a`",
            ),
            (
                "def f(a,/,*args,b,**kwargs):\n    pass\nf(1,2,c=3)\n",
                "f",
                "missing required argument `b`",
            ),
            (
                "def f(**kwargs):\n    pass\nf(x=1,x=2)\n",
                "x",
                "repeated keyword argument `x`",
            ),
            (
                "def f(*args,**kwargs):\n    pass\nf(1,x=1,x=2)\n",
                "x",
                "repeated keyword argument `x`",
            ),
        ] {
            bad(src, span, part);
        }
        for src in [
            "def f(a,*args):\n    pass\nf(1,2,3)\n",
            "def f(a,*args,b):\n    pass\nf(1,2,3,b=4)\n",
            "def f(a,**kwargs):\n    pass\nf(a=1,kwargs=2)\n",
            "def f(a,/,**kwargs):\n    pass\nf(1,a=2)\n",
            "def f(a=1,/,**kwargs):\n    pass\nf(a=2)\n",
            "def f(a,*,b,**kwargs):\n    pass\nf(1,b=2,x=3)\n",
            "def f(*args,**kwargs):\n    pass\nf(1,args=2,kwargs=3)\n",
            "def f(*args,):\n    pass\nf()\n",
            "def f(**kwargs,):\n    pass\nf()\n",
            "def f(*args,**kwargs):\n    pass\nf(*x)\n",
            "def f(*args,**kwargs):\n    pass\nf(**x)\n",
            "def f(*args: tuple, b):\n    pass\nf()\n",
            "def f(*,**kwargs):\n    pass\nf()\n",
            "def f(*args,args):\n    pass\nf()\n",
            "def f(a,**kwargs,b):\n    pass\nf()\n",
        ] {
            assert!(checks(src).is_empty(), "{src}: {:?}", checks(src));
        }
    }
    #[test]
    fn bounded_arity_pass() {
        let mut src = String::new();
        for i in 0..64 {
            src.push_str(&format!("def f{i}(a):\n    pass\nf{i}()\n"));
        }
        assert_eq!(checks(&src).len(), super::super::MAX_DIAGNOSTICS);
    }
}
