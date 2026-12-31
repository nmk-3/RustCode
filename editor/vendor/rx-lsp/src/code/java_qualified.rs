//! Navigation-only workspace witness for ordinary Java qualified type names.
//! This deliberately does not participate in resolution, references, rename,
//! completion or compiler/classpath analysis. Both source buffers must be
//! current, open, indexed and in the same complete registered root.
use super::super::{
    index::{text_stamp, Entry, Index, Source},
    keywords,
    model::{Kind, Role, Span, Tk},
    resolve::{Def, Resolver},
};
use crate::scan::Lang;
use std::collections::HashMap;

const MAX_SOURCE: usize = 256 * 1024;
const MAX_TOKENS: usize = 16_384;
const MAX_SYMBOLS: usize = 4096;
const MAX_NAMED_FILES: usize = 128;
const MAX_SEGMENTS: usize = 20;

fn token(s: &Source, i: usize) -> &str {
    s.file.text(&s.text, i)
}

fn identifier(s: &Source, i: usize) -> bool {
    let name = token(s, i);
    let mut bytes = name.bytes();
    s.file.tokens.get(i).is_some_and(|t| t.kind == Tk::Ident)
        && name.len() <= 128
        && bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && name != "_"
        && !keywords(Lang::Java).contains(&name)
}

fn package_segment(s: &Source, i: usize) -> bool {
    identifier(s, i)
        && token(s, i).bytes().all(|b| !b.is_ascii_uppercase())
        && token(s, i).as_bytes()[0].is_ascii_lowercase()
}

fn bounded(s: &Source) -> bool {
    s.file.lang == Lang::Java
        && s.text.len() <= MAX_SOURCE
        && s.file.tokens.len() <= MAX_TOKENS
        && s.file.symbols.len() <= MAX_SYMBOLS
        && s.file.errors.is_empty()
        && !s.file.rename_incomplete
        && !s.file.rename_member_incomplete
        && !s.text.contains("\\u")
}

fn fresh(s: &Source, e: &Entry) -> bool {
    bounded(s)
        && e.lang == Lang::Java
        && e.uri == s.uri
        && e.namespace == s.file.namespace
        && e.stamp == text_stamp(&s.text)
        && !e.rename_incomplete
        && !e.rename_member_incomplete
}

fn pair(s: &Source, i: usize, left: &str, right: &str) -> Option<usize> {
    if token(s, i) != left {
        return None;
    }
    let j = *s.file.mate.get(i)? as usize;
    (j > i && token(s, j) == right && s.file.mate.get(j) == Some(&(i as u32))).then_some(j)
}

/// Exact package header, independent of filesystem directory spelling.
fn package_end(s: &Source) -> Option<usize> {
    if token(s, 0) != "package" {
        return None;
    }
    let mut parts = Vec::new();
    let mut i = 1;
    loop {
        if parts.len() >= MAX_SEGMENTS || !package_segment(s, i) {
            return None;
        }
        parts.push(token(s, i));
        i += 1;
        match token(s, i) {
            "." => i += 1,
            ";" => break,
            _ => return None,
        }
    }
    (parts.join(".") == s.file.namespace.as_ref()).then_some(i + 1)
}

struct Path<'a> {
    parts: Vec<&'a str>,
    name: &'a str,
}

