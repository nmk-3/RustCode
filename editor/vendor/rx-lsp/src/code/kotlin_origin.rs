//! Bounded return-type witnesses for open, ordinary Kotlin source files.
//! These are only navigation candidates. They are rebuilt from the current
//! Source, never from a short indexed type spelling, and never authorize edits.
use super::{
    index::Source,
    keywords,
    model::{Kind, ScopeKind, Span, Tk},
};
use crate::scan::Lang;

/// No text, paths or type names duplicated in the index. The exact declaration
/// and nominal spans refer to the same immutable indexed source snapshot.
#[derive(Clone, Copy, Debug)]
pub(super) struct KotlinReturn {
    pub callable: Span,
    pub nominal: Span,
    pub arity: u16,
}

pub(super) struct KotlinWitnesses {
    pub returns: Box<[KotlinReturn]>,
    pub members: Box<[Span]>,
}

impl KotlinWitnesses {
    pub fn items(&self) -> usize {
        self.returns.len() + self.members.len()
    }
}

/// The modern parser may omit a modifier separated by a newline from a
/// declaration head. Decline it explicitly; public-default ordinary syntax
/// is the only positive foreign-member/return witness.
fn ordinary_head(source: &Source, i: usize) -> bool {
    i.checked_sub(1).is_none_or(|j| {
        !matches!(
            source.file.text(&source.text, j),
            "private"
                | "internal"
                | "protected"
                | "public"
                | "override"
                | "inline"
                | "suspend"
                | "operator"
                | "open"
                | "final"
                | "abstract"
                | "external"
                | "tailrec"
                | "infix"
                | "const"
                | "lateinit"
                | "vararg"
                | "crossinline"
                | "noinline"
                | "reified"
                | "expect"
                | "actual"
                | "data"
                | "sealed"
                | "enum"
                | "annotation"
                | "value"
                | "inner"
                | "companion"
        )
    })
}

fn ident(source: &Source, i: usize) -> bool {
    let f = &source.file;
    let Some(tok) = f.tokens.get(i) else {
        return false;
    };
    let word = f.text(&source.text, i);
    let mut bytes = word.bytes();
    tok.kind == Tk::Ident
        && bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && word != "_"
        && !keywords(Lang::Kotlin).contains(&word)
        && source
            .text
            .as_bytes()
            .get(tok.start.saturating_sub(1) as usize)
            != Some(&b'`')
        && source.text.as_bytes().get(tok.end as usize) != Some(&b'`')
}

/// Only an ordinary nonempty package declaration as the first actual token.
/// A guessed directory/package, escaped spelling, file annotation or default
/// package is not enough evidence for this optional cross-file inference.
pub(super) fn exact_package(source: &Source) -> bool {
    let f = &source.file;
    let t = |i| f.text(&source.text, i);
    if f.lang != Lang::Kotlin || t(0) != "package" || f.namespace.is_empty() {
        return false;
    }
    let mut i = 1;
    let mut parts = f.namespace.split('.').peekable();
    let mut count = 0;
    while let Some(part) = parts.next() {
        count += 1;
        if count > 32 || !ident(source, i) || t(i) != part {
            return false;
        }
        i += 1;
        if parts.peek().is_some() {
            if t(i) != "." {
                return false;
            }
            i += 1;
        }
    }
    match f.tokens.get(i) {
        None => true,
        Some(_) if t(i) == ";" => true,
        Some(next) => source
            .text
            .get(f.tokens[i - 1].end as usize..next.start as usize)
            .is_some_and(|gap| gap.contains(['\r', '\n'])),
    }
}

fn names_type(kind: Kind) -> bool {
    kind.is_type() || matches!(kind, Kind::TypeParam | Kind::Import | Kind::Module)
}

