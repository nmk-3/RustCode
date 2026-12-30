//! Boolean when-expression exhaustiveness in a deliberately closed local
//! Kotlin subset. Boolean literal subjects (or a directly adjacent local
//! val initialized by one) need both literal branches or an else. No
//! type resolution, overloads, condition expressions or statement-mode
//! language-version assumptions.
use crate::{
    code::{
        keywords,
        model::{File, Kind, ScopeKind, Span, Tk, NONE},
    },
    scan::Lang,
};

fn plain_name(file: &File, src: &str, i: usize) -> bool {
    let Some(t) = file.tokens.get(i) else {
        return false;
    };
    let name = file.text(src, i);
    let mut bytes = name.bytes();
    t.kind == Tk::Ident
        && bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !name.bytes().all(|b| b == b'_')
        && !keywords(Lang::Kotlin).contains(&name)
        && t.start
            .checked_sub(1)
            .is_none_or(|at| src.as_bytes().get(at as usize) != Some(&b'`'))
        && src.as_bytes().get(t.end as usize) != Some(&b'`')
}

fn gap<'a>(file: &File, src: &'a str, a: usize, b: usize) -> Option<&'a str> {
    let a = file.tokens.get(a)?.end as usize;
    let b = file.tokens.get(b)?.start as usize;
    let text = src.get(a..b)?;
    text.bytes()
        .all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
        .then_some(text)
}

