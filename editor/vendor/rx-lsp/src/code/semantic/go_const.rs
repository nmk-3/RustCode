//! Diagnose only a local constant's immediate direct assignment. A
//! complete local binding proof does not depend on package-level names,
//! imported types, constant folding, or runtime evaluation.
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
    let name = file.text(src, i);
    let mut bytes = name.bytes();
    file.tokens.get(i).is_some_and(|t| t.kind == Tk::Ident)
        && name != "_"
        && name.len() <= 128
        && bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !keywords(Lang::Go).contains(&name)
}

fn closed_literal(file: &File, src: &str, start: usize) -> Option<usize> {
    // Plain decimal integers and simple quoted strings/runes only.
    // No shadowable names (including true/false), calls, escapes,
    // grouped/composite/folded expressions or contextual numeric widths.
    let signed = is(file, src, start, "+") || is(file, src, start, "-");
    let i = start + usize::from(signed);
    let t = file.tokens.get(i)?;
    let text = file.text(src, i);
    match t.kind {
        Tk::Number => {
            let digits = text.as_bytes();
            if digits.is_empty()
                || digits.len() > 18
                || !digits.iter().all(u8::is_ascii_digit)
                || digits.len() > 1 && digits[0] == b'0'
            {
                return None;
            }
        }
        Tk::Str if !signed => {
            let quote = text.as_bytes().first().copied()?;
            if !matches!(quote, b'\'' | b'"') || text.len() < 2 {
                return None;
            }
            let content = text.as_bytes().get(1..text.len() - 1)?;
            if text.as_bytes().last().copied()? != quote
                || quote == b'\'' && content.len() != 1
                || !content
                    .iter()
                    .all(|&b| (b' '..=b'~').contains(&b) && b != quote && b != b'\\')
            {
                return None;
            }
        }
        _ => return None,
    }
    Some(i + 1)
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

fn statement_end(file: &File, src: &str, next: usize) -> Option<usize> {
    if is(file, src, next, ";") {
        Some(next + 1)
    } else if is(file, src, next, "}") || newline(file, src, next.checked_sub(1)?, next) {
        Some(next)
    } else {
        None
    }
}

fn local_scope(file: &File, mut scope: u32) -> bool {
    let mut in_function = false;
    for _ in 0..64 {
        if scope == 0 {
            return in_function;
        }
        let Some(s) = file.scopes.get(scope as usize) else {
            return false;
        };
        match s.kind {
            ScopeKind::Function => in_function = true,
            ScopeKind::Block => {}
            _ => return false,
        }
        scope = s.parent;
    }
    false
}

fn finding(file: &File, src: &str, keyword: usize) -> Option<(Span, String)> {
    let prior = keyword.checked_sub(1)?;
    // The declaration begins a statement, rather than a header/label/
    // grouped declaration. Ordinary prior complete statements are allowed
    // only with an explicit delimiter.
    if !is(file, src, prior, "{") && !is(file, src, prior, ";") {
        return None;
    }
    let name = keyword + 1;
    if !ident(file, src, name) || !is(file, src, name + 1, "=") {
        return None;
    }
    let init_end = closed_literal(file, src, name + 2)?;
    let id = file.declaration(name)?;
    let sym = &file.symbols[id];
    let scope = sym.scope;
    let decl = file.tokens.get(name)?;
    if sym.kind != Kind::Constant
        || sym.import.is_some()
        || sym.rename_unsafe
        || sym.at != (decl.start, decl.end)
        || sym.full != (decl.start, file.tokens.get(init_end - 1)?.end)
        || !local_scope(file, scope)
        || file.scope_of.get(name).copied() != Some(scope)
    {
        return None;
    }
    let mut names = file.named(&sym.name);
    if names.next() != Some(id) || names.next().is_some() {
        return None;
    }
    let lhs = statement_end(file, src, init_end)?;
    let token = file.tokens.get(lhs)?;
    if !ident(file, src, lhs)
        || file.text(src, lhs) != sym.name.as_ref()
        || token.start < sym.from
        || file.scope_of.get(lhs).copied() != Some(scope)
        || file.declaration(lhs).is_some()
        || file.roles.contains_key(&(lhs as u32))
        || file.aliased.contains_key(&(lhs as u32))
        || file.lookup(&sym.name, scope, token.start, |_| true) != Some(id)
        || !is(file, src, lhs + 1, "=")
    {
        return None;
    }
    let rhs_end = closed_literal(file, src, lhs + 2)?;
    statement_end(file, src, rhs_end)?;
    Some((
        (token.start, token.end),
        format!("Cannot assign to constant '{}'.", sym.name),
    ))
}

pub(super) fn check(file: &File, src: &str, errors: &mut Vec<(Span, String)>) {
    if file.lang != Lang::Go
        || file.rename_incomplete
        || file.rename_member_incomplete
        || !file.errors.is_empty()
        || !is(file, src, 0, "package")
        || src.contains("//go:")
        || src.contains("// +build")
        || src.contains("//+build")
        || file.tokens.iter().enumerate().any(|(i, token)| {
            token.kind == Tk::Ident && (!file.text(src, i).is_ascii() || is(file, src, i, "import"))
        })
    {
        return;
    }
    for (i, token) in file.tokens.iter().enumerate() {
        if errors.len() >= super::MAX_DIAGNOSTICS {
            break;
        }
        if token.kind == Tk::Ident && is(file, src, i, "const") {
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
        let file = crate::code::analyze(Lang::Go, src).unwrap();
        let mut out = vec![];
        check(&file, src, &mut out);
        out
    }

    #[test]
    fn exact_constant_assignment() {
        for body in [
            "const x=1; x=2",
            "const x=1\nx=2",
            "const x=-1; x=2",
            "const x=\"a\"; x=\"b\"",
            "const x='a'; x='b'",
            "{const x=1; x=2}",
        ] {
            let src = format!("package demo\nfunc f(){{{body}}}");
            let out = checks(&src);
            assert_eq!(out.len(), 1, "{src}: {out:?}");
            let (a, b) = out[0].0;
            assert_eq!(&src[a as usize..b as usize], "x");
            assert!(a as usize > src.find("x").unwrap());
            assert_eq!(out[0].1, "Cannot assign to constant 'x'.");
        }
    }

    #[test]
    fn unsupported_or_valid_decline() {
        for body in [
            "const x=1; _=x",
            "const x=1; {x:=2; x=3;_=x};_=x",
            "const x=1; {var x=2; x=3;_=x};_=x",
            "var x=1; x=2;_=x",
            "const x=1; x,y:=2,3;_,_=x,y",
            "const x=1; {x=2}",
            "const x=1; x+=2",
            "const x=1; x++",
            "const(x=1);x=2",
            "const x int=1;x=2",
            "const x=1; x,y=2,3",
            "const x=1; x=f()",
            "const x=true; x=false",
            "const x=1; label: x=2",
            "const x=1; x:=2",
            "const x=1; other();x=2",
        ] {
            let src = format!("package demo\nfunc f(){{{body}}}");
            assert!(checks(&src).is_empty(), "{src}: {:?}", checks(&src));
        }
        assert!(checks("package demo\nconst x=1\nfunc f(){x=2}").is_empty());
    }
}
