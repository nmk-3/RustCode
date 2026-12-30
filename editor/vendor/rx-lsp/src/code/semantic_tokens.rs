//! Optional declaration and narrowly proven local-reference highlighting.
//! No workspace lookup, general reference resolution, or edits.
use super::{
    index::Source,
    keywords,
    model::{File, Kind, ScopeKind, Symbol, Tk},
};
use crate::scan::Lang;
use std::ops::Range;

pub const TYPES: &[&str] = &[
    "namespace",
    "class",
    "struct",
    "interface",
    "enum",
    "enumMember",
    "type",
    "typeParameter",
    "function",
    "method",
    "property",
    "variable",
    "parameter",
    "macro",
];
pub const MODIFIERS: &[&str] = &["declaration"];
const MAX_TEXT: usize = 256 * 1024;
const MAX_TOKENS: usize = 32 * 1024;

fn kind(kind: Kind) -> Option<u32> {
    Some(match kind {
        Kind::Module => 0,
        Kind::Class => 1,
        Kind::Struct => 2,
        Kind::Interface => 3,
        Kind::Enum => 4,
        Kind::EnumMember => 5,
        Kind::TypeAlias => 6,
        Kind::TypeParam => 7,
        Kind::Function => 8,
        Kind::Method => 9,
        Kind::Field => 10,
        Kind::Variable | Kind::Constant => 11,
        Kind::Parameter => 12,
        Kind::Macro => 13,
        // Imports, generated symbols and language-specific structural names
        // do not have a reliably interchangeable semantic token category.
        Kind::Constructor | Kind::Import | Kind::Key | Kind::Style => return None,
    })
}

/// Return a declaration's exact source token span and legend kind. This
/// excludes generated or differently spelled names, including partial tokens.
fn declaration_span(source: &Source, symbol: &Symbol) -> Option<(u32, u32, u32)> {
    let (a, b) = symbol.at;
    if symbol.rename_unsafe || a >= b {
        return None;
    }
    let word = source.text.get(a as usize..b as usize)?;
    if word != symbol.name.as_ref() || word.contains(['\r', '\n', '\u{2028}', '\u{2029}']) {
        return None;
    }
    let i = source.file.tokens.partition_point(|t| t.start < a);
    if !source
        .file
        .tokens
        .get(i)
        .is_some_and(|t| t.start == a && t.end == b && t.kind == Tk::Ident)
    {
        return None;
    }
    Some((a, b, kind(symbol.kind)?))
}

fn text_at<'a>(file: &File, text: &'a str, i: usize) -> &'a str {
    file.tokens
        .get(i)
        .and_then(|t| text.get(t.start as usize..t.end as usize))
        .unwrap_or("")
}

fn local_kind(s: &Symbol) -> bool {
    matches!(s.kind, Kind::Variable | Kind::Constant | Kind::Parameter)
        && !s.rename_unsafe
        && s.import.is_none()
}

/// Prove a direct, unqualified value token names the single existing local
/// declaration of this spelling in the exact scope, already visible here.
/// This deliberately does not walk outer scopes or infer missing declarations.
fn local_reference(file: &File, text: &str, i: usize) -> Option<usize> {
    let token = file.tokens.get(i)?;
    if token.kind != Tk::Ident
        || file.declaration(i).is_some()
        || file.roles.contains_key(&(i as u32))
        || file.aliased.contains_key(&(i as u32))
        || i.checked_sub(1)
            .is_some_and(|p| matches!(text_at(file, text, p), "." | "::" | "->" | "?."))
        || matches!(text_at(file, text, i + 1), "::" | "." | "->")
    {
        return None;
    }
    let word = text_at(file, text, i);
    let mut named = file.named(word);
    let id = named.next()?;
    if named.next().is_some() {
        return None;
    }
    let symbol = &file.symbols[id];
    if !local_kind(symbol)
        || symbol.name.as_ref() != word
        || symbol.at.0 >= token.start
        || symbol.from > token.start
        || file.scope_of.get(i).copied() != Some(symbol.scope)
        || !matches!(
            file.scopes.get(symbol.scope as usize)?.kind,
            ScopeKind::Function | ScopeKind::Block
        )
    {
        return None;
    }
    let declaration = file.tokens.partition_point(|t| t.start < symbol.at.0);
    if file.declaration(declaration) != Some(id) {
        return None;
    }
    Some(id)
}

