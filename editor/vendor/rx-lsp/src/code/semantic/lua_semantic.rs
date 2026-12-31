//! Very small compile-error subset for Lua. Explicit <const> establishes
//! the Lua 5.4 grammar locally; no runtime type or control-flow inference.
//! Same-block duplicate labels and missing spellings in the complete local
//! label inventory are checked independently; no jump visibility inference.
use crate::{
    code::{
        keywords,
        model::{File, Kind, Role, ScopeKind, Span, Tk},
    },
    scan::Lang,
};
use std::collections::{HashMap, HashSet};

fn is(file: &File, src: &str, i: usize, word: &str) -> bool {
    file.tokens.get(i).is_some_and(|t| t.kind != Tk::Str) && file.text(src, i) == word
}

fn ident(file: &File, src: &str, i: usize) -> bool {
    let name = file.text(src, i);
    let mut bytes = name.bytes();
    file.tokens.get(i).is_some_and(|t| t.kind == Tk::Ident)
        && name.len() <= 128
        && bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !keywords(Lang::Lua).contains(&name)
}

fn closed_literal(file: &File, src: &str, start: usize) -> Option<usize> {
    let negative = is(file, src, start, "-");
    let i = start + usize::from(negative);
    let t = file.tokens.get(i)?;
    let word = file.text(src, i);
    match t.kind {
        Tk::Number => {
            let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
            if word.len() > 18
                || !(digits(word)
                    || word
                        .split_once('.')
                        .is_some_and(|(a, b)| digits(a) && digits(b)))
            {
                return None;
            }
        }
        Tk::Ident if !negative && matches!(word, "true" | "false" | "nil") => {}
        Tk::Str if !negative => {
            let quote = word.as_bytes().first().copied()?;
            if !matches!(quote, b'\'' | b'"') || word.len() < 2 {
                return None;
            }
            let content = word.as_bytes().get(1..word.len() - 1)?;
            if word.as_bytes().last().copied()? != quote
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
        .is_some_and(|gap| gap.contains(['\n', '\r']))
}

fn statement_start(file: &File, src: &str, at: usize) -> bool {
    let Some(prev) = at.checked_sub(1) else {
        return true;
    };
    matches!(
        file.text(src, prev),
        ";" | "do" | "then" | "else" | "repeat" | ")"
    ) && file.tokens[prev].kind != Tk::Str
        || newline(file, src, prev, at)
}

fn assignment_end(file: &File, src: &str, at: usize) -> bool {
    // Lua has no newline-based semicolon insertion. Restrict the end to
    // EOF, an explicit semicolon, or an actual block/branch terminator;
    // a following operator/name is not an independently proven value.
    at == file.tokens.len()
        || [";", "end", "else", "elseif", "until"]
            .iter()
            .any(|word| is(file, src, at, word))
}

fn ordinary_scope(file: &File, mut scope: u32) -> bool {
    for _ in 0..64 {
        if scope == 0 {
            return true;
        }
        let Some(s) = file.scopes.get(scope as usize) else {
            return false;
        };
        if !matches!(s.kind, ScopeKind::Function | ScopeKind::Block) {
            return false;
        }
        scope = s.parent;
    }
    false
}

// In Lua, ordinary control-flow blocks do not change the enclosing
// function or chunk's vararg/loop eligibility. Walk only exact nested
// lexical Block scopes and decline on malformed spans or other scope kinds.
fn lexical_context(file: &File, at: usize) -> Option<u32> {
    let token = file.tokens.get(at)?;
    let mut id = *file.scope_of.get(at)?;
    for _ in 0..64 {
        let scope = file.scopes.get(id as usize)?;
        if token.start < scope.span.0 || token.end > scope.span.1 {
            return None;
        }
        if scope.kind == ScopeKind::Function || id == 1 && scope.kind == ScopeKind::Block {
            return Some(id);
        }
        if scope.kind != ScopeKind::Block || scope.parent >= id {
            return None;
        }
        let parent = file.scopes.get(scope.parent as usize)?;
        if scope.span.0 < parent.span.0 || scope.span.1 > parent.span.1 {
            return None;
        }
        id = scope.parent;
    }
    None
}

/// An exact semicolon or physical line break after a proven complete
/// declaration. Lua does not insert semicolons: the caller additionally
/// confirms each next statement's full parser span.
fn next_simple(file: &File, src: &str, end: usize) -> Option<usize> {
    if is(file, src, end, ";") {
        Some(end + 1)
    } else if newline(file, src, end.checked_sub(1)?, end) {
        Some(end)
    } else {
        None
    }
}

/// One independent plain local with exact single scalar initializer and
/// parser declaration span, in the same lexical block as the const. No
/// attributes, multiple formals, calls, construction or same-name shadow.
fn unrelated_local(
    file: &File,
    src: &str,
    at: usize,
    constant_name: &str,
    scope: u32,
) -> Option<usize> {
    let name = at + 1;
    if !is(file, src, at, "local")
        || !ident(file, src, name)
        || file.text(src, name) == constant_name
        || !is(file, src, name + 1, "=")
    {
        return None;
    }
    let end = closed_literal(file, src, name + 2)?;
    let sym = &file.symbols[file.declaration(name)?];
    let token = file.tokens.get(name)?;
    if sym.kind != Kind::Variable
        || sym.scope != scope
        || sym.rename_unsafe
        || sym.import.is_some()
        || sym.at != (token.start, token.end)
        || sym.full != (file.tokens[at].start, file.tokens.get(end - 1)?.end)
        || sym.head != sym.full
        || sym.from != sym.full.1
        || (at..end).any(|i| file.scope_of.get(i).copied() != Some(scope))
    {
        return None;
    }
    next_simple(file, src, end)
}

fn constant(file: &File, src: &str, at: usize) -> Option<(Span, String)> {
    let name = at + 1;
    if !statement_start(file, src, at)
        || !ident(file, src, name)
        || !is(file, src, name + 1, "<")
        || !(is(file, src, name + 2, "const") || is(file, src, name + 2, "close"))
        || !is(file, src, name + 3, ">")
        || !is(file, src, name + 4, "=")
        || file.roles.get(&((name + 2) as u32)) != Some(&Role::Ignore)
    {
        return None;
    }
    let end = closed_literal(file, src, name + 5)?;
    // Lua 5.4 to-be-closed locals cannot be reassigned either. Restrict the
    // initial value to nil/false, which need no closing metamethod.
    if is(file, src, name + 2, "close")
        && !(is(file, src, name + 5, "nil") || is(file, src, name + 5, "false"))
    {
        return None;
    }
    let id = file.declaration(name)?;
    let s = &file.symbols[id];
    let t = file.tokens.get(name)?;
    if s.kind != Kind::Variable
        || s.import.is_some()
        || s.rename_unsafe
        || s.at != (t.start, t.end)
        || s.full != (file.tokens[at].start, file.tokens.get(end - 1)?.end)
        || !ordinary_scope(file, s.scope)
        || file.scope_of.get(name).copied() != Some(s.scope)
    {
        return None;
    }
    let mut names = file.named(&s.name);
    if names.next() != Some(id) || names.next().is_some() {
        return None;
    }
    // Explicit delimiter or physical line break before the exact bare
    // assignment grammar below; the declaration's complete parser span
    // independently excludes expression continuation.
    let mut lhs = next_simple(file, src, end)?;
    // A bounded sequence of independent exact local declarations cannot
    // change the constant's lexical identity. Stop at any other statement
    // rather than approximating arbitrary control flow or binding changes.
    let mut skipped = 0;
    while is(file, src, lhs, "local") {
        if skipped >= 8 || lhs - at > 64 {
            return None;
        }
        lhs = unrelated_local(file, src, lhs, &s.name, s.scope)?;
        skipped += 1;
    }
    if lhs - at > 64 {
        return None;
    }
    let token = file.tokens.get(lhs)?;
    if !ident(file, src, lhs)
        || file.text(src, lhs) != s.name.as_ref()
        || token.start < s.from
        || file.scope_of.get(lhs).copied() != Some(s.scope)
        || file.declaration(lhs).is_some()
        || file.roles.contains_key(&(lhs as u32))
        || file.aliased.contains_key(&(lhs as u32))
        || file.lookup(&s.name, s.scope, token.start, |_| true) != Some(id)
        || !is(file, src, lhs + 1, "=")
    {
        return None;
    }
    let rhs_end = closed_literal(file, src, lhs + 2)?;
    if !assignment_end(file, src, rhs_end) {
        return None;
    }
    Some((
        (token.start, token.end),
        format!("Cannot assign to constant '{}'.", s.name),
    ))
}

fn label(file: &File, src: &str, at: usize) -> Option<(usize, u32)> {
    let n = at + 1;
    if !is(file, src, at, "::")
        || !ident(file, src, n)
        || !is(file, src, at + 2, "::")
        || file.roles.get(&(n as u32)) != Some(&Role::Ignore)
    {
        return None;
    }
    let scope = *file.scope_of.get(n)?;
    if !ordinary_scope(file, scope)
        || file.scope_of.get(at).copied() != Some(scope)
        || file.scope_of.get(at + 2).copied() != Some(scope)
    {
        return None;
    }
    Some((n, scope))
}

/// Equal labels in the same uninterrupted lexical block are duplicate
/// declarations, regardless of ordinary intervening statements. We never
/// carry this inventory across a lexical block boundary: parser recovery
/// cannot make labels in different branches look equal.
fn duplicate_label<'a>(
    file: &File,
    src: &'a str,
    at: usize,
    seen: &mut HashMap<(u32, &'a str), usize>,
) -> Option<(Span, String)> {
    let (name_at, scope) = label(file, src, at)?;
    let name = file.text(src, name_at);
    // The role-marked complete label itself proves the statement spelling.
    // A sequence of labels does not require newline or semicolon separators.
    let duplicate = seen.insert((scope, name), name_at).is_some();
    if !duplicate {
        return None;
    }
    let t = &file.tokens[name_at];
    Some((
        (t.start, t.end),
        format!("Label '{name}' is already defined in this block."),
    ))
}

/// Only a missing spelling in the *entire* token inventory is definite
/// here. Even a matching label in a different or unknown scope suppresses
/// this diagnostic; visibility and jumps into local declarations are not
/// approximated. The lexical inventory is independent of label roles so
/// parser recovery cannot unnecessarily discard a possible target.
fn missing_label(
    file: &File,
    src: &str,
    at: usize,
    labels: &HashSet<&str>,
) -> Option<(Span, String)> {
    let n = at + 1;
    if !statement_start(file, src, at)
        || !ident(file, src, n)
        || file.roles.get(&(n as u32)) != Some(&Role::Ignore)
        || file.declaration(n).is_some()
        || file.aliased.contains_key(&(n as u32))
    {
        return None;
    }
    let scope = *file.scope_of.get(n)?;
    if !ordinary_scope(file, scope) || file.scope_of.get(at).copied() != Some(scope) {
        return None;
    }
    let end = n + 1;
    if !(assignment_end(file, src, end)
        || is(file, src, end, "::")
        || (newline(file, src, n, end)
            && [
                "local", "return", "goto", "if", "do", "while", "for", "repeat", "function",
            ]
            .iter()
            .any(|word| is(file, src, end, word))))
    {
        return None;
    }
    let name = file.text(src, n);
    if labels.contains(name) {
        return None;
    }
    let t = &file.tokens[n];
    Some((
        (t.start, t.end),
        format!("No label named '{name}' exists for this goto."),
    ))
}

/// A direct break in the exact chunk or ordinary function body is invalid
/// when that whole lexical context has no possible loop opener. A loop in
/// any nested region is a conservative veto. A function does not inherit
/// loop context from its enclosing function or block.
fn outside_loop(file: &File, src: &str, at: usize, loops: &[usize]) -> Option<(Span, String)> {
    if !statement_start(file, src, at)
        || file.roles.contains_key(&(at as u32))
        || file.declaration(at).is_some()
        || file.aliased.contains_key(&(at as u32))
    {
        return None;
    }
    let next = at + 1;
    if !(assignment_end(file, src, next)
        || newline(file, src, at, next)
            && [
                "local", "return", "goto", "break", "if", "do", "while", "for", "repeat",
                "function",
            ]
            .iter()
            .any(|word| is(file, src, next, word)))
    {
        return None;
    }
    let scope_id = lexical_context(file, at)?;
    let scope = file.scopes.get(scope_id as usize)?;
    let chunk_span = (0, u32::try_from(src.len()).ok()?.checked_add(1)?);
    // Lua gives its top-level lexical chunk a separate Block scope.
    let (first, last) = if scope.kind == ScopeKind::Block
        && scope_id == 1
        && scope.parent == 0
        && scope.span == chunk_span
        && file
            .scopes
            .first()
            .is_some_and(|s| s.kind == ScopeKind::File && s.span == chunk_span)
    {
        (0, file.tokens.len())
    } else if scope.kind == ScopeKind::Function && ordinary_scope(file, scope_id) {
        let open = file.tokens.partition_point(|t| t.start < scope.span.0);
        let end = file.tokens.partition_point(|t| t.end < scope.span.1);
        if file.tokens.get(open)?.start != scope.span.0
            || !is(file, src, open, "(")
            || file.tokens.get(end)?.end != scope.span.1
            || !is(file, src, end, "end")
        {
            return None;
        }
        // Ordinary named or anonymous functions only, with an actual
        // lexical function keyword immediately preceding the header.
        let prev = open.checked_sub(1)?;
        let keyword = if is(file, src, prev, "function") {
            prev
        } else if ident(file, src, prev) {
            prev.checked_sub(1)?
        } else {
            return None;
        };
        if !is(file, src, keyword, "function") {
            return None;
        }
        let close = *file.mate.get(open)? as usize;
        if !is(file, src, close, ")")
            || *file.mate.get(close)? as usize != open
            || !(open < close && close < at && at < end)
            || file.scope_of.get(open).copied() != Some(scope_id)
            || file.scope_of.get(close).copied() != Some(scope_id)
        {
            return None;
        }
        (open, end)
    } else {
        // No guesses about loop nesting or parser recovery in sub-blocks.
        return None;
    };
    if loops.partition_point(|&i| i < first) != loops.partition_point(|&i| i < last) {
        return None;
    }
    let t = file.tokens.get(at)?;
    Some((
        (t.start, t.end),
        "Cannot use 'break' outside a loop.".into(),
    ))
}

/// The chunk itself is vararg; a named or anonymous ordinary function is
/// not, unless its exact comma-separated formal list has an ellipsis.
/// An intervening function keyword vetoes the proof even if the symbol
/// parser did not recognize the nested function's scope.
fn non_vararg_use(
    file: &File,
    src: &str,
    at: usize,
    functions: &[usize],
) -> Option<(Span, String)> {
    let scope_id = lexical_context(file, at)?;
    let scope = file.scopes.get(scope_id as usize)?;
    if scope.kind != ScopeKind::Function || !ordinary_scope(file, scope_id) {
        return None;
    }
    let open = file.tokens.partition_point(|t| t.start < scope.span.0);
    let end = file.tokens.partition_point(|t| t.end < scope.span.1);
    if file.tokens.get(open)?.start != scope.span.0
        || !is(file, src, open, "(")
        || file.tokens.get(end)?.end != scope.span.1
        || !is(file, src, end, "end")
    {
        return None;
    }
    let prev = open.checked_sub(1)?;
    let keyword = if is(file, src, prev, "function") {
        prev
    } else if ident(file, src, prev) {
        prev.checked_sub(1)?
    } else {
        return None;
    };
    if !is(file, src, keyword, "function") {
        return None;
    }
    let close = *file.mate.get(open)? as usize;
    if !is(file, src, close, ")")
        || *file.mate.get(close)? as usize != open
        || !(open < close && close < at && at < end)
        || close - open > 128
        || file.scope_of.get(open).copied() != Some(scope_id)
        || file.scope_of.get(close).copied() != Some(scope_id)
        || functions.partition_point(|&i| i <= close) != functions.partition_point(|&i| i < at)
    {
        return None;
    }
    // Incomplete and extended headers are unknown. A fully ordinary
    // sequence of formal names (duplicates are legal in Lua) cannot be vararg.
    let mut i = open + 1;
    while i < close {
        if !ident(file, src, i) {
            return None;
        }
        i += 1;
        if i < close {
            if !is(file, src, i, ",") || i + 1 == close {
                return None;
            }
            i += 1;
        }
    }
    let t = file.tokens.get(at)?;
    Some((
        (t.start, t.end),
        "Cannot use '...' outside a vararg function.".into(),
    ))
}

pub(super) fn check(file: &File, src: &str, errors: &mut Vec<(Span, String)>) {
    if file.lang != Lang::Lua
        || !file.errors.is_empty()
        || file.rename_incomplete
        || file.rename_member_incomplete
        || file
            .tokens
            .iter()
            .enumerate()
            .any(|(i, t)| t.kind == Tk::Ident && !file.text(src, i).is_ascii())
    {
        return;
    }
    let mut labels = HashSet::new();
    let mut loops = Vec::new();
    let mut functions = Vec::new();
    for (i, t) in file.tokens.iter().enumerate() {
        if t.kind == Tk::Op
            && is(file, src, i, "::")
            && ident(file, src, i + 1)
            && is(file, src, i + 2, "::")
        {
            labels.insert(file.text(src, i + 1));
        }
        if t.kind == Tk::Ident && matches!(file.text(src, i), "for" | "while" | "repeat") {
            loops.push(i);
        }
        if t.kind == Tk::Ident && is(file, src, i, "function") {
            functions.push(i);
        }
    }
    let mut seen_labels = HashMap::new();
    for (i, t) in file.tokens.iter().enumerate() {
        if t.kind == Tk::Ident
            && matches!(
                file.text(src, i),
                "function" | "do" | "then" | "else" | "elseif" | "repeat" | "end" | "until"
            )
        {
            seen_labels.clear();
        }
        if errors.len() >= super::MAX_DIAGNOSTICS {
            break;
        }
        let finding = if t.kind == Tk::Ident && is(file, src, i, "local") {
            constant(file, src, i)
        } else if t.kind == Tk::Ident && is(file, src, i, "goto") {
            missing_label(file, src, i, &labels)
        } else if t.kind == Tk::Ident && is(file, src, i, "break") {
            outside_loop(file, src, i, &loops)
        } else if t.kind == Tk::Op && is(file, src, i, "...") {
            non_vararg_use(file, src, i, &functions)
        } else if t.kind == Tk::Op && is(file, src, i, "::") {
            duplicate_label(file, src, i, &mut seen_labels)
        } else {
            None
        };
        if let Some(d) = finding {
            errors.push(d);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn checks(src: &str) -> Vec<(Span, String)> {
        let f = crate::code::analyze(Lang::Lua, src).unwrap();
        let mut d = vec![];
        check(&f, src, &mut d);
        d
    }

    #[test]
    fn const_assignment_exact_binding() {
        for src in [
            "local x <const> = 1; x=2",
            "local x<const> = 1\nx=2",
            "local x<const> = 'a'; x='b'",
            "local x<const> = true; x=false",
            "local x<const> = nil; x=1",
            "local x<const> = -1.25; x=2.5",
            "local x<close> = nil; x=2",
            "local x<close> = false; x=nil",
            "do local x<const> = -1; x=2 end",
            "local function f() local x<const> = 1; x=2 end",
            "local x<const> = 1; local y=2; x=3",
            "local x<const> = 1\nlocal y=2\nx=3",
            "local x<close> = nil; local y=false; x=3",
            "do local x<const> = 1; local y=2; x=3 end",
            "local function f() local x<const> = 1; local y=2; local z='a'; x=3 end",
        ] {
            let d = checks(src);
            assert_eq!(d.len(), 1, "{src}: {d:?}");
            let (a, b) = d[0].0;
            assert_eq!(&src[a as usize..b as usize], "x");
            assert_eq!(a as usize, src.rfind('x').unwrap());
            assert_eq!(d[0].1, "Cannot assign to constant 'x'.");
        }
        for src in [
            "local x<const> = 1; return x",
            "local x<const> = 1; local x=2; x=3",
            "local x<const> = 1; do local x=2; x=3 end",
            "local x=1; x=2",
            "local x<close> = f(); x=2",
            "local x<close> = nil; return x",
            "local x<close> = nil; local x=2; x=3",
            "local x<const> = 1; do x=2 end",
            "local x<const> = 1; x,y=2,3",
            "local x<const> = f(); x=2",
            "local x<const> = {}; x.a=2",
            "local x<const> = 1; x=f()",
            "local x<const> = 1; x=2+3",
            "local x<const> = 1; x=2\nprint(x)",
            "local x<const> = 1; local y=2; return x",
            "local x<const> = 1; local y=2; local x=3; x=4",
            "local x<const> = 1; local y=f(); x=3",
            "local x<const> = 1; do local y=2; x=3 end",
            "local x<const> = 1; local y=2; y=3; x=4",
            "local x<const> = 1; local y,z=2,3; x=4",
            "local x<const> = 1; local y; x=4",
            "local x<const> = 1; local y=2; x=3+4",
        ] {
            assert!(checks(src).is_empty(), "{src}: {:?}", checks(src));
        }
    }

    #[test]
    fn constant_sequence_has_small_explicit_work_bound() {
        let seq = |n| {
            format!(
                "local x<const> = 1; {}x=3",
                (0..n)
                    .map(|i| format!("local y{i}=2; "))
                    .collect::<String>()
            )
        };
        assert_eq!(checks(&seq(8)).len(), 1);
        assert!(checks(&seq(9)).is_empty());
    }

    #[test]
    fn missing_only_when_no_matching_label_anywhere() {
        for src in [
            "goto absent",
            "goto absent;",
            "do goto absent end",
            "local function f() goto absent end",
            "goto absent; local s='::absent::'",
            "goto absent; -- ::absent::\n",
            "goto absent; --[[::absent::]]",
            "goto absent\nlocal x=1",
            "goto absent; ::other::",
        ] {
            let d = checks(src);
            assert_eq!(d.len(), 1, "{src}: {d:?}");
            let (a, b) = d[0].0;
            assert_eq!(&src[a as usize..b as usize], "absent");
            assert_eq!(a as usize, src.find("absent").unwrap());
            assert_eq!(d[0].1, "No label named 'absent' exists for this goto.");
        }
        for src in [
            "goto next; ::next::",
            "::start:: goto start",
            "do goto finish end; ::finish::",
            "goto inside; do ::inside:: end",
            "do goto side end; do ::side:: end",
            "local function f() goto elsewhere end; ::elsewhere::",
            "goto target; local function f() ::target:: end",
            "local function f() goto target; ::target:: end",
            "goto target; local x=1; ::target::",
            "goto target; local x=1; ::target:: print(x)",
            "local goto_name=1; return goto_name",
            "goto absent a=1",
        ] {
            assert!(checks(src).is_empty(), "{src}: {:?}", checks(src));
        }
    }

    #[test]
    fn duplicate_labels_in_uninterrupted_block() {
        for src in [
            "::a:: ::a::",
            "::a::; ::a::",
            "do ::a::\n::a:: end",
            "::a:: print(1); ::a::",
            "::a::; local n=1; print(n); ::a::",
            "function f() ::a::; print(1); ::a:: end",
        ] {
            let d = checks(src);
            assert_eq!(d.len(), 1, "{src}: {d:?}");
            let (a, b) = d[0].0;
            assert_eq!(&src[a as usize..b as usize], "a");
            assert_eq!(a as usize, src.rfind('a').unwrap());
        }
        for src in [
            "do ::a:: end; do ::a:: end",
            "::a:: do ::a:: end",
            "local function a() ::x:: end; local function b() ::x:: end",
            "if true then ::x:: else ::x:: end",
            "::a:: ::b::",
            "::a::; local function f() ::a:: end",
            "if true then ::a:: elseif false then ::a:: end",
            "repeat ::a:: print(1) until true; ::a::",
        ] {
            assert!(checks(src).is_empty(), "{src}: {:?}", checks(src));
        }
    }

    #[test]
    fn ordinary_functions_need_vararg_formals() {
        for src in [
            "function f() return ... end",
            "local function f(a,b) return ... end",
            "local f=function() print(...) end",
            "function f(a,a) return ... end",
            "function f() local s='...'; return ... end",
            "function f() local t={...}; return t end",
            "function f(...) return function() return ... end end",
            "function f() do return ... end end",
            "local function f(a) if true then return ... else return a end end",
            "function f() for i=1,3 do print(...) end end",
            "function f() while true do do print(...) end; break end end",
        ] {
            let d = checks(src);
            assert_eq!(d.len(), 1, "{src}: {d:?}");
            let (a, b) = d[0].0;
            assert_eq!(&src[a as usize..b as usize], "...");
            assert_eq!(d[0].1, "Cannot use '...' outside a vararg function.");
        }
        for src in [
            "return ...",
            "function f(...) return ... end",
            "function f(a,b,...) return ... end",
            "function f(...) do return ... end end",
            "function f(...) if true then print(...) end end",
            "function f(...) for i=1,3 do print(...) end end",
            "do return ... end",
            "local f=function(...) return ... end",
            "function f() local s='...'; return s end",
            "function f() return [[...]] end",
            "function f() -- ...\n return 1 end",
            "function f() return function(...) return ... end end",
            "function f() local t={function(...) return ... end}; return t end",
            // Unproven/unfinished grammar is not inferred.
            "function f(a,) return ... end",
            "function f() return ...",
        ] {
            assert!(checks(src).is_empty(), "{src}: {:?}", checks(src));
        }
    }

    #[test]
    fn break_requires_exact_direct_context_without_loop() {
        for src in [
            "break",
            "break;",
            "local x=1; break",
            "local x=1\nbreak",
            "break; local x=1",
            "-- for while repeat\nbreak",
            "local s='while'; break",
            "local s=[==[for while repeat]==]; break",
            "function f() break end",
            "local function f(a) break; end",
            "local f=function() break end",
            "local function f() local x=1; break end",
            "while true do local f=function() break end end",
            "for i=1,3 do local function f() break; end end",
            "repeat local f=function() break end until true",
            "do break end",
            "if true then break end",
            "function f() if true then break end end",
            "do do break end end",
            "while true do local f=function() do break end end end",
        ] {
            let d = checks(src);
            assert_eq!(d.len(), 1, "{src}: {d:?}");
            let (a, b) = d[0].0;
            assert_eq!(&src[a as usize..b as usize], "break");
            assert_eq!(d[0].1, "Cannot use 'break' outside a loop.");
        }
        for src in [
            "while true do break end",
            "while true do do if true then break end end end",
            "function f() while true do if true then break end end end",
            "repeat break until true",
            "for i=1,5 do break end",
            "for k,v in pairs({}) do break end",
            "local function f() while true do break end end",
            "function f() repeat break until true end",
            "while true do local f=function() while true do break end end; break end",
            "local s='break'; return s",
            "local s=[[break]]; return s",
            "-- break\nreturn 1",
            "--[==[break]==]\nreturn 1",
            // Unsupported or uncertain contexts are not inferred.
            "while true do break end; break",
            "local function f() while true do end; break end",
            "local function f() local function g() while true do break end end; break end",
            "function f() break",
            "function t.f() break end",
            "function t:f() break end",
        ] {
            assert!(checks(src).is_empty(), "{src}: {:?}", checks(src));
        }
    }
}
