//! A small read-only same-document JSON Schema 2020-12 definition witness.
//! It resolves one literal #/$defs/name fragment in an explicitly declared
//! dialect. No schema fetching, external files, URI evaluation, rename,
//! indexing or recursive reference following.
use super::super::{
    index::{uri_to_path, Source},
    model::{Span, Tk},
};
use crate::scan::Lang;
use std::collections::HashSet;

const MAX_BYTES: usize = 64 * 1024;
const MAX_TOKENS: usize = 8192;
const MAX_MEMBERS: usize = 256;
const DIALECT: &str = "\"https://json-schema.org/draft/2020-12/schema\"";

fn text(s: &Source, i: usize) -> &str {
    s.file.text(&s.text, i)
}

fn pair(s: &Source, open: usize) -> Option<usize> {
    let f = &s.file;
    let close = *f.mate.get(open)? as usize;
    (close > open
        && f.mate.get(close) == Some(&(open as u32))
        && matches!((text(s, open), text(s, close)), ("{", "}") | ("[", "]")))
    .then_some(close)
}

fn plain_key(s: &Source, i: usize) -> Option<&str> {
    if s.file.tokens.get(i)?.kind != Tk::Str {
        return None;
    }
    let name = text(s, i).strip_prefix('"')?.strip_suffix('"')?;
    // An escaped key could duplicate a differently spelled raw key.
    // Do not use serde_json's last-wins duplicate behavior for navigation.
    (!name
        .chars()
        .any(|c| c.is_control() || matches!(c, '\\' | '"')))
    .then_some(name)
}

struct Member<'a> {
    name: &'a str,
    key: usize,
    value: usize,
}

/// Walk only direct object members, skipping complete paired nested values.
/// Strict JSON parsing precedes this mapping from actual keys to spans.
fn members(s: &Source, open: usize) -> Option<Vec<Member<'_>>> {
    if text(s, open) != "{" {
        return None;
    }
    let end = pair(s, open)?;
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut i = open + 1;
    while i < end {
        let name = plain_key(s, i)?;
        if out.len() >= MAX_MEMBERS || !seen.insert(name) || text(s, i + 1) != ":" {
            return None;
        }
        let value = i + 2;
        out.push(Member {
            name,
            key: i,
            value,
        });
        i = match text(s, value) {
            "{" | "[" => pair(s, value)? + 1,
            "-" if s.file.tokens.get(value + 1)?.kind == Tk::Number => value + 2,
            _ if matches!(s.file.tokens.get(value)?.kind, Tk::Str | Tk::Number) => value + 1,
            _ => return None,
        };
        if i == end {
            break;
        }
        if i >= end || text(s, i) != "," || i + 1 == end {
            return None;
        }
        i += 1;
    }
    Some(out)
}

fn object_value<'a, 's>(items: &'a [Member<'s>], name: &str) -> Option<&'a Member<'s>> {
    items.iter().find(|member| member.name == name)
}

fn schema_object_ref(s: &Source, object: usize, reference: usize) -> bool {
    members(s, object).is_some_and(|items| {
        items
            .iter()
            .any(|m| m.name == "$ref" && m.value == reference)
    })
}

fn literal_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// Return the exact unquoted definition-key span, only when the selected
/// $ref value and target are both justified by source structure. The root
/// and direct entries in $defs/properties/patternProperties are known schema
/// positions; values under default/examples/const and unknown keywords are
/// never interpreted as schemas.
pub(super) fn definition(s: &Source, offset: u32) -> Option<Span> {
    let f = &s.file;
    if f.lang != Lang::Json
        || s.text.len() > MAX_BYTES
        || f.tokens.len() > MAX_TOKENS
        || !f.errors.is_empty()
        || !f.comments.is_empty()
        || !s.text.is_char_boundary(offset as usize)
        || uri_to_path(&s.uri)?.extension()? != "json"
    {
        return None;
    }
    let i = f
        .tokens
        .partition_point(|t| t.start < offset)
        .checked_sub(1)?;
    let reference = f.tokens[i];
    if reference.kind != Tk::Str
        || !(reference.start < offset && offset < reference.end)
        || i < 2
        || text(s, i - 1) != ":"
        || plain_key(s, i - 2)? != "$ref"
    {
        return None;
    }
    let name = text(s, i).strip_prefix("\"#/$defs/")?.strip_suffix('"')?;
    // This subset needs neither percent-decoding nor RFC6901 ~0/~1
    // unescaping. More complex pointers are withheld, not misresolved.
    if !literal_name(name) || text(s, 0) != "{" || pair(s, 0)? + 1 != f.tokens.len() {
        return None;
    }
    serde_json::from_str::<serde_json::Value>(&s.text).ok()?;
    // Verify every object's direct raw key list once. Nested objects may
    // identify another resource/dialect; this first implementation refuses
    // all such metadata (even in an otherwise unrelated object).
    for (open, token) in f.tokens.iter().enumerate() {
        if token.kind != Tk::Op || text(s, open) != "{" {
            continue;
        }
        let items = members(s, open)?;
        if items.iter().any(|m| {
            matches!(
                m.name,
                "$id"
                    | "$anchor"
                    | "$dynamicAnchor"
                    | "$dynamicRef"
                    | "$recursiveAnchor"
                    | "$recursiveRef"
                    | "$vocabulary"
            ) || open != 0 && m.name == "$schema"
        }) {
            return None;
        }
    }
    let root = members(s, 0)?;
    if text(s, object_value(&root, "$schema")?.value) != DIALECT {
        return None;
    }
    let defs = members(s, object_value(&root, "$defs")?.value)?;
    let target = object_value(&defs, name)?;
    if !matches!(text(s, target.value), "{" | "true" | "false") {
        return None;
    }
    let valid_ref = object_value(&root, "$ref").is_some_and(|m| m.value == i)
        || ["$defs", "properties", "patternProperties"]
            .iter()
            .filter_map(|keyword| object_value(&root, keyword))
            .filter_map(|m| members(s, m.value))
            .any(|items| items.iter().any(|m| schema_object_ref(s, m.value, i)));
    if !valid_ref {
        return None;
    }
    let key = f.tokens[target.key];
    Some((key.start + 1, key.end - 1))
}