/// Only use contexts with an unambiguous plain value role; a same-spelled
/// type, receiver, macro argument or arbitrary expression is not evidence.
fn direct_value_context(file: &File, text: &str, i: usize) -> bool {
    let Some(p) = i.checked_sub(1) else {
        return false;
    };
    let prev = text_at(file, text, p);
    let next = text_at(file, text, i + 1);
    let boundary = matches!(next, ";" | "}");
    if prev == "return" && boundary {
        return true;
    }
    if boundary && matches!(prev, "=" | ":=") {
        let Some(lhs) = p.checked_sub(1) else {
            return false;
        };
        // Only a plain name on the LHS, with a proven local declaration or
        // local reference, not a type alias or a member expression.
        if let Some(id) = file
            .declaration(lhs)
            .or_else(|| local_reference(file, text, lhs))
        {
            let symbol = &file.symbols[id];
            return local_kind(symbol) && file.scope_of.get(i).copied() == Some(symbol.scope);
        }
    }
    // Simple assignment target, or a one-token Rust tail expression.
    // A leading `{ name = ... }` can be a managed-language object
    // initializer rather than a local assignment. Require a statement
    // separator for the target proof.
    prev == ";" && next == "="
        || file.lang == Lang::Rust && matches!(prev, ";" | "{") && next == "}"
}

/// Extra languages use a much narrower context than the original pass.
/// No assignment roles, block/outer lookups, automatic semicolon insertion
/// across the return/newline boundary, labeled returns or complex operands.
fn direct_return_context(file: &File, text: &str, i: usize) -> bool {
    let Some(start) = i.checked_sub(2) else {
        return false;
    };
    let ret = start + 1;
    let plain_op = |n: usize, spelling: &str| {
        file.tokens.get(n).is_some_and(|t| t.kind == Tk::Op) && text_at(file, text, n) == spelling
    };
    if !(plain_op(start, "{") || plain_op(start, ";"))
        || file.tokens[ret].kind != Tk::Ident
        || text_at(file, text, ret) != "return"
        || !(plain_op(i + 1, ";")
            || !matches!(file.lang, Lang::C | Lang::Cpp) && plain_op(i + 1, "}"))
    {
        return false;
    }
    let word = text_at(file, text, i);
    let mut bytes = word.bytes();
    bytes
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !keywords(file.lang).contains(&word)
        && text
            .get(file.tokens[ret].end as usize..file.tokens[i].start as usize)
            .is_some_and(|gap| !gap.is_empty() && gap.bytes().all(|b| matches!(b, b' ' | b'\t')))
}

fn return_only_eligible(source: &Source) -> bool {
    let file = &source.file;
    let text = &source.text;
    match file.lang {
        Lang::C | Lang::Cpp => {
            // Preprocessing, physical line continuation and alternate
            // preprocessor spellings are not represented by the parser.
            !text.contains(['#', '\\'])
                && !text.contains("%:")
                && !text.contains("??")
                && !file.tokens.iter().enumerate().any(|(i, t)| {
                    t.kind == Tk::Ident
                        && matches!(
                            text_at(file, text, i),
                            "_Pragma" | "asm" | "__asm" | "__asm__"
                        )
                })
        }
        Lang::JS => {
            // Lang::Jsx is independently declined by encode_filtered.
            !text.contains(['\\', '@'])
                && !file.tokens.iter().enumerate().any(|(i, t)| {
                    t.kind == Tk::Ident && matches!(text_at(file, text, i), "with" | "eval")
                })
        }
        Lang::Swift | Lang::Kotlin => {
            // Macro/annotation, conditional compilation and quoted
            // identifiers are not part of this local spelling proof.
            !text.contains(['#', '@', '`', '\\'])
        }
        _ => false,
    }
}