fn proof(source: &Source, id: usize) -> Option<KotlinReturn> {
    let f = &source.file;
    let t = |i| f.text(&source.text, i);
    let s = &f.symbols[id];
    if s.kind != Kind::Function
        || !s.container.is_empty()
        || f.scopes[s.scope as usize].kind != ScopeKind::File
        || s.rename_unsafe
        || s.import.is_some()
        || s.private
        || f.named(&s.name)
            .filter(|&i| f.symbols[i].scope == s.scope)
            .take(2)
            .count()
            != 1
    {
        return None;
    }
    let n = f.tokens.binary_search_by_key(&s.at.0, |t| t.start).ok()?;
    let kw = n.checked_sub(1)?;
    if f.declaration(n) != Some(id)
        || !ident(source, n)
        || t(kw) != "fun"
        || f.tokens[kw].start != s.full.0
        || !ordinary_head(source, kw)
        || t(n + 1) != "("
    {
        return None;
    }
    let open = n + 1;
    let close = *f.mate.get(open)? as usize;
    if close <= open
        || close - open > 128
        || t(close) != ")"
        || f.mate.get(close).copied() != Some(open as u32)
        || t(close + 1) != ":"
    {
        return None;
    }
    let ret = close + 2;
    if !ident(source, ret)
        || t(ret) != s.ty.as_ref()
        || !matches!(t(ret + 1), "{" | "=")
        || f.tokens.get(ret + 1)?.start != s.head.1
    {
        return None;
    }
    let mut i = open + 1;
    let mut arity = 0u16;
    let mut formals = std::collections::HashSet::new();
    while i < close {
        if !ident(source, i)
            || t(i + 1) != ":"
            || !ident(source, i + 2)
            || i + 2 >= close
            || !formals.insert(t(i))
        {
            return None;
        }
        arity = arity.checked_add(1)?;
        i += 3;
        if i < close {
            if t(i) != "," {
                return None;
            }
            i += 1;
            if i == close {
                return None;
            }
        }
    }

    // No typealias/import/type parameter/spelling-only proof: the return
    // token must name exactly one ordinary file-level type in this source.
    let ty = t(ret);
    let nominal_id = f.lookup(ty, f.scope_of[ret], f.tokens[ret].start, |s| {
        names_type(s.kind)
    })?;
    let nominal = &f.symbols[nominal_id];
    if !matches!(nominal.kind, Kind::Class | Kind::Interface | Kind::Enum)
        || f.scopes[nominal.scope as usize].kind != ScopeKind::File
        || nominal.rename_unsafe
        || nominal.private
        || nominal.import.is_some()
        || f.named(ty)
            .filter(|&i| names_type(f.symbols[i].kind))
            .take(2)
            .count()
            != 1
    {
        return None;
    }
    let name = f
        .tokens
        .binary_search_by_key(&nominal.at.0, |t| t.start)
        .ok()?;
    let start = f
        .tokens
        .binary_search_by_key(&nominal.full.0, |t| t.start)
        .ok()?;
    if f.declaration(name) != Some(nominal_id)
        || !ident(source, name)
        || t(name + 1) == "<"
        || !ordinary_head(source, start)
        || !(matches!(t(start), "class" | "interface") && start + 1 == name
            || matches!(t(start), "data" | "enum") && t(start + 1) == "class" && start + 2 == name)
    {
        return None;
    }
    Some(KotlinReturn {
        callable: s.at,
        nominal: nominal.at,
        arity,
    })
}

/// Public-default direct member spans only, in their proof-bearing nominal.
fn public_member(source: &Source, id: usize) -> bool {
    let f = &source.file;
    let s = &f.symbols[id];
    if !matches!(s.kind, Kind::Field | Kind::Method)
        || s.rename_unsafe
        || s.private
        || s.import.is_some()
        || f.scopes[s.scope as usize].kind != ScopeKind::Type
    {
        return false;
    }
    let Ok(n) = f.tokens.binary_search_by_key(&s.at.0, |t| t.start) else {
        return false;
    };
    let Some(kw) = n.checked_sub(1) else {
        return false;
    };
    let t = |i| f.text(&source.text, i);
    f.declaration(n) == Some(id)
        && ident(source, n)
        && f.tokens[kw].start == s.full.0
        && ordinary_head(source, kw)
        && if s.kind == Kind::Field {
            matches!(t(kw), "val" | "var")
        } else {
            t(kw) == "fun"
        }
}

/// Called only for a synchronized open source. Closed-file scans retain no
/// witness; the file and proof are replaced together on document changes.
pub(super) fn witnesses(source: &Source) -> Option<Box<KotlinWitnesses>> {
    let f = &source.file;
    if f.lang != Lang::Kotlin
        || source.text.len() > 256 * 1024
        || f.tokens.len() > 32768
        || f.symbols.len() > 4096
        || f.rename_incomplete
        || f.rename_member_incomplete
        || !f.errors.is_empty()
        || !f.globs.is_empty()
        || !exact_package(source)
        // A qualified or grouped Kotlin annotation can detach an adjacent
        // visibility modifier from a parsed declaration head. Until its
        // complete modifier grammar is modeled, annotated sources have no
        // optional foreign witness. Ordinary local/explicit-type navigation
        // and rename rules do not use these witnesses.
        || f.tokens
            .iter()
            .enumerate()
            .any(|(i, _)| f.text(&source.text, i) == "@")
    {
        return None;
    }
    let mut out = Vec::new();
    for id in 0..f.symbols.len() {
        if let Some(p) = proof(source, id) {
            if out.len() == 128 {
                return None;
            }
            out.push(p);
        }
    }
    if out.is_empty() {
        return None;
    }
    let mut homes = std::collections::HashMap::new();
    for proof in &out {
        let id = f.first_at(proof.nominal.0)?;
        let s = &f.symbols[id];
        if s.at != proof.nominal {
            return None;
        }
        homes.insert(s.name.as_ref(), s.full);
    }
    let mut members = Vec::new();
    for (id, s) in f.symbols.iter().enumerate() {
        if homes
            .get(s.container.as_ref())
            .is_some_and(|span| span.0 <= s.at.0 && s.at.1 <= span.1)
            && public_member(source, id)
        {
            if members.len() == 256 {
                return None;
            }
            members.push(s.at);
        }
    }
    members.sort_unstable();
    members.dedup();
    Some(Box::new(KotlinWitnesses {
        returns: out.into_boxed_slice(),
        members: members.into_boxed_slice(),
    }))
}