fn pair(file: &File, src: &str, open: usize, left: &str, right: &str) -> Option<usize> {
    if file.text(src, open) != left {
        return None;
    }
    let close = *file.mate.get(open)? as usize;
    (close > open && file.text(src, close) == right && file.mate.get(close) == Some(&(open as u32)))
        .then_some(close)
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

fn local_binding(file: &File, src: &str, name: usize, allow_var: bool) -> Option<usize> {
    if !plain_name(file, src, name) || name == 0 || file.text(src, name + 1) != "=" {
        return None;
    }
    let kind = match file.text(src, name - 1) {
        "val" => Kind::Constant,
        "var" if allow_var => Kind::Variable,
        _ => return None,
    };
    let id = file.declaration(name)?;
    let symbol = &file.symbols[id];
    let token = file.tokens[name];
    (symbol.kind == kind
        && symbol.at == (token.start, token.end)
        && symbol.name.as_ref() == file.text(src, name)
        && !symbol.rename_unsafe
        && symbol.import.is_none()
        && file.scope_of.get(name) == Some(&symbol.scope)
        && local_function(file, symbol.scope))
    .then_some(id)
}

/// A subject name means only one immediately preceding ordinary local val
/// initialized directly by true/false. No type annotation, lookup of a
/// property/import, reassignment, capture, or intervening statement.
fn adjacent_boolean(file: &File, src: &str, out: usize, subject: usize) -> bool {
    if !plain_name(file, src, subject)
        || file.declaration(subject).is_some()
        || file.roles.contains_key(&(subject as u32))
        || file.aliased.contains_key(&(subject as u32))
    {
        return false;
    }
    let mut named = file.named(file.text(src, subject));
    let Some(id) = named.next() else {
        return false;
    };
    if named.next().is_some() {
        return false;
    }
    let s = &file.symbols[id];
    let name = file.tokens.partition_point(|t| t.start < s.at.0);
    if local_binding(file, src, name, false) != Some(id)
        || !matches!(file.text(src, name + 2), "true" | "false")
        || file.scope_of.get(out) != Some(&s.scope)
        || s.from > file.tokens[subject].start
    {
        return false;
    }
    let initial = name + 2;
    if initial + 1 == out {
        return gap(file, src, initial, out).is_some_and(|text| text.contains(['\r', '\n']));
    }
    initial + 2 == out
        && file.text(src, initial + 1) == ";"
        && gap(file, src, initial, initial + 1).is_some()
        && gap(file, src, initial + 1, out).is_some()
}

fn literal(file: &File, src: &str, i: usize) -> bool {
    let text = file.text(src, i);
    match file.tokens.get(i).map(|t| t.kind) {
        Some(Tk::Ident) => matches!(text, "true" | "false"),
        Some(Tk::Number) => {
            let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
            let decimal = |s: &str| digits(s) && (s.len() == 1 || !s.starts_with('0'));
            if decimal(text) {
                text.parse::<u64>().is_ok_and(|v| v <= i64::MAX as u64)
            } else if text
                .split_once('.')
                .is_some_and(|(a, b)| decimal(a) && digits(b))
            {
                text.parse::<f64>().is_ok_and(|n| {
                    n.is_finite() && (n != 0.0 || text.bytes().all(|b| matches!(b, b'0' | b'.')))
                })
            } else {
                false
            }
        }
        Some(Tk::Str) => {
            let Some(quote) = text.chars().next().filter(|c| matches!(c, '\'' | '"')) else {
                return false;
            };
            let Some(body) = text.strip_prefix(quote).and_then(|b| b.strip_suffix(quote)) else {
                return false;
            };
            !body
                .chars()
                .any(|c| c.is_control() || c == '\\' || c == quote || c == '$')
                && (quote != '\'' || body.chars().count() == 1 && body.encode_utf16().count() == 1)
        }
        _ => false,
    }
}

fn missing_branch(file: &File, src: &str, out: usize) -> Option<(usize, &'static str)> {
    local_binding(file, src, out + 1, true)?;
    let when = out + 3;
    if file.text(src, when) != "when" {
        return None;
    }
    let subject = when + 2;
    if pair(file, src, when + 1, "(", ")")? != subject + 1 {
        return None;
    }
    // A normal literal local declaration, or the exact adjacent binding whose
    // name independently proves the Boolean subject.
    if matches!(file.text(src, subject), "true" | "false") {
        if out == 0 || !matches!(file.text(src, out - 1), "{" | ";" | "}") {
            return None;
        }
    } else if !adjacent_boolean(file, src, out, subject) {
        return None;
    }
    let end = pair(file, src, subject + 2, "{", "}")?;
    // Ensure the when is the complete direct local initializer, not a
    // receiver, operator, or continuation expression after the close.
    if !(matches!(file.text(src, end + 1), ";" | "}")
        || matches!(file.text(src, end + 1), "val" | "var" | "return")
            && gap(file, src, end, end + 1).is_some_and(|s| s.contains(['\r', '\n'])))
    {
        return None;
    }
    let mut seen_true = false;
    let mut seen_false = false;
    let mut seen_else = false;
    let mut i = subject + 3;
    while i < end {
        if seen_else || i + 2 >= end || file.text(src, i + 1) != "->" {
            return None;
        }
        match file.text(src, i) {
            "true" if !seen_true => seen_true = true,
            "false" if !seen_false => seen_false = true,
            "else" => seen_else = true,
            // Combined conditions, guards, duplicate branches, expressions
            // and unresolved subject types are never approximated.
            _ => return None,
        }
        let first = i + 2;
        // A branch with a literal expression or an exact block containing
        // just that literal has the same coverage. Don't approximate nested
        // control flow or other statements.
        let body = if literal(file, src, first) {
            first
        } else {
            let close = pair(file, src, first, "{", "}")?;
            if close >= end
                || !literal(file, src, first + 1)
                || !(close == first + 2 || close == first + 3 && file.text(src, first + 2) == ";")
            {
                return None;
            }
            close
        };
        i = body + 1;
        if i < end {
            if file.text(src, i) == ";" {
                gap(file, src, body, i)?;
                i += 1;
            } else if !gap(file, src, body, i)?.contains(['\r', '\n']) {
                return None;
            }
        }
    }
    if seen_else || seen_true && seen_false {
        return None;
    }
    Some((
        when,
        match (seen_true, seen_false) {
            (true, false) => "false",
            (false, true) => "true",
            (false, false) => "both",
            (true, true) => return None,
        },
    ))
}

pub(super) fn check(file: &File, src: &str, errors: &mut Vec<(Span, String)>) {
    if file.lang != Lang::Kotlin
        || src.len() > super::MAX_TEXT_BYTES
        || file.tokens.len() > super::MAX_TOKENS
        || !file.errors.is_empty()
        || file.rename_incomplete
        || file.rename_member_incomplete
        || errors.len() >= super::MAX_DIAGNOSTICS
    {
        return;
    }
    for (i, t) in file.tokens.iter().enumerate() {
        if errors.len() >= super::MAX_DIAGNOSTICS {
            break;
        }
        if t.kind != Tk::Ident || !matches!(file.text(src, i), "val" | "var") {
            continue;
        }
        let Some((at, missing)) = missing_branch(file, src, i) else {
            continue;
        };
        let token = file.tokens[at];
        errors.push((
            (token.start, token.end),
            if missing == "both" {
                "Boolean 'when' expression must be exhaustive; add the 'true' and 'false' branches or an 'else' branch.".into()
            } else {
                format!("Boolean 'when' expression must be exhaustive; add the '{missing}' branch or an 'else' branch.")
            },
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn diagnostics(src: &str) -> Vec<(Span, String)> {
        let file = crate::code::analyze(Lang::Kotlin, src).unwrap();
        let mut errors = Vec::new();
        check(&file, src, &mut errors);
        errors
    }
    #[test]
    fn exact_boolean_when_missing_branch() {
        for (src, branch) in [
            ("fun f(){val out=when(true){true->1}}", "false"),
            ("fun f(){val out=when(false){false->2}}", "true"),
            ("fun f(){var out=when(true){true->1}}", "false"),
            ("fun f(){val out=when(true){true->{1}}}", "false"),
            ("fun f(){val out=when(false){false->{2;}}}", "true"),
            (
                "fun f(){val flag=true;val out=when(flag){true->1}}",
                "false",
            ),
            (
                "fun f(){\n val flag=false\n val out=when(flag){\n false->2\n }\n}",
                "true",
            ),
        ] {
            let found = diagnostics(src);
            assert_eq!(found.len(), 1, "{src:?}: {found:?}");
            let ((a, b), m) = &found[0];
            assert_eq!(&src[*a as usize..*b as usize], "when");
            assert!(m.contains(&format!("add the '{branch}' branch")), "{m}");
        }
        let found = diagnostics(
            "fun f(){val out=when(true){true->1}} fun g(){val out=when(false){false->2}}",
        );
        assert_eq!(found.len(), 2, "{found:?}");
        for src in [
            "fun f(){val out=when(true){}}",
            "fun f(){var out=when(false){}}",
        ] {
            let found = diagnostics(src);
            assert_eq!(found.len(), 1, "{src:?}: {found:?}");
            assert!(found[0].1.contains("add the 'true' and 'false' branches"));
        }
    }
    #[test]
    fn exhaustive_and_uncertain_forms_are_not_guessed() {
        for src in [
            "fun f(){val out=when(true){true->1;false->2}}",
            "fun f(){val out=when(true){true->1;else->2}}",
            "fun f(){val out=when(true){else->2}}",
            "fun f(){val out=when(true){true,false->1}}",
            "fun f(){when(true){true->1}}",
            "fun f(){val out=when(true){true if flag->1}}",
            "fun f(){val out=when(true){true->{1};false->{2}}}",
            "fun f(){val out=when(true){true->{1+2}}}",
            "fun f(){val out=when(true){true->1+2}}",
            "fun f(){val out=when(true){true->1;true->2}}",
            "fun f(){when(true){}}",
            "fun f(flag:Boolean){val out=when(flag){true->1}}",
            "fun f(){var flag=true;val out=when(flag){true->1}}",
            "fun f(){val flag:Boolean=true;val out=when(flag){true->1}}",
            "fun f(){val flag=true;other();val out=when(flag){true->1}}",
            "fun f(){val flag=true;run{val flag=false;val out=when(flag){true->1}}}",
            "fun f(){val out=when(true){true->1}.toString()}",
            "fun f(){val out=when(true){true->1",
        ] {
            assert!(diagnostics(src).is_empty(), "{src:?}");
        }
    }
}