fn reference_spans(source: &Source, spans: &mut Vec<(u32, u32, u32, u32)>) {
    let file = &source.file;
    let return_only = return_only_eligible(source);
    // Avoid unresolved expansion/preprocessor semantics. This is narrower
    // than declaration highlighting and intentionally declines many files.
    if (!matches!(file.lang, Lang::Rust | Lang::Go | Lang::Java | Lang::CSharp) && !return_only)
        || file.lang == Lang::Rust && source.text.contains(['!', '#'])
        || file.lang == Lang::Java && source.text.contains("\\u")
        || file.lang == Lang::CSharp && source.text.contains('#')
    {
        return;
    }
    for (i, t) in file.tokens.iter().enumerate() {
        if t.kind != Tk::Ident
            || !(if return_only {
                direct_return_context(file, &source.text, i)
            } else {
                direct_value_context(file, &source.text, i)
            })
        {
            continue;
        }
        let Some(id) = local_reference(file, &source.text, i) else {
            continue;
        };
        if return_only && file.scopes[file.symbols[id].scope as usize].kind != ScopeKind::Function {
            continue;
        }
        let Some((_, _, kind)) = declaration_span(source, &file.symbols[id]) else {
            continue;
        };
        let Some(word) = source.text.get(t.start as usize..t.end as usize) else {
            continue;
        };
        if word != file.symbols[id].name.as_ref() {
            continue;
        }
        spans.push((t.start, t.end, kind, 0));
    }
}

pub fn encode(source: &Source) -> Vec<u32> {
    encode_filtered(source, None)
}

/// Same token proof as full-document encoding. The first delta remains
/// relative to the document origin; boundary tokens are returned whole.
pub fn encode_range(source: &Source, range: Range<usize>) -> Vec<u32> {
    if range.start >= range.end
        || range.end > source.text.len()
        || !source.text.is_char_boundary(range.start)
        || !source.text.is_char_boundary(range.end)
    {
        return Vec::new();
    }
    encode_filtered(source, Some(range))
}

fn encode_filtered(source: &Source, requested: Option<Range<usize>>) -> Vec<u32> {
    let file = &source.file;
    if source.text.len() > MAX_TEXT
        || file.tokens.len() > MAX_TOKENS
        || file.symbols.len() > MAX_TOKENS
        || !file.errors.is_empty()
        || file.rename_incomplete
        || file.rename_member_incomplete
        || matches!(
            file.lang,
            Lang::Regex | Lang::Html | Lang::Css | Lang::Json | Lang::Jsx | Lang::Bash
        )
    {
        return Vec::new();
    }
    let mut spans = Vec::new();
    for symbol in &file.symbols {
        if let Some((a, b, kind)) = declaration_span(source, symbol) {
            spans.push((a, b, kind, 1));
        }
    }
    reference_spans(source, &mut spans);
    spans.sort_unstable();
    spans.dedup();
    let mut data = if requested.is_some() {
        Vec::new()
    } else {
        Vec::with_capacity(spans.len() * 5)
    };
    let (mut prev_line, mut prev_col) = (0, 0);
    for (i, &(a, b, kind, modifiers)) in spans.iter().enumerate() {
        // Conflicting classifications or any overlap are ambiguous. Skip both.
        if i > 0 && spans[i - 1].1 > a || spans.get(i + 1).is_some_and(|next| next.0 < b) {
            continue;
        }
        // Check overlaps against the complete candidate list first. A token
        // partially crossing either requested endpoint is returned whole.
        if requested
            .as_ref()
            .is_some_and(|range| b as usize <= range.start || a as usize >= range.end)
        {
            continue;
        }
        let (line, col) = source.lines.position(&source.text, a);
        let (end_line, end_col) = source.lines.position(&source.text, b);
        if line != end_line || end_col <= col {
            continue;
        }
        let delta_line = line - prev_line;
        let delta_col = if delta_line == 0 { col - prev_col } else { col };
        data.extend([delta_line, delta_col, end_col - col, kind, modifiers]);
        (prev_line, prev_col) = (line, col);
    }
    data
}

// The optional delta protocol retains just one complete token array. This is
// not an analysis cache: current tokens are always encoded from the live
// synchronized source, and an unknown previous result falls back to full.
const MAX_DELTA_WORDS: usize = 128 * 1024;

struct DeltaEntry {
    uri: String,
    id: String,
    data: Box<[u32]>,
}

pub struct DeltaCache {
    session: String,
    sequence: u64,
    previous: Option<DeltaEntry>,
}

impl DeltaCache {
    pub fn new() -> Self {
        // Result IDs are opaque and scoped to this server process. Include
        // a process/session component so a restarted server does not reuse
        // an earlier client's sequence accidentally.
        let time = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        Self {
            session: format!("rx-{}-{time}", std::process::id()),
            sequence: 0,
            previous: None,
        }
    }