/// The managed parser marks every component of an explicit type. In
/// addition require a complete simple name in an actual declaration or
/// ordinary explicit `new` expression, never an expression receiver.
fn qualified_path(s: &Source, i: usize) -> Option<Path<'_>> {
    if !bounded(s)
        || package_end(s).is_none()
        || !s.file.globs.is_empty()
        || s.file.symbols.iter().any(|t| t.kind == Kind::Import)
        || !identifier(s, i)
        || s.file.roles.get(&(i as u32)) != Some(&Role::Type)
        || s.file.declaration(i).is_some()
        || s.file.aliased.contains_key(&(i as u32))
    {
        return None;
    }
    let mut start = i;
    let mut parts = Vec::new();
    while start >= 2 && token(s, start - 1) == "." {
        start -= 2;
        if parts.len() >= MAX_SEGMENTS
            || !package_segment(s, start)
            || s.file.roles.get(&(start as u32)) != Some(&Role::Type)
            || s.file.declaration(start).is_some()
        {
            return None;
        }
        parts.push(token(s, start));
    }
    if parts.is_empty() {
        return None;
    }
    parts.reverse();
    let ordinary_new = start > 0 && token(s, start - 1) == "new";
    if ordinary_new {
        let close = pair(s, i + 1, "(", ")")?;
        if token(s, close + 1) == "{" {
            return None; // anonymous construction
        }
    } else if !identifier(s, i + 1)
        || !s.file.declaration(i + 1).is_some_and(|id| {
            matches!(
                s.file.symbols[id].kind,
                Kind::Variable | Kind::Parameter | Kind::Field | Kind::Method | Kind::Constant
            )
        })
    {
        return None;
    }
    // A source-local value/type/alias with the leading name may change
    // how the compiler interprets the qualified spelling. Decline even
    // a same-spelled declaration outside this precise lexical scope.
    if s.file.named(parts[0]).next().is_some() {
        return None;
    }
    Some(Path {
        parts,
        name: token(s, i),
    })
}

/// Verify a top-level public class from the current open source's exact
/// declaration tokens, rather than the index's coarse visibility bit.
/// Imports, additional top-level types, annotations, bases and generics
/// deliberately remain outside this first witness.
fn public_class(s: &Source, name: &str) -> Option<Span> {
    if !bounded(s)
        || !s.file.globs.is_empty()
        || s.file.symbols.iter().any(|t| t.kind == Kind::Import)
    {
        return None;
    }
    let public = package_end(s)?;
    let mut i = public;
    if token(s, i) != "public" {
        return None;
    }
    i += 1;
    if token(s, i) == "final" {
        i += 1;
    }
    if token(s, i) != "class" || token(s, i + 1) != name || !identifier(s, i + 1) {
        return None;
    }
    let at = i + 1;
    let close = pair(s, i + 2, "{", "}")?;
    if close + 1 != s.file.tokens.len() {
        return None;
    }
    let id = s.file.declaration(at)?;
    let symbol = &s.file.symbols[id];
    if symbol.kind != Kind::Class
        || symbol.scope != 0
        || !symbol.container.is_empty()
        || symbol.private
        || s.file
            .named(name)
            .filter(|&n| s.file.symbols[n].kind.is_type())
            .count()
            != 1
        || s.key.rsplit('/').next()? != format!("{name}.java")
    {
        return None;
    }
    let t = s.file.tokens[at];
    (symbol.at == (t.start, t.end)
        && symbol.head == (s.file.tokens[public].start, t.end)
        && symbol.full == (s.file.tokens[public].start, s.file.tokens[close].end))
        .then_some(symbol.at)
}

/// Namespace/type collisions in any bounded indexed package prefix, or a
/// same-package type shadowing the first name, are not package evidence.
fn prefix_unambiguous(index: &Index, s: &Source, parts: &[&str]) -> bool {
    let mut namespace = String::new();
    let mut scanned = 0usize;
    for (n, name) in parts.iter().enumerate() {
        for k in index.files_with(name) {
            scanned += 1;
            if scanned > MAX_NAMED_FILES {
                return false;
            }
            let Some(e) = index.entries.get(k) else {
                return false;
            };
            if e.lang != Lang::Java
                || !(n == 0 && e.namespace == s.file.namespace
                    || n > 0 && e.namespace.as_ref() == namespace.as_str())
            {
                continue;
            }
            if e.symbols.len() > MAX_SYMBOLS
                || e.symbols
                    .iter()
                    .any(|t| t.kind.is_type() && t.name.as_ref() == *name)
            {
                return false;
            }
        }
        if n > 0 {
            namespace.push('.');
        }
        namespace.push_str(name);
    }
    true
}

