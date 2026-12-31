//! Presentation-only parents for proven ordinary inherent Rust impl blocks.
//! Nothing here is indexed or becomes a declaration/rename target.
use super::super::{
    index::Source,
    keywords,
    model::{Kind, ScopeKind, Span, Symbol, Tk},
};
use crate::scan::Lang;
use std::collections::BTreeMap;

pub(super) struct ImplParent<'a> {
    pub full: Span,
    pub selection: Span,
    pub owner: &'a str,
}

/// Only exact reciprocal paired delimiters are skipped. The closing token
/// must be inside the enclosing lexical region.
fn pair(s: &Source, i: usize, limit: usize) -> Option<usize> {
    let f = &s.file;
    let expected = match f.text(&s.text, i) {
        "(" => ")",
        "[" => "]",
        "{" => "}",
        _ => return None,
    };
    let close = *f.mate.get(i)? as usize;
    if close <= i
        || close >= limit
        || f.text(&s.text, close) != expected
        || *f.mate.get(close)? as usize != i
    {
        return None;
    }
    Some(close)
}

fn ordinary_owner(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && name != "_"
        && !keywords(Lang::Rust).contains(&name)
}

/// The parser's direct member scope alone is insufficient (some macros
/// deliberately expose nested items in the surrounding scope). Check every
/// displayed member's start at the impl body's lexical top level as well.
fn direct_members(
    s: &Source,
    open: usize,
    close: usize,
    scope_id: u32,
    owner: &str,
    members: &[&Symbol],
) -> bool {
    let f = &s.file;
    if members.is_empty() {
        return false;
    }
    let mut end = f.tokens[open].end;
    for d in members {
        if d.scope != scope_id
            || d.container.as_ref() != owner
            || !matches!(d.kind, Kind::Method | Kind::Constant)
            || d.rename_unsafe
            || d.full.0 < end
            || d.full.0 >= d.full.1
            || d.full.1 > f.tokens[close].start
            || d.at.0 < d.full.0
            || d.at.0 >= d.at.1
            || d.at.1 > d.full.1
        {
            return false;
        }
        end = d.full.1;
    }
    let mut i = open + 1;
    let mut next = 0;
    while i < close {
        if let Some(d) = members.get(next) {
            if d.full.0 < f.tokens[i].start {
                return false;
            }
            if d.full.0 == f.tokens[i].start {
                next += 1;
            }
        }
        if f.tokens[i].kind == Tk::Op {
            match f.text(&s.text, i) {
                "(" | "[" | "{" => {
                    let Some(end) = pair(s, i, close) else {
                        return false;
                    };
                    i = end + 1;
                    continue;
                }
                ")" | "]" | "}" => return false,
                "!" if i > open + 1
                    && f.tokens[i - 1].kind == Tk::Ident
                    && matches!(f.text(&s.text, i + 1), "(" | "[" | "{") =>
                {
                    // A macro at item level can introduce unmodeled members.
                    // A macro inside an ordinary method body is skipped with
                    // that body's proven paired delimiters.
                    return false;
                }
                _ => {}
            }
        }
        i += 1;
    }
    next == members.len()
}

/// The list is already sorted/capped by the existing outline code; synthetic
/// parents may use only spare capacity. Decline any owner or lexical shape
/// that is not a simple, top-level, unmodified inherent `impl Name { … }`.
pub(super) fn parents<'a>(s: &'a Source, list: &[&Symbol], spare: usize) -> Vec<ImplParent<'a>> {
    let f = &s.file;
    if spare == 0 || f.lang != Lang::Rust || !f.errors.is_empty() || f.tokens.len() > 131_072 {
        return Vec::new();
    }
    // Only scopes with an existing displayed member can get a parent.
    // Duplicate scope starts are ambiguous, not a choice between scopes.
    let mut candidates = BTreeMap::new();
    for d in list {
        if !matches!(d.kind, Kind::Method | Kind::Constant) {
            continue;
        }
        let Some(scope) = f.scopes.get(d.scope as usize) else {
            continue;
        };
        if scope.kind != ScopeKind::Type
            || f.scopes.get(scope.parent as usize).map(|p| p.kind) != Some(ScopeKind::File)
        {
            continue;
        }
        candidates
            .entry(scope.span.0)
            .and_modify(|old| {
                if *old != Some(d.scope) {
                    *old = None;
                }
            })
            .or_insert(Some(d.scope));
    }
    let mut out = Vec::new();
    let mut i = 0;
    let mut previous = 0;
    let mut previous_end = 0;
    while i < f.tokens.len() && !candidates.is_empty() && out.len() < spare {
        let token = f.tokens[i];
        // Lexical top-level only, including when macros expose their
        // contents as declarations in the parser's file scope.
        if let Some(Some(id)) = candidates.remove(&token.start) {
            let scope = &f.scopes[id as usize];
            let owner = scope.owner.as_ref();
            let open = i + 2;
            if token.kind == Tk::Ident
                && f.text(&s.text, i) == "impl"
                && (i == 0 || matches!(f.text(&s.text, i - 1), ";" | "}"))
                && f.tokens.get(i + 1).is_some_and(|t| t.kind == Tk::Ident)
                && f.text(&s.text, i + 1) == owner
                && ordinary_owner(owner)
                && f.text(&s.text, open) == "{"
                && f.scope_of.get(i).copied() == Some(id)
                && f.scope_of.get(i + 1).copied() == Some(id)
            {
                if let Some(close) = pair(s, open, f.tokens.len()) {
                    if scope.span == (token.start, f.tokens[close].end) {
                        let lo = list.partition_point(|d| d.full.0 < scope.span.0);
                        let hi = list.partition_point(|d| d.full.0 < scope.span.1);
                        // Preserve all preexisting ancestry and decline any
                        // overlap with another displayed declaration.
                        while previous < lo {
                            previous_end = previous_end.max(list[previous].full.1);
                            previous += 1;
                        }
                        if previous_end <= scope.span.0
                            && direct_members(s, open, close, id, owner, &list[lo..hi])
                        {
                            let at = f.tokens[i + 1];
                            out.push(ImplParent {
                                full: scope.span,
                                selection: (at.start, at.end),
                                owner,
                            });
                        }
                    }
                }
            }
        }
        if token.kind == Tk::Op {
            match f.text(&s.text, i) {
                "(" | "[" | "{" => {
                    let Some(close) = pair(s, i, f.tokens.len()) else {
                        break;
                    };
                    i = close + 1;
                    continue;
                }
                ")" | "]" | "}" => break,
                _ => {}
            }
        }
        i += 1;
    }
    out
}