    pub fn forget(&mut self, uri: &str) {
        if self.previous.as_ref().is_some_and(|entry| entry.uri == uri) {
            self.previous = None;
        }
    }

    pub fn result(
        &mut self,
        uri: &str,
        data: Vec<u32>,
        previous_id: Option<&str>,
    ) -> serde_json::Value {
        use serde_json::json;
        if data.len() > MAX_DELTA_WORDS
            || !data.len().is_multiple_of(5)
            || uri.len() > super::index::MAX_URI_BYTES
        {
            self.previous = None;
            return json!({"data":data});
        }
        let Some(sequence) = self.sequence.checked_add(1) else {
            self.previous = None;
            return json!({"data":data});
        };
        self.sequence = sequence;
        let id = format!("{}-{sequence}", self.session);
        let previous = self
            .previous
            .as_ref()
            .filter(|entry| entry.uri == uri && Some(entry.id.as_str()) == previous_id);
        let reply = if let Some(entry) = previous {
            let old = &entry.data;
            if old.as_ref() == data.as_slice() {
                json!({"resultId":&id,"edits":[]})
            } else {
                // Replace one middle section, retaining complete groups of
                // five integers at both ends. This reconstructs the exact
                // current delta-encoded array, including changed positions.
                let (old_groups, _) = old.as_chunks::<5>();
                let (new_groups, _) = data.as_chunks::<5>();
                let prefix_groups = old_groups
                    .iter()
                    .zip(new_groups.iter())
                    .take_while(|(a, b)| a == b)
                    .count();
                let suffix = old_groups[prefix_groups..]
                    .iter()
                    .rev()
                    .zip(new_groups[prefix_groups..].iter().rev())
                    .take_while(|(a, b)| a == b)
                    .count()
                    * 5;
                let prefix = prefix_groups * 5;
                let inserted = &data[prefix..data.len() - suffix];
                let removed = old.len() - prefix - suffix;
                // Small changes are compact. For large changes a full
                // response is simpler and may be smaller than edit metadata.
                if inserted.len().saturating_add(6) < data.len() {
                    json!({"resultId":&id,"edits":[{"start":prefix,"deleteCount":removed,"data":inserted}]})
                } else {
                    json!({"resultId":&id,"data":&data})
                }
            }
        } else {
            json!({"resultId":&id,"data":&data})
        };
        self.previous = Some(DeltaEntry {
            uri: uri.to_owned(),
            id,
            data: data.into_boxed_slice(),
        });
        reply
    }
}

#[cfg(test)]
mod return_tests {
    use super::*;

    fn source(lang: Lang, text: &str) -> Source {
        Source::new("untitled:semantic-return-test".into(), lang, text.into()).unwrap()
    }

    #[test]
    fn ordinary_new_language_returns_highlight_only_the_exact_value_span() {
        for (lang, text, expected_kind) in [
            (Lang::C, "int f(int v) { return v; }", 12),
            (Lang::Cpp, "int f(int v) { return v; }", 12),
            (Lang::C, "int f(void){int v=1; return v;}", 11),
            (Lang::Cpp, "int f(){int v=1; return v;}", 11),
            (Lang::JS, "function f(v) { return v; }", 12),
            (Lang::JS, "function f(v: number): number { return v; }", 12),
            (Lang::JS, "function f(){let v=1; return v;}", 11),
            (Lang::Swift, "func f(_ v: Int) -> Int { return v }", 12),
            (Lang::Kotlin, "fun f(v: Int): Int { return v }", 12),
        ] {
            let s = source(lang, text);
            let a = text.rfind("return v").unwrap() + "return ".len();
            let mut refs = Vec::new();
            reference_spans(&s, &mut refs);
            assert_eq!(
                refs,
                vec![(a as u32, (a + 1) as u32, expected_kind, 0)],
                "{lang:?} {text}"
            );
            let token = encode_range(&s, a..a + 1);
            assert_eq!(token, [0, a as u32, 1, expected_kind, 0], "{lang:?} {text}");
            assert!(encode(&s).as_chunks::<5>().0.iter().any(|row| row[4] == 1));
        }
    }