pub(super) fn definition(
    index: &Index,
    open: &HashMap<String, Source>,
    caller: &Source,
    token_index: usize,
) -> Option<Def> {
    let path = qualified_path(caller, token_index)?;
    if !index.complete_for_semantic()
        || !std::ptr::eq(open.get(&caller.key)?, caller)
        || !fresh(caller, index.entries.get(&caller.key)?)
        || !prefix_unambiguous(index, caller, &path.parts)
    {
        return None;
    }
    let root = index.semantic_root_of(&caller.key)?;
    let namespace = path.parts.join(".");
    let mut selected = None;
    for (n, key) in index.files_with(path.name).enumerate() {
        if n >= MAX_NAMED_FILES {
            return None;
        }
        let e = index.entries.get(key)?;
        if e.lang != Lang::Java || e.namespace.as_ref() != namespace.as_str() {
            continue;
        }
        if e.symbols.len() > MAX_SYMBOLS {
            return None;
        }
        for (i, t) in e.symbols.iter().enumerate() {
            if t.name.as_ref() == path.name && t.kind.is_type() && t.container.is_empty() {
                if selected.is_some() {
                    return None;
                }
                selected = Some((key, e, i));
            }
        }
    }
    let (key, entry, i) = selected?;
    let target = open.get(key)?;
    if index.semantic_root_of(key)? != root
        || !fresh(target, entry)
        || target.key != *key
        || entry.symbols[i].at != public_class(target, path.name)?
    {
        return None;
    }
    let a = target.lines.position(&target.text, entry.symbols[i].at.0);
    let b = target.lines.position(&target.text, entry.symbols[i].at.1);
    (entry.ranges.get(i)? == &[a.0, a.1, b.0, b.1]).then(|| Resolver::global(key, entry, i))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(name: &str, text: &str) -> Source {
        Source::new(format!("file:///w/{name}"), Lang::Java, text.into()).unwrap()
    }

    #[test]
    fn simple_qualified_type_requires_parser_role_and_declaration_shape() {
        for text in [
            "package use; class Use { lib.Point p; }",
            "package use; class Use { lib.Point p = new lib.Point(1); }",
            "package use; class Use { void f(lib.Point p){} }",
        ] {
            let s = source("Use.java", text);
            for (i, t) in s.file.tokens.iter().enumerate() {
                if &s.text[t.start as usize..t.end as usize] == "Point" {
                    let path = qualified_path(&s, i).expect(text);
                    assert_eq!(path.parts, vec!["lib"]);
                    assert_eq!(path.name, "Point");
                }
            }
        }
        for text in [
            "package use; class Use { int f(){return lib.Point.value;} }",
            "package use; class Use { lib.Point<String> p; }",
            "package use; class Use { lib.Point[] p; }",
            "package use; import other.lib; class Use { lib.Point p; }",
            "package use; class Use { static class lib {} lib.Point p; }",
            "class Use { lib.Point p; }",
        ] {
            let s = source("Use.java", text);
            let i = s
                .file
                .tokens
                .iter()
                .position(|t| &s.text[t.start as usize..t.end as usize] == "Point")
                .unwrap();
            assert!(qualified_path(&s, i).is_none(), "{text}");
        }
    }

    #[test]
    fn public_class_requires_exact_source_witness() {
        for text in [
            "package lib; public class Point {}",
            "package lib; public final class Point { public Point(int x){} }",
        ] {
            let s = source("Point.java", text);
            let at = public_class(&s, "Point").unwrap();
            assert_eq!(&s.text[at.0 as usize..at.1 as usize], "Point");
        }
        for text in [
            "package lib; class Point {}",
            "package lib; public class Outer { public class Point {} }",
            "package lib; public class Point<T> {}",
            "package lib; public class Point extends Base {}",
            "package lib; public class Point {} class Other {}",
        ] {
            assert!(
                public_class(&source("Point.java", text), "Point").is_none(),
                "{text}"
            );
        }
        assert!(public_class(
            &source("Other.java", "package lib; public class Point {}"),
            "Point"
        )
        .is_none());
    }
}
