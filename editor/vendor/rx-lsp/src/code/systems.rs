//! Go, Rust, Swift and Kotlin.
mod go;
mod kotlin;
mod modern;
mod rust;
mod swift;

use super::model::{Builder, File, ScopeKind, Span};
use crate::scan::Lang;

pub fn parse(lang: Lang, src: &str) -> File {
    match lang {
        Lang::Go => go::parse(src),
        Lang::Rust => rust::parse(src),
        Lang::Swift => swift::parse(src),
        _ => kotlin::parse(src),
    }
}
pub fn keywords(lang: Lang) -> &'static [&'static str] {
    match lang {
        Lang::Go => go::KEYWORDS,
        Lang::Rust => rust::KEYWORDS,
        Lang::Swift => swift::KEYWORDS,
        _ => kotlin::KEYWORDS,
    }
}
pub fn builtins(lang: Lang) -> &'static [&'static str] {
    match lang {
        Lang::Go => go::BUILTINS,
        Lang::Rust => rust::BUILTINS,
        Lang::Swift => swift::BUILTINS,
        _ => kotlin::BUILTINS,
    }
}

/// Beyond this nesting, code is scanned without opening further scopes.
const DEPTH: usize = 100;

/// Open a scope within its parent, even if brackets are missing.
fn scope(b: &mut Builder, kind: ScopeKind, span: Span, parent: u32) -> u32 {
    let outer = b.file.scopes[parent as usize].span;
    let start = span.0.clamp(outer.0, outer.1);
    b.scope(kind, (start, span.1.clamp(start, outer.1)), parent)
}
fn type_scope(b: &mut Builder, owner: &str, span: Span, parent: u32) -> u32 {
    let id = scope(b, ScopeKind::Type, span, parent);
    b.file.scopes[id as usize].owner = owner.into();
    id
}

/// The token after `i`, past everything nested if a bracket opens there.
fn skip(b: &Builder, i: usize) -> usize {
    if b.any(i, &["(", "[", "{"]) {
        b.close(i) + 1
    } else {
        i + 1
    }
}

/// The `>` that closes the `<` at `i`, in a place where only types can be.
fn angles(b: &Builder, i: usize, hi: usize) -> Option<usize> {
    let mut depth = 0;
    let mut k = i;
    while k < hi {
        match b.text(k) {
            "<" => depth += 1,
            ">" => {
                depth -= 1;
                if depth == 0 {
                    return Some(k);
                }
            }
            ";" | ")" | "]" | "}" => return None,
            _ => {}
        }
        k = skip(b, k);
    }
    None
}

/// Split `lo..hi` at the commas outside of any brackets, `<…>` included.
fn parts(b: &Builder, lo: usize, hi: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let (mut k, mut from, mut depth) = (lo, lo, 0i32);
    let hi = hi.min(b.len());
    while k < hi {
        match b.text(k) {
            "<" => depth += 1,
            ">" => depth = (depth - 1).max(0),
            "," if depth == 0 => {
                if k > from {
                    out.push((from, k));
                }
                from = k + 1;
            }
            _ => {}
        }
        k = skip(b, k);
    }
    if hi > from {
        out.push((from, hi));
    }
    out
}