    #[test]
    fn new_return_subset_declines_ambiguous_or_non_plain_references() {
        for (lang, text) in [
            (Lang::C, "#define v x\nint f(int v) { return v; }"),
            (Lang::Cpp, "int f(int v) { return v; } /* %: */"),
            (Lang::Cpp, "int f(int v) { return v; } /* ?? */"),
            (Lang::C, "int f(int v) { return v+1; }"),
            (Lang::Cpp, "int f(int v) { { return v; } }"),
            (Lang::C, "int v; int f(void) { return v; }"),
            (Lang::C, "int f(int v) { return\nv; }"),
            (Lang::JS, "function f(v){ return\nv; }"),
            (Lang::JS, "function f(v){ eval('v'); return v; }"),
            (Lang::JS, "function f(v){ with(v){} return v; }"),
            (Lang::JS, "function f(v){return v.member;}"),
            (Lang::JS, "function f(v){let x=v;return 1;}"),
            (Lang::JS, "function f(v){ if(v) return v; }"),
            (
                Lang::JS,
                "function f(v){ return v; } function g(v){return v;}",
            ),
            (Lang::JS, "function f(v){ return \\u0076; }"),
            (Lang::Swift, "func f(_ v: Int) -> Int { return v + 1 }"),
            (
                Lang::Swift,
                "#if DEBUG\nfunc f(_ v: Int) -> Int { return v }\n#endif",
            ),
            (Lang::Kotlin, "fun f(v: Int): Int { return v+1 }"),
            (
                Lang::Kotlin,
                "@Deprecated(\"x\") fun f(v: Int): Int { return v }",
            ),
        ] {
            let s = source(lang, text);
            let mut refs = Vec::new();
            reference_spans(&s, &mut refs);
            assert!(refs.is_empty(), "{lang:?} {text}: {refs:?}");
        }
    }
}

#[cfg(test)]
mod delta_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn exact_reconstruction_and_fallback_on_unknown_identity() {
        let mut cache = DeltaCache::new();
        let old: Vec<u32> = (0..100).collect();
        let full = cache.result("file:///a.rs", old.clone(), None);
        assert_eq!(full["data"], json!(old));
        let old_id = full["resultId"].as_str().unwrap();
        let mut new = old.clone();
        new.splice(30..35, [7, 8, 9, 10, 11, 12, 13, 14, 15, 16]);
        let delta = cache.result("file:///a.rs", new.clone(), Some(old_id));
        assert_eq!(delta["edits"].as_array().unwrap().len(), 1);
        let edit = &delta["edits"][0];
        let start = edit["start"].as_u64().unwrap() as usize;
        let count = edit["deleteCount"].as_u64().unwrap() as usize;
        let data: Vec<u32> = edit["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap() as u32)
            .collect();
        let mut reconstructed = old;
        reconstructed.splice(start..start + count, data);
        assert_eq!(reconstructed, new);
        let next_id = delta["resultId"].as_str().unwrap();
        let unchanged = cache.result("file:///a.rs", new.clone(), Some(next_id));
        assert_eq!(unchanged["edits"], json!([]));
        let foreign = cache.result("file:///b.rs", new.clone(), unchanged["resultId"].as_str());
        assert_eq!(foreign["data"], json!(new));
        cache.forget("file:///b.rs");
        let fallback = cache.result("file:///b.rs", new.clone(), foreign["resultId"].as_str());
        assert_eq!(fallback["data"], json!(new));
        let missing = cache.result("file:///b.rs", new.clone(), Some("unknown-id"));
        assert_eq!(missing["data"], json!(new));
    }

    #[test]
    fn delta_retention_is_bounded_and_large_changes_return_full() {
        let mut cache = DeltaCache::new();
        let first = cache.result("file:///a.rs", vec![1; 100], None);
        let all_changed = cache.result("file:///a.rs", vec![2; 100], first["resultId"].as_str());
        assert_eq!(all_changed["data"], json!(vec![2; 100]));
        let oversized = cache.result(
            "file:///a.rs",
            vec![3; MAX_DELTA_WORDS + 3],
            all_changed["resultId"].as_str(),
        );
        assert!(oversized.get("resultId").is_none());
        assert!(cache.previous.is_none());
        assert_eq!(
            oversized["data"].as_array().unwrap().len(),
            MAX_DELTA_WORDS + 3
        );
    }
}
