//! LSP requests about ordinary code.
#[path = "c_rename.rs"]
mod c_rename;
#[path = "go_stdlib.rs"]
mod go_stdlib;
#[path = "java_qualified.rs"]
mod java_qualified;
#[path = "json_schema.rs"]
mod json_schema;
#[path = "rust_outline.rs"]
mod rust_outline;
#[path = "signature_presentation.rs"]
mod signature_presentation;
#[path = "signature_swift.rs"]
mod signature_swift;
use super::{
    builtin_members, builtins,
    index::{
        go_package, key, read_text, text_stamp, uri_to_path, Index, Lines, Shared, Source,
        WORKSPACE_SEMANTIC_SUPPORTED,
    },
    keywords, lex,
    model::{bare, Kind, Role, ScopeKind, Span, Symbol, Tk, NONE},
    resolve::{
        exports, html_path_key, member_op, segments, shares_globals, Def, Receiver, Resolver,
    },
    web,
};
use crate::scan::Lang;
use serde_json::{json, Value};
use std::{
    cell::RefCell,
    cmp::Ordering,
    collections::{BTreeMap, BinaryHeap, HashMap, HashSet, VecDeque},
    mem::size_of,
    sync::{Arc, Weak},
    time::Duration,
};

const SCAN_WAIT: Duration = Duration::from_secs(10);
const MAX_ITEMS: usize = 300;
const MAX_SYMBOLS: usize = 500;
const MAX_HITS: usize = 10_000;
const MAX_MATCH_BYTES: usize = 64 * 1024 * 1024;

type Answer = Result<Value, (i32, String)>;

const INVALID: i32 = -32602;
/// RequestFailed: valid, but it cannot be carried out.
const FAILED: i32 = -32803;

#[derive(Default)]
pub struct Code {
    pub shared: Shared,
    open: HashMap<String, Source>,
    // Small local-only pull LRU. Exact immutable snapshot identity is
    // checked again at lookup; edits/close evict only the affected key.
    local_pull: RefCell<VecDeque<LocalPull>>,
    pub flat_symbols: bool,
    pub completion_insert_replace: bool,
    pub signature_label_offsets: bool,
    // Cargo manifests may be opened with an unsupported language ID. Keep
    // URI-only lifecycle evidence separate from the source/index model.
    open_manifests: HashSet<String>,
    manifest_markers_overflow: bool,
}

struct LocalPull {
    uri: Box<str>,
    key: Box<str>,
    lang: Lang,
    text: Weak<String>,
    items: Box<[(Span, String)]>,
}

const LOCAL_PULL_ENTRIES: usize = 8;
const LOCAL_PULL_BYTES: usize = 16 * 1024;

impl LocalPull {
    fn matches(&self, source: &Source) -> bool {
        self.uri.as_ref() == source.uri
            && self.key.as_ref() == source.key
            && self.lang == source.file.lang
            && self
                .text
                .upgrade()
                .is_some_and(|text| Arc::ptr_eq(&text, &source.text))
    }

    // Retained payload capacities, vector slots and the weak allocation
    // shell are counted separately. Allocator bookkeeping is not an exact
    // process-wide memory cap. The Weak cannot retain the source string heap.
    fn payload_bytes(&self) -> usize {
        self.uri
            .len()
            .saturating_add(self.key.len())
            .saturating_add(size_of::<String>() + 2 * size_of::<usize>())
            .saturating_add(self.items.len().saturating_mul(size_of::<(Span, String)>()))
            .saturating_add(
                self.items
                    .iter()
                    .map(|(_, message)| message.capacity())
                    .fold(0usize, usize::saturating_add),
            )
    }
}

pub fn capabilities() -> Value {
    json!({
        "textDocumentSync":{"openClose":true,"change":2,"save":true},
        "positionEncoding":"utf-16",
        "hoverProvider":true,
        "completionProvider":{"triggerCharacters":[".",":",">","$","@"]},
        "signatureHelpProvider":{"triggerCharacters":["(",","]},
        "definitionProvider":true,
        "typeDefinitionProvider":true,
        "implementationProvider":true,
        "referencesProvider":true,
        "documentHighlightProvider":true,
        "documentSymbolProvider":true,
        "workspaceSymbolProvider":true,
        "renameProvider":{"prepareProvider":true},
        "foldingRangeProvider":true,
        "selectionRangeProvider":true,
        "documentFormattingProvider":true,
        "documentRangeFormattingProvider":true,
        "inlayHintProvider":true,
        "semanticTokensProvider":{"legend":{"tokenTypes":super::semantic_tokens::TYPES,"tokenModifiers":super::semantic_tokens::MODIFIERS},"full":true,"range":true},
        "workspace":{"workspaceFolders":{"supported":true,"changeNotifications":true}}
    })
}

fn span(range: [u32; 4]) -> Value {
    json!({
        "start":{"line":range[0],"character":range[1]},
        "end":{"line":range[2],"character":range[3]}
    })
}

fn range_of(s: &Source, (a, b): (u32, u32)) -> [u32; 4] {
    let a = s.lines.position(&s.text, a);
    let b = s.lines.position(&s.text, b);
    [a.0, a.1, b.0, b.1]
}

fn location(d: &Def) -> Value {
    json!({"uri":d.uri,"range":span(d.range)})
}

fn symbol_kind(k: Kind) -> u8 {
    match k {
        Kind::Module => 2,
        Kind::Class => 5,
        Kind::Method => 6,
        Kind::Field | Kind::Style => 8,
        Kind::Constructor => 9,
        Kind::Enum => 10,
        Kind::Interface => 11,
        Kind::Function | Kind::Macro => 12,
        Kind::Variable | Kind::Parameter | Kind::Import => 13,
        Kind::Constant => 14,
        Kind::Key => 20,
        Kind::EnumMember => 22,
        Kind::Struct => 23,
        Kind::TypeParam => 26,
        Kind::TypeAlias => 5,
    }
}

fn item_kind(k: Kind) -> u8 {
    match k {
        Kind::Method => 2,
        Kind::Function | Kind::Macro => 3,
        Kind::Constructor => 4,
        Kind::Field | Kind::Key | Kind::Style => 5,
        Kind::Variable | Kind::Parameter => 6,
        Kind::Class | Kind::TypeAlias => 7,
        Kind::Interface => 8,
        Kind::Module | Kind::Import => 9,
        Kind::Enum => 13,
        Kind::EnumMember => 20,
        Kind::Constant => 21,
        Kind::Struct => 22,
        Kind::TypeParam => 25,
    }
}

fn fence(lang: Lang) -> &'static str {
    use Lang::*;
    match lang {
        Rust => "rust",
        JS | Jsx | Html => "typescript",
        Python => "python",
        Go => "go",
        Java => "java",
        C => "c",
        Cpp => "cpp",
        CSharp => "csharp",
        Php => "php",
        Ruby => "ruby",
        Swift => "swift",
        Kotlin => "kotlin",
        Bash => "sh",
        Lua => "lua",
        Css => "css",
        Json => "json",
        Regex => "",
    }
}

/// Collapse whitespace so that a declaration over several lines fits one.
fn one_line(text: &str, limit: usize) -> String {
    let mut out = String::new();
    let mut count = 0;
    for word in text.split_whitespace() {
        if count != 0 {
            if count == limit {
                out.push('…');
                break;
            }
            out.push(' ');
            count += 1;
        }
        for c in word.chars() {
            if count == limit {
                out.push('…');
                return out;
            }
            out.push(c);
            count += 1;
        }
    }
    out
}

/// Every character of `query` in order, ignoring case.
fn matches(name: &str, query: &str) -> bool {
    let mut rest = name.chars().flat_map(char::to_lowercase);
    query
        .chars()
        .flat_map(char::to_lowercase)
        .all(|q| rest.any(|c| c == q))
}

/// The comment right above a declaration, or a Python docstring below it.
fn documentation(s: &Source, d: &Symbol) -> String {
    let text = &s.text;
    if s.file.lang == Lang::Python && (d.kind.is_callable() || d.kind.is_type()) {
        let n = s.file.tokens.partition_point(|t| t.start < d.head.1);
        // The colon may or may not belong to the head.
        let at = n + usize::from(s.file.text(text, n) == ":");
        if let Some(t) = s.file.tokens.get(at).filter(|t| t.kind == Tk::Str) {
            if t.end <= d.full.1 {
                let doc =
                    text[t.start as usize..t.end as usize].trim_start_matches(['r', 'u', 'R']);
                return clean(doc.trim_matches(['"', '\'']));
            }
        }
        return String::new();
    }
    let mut end = d.full.0 as usize;
    let mut found = Vec::new();
    for &(a, b) in s.file.comments.iter().rev() {
        let (a, b) = (a as usize, b as usize);
        if b > end {
            continue;
        }
        let gap = &text[b..end];
        // Trailing comments belong to the line they stand on.
        let line = text[..a].rfind('\n').map_or(0, |n| n + 1);
        if !gap.trim().is_empty()
            || gap.matches('\n').count() > 1
            || !text[line..a].trim().is_empty()
        {
            break;
        }
        found.push(&text[a..b]);
        end = a;
    }
    found.reverse();
    clean(&found.join("\n"))
}

fn clean(comment: &str) -> String {
    let body = comment.trim();
    let lines = body.lines().map(|l| {
        let mut l = l.trim();
        for mark in ["/**", "/*", "///", "//!", "//", "--[[", "---", "--"] {
            if let Some(rest) = l.strip_prefix(mark) {
                l = rest;
                break;
            }
        }
        let l = l.strip_suffix("*/").unwrap_or(l);
        l.trim_start_matches(['*', '#']).trim()
    });
    let mut out = lines.collect::<Vec<_>>().join("\n").trim().to_owned();
    if let Some((n, _)) = out.char_indices().nth(2000) {
        out.truncate(n);
        out.push('…');
    }
    out
}

/// One place where a name occurs.
struct Hit {
    key: String,
    uri: String,
    range: [u32; 4],
    certain: bool,
    declares: bool,
    writes: bool,
    /// For `{ x }`: whether the variable, not the member, is meant.
    shorthand: Option<bool>,
    spelling: Box<str>,
    modifiers: Box<str>,
    rename_start: Option<(u32, u32)>,
}

impl Code {
    /// We do not analyze or retain TOML editor buffers. If one is open,
    /// its on-disk manifest is not evidence of the live configuration.
    /// This only gates optional cross-file diagnostics, not other features.
    pub fn manifest_lifecycle(&mut self, uri: &str, opening: bool) {
        const MAX_MARKERS: usize = 64;
        const MAX_MARKER_BYTES: usize = 64 * 1024;
        if !WORKSPACE_SEMANTIC_SUPPORTED
            || !uri_to_path(uri)
                .as_deref()
                .and_then(|p| p.file_name())
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.eq_ignore_ascii_case("Cargo.toml"))
        {
            return;
        }
        if !opening {
            self.open_manifests.remove(uri);
            return;
        }
        if self.open_manifests.contains(uri) {
            return;
        }
        let retained: usize = self.open_manifests.iter().map(String::len).sum();
        if self.open_manifests.len() >= MAX_MARKERS
            || retained.saturating_add(uri.len()) > MAX_MARKER_BYTES
        {
            // A dropped marker cannot later be recovered reliably; fail
            // closed for this optional feature until a server restart.
            self.manifest_markers_overflow = true;
            return;
        }
        self.open_manifests.insert(uri.to_owned());
    }
    #[cfg(test)]
    pub fn update(&mut self, uri: &str, lang: Lang, text: String) {
        self.update_shared(uri, lang, Arc::new(text));
    }
    pub fn update_shared(&mut self, uri: &str, lang: Lang, text: Arc<String>) {
        let canonical = key(uri);
        if let Some(source) = self
            .open
            .get(&canonical)
            .filter(|old| old.uri == uri && old.file.lang == lang && Arc::ptr_eq(&old.text, &text))
        {
            // A valid identical incremental edit can preserve the immutable
            // Document snapshot. Re-note/rebuild the index entry exactly as
            // before; avoid reparsing the same text and rebuilding Lines.
            self.shared.lock().put(source);
            return;
        }
        self.forget_local_pull(&canonical);
        match Source::from_shared(uri.to_owned(), lang, text) {
            Some(source) => {
                self.shared.lock().put(&source);
                self.open.insert(source.key.clone(), source);
            }
            None => {
                if lang == Lang::Regex {
                    self.close(uri);
                } else {
                    self.invalidate(uri);
                }
            }
        }
    }
    pub fn invalidate(&mut self, uri: &str) {
        let canonical = key(uri);
        self.forget_local_pull(&canonical);
        self.open.remove(&canonical);
        self.shared.lock().invalidate(uri);
    }
    pub fn close(&mut self, uri: &str) {
        let canonical = key(uri);
        self.forget_local_pull(&canonical);
        self.open.remove(&canonical);
        self.shared.lock().refresh(uri, true);
    }
    fn forget_local_pull(&mut self, canonical: &str) {
        self.local_pull
            .get_mut()
            .retain(|entry| entry.key.as_ref() != canonical && entry.text.strong_count() != 0);
    }
    pub fn source(&self, uri: &str) -> Option<&Source> {
        // Canonical keys index a physical document, but LSP requests belong
        // to a specific opened URI and cannot silently borrow another buffer.
        self.open.get(&key(uri)).filter(|s| s.uri == uri)
    }
    // Do not cache parser or workspace findings: the latter depend on current
    // files, index state and project configuration. A bounded pure local
    // semantic result can be reused only for the exact immutable open source.
    fn local_semantic(&self, s: &Source, pull: bool) -> Vec<(Span, String)> {
        if !pull {
            return super::semantic::diagnostics(&s.file, &s.text);
        }
        {
            let mut cached = self.local_pull.borrow_mut();
            cached.retain(|entry| entry.text.strong_count() != 0);
            if let Some(index) = cached.iter().position(|entry| entry.matches(s)) {
                let entry = cached.remove(index).expect("cache entry exists");
                let items = entry.items.to_vec();
                cached.push_back(entry);
                return items;
            }
        }
        let items = super::semantic::diagnostics(&s.file, &s.text);
        let entry = LocalPull {
            uri: s.uri.as_str().into(),
            key: s.key.as_str().into(),
            lang: s.file.lang,
            text: Arc::downgrade(&s.text),
            items: items.clone().into_boxed_slice(),
        };
        let mut cached = self.local_pull.borrow_mut();
        if cached.capacity() == 0 {
            cached.reserve_exact(LOCAL_PULL_ENTRIES);
        }
        let fixed = cached.capacity().saturating_mul(size_of::<LocalPull>());
        let bytes = entry.payload_bytes();
        if fixed.saturating_add(bytes) > LOCAL_PULL_BYTES {
            return items;
        }
        // Only one result can belong to the canonical open key. Do not
        // flush unrelated results when an oversized entry cannot be cached.
        cached.retain(|old| old.key != entry.key);
        let mut retained = cached
            .iter()
            .map(LocalPull::payload_bytes)
            .fold(fixed, usize::saturating_add);
        while cached.len() >= LOCAL_PULL_ENTRIES
            || retained.saturating_add(bytes) > LOCAL_PULL_BYTES
        {
            let Some(old) = cached.pop_front() else {
                break;
            };
            retained = retained.saturating_sub(old.payload_bytes());
        }
        cached.push_back(entry);
        items
    }
    /// Parser errors and conservative semantic findings for the live buffer.
    pub fn diagnostics(&self, uri: &str, workspace_allowed: bool) -> Vec<Value> {
        let Some(s) = self.source(uri) else {
            return Vec::new();
        };
        let mut semantic = self.local_semantic(s, workspace_allowed);
        // Only negotiated pull requests include cross-file diagnostics.
        // A busy scan or uncertain index must never delay or guess a finding.
        if workspace_allowed
            && WORKSPACE_SEMANTIC_SUPPORTED
            && self.open_manifests.is_empty()
            && !self.manifest_markers_overflow
            && s.file.errors.is_empty()
            && semantic.len() < super::semantic::MAX_DIAGNOSTICS
        {
            if let Some(index) = self.shared.try_lock() {
                super::semantic::add_workspace_diagnostics(&index, s, &self.open, &mut semantic);
            }
        }
        let comma = super::quickfix::candidate(s);
        s.file
            .errors
            .iter()
            .chain(semantic.iter())
            .take(super::semantic::MAX_DIAGNOSTICS)
            .map(|(at, message)| {
                let mut item = json!({
                    "range":span(range_of(s, *at)),
                    "message":message,"severity":1,"source":"rx-lsp"
                });
                if comma.is_some_and(|candidate| candidate.issue == *at)
                    && message == web::MISSING_COMMA_MESSAGE
                {
                    item["code"] = json!(super::quickfix::CODE);
                }
                item
            })
            .collect()
    }

    /// Run `f` on a file, from the editor's buffer if it is open there.
    fn with<T>(&self, k: &str, uri: &str, f: impl FnOnce(&Source) -> T) -> Option<T> {
        if let Some(s) = self.open.get(k) {
            return Some(f(s));
        }
        uri_to_path(uri)
            .and_then(|p| Source::read(&p))
            .map(|s| f(&s))
    }

    /// Answer a request, or None if the method is not ours.
    pub fn request(&self, method: &str, params: &Value) -> Option<Answer> {
        if method == "workspace/symbol" {
            return Some(Ok(self.workspace_symbols(params)));
        }
        let handler: fn(&Self, &Source, &Value) -> Answer = match method {
            "textDocument/documentSymbol" => |c, s, _| Ok(c.document_symbols(s)),
            "textDocument/foldingRange" => |_, s, _| Ok(folding(s)),
            "textDocument/selectionRange" => |_, s, p| selection(s, p),
            "textDocument/completion" => |c, s, p| {
                let position = at(p)?;
                let offset = s
                    .lines
                    .checked_offset(&s.text, position.line, position.character)
                    .ok_or_else(|| {
                        (
                            INVALID,
                            "Expected an exact UTF-16 completion position".into(),
                        )
                    })?;
                Ok(c.completion(s, offset, p))
            },
            "textDocument/signatureHelp" => |c, s, p| {
                let position = at(p)?;
                let offset = s
                    .lines
                    .checked_offset(&s.text, position.line, position.character)
                    .ok_or_else(|| {
                        (
                            INVALID,
                            "Expected an exact UTF-16 signature position".into(),
                        )
                    })?;
                Ok(c.signature(s, offset))
            },
            "textDocument/definition" => |c, s, p| at(p).map(|p| c.definition(s, p)),
            "textDocument/typeDefinition" => |c, s, p| at(p).map(|p| c.type_definition(s, p)),
            "textDocument/implementation" => |c, s, p| at(p).map(|p| c.implementation(s, p)),
            "textDocument/references" => |c, s, p| at(p).map(|at| c.references(s, at, p)),
            "textDocument/documentHighlight" => |c, s, p| at(p).map(|p| c.highlights(s, p)),
            "textDocument/prepareRename" => |c, s, p| at(p).map(|p| c.prepare_rename(s, p)),
            "textDocument/rename" => |c, s, p| at(p).and_then(|at| c.rename(s, at, p)),
            _ => return None,
        };
        let Some(uri) = params["textDocument"]["uri"].as_str() else {
            return Some(Err((INVALID, "Expected textDocument.uri".into())));
        };
        Some(match self.source(uri) {
            Some(source) => handler(self, source, params),
            None => Ok(Value::Null),
        })
    }

    fn definition(&self, s: &Source, at: Position) -> Value {
        let offset = at.offset(s);
        if s.file.lang == Lang::Json
            && s.lines.checked_offset(&s.text, at.line, at.character) == Some(offset)
        {
            if let Some(target) = json_schema::definition(s, offset) {
                return json!([{"uri":s.uri,"range":span(range_of(s,target))}]);
            }
        }
        let index = self.shared.wait(SCAN_WAIT);
        let r = Resolver::new(&index, s);
        if let Some(fragment) = s
            .file
            .html_fragments
            .iter()
            .find(|link| link.at.0 <= offset && offset <= link.at.1)
        {
            if fragment.name.is_empty() || s.file.html_anchor_incomplete {
                return json!([]);
            }
            // HTML ID declarations are Key symbols in the empty synthetic
            // type scope; embedded CSS outline keys have container "rule".
            let matches_id = |sym: &Symbol| {
                sym.kind == Kind::Key && sym.container.is_empty() && sym.name == fragment.name
            };
            let mut defs: Vec<Def> = if fragment.module.is_empty() {
                s.file
                    .symbols
                    .iter()
                    .enumerate()
                    .filter(|(_, sym)| matches_id(sym))
                    .take(2)
                    .map(|(i, _)| r.own(i))
                    .collect()
            } else {
                let Some(target) = html_path_key(&s.key, &fragment.module) else {
                    return json!([]);
                };
                let Some((key, page)) = index
                    .entries
                    .get_key_value(&target)
                    .filter(|(_, e)| e.lang == Lang::Html && !e.html_anchor_incomplete)
                else {
                    return json!([]);
                };
                page.symbols
                    .iter()
                    .enumerate()
                    .filter(|(_, sym)| matches_id(sym))
                    .take(2)
                    .map(|(i, _)| Resolver::global(key, page, i))
                    .collect()
            };
            return if defs.len() == 1 {
                json!([location(&defs.remove(0))])
            } else {
                json!([])
            };
        }
        if let Some((_, module)) = s
            .file
            .html_links
            .iter()
            .find(|(l, _)| l.0 <= offset && offset <= l.1)
        {
            return html_path_key(&s.key, module)
                .and_then(|k| index.entries.get(&k))
                .map_or_else(
                    || json!([]),
                    |e| json!([{"uri":e.uri,"range":span([0; 4])}]),
                );
        }
        if let Some((_, module)) = s
            .file
            .links
            .iter()
            .find(|(l, _)| l.0 <= offset && offset <= l.1)
        {
            return r
                .files_of(module)
                .into_iter()
                .map(|(_, e)| json!({"uri":e.uri,"range":span([0; 4])}))
                .collect();
        }
        let Some(i) = s.file.token_at(offset) else {
            return Value::Null;
        };
        let mut defs = r.resolve(i).defs;
        if defs.is_empty() && s.lines.checked_offset(&s.text, at.line, at.character) == Some(offset)
        {
            if let Some(witness) = java_qualified::definition(&index, &self.open, s, i) {
                defs.push(witness);
            }
        }
        if defs.is_empty() && s.file.roles.get(&(i as u32)) == Some(&Role::Shorthand) {
            defs = r.keyed(i, s.file.text(&s.text, i), 0).defs;
        }
        // One token may declare two things.
        defs.dedup_by(|a, b| a.key == b.key && a.range == b.range);
        defs.iter().take(100).map(location).collect()
    }

    fn type_definition(&self, s: &Source, at: Position) -> Value {
        let index = self.shared.wait(SCAN_WAIT);
        let r = Resolver::new(&index, s);
        let Some(i) = s.file.token_at(at.offset(s)) else {
            return Value::Null;
        };
        let mut out = Vec::new();
        let found = r.resolve(i);
        if found.call_derived {
            return json!([]);
        }
        for d in found.defs {
            let Some(symbol) = &d.symbol else { continue };
            if symbol.kind.is_type() {
                out.push(location(&d));
            } else if let Some(t) = r.value_type_def(&d, 0) {
                out.extend(r.types(&t).iter().map(location));
            }
        }
        out.into()
    }

    /// Subtypes of a type, or the methods that override one.
    fn implementation(&self, s: &Source, at: Position) -> Value {
        let index = self.shared.wait(SCAN_WAIT);
        let r = Resolver::new(&index, s);
        let Some(i) = s.file.token_at(at.offset(s)) else {
            return Value::Null;
        };
        let mut out = Vec::new();
        for d in r.resolve(i).defs.iter().filter_map(|d| d.symbol.as_ref()) {
            let base = if d.kind.is_type() {
                &d.name
            } else {
                &d.container
            };
            if base.is_empty() {
                continue;
            }
            let mut names = vec![base.clone()];
            let mut n = 0;
            while n < names.len() && n < 1000 {
                for (key, e) in r.related() {
                    for (i, t) in e.symbols.iter().enumerate() {
                        if t.kind.is_type() && t.bases.contains(&names[n]) {
                            if d.kind.is_type() {
                                out.push(location(&Resolver::global(key, e, i)));
                            }
                            if !names.contains(&t.name) {
                                names.push(t.name.clone());
                            }
                        }
                    }
                }
                n += 1;
            }
            if !d.kind.is_type() {
                for (key, e) in r.related() {
                    for (i, m) in e.symbols.iter().enumerate() {
                        if m.name == d.name && names[1..].contains(&m.container) {
                            out.push(location(&Resolver::global(key, e, i)));
                        }
                    }
                }
            }
        }
        let mut seen = HashSet::new();
        out.retain(|v| seen.insert(v.to_string()));
        out.into()
    }

    /// A missing or uncertain dotted Java type reference can still be an
    /// occurrence of the type or constructor being renamed. This is a
    /// completeness veto, not an identity or a new navigation target.
    /// The ordinary resolver remains authoritative for known references.
    fn unresolved_java_qualified_type(
        index: &Index,
        s: &Source,
        i: usize,
        targets: &[Def],
    ) -> bool {
        let f = &s.file;
        if f.lang != Lang::Java
            || i < 2
            || f.text(&s.text, i - 1) != "."
            || f.declaration(i).is_some()
            || f.aliased.contains_key(&(i as u32))
        {
            return false;
        }
        let typed = f.roles.get(&(i as u32)) == Some(&Role::Type);
        let qualifier = matches!(f.text(&s.text, i + 1), "." | "::");
        if !typed && !qualifier {
            return false;
        }
        // Recover at most the parser's bounded number of plain dotted
        // segments. A generic or unrecognizable type prefix lacks proof;
        // an expression qualifier needs positive package spelling.
        let mut parts = Vec::new();
        let mut at = i;
        let mut prefix = None;
        while at >= 2 && f.text(&s.text, at - 1) == "." {
            at -= 2;
            let segment = f.text(&s.text, at);
            if parts.len() >= 20
                || f.tokens[at].kind != Tk::Ident
                || segment.is_empty()
                || segment.len() > 128
                || !segment
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'$')
                || keywords(Lang::Java).contains(&segment)
            {
                parts.clear();
                break;
            }
            parts.push(segment);
        }
        if !parts.is_empty() {
            parts.reverse();
            prefix = Some(parts.join("."));
        }
        targets.iter().any(|d| {
            let Some(sym) = &d.symbol else {
                return false;
            };
            if sym.name.as_ref() != f.text(&s.text, i)
                || !(sym.kind.is_type() || sym.kind == Kind::Constructor)
            {
                return false;
            }
            if sym.repeats_type()
                && targets.iter().any(|t| {
                    t.key == d.key
                        && t.symbol
                            .as_ref()
                            .is_some_and(|ty| ty.kind.is_type() && ty.name == sym.name)
                })
            {
                // The corresponding type target handles the veto.
                return false;
            }
            let entry = index.entries.get(&d.key);
            // The enclosing-class spelling alone cannot prove a
            // constructor's nominal scope when another nested type has
            // that name. An actual type target supplies this evidence.
            let top_level = sym.kind.is_type() && sym.container.is_empty();
            if top_level {
                if let Some((path, package)) = prefix.as_deref().zip(
                    entry
                        .filter(|e| e.lang == Lang::Java && !e.namespace.is_empty())
                        .map(|e| e.namespace.as_ref()),
                ) {
                    // A top-level type cannot be selected under a different
                    // package spelling. This uses existing target namespace
                    // evidence, not a guessed identity of the other path.
                    return path == package;
                }
            }
            // No known package spelling for a top-level type, or a nested
            // type with unresolved ownership: avoid guessing an annotation
            // or construction target. No general receiver-field veto.
            typed
        })
    }

    // This is an edit-only proof; navigation retains the more permissive
    // inference used for hover/completion. The parser's short type name is
    // not evidence that a runtime receiver has kept its initial class.
    fn plain_binding(s: &Source, i: usize) -> Option<usize> {
        let f = &s.file;
        let t = f.tokens.get(i)?;
        if t.kind != Tk::Ident
            || i > 0 && member_op(f.lang, f.text(&s.text, i - 1))
            || matches!(
                f.roles.get(&(i as u32)),
                Some(Role::Member | Role::Ignore | Role::Type)
            )
        {
            return None;
        }
        f.declaration(i)
            .or_else(|| f.aliased.get(&(i as u32)).map(|&id| id as usize))
            .or_else(|| f.lookup(f.text(&s.text, i), f.scope_of[i], t.start, |_| true))
    }

    /// Record ordinary writes against lexical bindings, including the
    /// declaration's initializer. Unknown RHS is a veto, never a guessed type.
    fn receiver_writes(s: &Source) -> HashMap<usize, Vec<Option<usize>>> {
        let f = &s.file;
        let text = |i| f.text(&s.text, i);
        let mut writes: HashMap<usize, Vec<Option<usize>>> = HashMap::new();
        for (i, t) in f.tokens.iter().enumerate() {
            if t.kind != Tk::Ident {
                continue;
            }
            if f.lang == Lang::Python && i > 0 && matches!(text(i - 1), "def" | "class") {
                // The parser collapses a repeated declaration, and the name
                // token can be marked as a non-reference. Check its binding
                // independently of that annotation.
                let scope = f.scope_of[i - 1];
                if let Some(id) = f.lookup(text(i), scope, t.start, |_| true) {
                    let symbol = &f.symbols[id];
                    if symbol.kind == Kind::Class && symbol.at.0 != t.start && symbol.scope == scope
                    {
                        writes.insert(id, vec![None]);
                    }
                }
            }
            let mut op = i + 1;
            if text(op) == ":" && matches!(f.lang, Lang::Python | Lang::JS | Lang::Jsx | Lang::Html)
            {
                // A shallow simple annotation before an assignment. The
                // real parser handles annotations; an unknown shape is not
                // used here to establish a class binding.
                let start = t.end as usize;
                op = (op + 1..f.tokens.len().min(op + 32))
                    .take_while(|&j| {
                        !matches!(text(j), ";" | "," | "{" | "}" | "(" | ")")
                            && s.text
                                .get(start..f.tokens[j].start as usize)
                                .is_some_and(|gap| !gap.contains('\n'))
                    })
                    .find(|&j| text(j) == "=")
                    .unwrap_or(i + 1);
            }
            let direct = matches!(text(op), "=" | ":=");
            // Parser declarations are intentionally collapsed for repeated
            // Python spellings. A later def/class of the same binding or a
            // loop rebinding is not proof of the earlier class's identity.
            let rebinding = f.lang == Lang::Python
                && i > 0
                && matches!(text(i - 1), "def" | "class")
                && f.declaration(i).is_none()
                || matches!(text(i + 1), "in" | "of")
                    && i > 0
                    && (text(i - 1) == "for" || i > 1 && text(i - 2) == "for");
            let other = rebinding
                || matches!(
                    text(op),
                    "+=" | "-="
                        | "*="
                        | "/="
                        | "//="
                        | "%="
                        | "**="
                        | "&="
                        | "|="
                        | "^="
                        | "<<="
                        | ">>="
                        | "&&="
                        | "||="
                        | "??="
                        | "++"
                        | "--"
                )
                || i > 0 && matches!(text(i - 1), "++" | "--");
            if !direct && !other {
                continue;
            }
            let Some(id) = Self::plain_binding(s, i) else {
                continue;
            };
            let vals = writes.entry(id).or_default();
            // 8 observations are sufficient for common repeated initializers;
            // beyond that limit retain an explicit unknown observation.
            if vals.len() == 8 {
                vals.push(None);
            } else if vals.len() < 8 {
                vals.push(direct.then_some(op + 1));
            }
        }
        // Pattern assignments have no single identifier immediately before
        // '='. Do not certify those bindings from their earlier initializer.
        for (eq, _) in f.tokens.iter().enumerate().filter(|(i, _)| text(*i) == "=") {
            if eq < 2 {
                continue;
            }
            let close = eq - 1;
            if !matches!(text(close), "]" | "}" | ")") {
                continue;
            }
            let open = f.mate[close] as usize;
            if open >= close || close - open > 128 {
                continue;
            }
            // Exclude ordinary indexing or call expressions from this
            // lexical pattern. Array/tuple/object patterns are admitted
            // only at an evident statement/assignment boundary.
            if open > 0
                && !matches!(
                    text(open - 1),
                    ";" | "(" | "{" | "}" | "let" | "const" | "var" | "="
                )
                && !s
                    .text
                    .get(f.tokens[open - 1].end as usize..f.tokens[open].start as usize)
                    .is_some_and(|gap| gap.contains('\n'))
            {
                continue;
            }
            for i in open + 1..close {
                if let Some(id) = Self::plain_binding(s, i) {
                    writes.insert(id, vec![None]);
                }
            }
        }
        writes
    }

    fn expression_ends(s: &Source, i: usize) -> bool {
        let f = &s.file;
        if i >= f.tokens.len() {
            return true;
        }
        let next = f.text(&s.text, i);
        if matches!(next, ";" | "," | "}" | ")") {
            return true;
        }
        i > 0
            && s.text
                .get(f.tokens[i - 1].end as usize..f.tokens[i].start as usize)
                .is_some_and(|gap| gap.contains('\n'))
    }

    fn direct_constructor(
        s: &Source,
        callee: usize,
        writes: &HashMap<usize, Vec<Option<usize>>>,
    ) -> Option<usize> {
        let id = Self::plain_binding(s, callee)?;
        let sym = &s.file.symbols[id];
        (sym.kind == Kind::Class && !writes.contains_key(&id)).then_some(id)
    }

    /// Only the simple, exact constructor/alias subset is certified. All
    /// writes must agree on a declaration identity, including nested lexical
    /// writes. Annotation strings cannot override contradictory initializers.
    fn receiver_class(
        s: &Source,
        id: usize,
        writes: &HashMap<usize, Vec<Option<usize>>>,
        cache: &mut HashMap<usize, Option<usize>>,
        depth: usize,
    ) -> Option<usize> {
        if let Some(result) = cache.get(&id) {
            return *result;
        }
        if depth >= 16 {
            return None;
        }
        // Insert pessimistically to break cycles in aliases (a=b; b=a).
        cache.insert(id, None);
        let result = (|| {
            let f = &s.file;
            let py = f.lang == Lang::Python;
            let text = |i| f.text(&s.text, i);
            let sym = &f.symbols[id];
            if sym.kind == Kind::Class {
                return (!writes.contains_key(&id)).then_some(id);
            }
            let vals = writes.get(&id)?;
            let mut class = None;
            for &val in vals {
                let mut rhs = val?;
                let new = !py && text(rhs) == "new";
                if new {
                    rhs += 1;
                }
                let ctor = if (py || new) && text(rhs + 1) == "(" {
                    let end = *f.mate.get(rhs + 1)? as usize;
                    if end == NONE as usize || !Self::expression_ends(s, end + 1) {
                        return None;
                    }
                    Self::direct_constructor(s, rhs, writes)?
                } else if !py && new && Self::expression_ends(s, rhs + 1) {
                    Self::direct_constructor(s, rhs, writes)?
                } else if !new && Self::expression_ends(s, rhs + 1) {
                    let alias = Self::plain_binding(s, rhs)?;
                    // A class object and its instance are different
                    // receivers; a bare class RHS isn't a construction proof.
                    if f.symbols[alias].kind == Kind::Class {
                        return None;
                    }
                    Self::receiver_class(s, alias, writes, cache, depth + 1)?
                } else {
                    return None;
                };
                if class.is_some_and(|old| old != ctor) {
                    return None;
                }
                class = Some(ctor);
            }
            class
        })();
        cache.insert(id, result);
        result
    }

    fn uncertain_dynamic_receiver(
        s: &Source,
        i: usize,
        writes: &HashMap<usize, Vec<Option<usize>>>,
        cache: &mut HashMap<usize, Option<usize>>,
    ) -> bool {
        let f = &s.file;
        if i < 2 || !member_op(f.lang, f.text(&s.text, i - 1)) {
            return false;
        }
        let receiver = i - 2;
        let recv = f.text(&s.text, receiver);
        if recv == ")" {
            let open = f.mate[receiver] as usize;
            if f.lang == Lang::Python && open > 0 && open < receiver {
                let callee = open - 1;
                let spelling = f.text(&s.text, callee);
                // Only veto our local class spelling when an ordinary
                // lexical binding/shadowing makes the inference uncertain.
                return f
                    .named(spelling)
                    .any(|id| f.symbols[id].kind == Kind::Class)
                    && Self::direct_constructor(s, callee, writes).is_none();
            }
            return false;
        }
        let Some(id) = Self::plain_binding(s, receiver) else {
            return false;
        };
        let sym = &f.symbols[id];
        if sym.kind == Kind::Class {
            return writes.contains_key(&id);
        }
        // No assignment evidence: parameters, static/import paths and
        // receiver keywords continue using the pre-existing conservative
        // resolver. Inferred initializer values, by contrast, are checked.
        if !writes.contains_key(&id) || !sym.kind.is_value() {
            return false;
        }
        match Self::receiver_class(s, id, writes, cache, 0) {
            Some(class) => !sym.ty.is_empty() && sym.ty != f.symbols[class].name,
            None => true,
        }
    }

    fn python_identifiers_opaque(s: &Source) -> bool {
        // Python normalizes identifiers (NFKC). The lightweight lexer
        // currently uses raw spellings, so it cannot certify a complete
        // edit in a file with non-ASCII identifier spellings. Ordinary
        // Unicode text inside comments/strings is not an identifier.
        s.file.lang == Lang::Python
            && s.file.tokens.iter().enumerate().any(|(i, t)| {
                matches!(t.kind, Tk::Ident | Tk::Op) && !s.file.text(&s.text, i).is_ascii()
            })
    }

    fn python_restricted_name(name: &str) -> bool {
        // No NFKC/XID implementation yet: do not emit unverifiable edits.
        // Double underscores may denote language hooks or mangled names.
        !name.is_ascii() || name.starts_with("__")
    }

    /// Occurrences of the declarations `targets` in one file.
    fn hits(
        &self,
        index: &Index,
        s: &Source,
        targets: &[Def],
        out: &mut Vec<Hit>,
        edit_proof: bool,
    ) -> bool {
        let r = Resolver::new(index, s);
        let names: HashSet<&str> = targets
            .iter()
            .filter_map(|d| d.symbol.as_ref())
            .map(|d| &*d.name)
            .collect();
        // `import { a as b }` makes `b` another name for `a`.
        let aliases: HashSet<&str> = s
            .file
            .symbols
            .iter()
            .filter(|d| {
                d.import
                    .as_ref()
                    .is_some_and(|i| names.contains(&*i.name) || &*i.name == "default")
            })
            .map(|d| &*d.name)
            .collect();
        let is_target = |d: &Def| targets.iter().any(|t| t.same(d));
        let mut complete = !c_rename::opaque_target_mention(s, targets, &names)
            && (!edit_proof || !Self::python_identifiers_opaque(s));
        let dynamic_members = edit_proof
            && matches!(
                s.file.lang,
                Lang::Python | Lang::JS | Lang::Jsx | Lang::Html
            )
            && targets.iter().any(|d| {
                d.symbol.as_ref().is_some_and(|sym| {
                    matches!(sym.kind, Kind::Method | Kind::Field | Kind::Constructor)
                })
            });
        let writes = dynamic_members.then(|| Self::receiver_writes(s));
        let mut receiver_cache = HashMap::new();
        let mut c_hit_proof = None;
        // A constructor spelling belongs to the type being renamed, not
        // to a separate callable. The resolver has already linked the type
        // at this token; other unresolved candidates still block rename.
        let covered = |d: &Def| {
            is_target(d)
                || d.symbol.as_ref().is_some_and(|s| {
                    s.repeats_type()
                        && targets.iter().any(|t| {
                            t.symbol
                                .as_ref()
                                .is_some_and(|ty| ty.kind.is_type() && ty.name == s.container)
                        })
                })
        };
        // Go's ordinary local variables/constants/parameters are visible
        // only within the declaring lexical scope (including nested captures).
        // Other languages can address named arguments or other local-looking
        // bindings from elsewhere, so leave their scans unchanged.
        let local_span = (s.file.lang == Lang::Go && !targets.is_empty())
            .then(|| {
                let mut area = (u32::MAX, 0);
                for target in targets {
                    let d = target.symbol.as_ref()?;
                    if !target.local
                        || target.key != s.key
                        || !matches!(d.kind, Kind::Parameter | Kind::Variable | Kind::Constant)
                    {
                        return None;
                    }
                    let scope = s.file.scopes.get(d.scope as usize)?;
                    if !matches!(scope.kind, ScopeKind::Function | ScopeKind::Block) {
                        return None;
                    }
                    area.0 = area.0.min(scope.span.0);
                    area.1 = area.1.max(scope.span.1);
                }
                Some(area)
            })
            .flatten();
        // An uncertain construct in a disjoint lexical scope cannot name
        // one exact ordinary local binding. Prove this from the declaration
        // identity and the known local scope, not from the spelling alone.
        // Parameters may have named argument labels outside their scopes;
        // fields, imports, type names and ambiguous targets remain guarded.
        // This narrows only the new edit-only fence, never the hit scan.
        let opaque_local_spans: Option<Vec<Span>> = if edit_proof
            && !targets.is_empty()
            && matches!(s.file.lang, Lang::Java | Lang::Ruby | Lang::Swift | Lang::Kotlin | Lang::Go)
        {
            targets.iter().map(|target| {
                let d = target.symbol.as_ref()?;
                if !target.local || target.key != s.key
                    || !matches!(d.kind, Kind::Variable | Kind::Constant)
                {
                    return None;
                }
                let scope = s.file.scopes.get(d.scope as usize)?;
                if !matches!(scope.kind, ScopeKind::Function | ScopeKind::Block)
                    || !(scope.span.0 <= d.at.0 && d.at.1 <= scope.span.1)
                {
                    return None;
                }
                let token = s.file.token_at(d.at.0)?;
                let exact = s.file.symbols.get(s.file.declaration(token)?)?;
                (exact.scope == d.scope && exact.at == d.at && exact.kind == d.kind
                    && exact.name == d.name).then_some(scope.span)
            }).collect()
        } else {
            None
        };
        let (first, last) = local_span.map_or((0, s.file.tokens.len()), |(a, b)| {
            (
                s.file.tokens.partition_point(|t| t.start < a),
                s.file.tokens.partition_point(|t| t.start < b),
            )
        });
        // Ruby writer declaration and call tokens spell radius, while the
        // method name is radius=. Include the declaration explicitly (also
        // covers generated quoted/percent attributes whose name is a subspan).
        let ruby_setters: HashSet<&str> = if s.file.lang == Lang::Ruby {
            names
                .iter()
                .filter_map(|name| name.strip_suffix('='))
                .collect()
        } else {
            HashSet::new()
        };
        let mut setter_decls = HashSet::new();
        if !ruby_setters.is_empty() {
            for target in targets.iter().filter(|d| d.key == s.key) {
                if let Some(symbol) = target
                    .symbol
                    .as_ref()
                    .filter(|symbol| symbol.name.ends_with('='))
                {
                    if setter_decls.insert(symbol.at) {
                        if out.len() == MAX_HITS {
                            return false;
                        }
                        out.push(Hit {
                            key: s.key.clone(),
                            uri: s.uri.clone(),
                            range: target.range,
                            certain: true,
                            declares: true,
                            writes: true,
                            shorthand: None,
                            spelling: symbol.name.trim_end_matches('=').into(),
                            modifiers: "".into(),
                            rename_start: None,
                        });
                    }
                }
            }
        }
        let ruby_coupled: HashSet<&str> = targets
            .iter()
            .filter_map(|t| t.symbol.as_ref())
            .filter(|d| {
                s.file.lang == Lang::Ruby && (d.kind.is_callable() || d.name.starts_with('@'))
            })
            .map(|d| d.name.trim_start_matches('@').trim_end_matches('='))
            .collect();
        if !ruby_coupled.is_empty()
            && s.file.symbols.iter().any(|symbol| {
                symbol.rename_unsafe
                    && ruby_coupled
                        .contains(symbol.name.trim_start_matches('@').trim_end_matches('='))
            })
        {
            complete = false;
        }
        for (i, t) in s.file.tokens.iter().enumerate().take(last).skip(first) {
            if !ruby_coupled.is_empty() {
                let raw = s.file.text(&s.text, i);
                let name = raw
                    .strip_prefix('"')
                    .and_then(|v| v.strip_suffix('"'))
                    .or_else(|| raw.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
                    .unwrap_or(raw);
                let symbol = i > 0
                    && s.file.text(&s.text, i - 1) == ":"
                    && s.file.tokens[i - 1].end == t.start;
                if t.kind == Tk::Str
                    && raw.starts_with('%')
                    && ruby_coupled.iter().any(|needle| raw.contains(*needle))
                {
                    complete = false;
                }
                if (symbol
                    || t.kind == Tk::Str && name != raw
                    || s.file.roles.get(&(i as u32)) == Some(&Role::Uncertain))
                    && ruby_coupled.contains(name.trim_start_matches('@').trim_end_matches('='))
                {
                    complete = false;
                }
            }
            if t.kind != Tk::Ident {
                continue;
            }
            let text = s.file.text(&s.text, i);
            let bare = bare(s.file.lang, text);
            if setter_decls.contains(&(t.start, t.end)) {
                continue;
            }
            if !names.contains(bare) && !aliases.contains(bare) && !ruby_setters.contains(bare) {
                // PHP methods are case-insensitive. Do not silently skip
                // a differently-cased member use during a declaration-side
                // rename, even when its receiver (including a relative
                // static-return marker) cannot be resolved. This is a veto,
                // not authority to edit a spelling or a dynamic target.
                if s.file.lang == Lang::Php
                    && (i > 0 && member_op(Lang::Php, s.file.text(&s.text, i - 1))
                        || s.file.roles.get(&(i as u32)) == Some(&Role::Member))
                    && targets.iter().any(|d| {
                        d.symbol.as_ref().is_some_and(|os| {
                            os.kind == Kind::Method && os.name.eq_ignore_ascii_case(bare)
                        })
                    })
                {
                    complete = false;
                }
                if edit_proof
                    && s.file.lang == Lang::Php
                    && !text.starts_with('$')
                    && targets.iter().any(|d| {
                        d.symbol.as_ref().is_some_and(|sym| {
                            matches!(
                                sym.kind,
                                Kind::Function | Kind::Class | Kind::Interface | Kind::Enum
                            ) && sym.name.eq_ignore_ascii_case(bare)
                        })
                    })
                {
                    complete = false;
                }
                continue;
            }
            if edit_proof && s.file.rename_opaque(i) {
                let disjoint = opaque_local_spans.as_ref().is_some_and(|spans| {
                    spans.iter().all(|&(lo, hi)| t.end <= lo || hi <= t.start)
                });
                if !disjoint {
                    complete = false;
                }
                // A provably exterior opaque token is not an occurrence of
                // the local declaration, even if the old parser guessed so.
                continue;
            }
            if s.file.roles.get(&(i as u32)) == Some(&Role::Uncertain)
                && s.file.declaration(i).is_none()
                && !s.file.aliased.contains_key(&(i as u32))
            {
                // No guessed reference location; block a partial rename.
                complete = false;
                continue;
            }
            if let Some(writes) = &writes {
                if Self::uncertain_dynamic_receiver(s, i, writes, &mut receiver_cache) {
                    complete = false;
                }
            }
            let short = s.file.roles.get(&(i as u32)) == Some(&Role::Shorthand);
            let mut found = r.resolve(i);
            if (!found.certain || found.defs.is_empty())
                && Self::unresolved_java_qualified_type(index, s, i, targets)
            {
                complete = false;
            }
            // An unresolved deferred receiver may still name one of the
            // selected members. Do not silently omit it from a rename.
            if found.call_derived
                && targets.iter().any(|d| {
                    d.symbol.as_ref().is_some_and(|sym| {
                        (sym.kind == Kind::Parameter
                            && s.file.roles.get(&(i as u32)) == Some(&Role::Member))
                            || !sym.container.is_empty()
                            || matches!(sym.kind, Kind::Field | Kind::Method | Kind::Constructor)
                    })
                })
            {
                complete = false;
            }
            if s.file.lang == Lang::Ruby
                && !ruby_coupled.is_empty()
                && i > 0
                && member_op(Lang::Ruby, s.file.text(&s.text, i - 1))
                && !found.certain
            {
                complete = false;
            }
            let mut shorthand = short.then_some(true);
            if short && !found.defs.iter().any(is_target) {
                found = r.keyed(i, bare, 0);
                shorthand = Some(false);
            }
            if found.defs.iter().any(is_target) {
                if out.len() == MAX_HITS {
                    return false;
                }
                let next = s.file.text(&s.text, i + 1);
                let declares = s.file.declaration(i).is_some();
                // A Rust pattern's modifiers are part of the later rewrite,
                // but not the reference's identifier range.
                let mut modifiers = "";
                let mut rename_start = None;
                if shorthand.is_some() && s.file.lang == Lang::Rust {
                    let mut first = i;
                    while first > 0 && matches!(s.file.text(&s.text, first - 1), "ref" | "mut") {
                        first -= 1;
                    }
                    let from = s.file.tokens[first].start;
                    modifiers = &s.text[from as usize..t.start as usize];
                    rename_start = Some(s.lines.position(&s.text, from));
                }
                out.push(Hit {
                    key: s.key.clone(),
                    uri: s.uri.clone(),
                    range: range_of(s, (t.end - bare.len() as u32, t.end)),
                    certain: found.certain
                        && found.defs.iter().all(covered)
                        && *c_hit_proof
                            .get_or_insert_with(|| c_rename::hit_is_proven(index, s, targets)),
                    declares,
                    writes: declares || matches!(next, "=" | ":=" | "+=" | "-=" | "++" | "--"),
                    shorthand,
                    spelling: bare.into(),
                    modifiers: modifiers.into(),
                    rename_start,
                });
            }
        }
        complete
    }

    /// Return partial results for navigation, but never use them for rename.
    fn all_hits(
        &self,
        index: &Index,
        s: &Source,
        targets: &[Def],
        edit_proof: bool,
    ) -> (Vec<Hit>, bool) {
        let mut out = Vec::new();
        if targets.iter().all(|t| t.local) {
            let complete = self.hits(index, s, targets, &mut out, edit_proof);
            return (out, complete);
        }
        let mut complete = true;
        let mut scanned = 0usize;
        let r = Resolver::new(index, s);
        for (k, e) in r.related() {
            if let Some(open) = self.open.get(k) {
                scanned = scanned.saturating_add(open.text.len());
                if scanned > MAX_MATCH_BYTES {
                    return (out, false);
                }
                complete &= self.hits(index, open, targets, &mut out, edit_proof);
                if out.len() == MAX_HITS {
                    return (out, false);
                }
                continue;
            }
            // Most files never mention the name; do not analyze those.
            let Some(path) = uri_to_path(&e.uri) else {
                complete = false;
                continue;
            };
            let Some(text) = read_text(&path) else {
                complete = false;
                continue;
            };
            scanned = scanned.saturating_add(text.len());
            if scanned > MAX_MATCH_BYTES {
                return (out, false);
            }
            if text_stamp(&text) != e.stamp {
                complete = false;
                continue;
            }
            let mentions = targets.iter().filter_map(|t| t.symbol.as_ref()).any(|t| {
                text.contains(&*t.name)
                    || e.lang == Lang::Ruby
                        && (t.name.starts_with('@')
                            && text.contains(t.name.trim_start_matches('@'))
                            || t.name.ends_with('=') && text.contains(t.name.trim_end_matches('=')))
            }) || e.lang == Lang::Php
                && targets.iter().any(|t| {
                    t.symbol.as_ref().is_some_and(|s| {
                        s.kind == Kind::Method
                            || edit_proof
                                && matches!(
                                    s.kind,
                                    Kind::Function | Kind::Class | Kind::Interface | Kind::Enum
                                )
                    })
                })
                && {
                    // Closed-file prefilter must also retain case variants
                    // for the PHP member-use completeness veto above.
                    let folded = text.to_ascii_lowercase();
                    targets.iter().filter_map(|t| t.symbol.as_ref()).any(|t| {
                        (t.kind == Kind::Method
                            || edit_proof
                                && matches!(
                                    t.kind,
                                    Kind::Function | Kind::Class | Kind::Interface | Kind::Enum
                                ))
                            && folded.contains(&t.name.to_ascii_lowercase())
                    })
                };
            // NFKC-equivalent spellings can exist without the literal old
            // name. Do not drop a Python closed file from the proof solely
            // because the raw spelling does not occur there.
            if mentions || edit_proof && e.lang == Lang::Python && !text.is_ascii() {
                if let Some(other) = Source::new(e.uri.clone(), e.lang, text) {
                    complete &= self.hits(index, &other, targets, &mut out, edit_proof);
                    if out.len() == MAX_HITS {
                        return (out, false);
                    }
                } else {
                    complete = false;
                }
            }
        }
        (out, complete)
    }

    fn targets(&self, index: &Index, s: &Source, offset: u32) -> Vec<Def> {
        let Some(i) = s.file.token_at(offset) else {
            return Vec::new();
        };
        let found = Resolver::new(index, s).resolve(i);
        found
            .defs
            .into_iter()
            .filter(|d| d.symbol.is_some())
            .collect()
    }

    fn references(&self, s: &Source, at: Position, params: &Value) -> Value {
        let index = self.shared.wait(SCAN_WAIT);
        let targets = self.targets(&index, s, at.offset(s));
        if targets.is_empty() {
            return json!([]);
        }
        let declarations = params["context"]["includeDeclaration"] != false;
        self.all_hits(&index, s, &targets, false)
            .0
            .into_iter()
            .filter(|h| declarations || !h.declares)
            .map(|h| json!({"uri":h.uri,"range":span(h.range)}))
            .collect()
    }

    fn highlights(&self, s: &Source, at: Position) -> Value {
        let index = self.shared.lock();
        let targets = self.targets(&index, s, at.offset(s));
        let mut hits = Vec::new();
        self.hits(&index, s, &targets, &mut hits, false);
        hits.into_iter()
            .map(|h| json!({"range":span(h.range),"kind":if h.writes {3} else {2}}))
            .collect()
    }

    /// Why a declaration must not be renamed, if there is a reason.
    fn fixed(target: &Def) -> Option<String> {
        let Some(s) = &target.symbol else {
            return Some("ファイル名はここでは変更できません".into());
        };
        if s.rename_unsafe {
            return Some(
                "関連するアクセサー・変数・メソッドをまとめて確認できないため、名前を変更しません"
                    .into(),
            );
        }
        if let Some(import) = &s.import {
            let original = if import.name.is_empty() {
                segments(&import.module).last().copied().unwrap_or("")
            } else {
                &import.name
            };
            if original == &*s.name {
                return Some(format!(
                    "「{}」はワークスペースの外で定義されているため、名前を変更できません",
                    s.name
                ));
            }
        }
        None
    }

    /// Do not turn ambiguous receiver/import guesses into a multi-file edit.
    /// Same-file overload groups are represented by one owner and spelling.
    fn rename_targets(&self, index: &Index, s: &Source, offset: u32) -> Vec<Def> {
        let Some(i) = s.file.token_at(offset) else {
            return Vec::new();
        };
        if s.file.rename_opaque(i) {
            return Vec::new();
        }
        let resolver = Resolver::new(index, s);
        let found = resolver.resolve(i);
        if !found.certain {
            return Vec::new();
        }
        let targets: Vec<_> = found
            .defs
            .into_iter()
            .filter(|d| d.symbol.is_some())
            .collect();
        if targets.iter().any(|t| {
            t.symbol
                .as_ref()
                .is_some_and(|sym| resolver.ambiguous_clike_symbol(sym))
        }) {
            return Vec::new();
        }
        if !c_rename::group_is_proven(self, index, s, &targets) {
            return Vec::new();
        }
        if s.file.lang == Lang::Go
            && targets.iter().any(|t| !t.local)
            && (go_package(s).is_none()
                || targets.iter().filter(|t| !t.local).any(|t| {
                    index
                        .entries
                        .get(&t.key)
                        .is_none_or(|e| e.go_package.is_none())
                }))
        {
            return Vec::new();
        }
        if s.file.lang == Lang::Ruby && targets.len() > 1 {
            return Vec::new();
        }
        if targets.len() > 1
            && !matches!(s.file.lang, Lang::C | Lang::Cpp)
            && !(s.file.lang == Lang::Css
                && targets
                    .iter()
                    .all(|t| t.symbol.as_ref().is_some_and(|sym| sym.kind == Kind::Style)))
            && targets.iter().any(|t| t.key != targets[0].key)
        {
            return Vec::new();
        }
        targets
    }

    fn bash_reserved_name(name: &str) -> bool {
        // Implicit shell state and conventional shell/environment controls have
        // semantics beyond ordinary variable references in a parsed document.
        name.starts_with("BASH_")
            || matches!(
                name,
                "PATH"
                    | "IFS"
                    | "RANDOM"
                    | "SRANDOM"
                    | "SECONDS"
                    | "LINENO"
                    | "REPLY"
                    | "MAPFILE"
                    | "OPTARG"
                    | "OPTIND"
                    | "ENV"
                    | "PROMPT_COMMAND"
                    | "PS0"
                    | "PS1"
                    | "PS2"
                    | "PS3"
                    | "PS4"
                    | "FUNCNAME"
                    | "DIRSTACK"
                    | "PIPESTATUS"
                    | "SHELLOPTS"
                    | "BASHOPTS"
                    | "BASHPID"
                    | "PPID"
                    | "UID"
                    | "EUID"
                    | "GROUPS"
                    | "PWD"
                    | "OLDPWD"
                    | "HOME"
                    | "CDPATH"
                    | "SHLVL"
                    | "COMP_WORDS"
                    | "COMP_CWORD"
                    | "COMP_LINE"
                    | "COMP_POINT"
                    | "COMPREPLY"
                    | "COMP_TYPE"
                    | "COMP_KEY"
                    | "HISTFILE"
                    | "HISTSIZE"
                    | "HISTFILESIZE"
                    | "HISTCONTROL"
                    | "HISTIGNORE"
                    | "HISTTIMEFORMAT"
                    | "GLOBIGNORE"
                    | "FIGNORE"
                    | "IGNOREEOF"
                    | "TMOUT"
                    | "LANG"
                    | "LC_ALL"
                    | "LC_CTYPE"
                    | "LC_COLLATE"
                    | "LC_MESSAGES"
                    | "LC_NUMERIC"
                    | "LC_TIME"
                    | "LC_MONETARY"
                    | "LC_PAPER"
                    | "LC_NAME"
                    | "LC_ADDRESS"
                    | "LC_TELEPHONE"
                    | "LC_MEASUREMENT"
                    | "LC_IDENTIFICATION"
                    | "HOSTNAME"
                    | "HOSTTYPE"
                    | "MACHTYPE"
                    | "OSTYPE"
                    | "SHELL"
                    | "MAIL"
                    | "MAILPATH"
                    | "MAILCHECK"
                    | "COLUMNS"
                    | "LINES"
                    | "EPOCHREALTIME"
                    | "EPOCHSECONDS"
                    | "COPROC"
                    | "_"
                    | "POSIXLY_CORRECT"
                    | "PROMPT_DIRTRIM"
                    | "EXECIGNORE"
                    | "TIMEFORMAT"
                    | "INPUTRC"
                    | "TMPDIR"
                    | "TERM"
                    | "TERMINFO"
                    | "TERMCAP"
            )
    }

    fn incomplete_bash_rename(index: &Index, s: &Source, targets: &[Def]) -> bool {
        // Dynamic sourcing and Bash's dynamic scope prevent proving references
        // in an incomplete index or across unrelated script files.
        s.file.lang == Lang::Bash
            && (s.file.rename_incomplete
                || !index.ready()
                || index.truncated
                || index.has_unanalyzed_open()
                || targets.iter().any(|t| t.local)
                    && index
                        .entries
                        .values()
                        .filter(|e| e.lang == Lang::Bash)
                        .take(2)
                        .count()
                        > 1
                || targets.iter().any(|t| {
                    t.symbol
                        .as_ref()
                        .is_some_and(|p| Self::bash_reserved_name(p.name.as_ref()))
                })
                || index
                    .entries
                    .values()
                    .any(|e| e.lang == Lang::Bash && e.rename_incomplete))
    }

    fn incomplete_script_rename(index: &Index, s: &Source, targets: &[Def]) -> bool {
        let lang = s.file.lang;
        if !matches!(
            lang,
            Lang::Python | Lang::JS | Lang::Jsx | Lang::Html | Lang::Php | Lang::Lua
        ) {
            return false;
        }
        let related = |e: &super::index::Entry| super::family(e.lang) == super::family(lang);
        if s.file.rename_incomplete
            || targets.iter().any(|d| !d.local)
                && index
                    .entries
                    .values()
                    .any(|e| related(e) && e.rename_incomplete)
        {
            return true;
        }
        let web = matches!(lang, Lang::JS | Lang::Jsx | Lang::Html);
        for d in targets {
            let Some(sym) = d.symbol.as_ref() else {
                continue;
            };
            let symbols = if d.key == s.key {
                Some(s.file.symbols.as_slice())
            } else {
                index.entries.get(&d.key).map(|e| e.symbols.as_slice())
            };
            let Some(symbols) = symbols else { return true };
            if web
                && symbols.iter().any(|o| {
                    o.name == sym.name
                        && o.scope == sym.scope
                        && o.container == sym.container
                        && o.kind.is_type() != sym.kind.is_type()
                        && o.kind != Kind::Constructor
                        && sym.kind != Kind::Constructor
                })
            {
                // Type and value namespaces can legally coexist. The
                // lightweight resolver does not identify every occurrence.
                return true;
            }
            let member = matches!(sym.kind, Kind::Field | Kind::Method)
                || lang == Lang::Lua && sym.kind == Kind::Function && !sym.container.is_empty();
            if web
                && member
                && symbols.iter().any(|o| {
                    matches!(o.kind, Kind::Interface | Kind::TypeAlias) && o.name == sym.container
                })
            {
                // Structural object literals may implement this member without
                // declaring the same nominal type.
                return true;
            }
            if member
                && matches!(lang, Lang::JS | Lang::Jsx | Lang::Html | Lang::Lua)
                && (s.file.rename_member_incomplete
                    || index
                        .entries
                        .values()
                        .any(|e| related(e) && e.rename_member_incomplete))
            {
                return true;
            }
        }
        false
    }

    fn incomplete_dynamic_rename(index: &Index, s: &Source, targets: &[Def]) -> bool {
        Self::incomplete_bash_rename(index, s, targets)
            || Self::incomplete_script_rename(index, s, targets)
            || s.file.lang == Lang::Ruby
                && (s.file.rename_incomplete
                    || targets.iter().any(|t| !t.local)
                        && index
                            .entries
                            .values()
                            .any(|e| e.lang == Lang::Ruby && e.rename_incomplete))
    }

    fn incomplete_css_selector_rename(index: &Index, s: &Source, targets: &[Def]) -> bool {
        if !targets
            .iter()
            .any(|t| t.symbol.as_ref().is_some_and(|d| d.kind == Kind::Style))
        {
            return false;
        }
        // Stylesheet names can be runtime DOM names or JS/HTML references, not workspace-global
        // declarations. Without a DOM/import graph, only a single plain CSS
        // document with statically spelled selectors can prove all edits.
        if s.file.lang != Lang::Css
            || !s.key.ends_with(".css")
            || s.key.ends_with(".module.css")
            || !index.ready()
            || index.truncated
            || index.has_unanalyzed_open()
            || !s.file.errors.is_empty()
            || targets
                .iter()
                .any(|t| targets[0].key != t.key || t.key != s.key)
            || index.entries.iter().any(|(k, e)| {
                *k != s.key && matches!(e.lang, Lang::Css | Lang::Html | Lang::JS | Lang::Jsx)
            })
        {
            return true;
        }
        // Escapes, interpolation and attribute selectors can hide equivalent
        // spellings. URL fragments/imports and string-valued selectors can
        // also refer outside the ordinary selector token stream.
        s.file.tokens.iter().enumerate().any(|(i, t)| {
            let text = s.file.text(&s.text, i);
            t.kind == Tk::Str
                || text.contains(['\\', '$'])
                || matches!(text, "[" | "#{")
                || targets
                    .iter()
                    .any(|d| d.symbol.as_ref().is_some_and(|d| *d.name == *text))
                    && matches!(
                        s.file.roles.get(&(i as u32)),
                        Some(Role::Ignore | Role::Uncertain)
                    )
                || text.eq_ignore_ascii_case("@import")
                || text.eq_ignore_ascii_case("url")
                || [
                    "global",
                    "local",
                    "composes",
                    "compose-with",
                    "export",
                    "import",
                ]
                .iter()
                .any(|v| text.eq_ignore_ascii_case(v))
        })
    }

    fn prepare_rename(&self, s: &Source, at: Position) -> Value {
        let Some(offset) = s.lines.checked_offset(&s.text, at.line, at.character) else {
            return Value::Null;
        };
        let index = self.shared.wait(SCAN_WAIT);
        let targets = self.rename_targets(&index, s, offset);
        if targets.is_empty()
            || s.file.lang == Lang::Python
                && (Self::python_identifiers_opaque(s)
                    || targets.iter().any(|t| {
                        t.symbol
                            .as_ref()
                            .is_some_and(|d| Self::python_restricted_name(&d.name))
                    }))
            || targets.iter().any(|t| Self::fixed(t).is_some())
            || Self::incomplete_dynamic_rename(&index, s, &targets)
            || Self::incomplete_css_selector_rename(&index, s, &targets)
            || self.untracked_named_parameter(&index, s, &targets)
        {
            return Value::Null;
        }
        let i = s.file.token_at(offset).unwrap();
        if matches!(
            s.file.lang,
            Lang::Python | Lang::JS | Lang::Jsx | Lang::Html
        ) && targets.iter().any(|d| {
            d.symbol.as_ref().is_some_and(|sym| {
                matches!(sym.kind, Kind::Method | Kind::Field | Kind::Constructor)
            })
        }) && i > 1
            && member_op(s.file.lang, s.file.text(&s.text, i - 1))
            && Self::uncertain_dynamic_receiver(
                s,
                i,
                &Self::receiver_writes(s),
                &mut HashMap::new(),
            )
        {
            return Value::Null;
        }
        let t = s.file.tokens[i];
        let text = s.file.text(&s.text, i);
        let skip = (text.len() - bare(s.file.lang, text).len()) as u32;
        span(range_of(s, (t.start + skip, t.end)))
    }

    fn rename(&self, s: &Source, at: Position, params: &Value) -> Answer {
        let fail = |m: String| Err((FAILED, m));
        let Some(offset) = s.lines.checked_offset(&s.text, at.line, at.character) else {
            return Err((INVALID, "Invalid UTF-16 rename position".into()));
        };
        let lang = s.file.lang_at(offset);
        let Some(new) = params["newName"].as_str() else {
            return Err((INVALID, "Expected newName".into()));
        };
        let new = bare(lang, new);
        if new.len() > 1024 {
            return Err((INVALID, "Rename name exceeds byte limit".into()));
        }
        if lang == Lang::Python
            && (Self::python_restricted_name(new) || Self::python_identifiers_opaque(s))
        {
            return fail("Python識別子の同一性を確認できないため、名前を変更しません".into());
        }
        if lang == Lang::Bash && Self::bash_reserved_name(new) {
            return fail("Bashの予約済み変数名は名前変更できません".into());
        }
        // These spellings are reserved placeholders/keywords, not ordinary
        // names. Reject before the alias-specific path as well.
        if lang == Lang::Rust && matches!(new, "_" | "try" | "gen")
            || lang == Lang::Kotlin && !new.is_empty() && new.bytes().all(|b| b == b'_')
        {
            return fail(format!("「{new}」は名前として使えません"));
        }
        if s.file.token_at(offset).is_some_and(|i| s.file.rename_opaque(i)) {
            return fail("この構文の名前の対応を確認できないため、名前を変更しません".into());
        }
        let index = self.shared.wait(SCAN_WAIT);
        if let Some((token, id)) = Self::alias(s, offset) {
            if Self::incomplete_script_rename(&index, s, &[]) {
                return fail("実行時に決まる名前を確認できないため、名前を変更しません".into());
            }
            return Self::rename_alias(s, token, id, new);
        }
        let mut targets = self.rename_targets(&index, s, offset);
        if targets.first().and_then(|t| t.symbol.as_ref()).is_none() {
            return fail("ここには名前を変更できるものがありません".into());
        }
        if Self::incomplete_css_selector_rename(&index, s, &targets) {
            return fail("HTMLや他のスタイルシートとの対応を確認できないため、セレクターの名前を変更しません".into());
        }
        if Self::incomplete_dynamic_rename(&index, s, &targets) {
            return fail(
                "実行時に決まる名前や不確かな構文をすべて確認できないため、名前を変更しません"
                    .into(),
            );
        }
        if lang == Lang::Python
            && targets.iter().any(|t| {
                t.symbol
                    .as_ref()
                    .is_some_and(|d| Self::python_restricted_name(&d.name))
            })
        {
            return fail("Pythonの特殊名や正規化が必要な名前は変更しません".into());
        }
        if let Some(reason) = targets.iter().find_map(Self::fixed) {
            return fail(reason);
        }
        if self.untracked_named_parameter(&index, s, &targets) {
            return fail(
                "呼び出し側の引数ラベルをすべて確認できないため、名前を変更しません".into(),
            );
        }
        let initial_targets = targets.len();
        if let Some(reason) = self.overridden(&index, s, &mut targets) {
            return fail(reason);
        }
        if initial_targets != targets.len() && !c_rename::group_is_proven(self, &index, s, &targets)
        {
            return fail("C/C++の宣言と実装の対応を確認できないため、名前を変更しません".into());
        }
        let first = targets[0].symbol.as_ref().unwrap();
        let old = &*first.name;
        if lang == Lang::Bash && first.kind.is_value() && !new.is_ascii()
            || lang == Lang::Java
                && first.kind.is_type()
                && matches!(new, "record" | "var" | "yield" | "sealed" | "permits")
        {
            return fail(format!("「{new}」は名前として使えません"));
        }
        if targets
            .iter()
            .any(|t| t.symbol.as_ref().unwrap().name != first.name)
        {
            return fail("候補が複数あるため、名前を変更できません".into());
        }
        if keywords(lang).contains(&old) {
            // `export default` of something without a name.
            return fail("ここには名前を変更できるものがありません".into());
        }
        // Ruby marks the kind of a name with its first and last characters;
        // private members in JavaScript and selectors in CSS have a sigil.
        let marks: &[char] = if lang == Lang::Ruby {
            &['@', '$']
        } else {
            &['@', '#', '.']
        };
        let sigil = |n: &str| n.len() - n.trim_start_matches(marks).len();
        let sigiled;
        let new = if matches!(sigil(old), 1) && sigil(new) == 0 && lang != Lang::Ruby {
            sigiled = format!("{}{new}", &old[..1]);
            &*sigiled
        } else {
            new
        };
        let core = new.trim_start_matches(marks);
        let core = match lang {
            Lang::Ruby => core.strip_suffix(['?', '!', '=']).unwrap_or(core),
            _ => core,
        };
        let extra = match lang {
            Lang::JS | Lang::Jsx | Lang::Html | Lang::Java => "$",
            Lang::Css => "-",
            _ => "",
        };
        let dashes = |n: &str| lang == Lang::Css && n.starts_with("--");
        let valid = old[..sigil(old)] == new[..sigil(new)]
            && dashes(old) == dashes(new)
            && core
                .chars()
                .next()
                .is_some_and(|c| lex::ident_start(c) || extra.contains(c))
            && core
                .chars()
                .all(|c| lex::ident_part(c) || extra.contains(c))
            && !keywords(lang).contains(&new);
        let ruby_kind_valid = lang != Lang::Ruby || {
            let suffixed = new.ends_with(['?', '!', '=']);
            let upper = core.chars().next().is_some_and(char::is_uppercase);
            match first.kind {
                Kind::Class | Kind::Module | Kind::Constant => {
                    upper && !suffixed && sigil(new) == 0
                }
                Kind::Variable | Kind::Parameter | Kind::Field => {
                    !suffixed && (sigil(new) > 0 || !upper)
                }
                Kind::Method | Kind::Function | Kind::Constructor => {
                    old.ends_with('=') == new.ends_with('=')
                        && upper == old.chars().next().is_some_and(char::is_uppercase)
                }
                _ => !suffixed,
            }
        };
        let numbered_ruby = lang == Lang::Ruby
            && new.len() == 2
            && new.as_bytes()[0] == b'_'
            && matches!(new.as_bytes()[1], b'1'..=b'9');
        if !valid || !ruby_kind_valid || numbered_ruby {
            return fail(format!("「{new}」は名前として使えません"));
        }
        if new == old {
            return Ok(json!({"changes":{}}));
        }
        let global = targets.iter().any(|t| !t.local);
        if global && !index.ready() {
            return fail("ワークスペースを読み込み中です。少し待ってからやり直してください".into());
        }
        if global && (index.truncated || index.has_unanalyzed_open()) {
            return fail(
                "ワークスペースの索引が不完全なため、名前を変更できません。ファイルサイズや索引の上限、読み取れないファイル、リンクされたフォルダーなどを確認し、原因を解消してから言語サーバーを再起動してください"
                    .into(),
            );
        }
        if global
            && lang == Lang::Go
            && targets.iter().filter(|t| !t.local).any(|t| {
                let dir = t.key.rsplit_once('/').map(|(d, _)| d);
                index.entries.iter().any(|(key, e)| {
                    e.lang == Lang::Go
                        && key.rsplit_once('/').map(|(d, _)| d) == dir
                        && e.go_package.is_none()
                })
            })
        {
            return fail(
                "パッケージを特定できないGoファイルがあるため、名前を変更できません".into(),
            );
        }
        let (hits, complete) = self.all_hits(&index, s, &targets, true);
        if !complete {
            return fail(
                "ファイルの変更や索引の上限により全体を確認できないため、名前を変更できません"
                    .into(),
            );
        }
        let unsure = hits.iter().filter(|h| !h.certain).count();
        if unsure > 0 {
            return fail(format!(
                "「{old}」と同じ名前で、別のものかもしれない箇所が{unsure}件あります。型を確かめられないため変更しません"
            ));
        }
        if let Some(reason) = self.conflict(&index, s, &targets, &hits, new) {
            return fail(reason);
        }
        let mut changes: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        for mut h in hits {
            // An alias keeps its own name; only the imported one changes.
            let modifiers = &h.modifiers;
            if *h.spelling != *old {
                continue;
            }
            if let Some(from) = h.rename_start {
                (h.range[0], h.range[1]) = from;
            }
            let text = match h.shorthand {
                Some(true) => format!("{old}: {modifiers}{new}"),
                Some(false) => format!("{new}: {modifiers}{old}"),
                None => new.to_owned(),
            };
            changes
                .entry(h.uri)
                .or_default()
                .push(json!({"range":span(h.range),"newText":text}));
        }
        // Recheck closed files once (not once per occurrence). A client must
        // still verify its buffers/files immediately before applying the edit.
        for uri in changes.keys() {
            let k = key(uri);
            if !self.open.contains_key(&k) {
                let same = index.entries.get(&k).is_some_and(|e| {
                    uri_to_path(uri)
                        .and_then(|p| read_text(&p))
                        .is_some_and(|text| text_stamp(&text) == e.stamp)
                });
                if !same {
                    return fail("ファイルが変更されたため、名前を変更できません".into());
                }
            }
        }
        if global {
            // Recheck all relevant closed sources, not just touched files:
            // an unedited file may have gained a reference during the scan.
            let mut bytes = 0usize;
            for (k, e) in Resolver::new(&index, s).related() {
                if self.open.contains_key(k) {
                    continue;
                }
                let Some(text) = uri_to_path(&e.uri).and_then(|p| read_text(&p)) else {
                    return fail("ファイルが変更されたため、名前を変更できません".into());
                };
                bytes = bytes.saturating_add(text.len());
                if bytes > MAX_MATCH_BYTES || text_stamp(&text) != e.stamp {
                    return fail("ファイルの変更や索引の上限により、名前を変更できません".into());
                }
            }
            if !index.inventory_current() {
                return fail(
                    "ワークスペースのファイルが変更されたため、名前を変更できません".into(),
                );
            }
        }
        Ok(json!({"changes":changes}))
    }

    /// The import whose own name, as in `import { a as b }`, is at `offset`:
    /// its token and its symbol.
    fn alias(s: &Source, offset: u32) -> Option<(usize, usize)> {
        let f = &s.file;
        let i = f.token_at(offset)?;
        let text = f.text(&s.text, i);
        let bare = bare(f.lang, text);
        let member = i > 0 && member_op(f.lang, f.text(&s.text, i - 1));
        let id = f.declaration(i).or_else(|| {
            if member || f.roles.contains_key(&(i as u32)) || f.aliased.contains_key(&(i as u32)) {
                return None;
            }
            f.lookup(bare, f.scope_of[i], f.tokens[i].start, |_| true)
        })?;
        let import = f.symbols[id].import.as_ref()?;
        // Where the name comes from the module path, nothing was renamed.
        let own = !import.name.is_empty() && *import.name != *bare;
        own.then_some((i, id))
    }
    /// Such a name is known only in its file, whatever it stands for.
    fn rename_alias(s: &Source, token: usize, id: usize, new: &str) -> Answer {
        let f = &s.file;
        let old = &*f.symbols[id].name;
        let lang = f.lang_at(f.tokens[token].start);
        let fail = |m: String| Err((FAILED, m));
        let extra = if matches!(lang, Lang::JS | Lang::Jsx | Lang::Html) {
            "$"
        } else {
            ""
        };
        let start = |c| lex::ident_start(c) || extra.contains(c);
        let part = |c| lex::ident_part(c) || extra.contains(c);
        if keywords(lang).contains(&old)
            || lang == Lang::Python && Self::python_restricted_name(old)
        {
            return fail("ここには名前を変更できるものがありません".into());
        }
        if !new.starts_with(start) || !new.chars().all(part) || keywords(lang).contains(&new) {
            return fail(format!("「{new}」は名前として使えません"));
        }
        let mut edits = Vec::new();
        for (i, t) in f.tokens.iter().enumerate() {
            let text = f.text(&s.text, i);
            let bare = bare(f.lang, text);
            if t.kind != Tk::Ident || bare != old && bare != new {
                continue;
            }
            let role = f.roles.get(&(i as u32)).copied();
            if f.rename_opaque(i) {
                return fail("すべての参照を確認できないため、名前を変更しません".into());
            }
            if role == Some(Role::Uncertain)
                && f.declaration(i).is_none()
                && !f.aliased.contains_key(&(i as u32))
            {
                return fail("すべての参照を確認できないため、名前を変更しません".into());
            }
            let member = i > 0 && member_op(f.lang, f.text(&s.text, i - 1))
                || matches!(role, Some(Role::Member | Role::Ignore))
                || f.aliased.contains_key(&(i as u32));
            let found = match f.declaration(i) {
                Some(d) => Some(d),
                None if member => None,
                None => f.lookup(bare, f.scope_of[i], t.start, |_| true),
            };
            if bare == new && new != old && !(member && found.is_none()) {
                return fail(format!("「{new}」はすでに使われています"));
            }
            if bare == old && found == Some(id) {
                if edits.len() >= MAX_HITS {
                    return fail("参照が多すぎるため、名前を変更できません".into());
                }
                let text = if role == Some(Role::Shorthand) {
                    format!("{old}: {new}")
                } else {
                    new.to_owned()
                };
                let at = (t.end - bare.len() as u32, t.end);
                edits.push(json!({"range":span(range_of(s, at)),"newText":text}));
            }
        }
        Ok(json!({"changes":{s.uri.clone():edits}}))
    }

    /// Do not silently leave externally visible argument labels unchanged.
    /// The current index does not store cross-file parameter declarations.
    fn untracked_named_parameter(&self, index: &Index, s: &Source, targets: &[Def]) -> bool {
        if s.file.lang == Lang::Python {
            let f = &s.file;
            let r = Resolver::new(index, s);
            for target in targets {
                let Some(param) = target
                    .symbol
                    .as_ref()
                    .filter(|p| p.kind == Kind::Parameter && target.key == s.key)
                else {
                    continue;
                };
                let Some(owner) = f.symbols.iter().find(|o| {
                    o.kind.is_callable()
                        && o.args
                            .is_some_and(|a| a.0 <= param.at.0 && param.at.1 <= a.1)
                }) else {
                    continue;
                };
                if matches!(
                    f.scopes[owner.scope as usize].kind,
                    ScopeKind::File | ScopeKind::Type
                ) && (!index.ready()
                    || index.truncated
                    || index.has_unanalyzed_open()
                    || r.related().any(|(key, _)| key != &s.key))
                {
                    return true;
                }
                let name = if owner.name.as_ref() == "__init__" {
                    &owner.container
                } else {
                    &owner.name
                };
                for (i, t) in f.tokens.iter().enumerate() {
                    let text = f.text(&s.text, i);
                    if owner.args.is_some_and(|a| a.0 <= t.start && t.end <= a.1) {
                        continue;
                    }
                    if text == "**" && i > 0 && matches!(f.text(&s.text, i - 1), "(" | ",") {
                        return true; // a dictionary can supply labels invisibly
                    }
                    if t.kind != Tk::Ident {
                        continue;
                    }
                    if text == name.as_ref()
                        && f.declaration(i).is_none()
                        && f.text(&s.text, i + 1) != "("
                        && f.roles.get(&(i as u32)) != Some(&Role::Type)
                    {
                        let found = r.resolve(i);
                        if !found.certain
                            || found.defs.iter().any(|d| {
                                d.key == s.key
                                    && d.symbol.as_ref().is_some_and(|o| {
                                        o.at == owner.at
                                            || owner.name.as_ref() == "__init__"
                                                && o.name == *name
                                                && o.kind == Kind::Class
                                    })
                            })
                        {
                            return true;
                        }
                    }
                    if text == param.name.as_ref()
                        && f.roles.get(&(i as u32)) == Some(&Role::Member)
                    {
                        let found = r.resolve(i);
                        if found.defs.is_empty() || !found.certain {
                            return true;
                        }
                    }
                }
            }
            return false;
        }
        if !matches!(s.file.lang, Lang::Swift | Lang::Kotlin) {
            return false;
        }
        for d in targets {
            let Some(param) = d
                .symbol
                .as_ref()
                .filter(|p| p.kind == Kind::Parameter && d.key == s.key)
            else {
                continue;
            };
            let Some(owner) = s.file.symbols.iter().find(|o| {
                o.kind.is_callable()
                    && o.args
                        .is_some_and(|a| a.0 <= param.at.0 && a.1 >= param.at.1)
            }) else {
                continue;
            };
            if !matches!(
                s.file.scopes[owner.scope as usize].kind,
                ScopeKind::File | ScopeKind::Type
            ) {
                continue;
            }
            if s.file.lang == Lang::Swift {
                let at = s.file.tokens.partition_point(|t| t.start < param.at.0);
                // `_ internal` or `external internal`: only the local name changes.
                if at > 0
                    && s.file.tokens[at - 1].kind == Tk::Ident
                    && s.file.text(&s.text, at - 1) != param.name.as_ref()
                {
                    continue;
                }
            }
            let overloaded = s
                .file
                .named(&owner.name)
                .filter(|&i| {
                    let o = &s.file.symbols[i];
                    o.kind.is_callable() && o.container == owner.container
                })
                .count()
                > 1;
            if overloaded
                || !index.ready()
                || index.truncated
                || Resolver::new(index, s)
                    .related()
                    .any(|(key, _)| key != &s.key)
            {
                return true;
            }
        }
        false
    }

    /// A method that overrides another, or implements an interface, only
    /// works under the same name. Add all of them to `targets`, or tell why
    /// that is not possible.
    fn overridden(&self, index: &Index, s: &Source, targets: &mut Vec<Def>) -> Option<String> {
        let r = Resolver::new(index, s);
        fn member(d: &Def) -> Option<&Symbol> {
            let s = d.symbol.as_ref()?;
            let shared = !d.local && !s.container.is_empty() && s.kind == Kind::Method;
            shared.then_some(s)
        }
        let first = member(targets.first()?)?.clone();
        if s.file.lang == Lang::Ruby {
            let owner = first
                .container
                .strip_suffix(super::resolve::RUBY_SINGLETON)
                .unwrap_or(&first.container);
            let types = r.types(owner);
            let inherited = types.len() != 1
                || types
                    .iter()
                    .any(|d| d.symbol.as_ref().is_some_and(|sym| !sym.bases.is_empty()))
                || r.related()
                    .flat_map(|(_, e)| &e.symbols)
                    .filter(|sym| sym.kind.is_type())
                    .any(|sym| {
                        sym.bases.iter().any(|base| {
                            base.as_ref() == owner
                                || owner.rsplit("::").next() == Some(base.as_ref())
                        })
                    });
            return inherited
                .then(|| "Rubyの継承関係を一意に確認できないため、名前を変更しません".into());
        }
        let all: Vec<(&String, &Symbol, usize)> = r
            .related()
            .flat_map(|(k, e)| e.symbols.iter().enumerate().map(move |(i, s)| (k, s, i)))
            .collect();
        let declares = |ty: &str| {
            all.iter()
                .any(|a| *a.1.container == *ty && a.1.name == first.name)
        };
        // Up to the types that introduce the name, then down to all others.
        let mut up = vec![first.container.clone()];
        let mut n = 0;
        while n < up.len() && n < 1000 {
            let current = up[n].clone();
            for (_, t, _) in all
                .iter()
                .filter(|a| a.1.kind.is_type() && a.1.name == current)
            {
                let new: Vec<_> = t
                    .bases
                    .iter()
                    .filter(|b| !up.contains(b))
                    .cloned()
                    .collect();
                up.extend(new);
            }
            n += 1;
        }
        if n < up.len()
            || up.iter().any(|name| {
                all.iter()
                    .filter(|a| a.1.kind.is_type() && a.1.name == *name)
                    .take(2)
                    .count()
                    > 1
            })
        {
            return Some("型の継承関係を一意に確認できないため、名前を変更しません".into());
        }
        let mut names: Vec<Box<str>> = up.iter().filter(|t| declares(t)).cloned().collect();
        let mut n = 0;
        while n < names.len() && n < 1000 {
            let current = names[n].clone();
            for (_, t, _) in all
                .iter()
                .filter(|a| a.1.kind.is_type() && a.1.bases.contains(&current))
            {
                if !names.contains(&t.name) {
                    names.push(t.name.clone());
                }
            }
            n += 1;
        }
        if n < names.len()
            || names.iter().any(|name| {
                all.iter()
                    .filter(|a| a.1.kind.is_type() && a.1.name == *name)
                    .take(2)
                    .count()
                    > 1
            })
        {
            return Some("型の継承関係を一意に確認できないため、名前を変更しません".into());
        }
        for (key, m, i) in &all {
            if m.kind == Kind::Method && m.name == first.name && names.contains(&m.container) {
                let d = Resolver::global(key, &index.entries[*key], *i);
                if !targets.iter().any(|t| t.same(&d)) {
                    targets.push(d);
                }
            }
        }
        let known = |t: &str| all.iter().any(|a| a.1.kind.is_type() && *a.1.name == *t);
        for t in targets.iter() {
            let Some(m) = member(t) else { continue };
            // Something outside the workspace may prescribe the name.
            let outside = match s.file.lang {
                Lang::Go => {
                    // Interfaces are implemented without saying so.
                    let other = |a: &&(&String, &Symbol, usize)| {
                        a.1.name == m.name
                            && a.1.container != m.container
                            && a.1.kind == Kind::Method
                    };
                    m.kind == Kind::Method && all.iter().any(|a| other(&a))
                }
                lang => self
                    .with(&t.key, &t.uri, |o| match lang {
                        Lang::Rust => implements(o, m).is_some_and(|t| !known(t)),
                        _ => {
                            let head = m.full.0 as usize..m.at.0 as usize;
                            let over = |w: &str| w == "override" || w == "@Override";
                            names.len() == 1
                                && o.text
                                    .get(head)
                                    .is_some_and(|h| h.split_whitespace().any(over))
                        }
                    })
                    .unwrap_or(false),
            };
            if outside {
                return Some(format!(
                    "「{}」は別の型のメソッドを実装している可能性があるため、変更しません",
                    m.name
                ));
            }
        }
        None
    }

    /// Whether the new name is already taken where the old one is used.
    fn conflict(
        &self,
        index: &Index,
        s: &Source,
        targets: &[Def],
        hits: &[Hit],
        new: &str,
    ) -> Option<String> {
        let taken = || Some(format!("「{new}」はすでに使われています"));
        for t in targets.iter().filter(|t| !t.local) {
            let symbol = t.symbol.as_ref()?;
            let e = index.entries.get(&t.key)?;
            let same_name = |o: &Symbol| {
                o.container == symbol.container
                    && (*o.name == *new
                        || e.lang == Lang::Php
                            && matches!(
                                symbol.kind,
                                Kind::Method
                                    | Kind::Function
                                    | Kind::Class
                                    | Kind::Interface
                                    | Kind::Enum
                            )
                            && o.name.eq_ignore_ascii_case(new))
            };
            if e.symbols.iter().any(same_name) {
                return taken();
            }
            // Go top-level names share the package namespace across files.
            if e.lang == Lang::Go && symbol.container.is_empty() {
                let dir = t.key.rsplit_once('/').map(|(d, _)| d);
                if index.files_with(new).any(|k| {
                    k.rsplit_once('/').map(|(d, _)| d) == dir
                        && index.entries[k].lang == Lang::Go
                        && index.entries[k].go_package == e.go_package
                        && index.entries[k].symbols.iter().any(same_name)
                }) {
                    return taken();
                }
            }
        }
        // Members are reached through a receiver and cannot be captured.
        if targets
            .iter()
            .filter(|t| !t.local)
            .filter_map(|t| t.symbol.as_ref())
            .any(|s| !s.container.is_empty() && !s.kind.is_type())
        {
            return None;
        }
        // Any other plain use of the new name nearby could change its meaning
        // or that of the renamed one.
        let files: BTreeMap<&str, &str> = hits.iter().map(|h| (&*h.key, &*h.uri)).collect();
        for (k, uri) in files {
            let clash = self.with(k, uri, |o| {
                let f = &o.file;
                let mut area = (0, u32::MAX);
                if let [t] = targets {
                    if t.local {
                        area = f.scopes[t.symbol.as_ref().unwrap().scope as usize].span;
                    }
                }
                f.tokens.iter().enumerate().any(|(i, t)| {
                    let text = f.text(&o.text, i);
                    t.kind == Tk::Ident
                        && area.0 <= t.start
                        && t.start < area.1
                        && bare(f.lang, text) == new
                        && !(i > 0 && member_op(f.lang, f.text(&o.text, i - 1)))
                        && !matches!(f.roles.get(&(i as u32)), Some(Role::Member | Role::Ignore))
                })
            });
            if clash == Some(true) {
                return taken();
            }
        }
        // A parameter may also be named by callers: `f(width=3)`.
        let named = matches!(
            s.file.lang,
            Lang::Python | Lang::Kotlin | Lang::Swift | Lang::CSharp | Lang::Php | Lang::Ruby
        );
        let p = targets[0].symbol.as_ref()?;
        if named && p.kind == Kind::Parameter {
            let owner = s
                .file
                .symbols
                .iter()
                .find(|f| f.args.is_some_and(|a| a.0 <= p.at.0 && p.at.1 <= a.1))?;
            let callers = [&owner.name, &owner.container];
            let r = Resolver::new(index, s);
            for (k, e) in r.related().filter(|(k, _)| **k != s.key) {
                let used = self.with(k, &e.uri, |o| {
                    o.file.roles.iter().any(|(&i, &role)| {
                        let i = i as usize;
                        role == Role::Member
                            && o.file.text(&o.text, i) == &*p.name
                            && callee(o, i).is_some_and(|c| callers.iter().any(|n| ***n == *c))
                    })
                });
                if used == Some(true) {
                    return Some(format!(
                        "「{}」は別のファイルの呼び出しで引数名として使われているため、変更しません",
                        p.name
                    ));
                }
            }
        }
        None
    }

    pub fn hover(&self, params: &Value) -> Option<Value> {
        let s = self.source(params["textDocument"]["uri"].as_str()?)?;
        let position = at(params).ok()?;
        let offset = position.offset(s);
        // The Bash parser already marks literal relative source operands for
        // read-only navigation. This is a lexical hint, not evidence that
        // the target exists, that a command executes, or what its cwd is.
        if s.file.lang == Lang::Bash
            && s.lines
                .checked_offset(&s.text, position.line, position.character)
                == Some(offset)
        {
            if let Some((range, path)) = s.file.links.iter().find(|(range, path)| {
                if !(range.0 <= offset && offset < range.1)
                    || path.len() > 512
                    || !path.bytes().all(|c| {
                        c.is_ascii_alphanumeric() || matches!(c, b'/' | b'.' | b'_' | b'-')
                    })
                    || !(path.starts_with("./") || path.starts_with("../"))
                {
                    return false;
                }
                // A complete unquoted or simply quoted operand; no expansion,
                // escaping, concatenated word segments or recovered text.
                s.text
                    .get(range.0 as usize..range.1 as usize)
                    .is_some_and(|raw| {
                        raw == &**path
                            || raw.strip_prefix('\'').and_then(|v| v.strip_suffix('\''))
                                == Some(&**path)
                            || raw.strip_prefix('"').and_then(|v| v.strip_suffix('"'))
                                == Some(&**path)
                    })
            }) {
                return Some(json!({
                    "contents":{"kind":"plaintext","value":format!(
                        "Bash source-path candidate: {path}\nRelative paths depend on the working directory at runtime. Editor navigation is a candidate only; the target and execution are not verified.")},
                    "range":span(range_of(s, *range))
                }));
            }
        }
        let i = s.file.token_at(offset)?;
        let index = self.shared.wait(Duration::from_secs(2));
        let r = Resolver::new(&index, s);
        let found = r.resolve(i);
        // Catalogued standard package members are informational hover results,
        // never synthetic declaration or navigation targets. Keep positively
        // resolved workspace definitions ahead of a static suggestion.
        if (!found.certain || found.defs.is_empty())
            && i >= 2
            && s.file.text(&s.text, i - 1) == "."
            && s.lines
                .checked_offset(&s.text, position.line, position.character)
                .is_some()
        {
            if let Some((path, entries)) = go_stdlib::package(s, &r, i - 2) {
                if let Some(api) = entries
                    .iter()
                    .find(|entry| entry.name == s.file.text(&s.text, i))
                {
                    let t = s.file.tokens[i];
                    return Some(json!({
                        "contents":{"kind":"plaintext","value":format!(
                            "{}\n\nGo standard package {} (curated API). {}", api.signature, path, api.summary)},
                        "range":span(range_of(s, (t.start, t.end)))
                    }));
                }
            }
        }
        let mut parts = Vec::new();
        for d in found.defs.iter().take(3) {
            let Some(symbol) = &d.symbol else {
                parts.push(format!("`{}`", d.key.rsplit('/').next().unwrap_or("")));
                continue;
            };
            let text = self.with(&d.key, &d.uri, |o| {
                // The file may have changed since it was indexed.
                let current = o.text.get(symbol.at.0 as usize..symbol.at.1 as usize);
                if current != Some(&*symbol.name) {
                    return None;
                }
                let head = one_line(&o.text[symbol.head.0 as usize..symbol.head.1 as usize], 400);
                Some((head, documentation(o, symbol)))
            });
            let (head, doc) = text
                .flatten()
                .unwrap_or((symbol.name.to_string(), "".into()));
            let mut part = format!("```{}\n{head}\n```", fence(s.file.lang_at(offset)));
            let mut place = Vec::new();
            if !symbol.container.is_empty() {
                place.push(format!("`{}`", symbol.container));
            }
            if d.key != s.key {
                place.push(d.key.rsplit('/').next().unwrap_or("").to_owned());
            }
            if !place.is_empty() {
                part.push_str(&format!("\n{}", place.join(" — ")));
            }
            if !doc.is_empty() {
                part.push_str(&format!("\n\n{doc}"));
            }
            parts.push(part);
        }
        // Known local definitions stay first. For an exact literal receiver a
        // standard hint may precede uncertain, broad name-only candidates.
        // It is never added to the resolver or used for navigation/rename.
        let standard = if parts.is_empty() || !found.certain {
            at(params)
                .ok()
                .and_then(|p| s.lines.checked_offset(&s.text, p.line, p.character))
                .and_then(|_| builtin_members::for_member(s, &r, i, s.file.lang_at(offset)))
                .and_then(|table| {
                    table
                        .members
                        .iter()
                        .find(|m| m.name == s.file.text(&s.text, i))
                        .map(|member| table.documentation(member))
                })
        } else {
            None
        };
        if found.call_derived && !parts.is_empty() {
            parts.insert(
                0,
                "明示された戻り値の型に基づく候補（名前変更には使用しません）".into(),
            );
        } else if !found.certain && !parts.is_empty() {
            parts.insert(0, "候補（型は確認できていません）".into());
        }
        if let Some(standard) = standard {
            parts.insert(0, standard);
        }
        if parts.is_empty() {
            return None;
        }
        let t = s.file.tokens[i];
        Some(json!({
            "contents":{"kind":"markdown","value":parts.join("\n\n---\n\n")},
            "range":span(range_of(s, (t.start, t.end)))
        }))
    }

    fn signature(&self, s: &Source, offset: u32) -> Value {
        let f = &s.file;
        let mut i = f.tokens.partition_point(|t| t.start < offset);
        let mut commas = 0;
        let open = loop {
            if i == 0 {
                return Value::Null;
            }
            i -= 1;
            if f.tokens[i].kind != Tk::Op {
                continue;
            }
            let m = f.mate[i];
            match f.text(&s.text, i) {
                // Between brackets that are closed again before the cursor.
                ")" | "]" | "}" if m != NONE && (m as usize) < i => i = m as usize,
                "," => commas += 1,
                "(" => break i,
                "{" | ";" => return Value::Null,
                _ => {}
            }
        };
        if open == 0 || f.declaration(open - 1).is_some() {
            return Value::Null;
        }
        let index = self.shared.lock();
        let r = Resolver::new(&index, s);
        let commas =
            signature_presentation::nested_generic_argument_slots(s, &r, open, offset, commas);
        let found = r.resolve(open - 1);
        if (!found.certain || found.defs.is_empty()) && s.file.lang == Lang::Go {
            if let Some(result) =
                go_stdlib::signature(s, &r, open, offset, self.signature_label_offsets)
            {
                return result;
            }
        }
        let exact_call = found.certain && found.defs.len() == 1;
        let mut defs = found.defs;
        let types: Vec<Box<str>> = defs
            .iter()
            .filter_map(|d| d.symbol.as_ref())
            .filter(|d| d.kind.is_type() && d.args.is_none())
            .map(|d| {
                if s.file.lang == Lang::Ruby {
                    r.type_of(d)
                } else {
                    d.name.clone()
                }
            })
            .collect();
        let python_call = if s.file.lang == Lang::Python && exact_call {
            if types.len() == 1 && types[0].as_ref() == f.text(&s.text, open - 1) {
                signature_presentation::PythonCall::Instance
            } else {
                signature_presentation::python_call(s, &r, open)
            }
        } else {
            signature_presentation::PythonCall::Unknown
        };
        let named_argument = if exact_call && types.is_empty() {
            signature_presentation::named_argument(s, open, offset)
        } else {
            None
        };
        if !types.is_empty() {
            defs = r
                .members(&types, None)
                .into_iter()
                .filter(|d| {
                    let m = d.symbol.as_ref().unwrap();
                    m.kind == Kind::Constructor || matches!(&*m.name, "__init__" | "initialize")
                })
                .collect();
        }
        let mut signatures = Vec::new();
        let mut active_parameters = Vec::new();
        for d in defs.iter().take(10) {
            let Some(symbol) = d.symbol.as_ref() else {
                continue;
            };
            let Some(args) = symbol.args else { continue };
            let Some((params, rest, python, named_active, doc)) = self.with(&d.key, &d.uri, |o| {
                let named = named_argument.filter(|_| {
                    d.key == s.key
                        && symbol.name.as_ref() == f.text(&s.text, open - 1)
                        && signature_presentation::named_callable(o, symbol, python_call)
                });
                let (mut params, rest, mut named_active) = split_parameters(o, args, named);
                if params.first().is_some_and(|p| {
                    signature_presentation::implicit_parameter(o, symbol, p, s, open, python_call)
                }) {
                    params.remove(0);
                    named_active = named_active.map(|index| index.and_then(|i| i.checked_sub(1)));
                }
                if exact_call
                    && types.is_empty()
                    && d.key == s.key
                    && Arc::ptr_eq(&o.text, &s.text)
                    && !rest
                    && o.file.lang == Lang::Swift
                {
                    if let Some(slot) =
                        signature_swift::argument_slot(s, &r, symbol, open, offset, params.len())
                    {
                        named_active = Some(Some(slot));
                    }
                }
                if exact_call
                    && types.is_empty()
                    && d.key == s.key
                    && Arc::ptr_eq(&o.text, &s.text)
                    && !rest
                    && o.file.lang == Lang::CSharp
                {
                    if let Some(slot) = signature_presentation::csharp_named_slot(
                        s,
                        symbol,
                        open,
                        offset,
                        params.len(),
                    ) {
                        named_active = Some(slot);
                    }
                }
                (
                    params,
                    rest,
                    o.file.lang == Lang::Python,
                    named_active,
                    documentation(o, symbol),
                )
            }) else {
                continue;
            };
            let label = format!("{}({})", symbol.name, params.join(", "));
            let mut parameter_at = symbol.name.encode_utf16().count() + 1;
            let parameter_labels: Vec<_> = params
                .iter()
                .map(|p| {
                    let end = parameter_at + p.encode_utf16().count();
                    let label = if self.signature_label_offsets {
                        json!([parameter_at, end])
                    } else {
                        json!(p)
                    };
                    parameter_at = end + 2;
                    json!({"label":label})
                })
                .collect();
            let active = if let Some(named) = named_active {
                named
            } else if let Some(p) = params.get(commas) {
                // A positional comma count does not prove a Python keyword
                // argument or a separator slot; named binding is separate.
                if python && (p.starts_with("**") || matches!(p.as_str(), "/" | "*")) {
                    None
                } else {
                    Some(commas)
                }
            } else if rest && !params.is_empty() {
                Some(params.len() - 1)
            } else {
                None
            };
            active_parameters.push(active);
            signatures.push(json!({
                "label":label,
                "documentation":{"kind":"markdown","value":doc},
                "parameters":parameter_labels
            }));
        }
        if signatures.is_empty() {
            return Value::Null;
        }
        let best = signatures
            .iter()
            .position(|s| s["parameters"].as_array().unwrap().len() > commas)
            .or_else(|| active_parameters.iter().position(Option::is_some))
            .unwrap_or(0);
        // LSP treats an absent activeParameter as zero; when no positional
        // parameter can be proven, avoid reporting an out-of-range index.
        // Keep the historical zero for an empty signature (LSP ignores it).
        let empty = signatures[best]["parameters"]
            .as_array()
            .unwrap()
            .is_empty();
        let mut answer = json!({"signatures":signatures,"activeSignature":best});
        if let Some(active) = active_parameters[best].or_else(|| empty.then_some(0)) {
            answer["activeParameter"] = json!(active);
        }
        answer
    }

    fn completion(&self, s: &Source, offset: u32, params: &Value) -> Value {
        let f = &s.file;
        let lang = f.lang_at(offset);
        let line_comment =
            |c: &(u32, u32)| !s.text[c.0 as usize..c.1 as usize].ends_with("*/") && offset == c.1;
        let context = web::contextual_completion(f, &s.text, offset, lang);
        if context.is_some() || matches!(lang, Lang::Html | Lang::Json) {
            // Context-specific local words: no workspace lock or guessing.
            let Some(context) = context else {
                return json!([]);
            };
            if context.end > offset && !self.completion_insert_replace {
                return json!([]);
            }
            let start = s.lines.position(&s.text, context.start);
            let cursor = s.lines.position(&s.text, offset);
            let end = s.lines.position(&s.text, context.end);
            let mut items = Items {
                lang,
                query: &s.text[context.start as usize..offset as usize],
                seen: HashSet::new(),
                list: Vec::new(),
                ranked: BinaryHeap::new(),
                more: false,
                edit: [start, cursor],
                replace_end: (context.end > offset && start.0 == end.0).then_some(end),
                dollar: false,
            };
            for name in context.candidates {
                let mut item = json!({"kind":context.kind});
                if let Some(detail) = context.detail {
                    item["detail"] = detail.into();
                }
                items.add(name, item, '5');
            }
            return items.done();
        }
        if f.comments
            .iter()
            .any(|c| c.0 < offset && (offset < c.1 || line_comment(c)))
        {
            return json!([]);
        }
        let mut n = f.tokens.partition_point(|t| t.start < offset);
        let mut start = offset;
        let mut replace_end = None;
        if let Some(t) = n.checked_sub(1).map(|i| f.tokens[i]) {
            match t.kind {
                Tk::Str if offset < t.end => return json!([]),
                Tk::Number if offset <= t.end => return json!([]),
                Tk::Ident if offset <= t.end => {
                    start = t.start;
                    // Clients that support InsertReplaceEdit can keep a suffix
                    // in insert mode, or replace the rest of this exact token.
                    if self.completion_insert_replace
                        && offset < t.end
                        && t.end as usize <= s.text.len()
                        && s.text.is_char_boundary(t.end as usize)
                        && s.lines.position(&s.text, start).0 == s.lines.position(&s.text, t.end).0
                    {
                        replace_end = Some(s.lines.position(&s.text, t.end));
                    }
                    n -= 1;
                }
                _ => {}
            }
        }
        let typed = &s.text[start as usize..offset as usize];
        // A Bash variable expansion is a name slot, not a shell command.
        // Classify only a lexer-proven adjacent dollar opener and ordinary
        // ASCII variable spelling. Braced expansions may be incomplete at
        // EOF or have the immediate closer; do not assume substring, array,
        // indirect or other expansion syntax is a simple variable.
        let bash_variable = lang == Lang::Bash
            && n.checked_sub(1).is_some_and(|previous| {
                let token = &f.tokens[previous];
                let opener = f.text(&s.text, previous);
                let valid_name = typed
                    .as_bytes()
                    .first()
                    .is_none_or(|b| b.is_ascii_alphabetic() || *b == b'_')
                    && typed
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_');
                if token.kind != Tk::Op
                    || token.end != start
                    || !matches!(opener, "$" | "${")
                    || !valid_name
                {
                    return false;
                }
                let identifier = f
                    .tokens
                    .get(n)
                    .filter(|t| t.kind == Tk::Ident && t.start == start && offset <= t.end);
                // At the very start of an existing name, the current edit
                // has no replace range. Keep the previous fallback instead.
                if typed.is_empty() && identifier.is_some() {
                    return false;
                }
                opener == "$"
                    || s.text
                        .get(identifier.map_or(offset, |t| t.end) as usize..)
                        .is_some_and(|tail| tail.is_empty() || tail.starts_with('}'))
            });
        let variable = bash_variable
            || lang == Lang::Php && typed.starts_with('$')
            || n > 0 && f.text(&s.text, n - 1) == "$";
        let query = bare(lang, typed);
        let member = n > 0 && member_op(lang, f.text(&s.text, n - 1));
        let trigger = params["context"]["triggerCharacter"].as_str().unwrap_or("");
        if !member && matches!(trigger, "." | ":" | ">") {
            return json!([]);
        }
        let index = self.shared.lock();
        let r = Resolver::new(&index, s);
        let mut items = Items {
            lang,
            query,
            seen: HashSet::new(),
            list: Vec::new(),
            ranked: BinaryHeap::new(),
            more: false,
            edit: [
                s.lines.position(&s.text, start),
                s.lines.position(&s.text, offset),
            ],
            replace_end,
            dollar: variable && typed.starts_with('$'),
        };
        if member {
            if n >= 2 {
                if let Some((path, entries)) = go_stdlib::package(s, &r, n - 2) {
                    for api in entries {
                        items.add(
                            api.name,
                            json!({"kind":3,"detail":api.signature,
                            "labelDetails":{"description":format!("Go standard: {path}")},
                            "documentation":{"kind":"plaintext","value":api.summary}}),
                            '1',
                        );
                    }
                    return items.done();
                }
            }
            let catalog = builtin_members::for_member(s, &r, n, lang);
            let receiver = if n >= 2 {
                r.receiver(n - 2, 0)
            } else {
                Receiver::Unknown
            };
            match receiver {
                Receiver::CallDerived(ty) => {
                    if let Some(t) = ty {
                        for d in r.modern_call_members(&t, None) {
                            items.symbol(d.symbol.as_ref().unwrap(), '1', &d.key);
                        }
                    }
                }
                Receiver::Types(types) => {
                    for d in r.members(&types, None) {
                        let sym = d.symbol.as_ref().unwrap();
                        if lang != Lang::Ruby
                            || sym.kind.is_callable()
                            || s.file.text(&s.text, n.saturating_sub(1)) == "::"
                                && sym.kind != Kind::Field
                        {
                            items.symbol(sym, '1', &d.key);
                        }
                    }
                }
                Receiver::Module(module) => {
                    for (k, e) in r.files_of(&module) {
                        for d in e.symbols.iter().filter(|d| exports(e, d)) {
                            items.symbol(d, '1', k);
                        }
                        // What a package takes over from its parts.
                        for d in e.imports.iter().filter(|_| lang == Lang::Python) {
                            items.symbol(d, '1', k);
                        }
                    }
                    if let Some(last) = segments(&module).last() {
                        for d in r.members(&[(*last).into()], None) {
                            items.symbol(d.symbol.as_ref().unwrap(), '1', &d.key);
                        }
                    }
                }
                Receiver::Unknown => {
                    // Exact literal hints outrank uncertain workspace-wide
                    // name candidates, without removing those candidates.
                    if let Some(table) = &catalog {
                        items.standard_members(table, '1');
                    }
                    if lang != Lang::Ruby {
                        for (k, e) in r.related() {
                            for d in e.symbols.iter().filter(|d| {
                                !d.container.is_empty()
                                    && r.reaches(k, d)
                                    && !d.kind.is_type()
                                    && d.kind != Kind::Constructor
                            }) {
                                items.symbol(d, '2', k);
                            }
                        }
                    }
                }
            }
            // A resolved project receiver was processed above; deduplication
            // preserves its existing declaration over supplemental hints.
            if let Some(table) = &catalog {
                items.standard_members(table, '4');
            }
            return items.done();
        }
        let mut scope = f.scope_at(offset.saturating_sub(1));
        let innermost = scope;
        let mut by_scope: HashMap<u32, Vec<usize>> = HashMap::new();
        for (i, d) in f.symbols.iter().enumerate() {
            by_scope.entry(d.scope).or_default().push(i);
        }
        let rank_of = |kind| match kind {
            ScopeKind::File => '3',
            ScopeKind::Type => '2',
            _ => '1',
        };
        // Normally local rank is monotone: a dropped duplicate cannot later
        // beat the heap threshold. A nested type in a function is the rare
        // inversion. Only there remember matching visible names even after
        // eviction, preserving the first lexical declaration. These borrowed
        // names are bounded by the current source, never the workspace index.
        let mut inverted = false;
        if !query.is_empty() {
            let mut cursor = scope;
            let mut previous = '0';
            while cursor != NONE {
                let info = &f.scopes[cursor as usize];
                let rank = rank_of(info.kind);
                if rank < previous {
                    inverted = true;
                    break;
                }
                previous = rank;
                cursor = info.parent;
            }
        }
        let mut seen_local = HashSet::new();
        while scope != NONE {
            let info = &f.scopes[scope as usize];
            let rank = rank_of(info.kind);
            for &i in by_scope.get(&scope).into_iter().flatten() {
                let d = &f.symbols[i];
                let value = matches!(d.kind, Kind::Variable | Kind::Parameter);
                if f.visible(i, offset, scope == innermost)
                    && (lang != Lang::Php || value == variable)
                    && (!bash_variable || value || d.kind == Kind::Constant)
                    && (lang != Lang::Ruby
                        || d.container.is_empty()
                        || !(d.kind.is_callable() || d.kind == Kind::Field)
                        || f.enclosing_type(innermost)
                            .is_some_and(|owner| owner == d.container.as_ref()))
                {
                    if !inverted {
                        // Monotone ranks, and the unfiltered traversal, need
                        // only the bounded selected-name deduplication set.
                        items.symbol(d, rank, &s.key);
                    } else if d.kind != Kind::Key
                        && items.eligible(&d.name)
                        && seen_local.insert(d.name.as_ref())
                    {
                        items.symbol_eligible(d, rank, &s.key);
                    }
                }
            }
            scope = info.parent;
        }
        if !variable {
            for module in &f.globs {
                for (k, e) in r.files_of(module) {
                    for d in e.symbols.iter().filter(|d| exports(e, d)) {
                        items.symbol(d, '4', k);
                    }
                }
            }
            if shares_globals(lang) {
                for (k, e) in r.related() {
                    for d in e.symbols.iter().filter(|d| {
                        (d.container.is_empty() || lang != Lang::Ruby && d.kind.is_type())
                            && r.reaches(k, d)
                    }) {
                        items.symbol(d, '4', k);
                    }
                }
            }
            for name in builtins(lang) {
                items.add(name, json!({"kind":3}), '5');
            }
            for name in keywords(lang) {
                items.add(name, json!({"kind":14}), '6');
            }
        }
        items.done()
    }

    fn document_symbols(&self, s: &Source) -> Value {
        let f = &s.file;
        let shown = |d: &&Symbol| {
            let kind = f.scopes[d.scope as usize].kind;
            match d.kind {
                Kind::Import | Kind::Parameter | Kind::TypeParam => false,
                // A class that is only mentioned, or shares its rule.
                Kind::Style => d.full != d.at,
                Kind::Variable | Kind::Constant => {
                    matches!(kind, ScopeKind::File | ScopeKind::Type)
                }
                _ => true,
            }
        };
        let mut list: Vec<&Symbol> = f.symbols.iter().filter(shown).collect();
        list.sort_by_key(|d| (d.full.0, std::cmp::Reverse(d.full.1)));
        // Bound the response and its serialization depth even for generated
        // files with thousands of equal-span declarations.
        list.truncate(10_000);
        if self.flat_symbols {
            return list
                .iter()
                .map(|d| {
                    json!({
                        "name":&*d.name,"kind":symbol_kind(d.kind),"containerName":&*d.container,
                        "location":{"uri":s.uri,"range":span(range_of(s, d.full))}
                    })
                })
                .collect();
        }
        // A stack of open parents; a finished node moves into the one below.
        fn fold(stack: &mut Vec<((u32, u32), Value)>, roots: &mut Vec<Value>) {
            let (_, node) = stack.pop().unwrap();
            match stack.last_mut() {
                Some((_, parent)) => parent["children"].as_array_mut().unwrap().push(node),
                None => roots.push(node),
            }
        }
        fn push_node(
            stack: &mut Vec<(Span, Value)>,
            roots: &mut Vec<Value>,
            full: Span,
            node: Value,
        ) {
            while stack.last().is_some_and(|p| {
                // A multi-binding declaration's symbols can have identical
                // full ranges. Such symbols are siblings, never ancestors.
                p.0 == full || p.0 .0 > full.0 || p.0 .1 < full.1
            }) || stack.len() >= 64
            {
                fold(stack, roots);
            }
            stack.push((full, node));
        }
        let mut parents = rust_outline::parents(s, &list, 10_000 - list.len())
            .into_iter()
            .peekable();
        let mut roots = Vec::new();
        let mut stack: Vec<(Span, Value)> = Vec::new();
        for d in list {
            // Every synthesized parent has at least one displayed direct
            // member. Merge it before the first child, without changing the
            // sorted declaration list or flat SymbolInformation output.
            while parents.peek().is_some_and(|p| p.full.0 < d.full.0) {
                let p = parents.next().unwrap();
                push_node(
                    &mut stack,
                    &mut roots,
                    p.full,
                    json!({
                        "name":format!("impl {}", p.owner),"kind":3,
                        "detail":"inherent implementation",
                        "range":span(range_of(s, p.full)),
                        "selectionRange":span(range_of(s, p.selection)),"children":[]
                    }),
                );
            }
            let head = one_line(&s.text[d.head.0 as usize..d.head.1 as usize], 80);
            push_node(
                &mut stack,
                &mut roots,
                d.full,
                json!({
                    "name":&*d.name,"kind":symbol_kind(d.kind),"detail":head,
                    "range":span(range_of(s, d.full)),
                    "selectionRange":span(range_of(s, d.at)),"children":[]
                }),
            );
        }
        while !stack.is_empty() {
            fold(&mut stack, &mut roots);
        }
        roots.into()
    }

    fn workspace_symbols(&self, params: &Value) -> Value {
        let query = params["query"].as_str().unwrap_or("");
        if query.len() > 4096 {
            return json!([]);
        }
        let index = self.shared.wait(SCAN_WAIT);
        let mut ranked: [Vec<Value>; 4] = std::array::from_fn(|_| Vec::new());
        let q = query.to_lowercase();
        for e in index.entries.values() {
            for (d, range) in e.symbols.iter().zip(&e.ranges) {
                if d.name.is_empty() || !matches(&d.name, query) {
                    continue;
                }
                // Exact and prefix matches first.
                let name = d.name.to_lowercase();
                let rank = match () {
                    _ if name == q => 0,
                    _ if name.starts_with(&q) => 1,
                    _ if name.contains(&q) => 2,
                    _ => 3,
                };
                if ranked[rank].len() < MAX_SYMBOLS {
                    ranked[rank].push(json!({
                        "name":&*d.name,"kind":symbol_kind(d.kind),"containerName":&*d.container,
                        "location":{"uri":e.uri,"range":span(*range)}
                    }));
                }
            }
        }
        ranked.into_iter().flatten().take(MAX_SYMBOLS).collect()
    }
}

/// The trait that a Rust `impl … for …` block around a member names.
fn implements<'a>(s: &'a Source, m: &Symbol) -> Option<&'a str> {
    let f = &s.file;
    let (at, scope) = (f.tokens.partition_point(|t| t.start < m.at.0), m.scope);
    let scope = f
        .scopes
        .get(scope as usize)
        .filter(|c| c.kind == ScopeKind::Type)?;
    let first = f.tokens.partition_point(|t| t.start < scope.span.0);
    let (mut depth, mut name) = (0, "");
    for i in first..at {
        match f.text(&s.text, i) {
            "impl" => {}
            "<" => depth += 1,
            ">" => depth -= 1,
            "{" => return None,
            "for" if depth == 0 => return Some(name),
            text if depth == 0 && f.tokens[i].kind == Tk::Ident => name = text,
            _ => {}
        }
    }
    None
}

/// The name before the parenthesis that encloses token `i`.
fn callee(s: &Source, i: usize) -> Option<&str> {
    let mut open = i;
    while open > 0 {
        open -= 1;
        let m = s.file.mate[open];
        if m != NONE && (m as usize) < open {
            open = m as usize;
        } else if s.file.text(&s.text, open).ends_with(['(', '[', '{']) {
            return open.checked_sub(1).map(|c| s.file.text(&s.text, c));
        }
    }
    None
}

fn split_parameters(
    s: &Source,
    args: (u32, u32),
    named: Option<&str>,
) -> (Vec<String>, bool, Option<Option<usize>>) {
    let f = &s.file;
    let mut out = Vec::new();
    let mut from = args.0;
    let mut i = f.tokens.partition_point(|t| t.start < args.0);
    let mut angle = 0i32;
    let mut rest = false;
    let mut named_formals = named
        .filter(|_| signature_presentation::complete_formals(s, args))
        .map(|name| signature_presentation::NamedFormals::new(s.file.lang, name));
    let mut named_uncertain = false;
    let mut formal_default = false;
    let mut push = |raw: &str, final_segment: bool| {
        let shown = one_line(raw, 200);
        if !shown.is_empty() {
            if let Some(formals) = &mut named_formals {
                formals.push(raw, out.len());
            }
            rest = signature_presentation::terminal_positional_rest(s, raw);
            out.push(shown);
        } else if !final_segment {
            if let Some(formals) = &mut named_formals {
                formals.decline();
            }
        }
    };
    while let Some(t) = f.tokens.get(i).filter(|t| t.end <= args.1) {
        let m = f.mate[i];
        let text = f.text(&s.text, i);
        if named.is_some() {
            if f.lang == Lang::Python && text == "lambda" {
                named_uncertain = true;
            }
            if f.lang == Lang::Kotlin && formal_default && matches!(text, "<" | ">") {
                named_uncertain = true;
            }
            if matches!(text, "(" | "[" | "{")
                && (m == NONE
                    || m as usize <= i
                    || f.tokens[m as usize].end > args.1
                    || f.mate.get(m as usize) != Some(&(i as u32)))
            {
                named_uncertain = true;
            }
            if angle == 0 && text == "=" {
                formal_default = true;
            }
        }
        match text {
            // Python has no angle-delimited generic syntax. JS/TS retains
            // generic type/default-call commas except an exact numeric
            // comparison default at the outer parameter level.
            "<" | ">"
                if f.lang == Lang::Python
                    || (angle == 0
                        && signature_presentation::numeric_comparison_default(
                            s, i, from, args.1,
                        )) => {}
            "<" => angle += 1,
            ">" => angle -= 1,
            "," if angle <= 0 => {
                push(&s.text[from as usize..t.start as usize], false);
                from = t.end;
                formal_default = false;
            }
            _ if m != NONE && m as usize > i => i = m as usize,
            _ => {}
        }
        if named.is_some() && angle < 0 {
            named_uncertain = true;
        }
        i += 1;
    }
    if args.1 >= from {
        push(&s.text[from as usize..args.1 as usize], true);
    }
    // Python separators describe argument binding, not positional slots.
    // Do not claim rest-index proof in such mixed signatures yet.
    if f.lang == Lang::Python && out.iter().any(|p| matches!(p.as_str(), "/" | "*")) {
        rest = false;
    }
    let named_active = if angle == 0 && !named_uncertain {
        named_formals.and_then(signature_presentation::NamedFormals::finish)
    } else {
        None
    };
    (out, rest, named_active)
}

struct Items<'a> {
    lang: Lang,
    query: &'a str,
    seen: HashSet<String>,
    list: Vec<Value>,
    ranked: BinaryHeap<RankedItem>,
    more: bool,
    edit: [(u32, u32); 2],
    replace_end: Option<(u32, u32)>,
    dollar: bool,
}

// The heap holds at most MAX_ITEMS fully constructed candidates. Its top
// is the worst retained rank, so later exact/prefix matches can replace it.
struct RankedItem {
    rank: char,
    quality: char,
    name: String,
    item: Value,
}

impl RankedItem {
    fn key(&self) -> (char, char, &str) {
        (self.rank, self.quality, &self.name)
    }
}

impl PartialEq for RankedItem {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}
impl Eq for RankedItem {}
impl PartialOrd for RankedItem {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for RankedItem {
    fn cmp(&self, other: &Self) -> Ordering {
        self.key().cmp(&other.key())
    }
}

fn css_sigil(name: &str) -> &str {
    if name.starts_with("--") {
        return &name[..2];
    }
    let n = usize::from(name.starts_with(['.', '#', '$', '@', '%']));
    &name[..n]
}

impl Items<'_> {
    fn standard_members(&mut self, table: &builtin_members::Catalog, rank: char) {
        for member in table.members {
            self.add(
                member.name,
                json!({
                    "kind":member.kind,
                    "detail":format!("{} · standard library candidate", table.owner),
                    "documentation":{"kind":"markdown","value":table.documentation(member)}
                }),
                rank,
            );
        }
    }

    fn eligible(&self, name: &str) -> bool {
        if name.is_empty() || self.seen.contains(name) || !matches(name, self.query) {
            return false;
        }
        // Different CSS sigils are different kinds of names, and a quoted
        // key cannot follow a dot.
        !(self.lang == Lang::Css && css_sigil(name) != css_sigil(self.query)
            || name.starts_with(['"', '\'']))
    }

    fn symbol(&mut self, d: &Symbol, rank: char, key: &str) {
        if d.kind != Kind::Key && self.eligible(&d.name) {
            self.symbol_eligible(d, rank, key);
        }
    }

    fn symbol_eligible(&mut self, d: &Symbol, rank: char, key: &str) {
        self.add_eligible(&d.name, rank, || {
            let mut detail = String::new();
            if !d.ty.is_empty() && !d.ty.ends_with("()") && !d.ty.contains("::") {
                detail.push_str(&d.ty);
            }
            let place = if d.container.is_empty() {
                key.rsplit('/').next().unwrap_or("")
            } else {
                &d.container
            };
            json!({
                "kind":item_kind(d.kind),"detail":detail,"labelDetails":{"description":place}
            })
        });
    }

    fn add(&mut self, name: &str, item: Value, rank: char) {
        if self.eligible(name) {
            self.add_eligible(name, rank, || item);
        }
    }

    fn add_eligible(&mut self, name: &str, rank: char, build: impl FnOnce() -> Value) {
        let quality = if self.query.is_empty() {
            // The unfiltered list is in declaration/traversal order, just as
            // before fuzzy ranking was introduced; its old sortText remains.
            if self.list.len() >= MAX_ITEMS {
                self.more = true;
                return;
            }
            None
        } else {
            // Keep lexical scope priority, then favor exact / case-sensitive
            // prefix / folded prefix / subsequence in the same scope.
            let quality = if name == self.query {
                '0'
            } else if name.starts_with(self.query) {
                '1'
            } else {
                let mut folded_name = name.chars().flat_map(char::to_lowercase);
                if self
                    .query
                    .chars()
                    .flat_map(char::to_lowercase)
                    .all(|c| folded_name.next() == Some(c))
                {
                    '2'
                } else {
                    '3'
                }
            };
            if self.ranked.len() >= MAX_ITEMS {
                self.more = true;
                if self
                    .ranked
                    .peek()
                    .is_some_and(|worst| (rank, quality, name) >= worst.key())
                {
                    return;
                }
                let worst = self.ranked.pop().expect("full completion heap");
                self.seen.remove(&worst.name);
            }
            Some(quality)
        };
        self.seen.insert(name.to_owned());
        let label = if self.dollar {
            format!("${name}")
        } else {
            name.to_owned()
        };
        let [a, b] = self.edit;
        // Do not allocate JSON or description strings for rejected candidates.
        let mut item = build();
        item["sortText"] = match quality {
            Some(q) => format!("{rank}{q}{name}"),
            None => format!("{rank}{name}"),
        }
        .into();
        let insert = span([a.0, a.1, b.0, b.1]);
        item["textEdit"] = if let Some(end) = self.replace_end {
            json!({"insert":insert,"replace":span([a.0,a.1,end.0,end.1]),"newText":label})
        } else {
            json!({"range":insert,"newText":label})
        };
        item["label"] = label.into();
        if let Some(quality) = quality {
            self.ranked.push(RankedItem {
                rank,
                quality,
                name: name.to_owned(),
                item,
            });
        } else {
            self.list.push(item);
        }
    }

    fn done(self) -> Value {
        // Lightweight clients can present wire order; both branches preserve
        // their contract, and the heap sorts only its bounded finalists.
        let items = if self.query.is_empty() {
            self.list
        } else {
            self.ranked
                .into_sorted_vec()
                .into_iter()
                .map(|entry| entry.item)
                .collect()
        };
        json!({"isIncomplete":self.more,"items":items})
    }
}

#[derive(Clone, Copy)]
struct Position {
    line: u64,
    character: u64,
}

impl Position {
    fn offset(self, s: &Source) -> u32 {
        s.lines.offset(&s.text, self.line, self.character)
    }
}

fn at(params: &Value) -> Result<Position, (i32, String)> {
    let p = &params["position"];
    match (p["line"].as_u64(), p["character"].as_u64()) {
        (Some(line), Some(character)) => Ok(Position { line, character }),
        _ => Err((INVALID, "Expected textDocument.uri and position".into())),
    }
}

fn folding(s: &Source) -> Value {
    let f = &s.file;
    let line = |offset: u32| s.lines.position(&s.text, offset).0;
    let mut out: BTreeMap<u32, (u32, Option<&str>)> = BTreeMap::new();
    let mut add = |a: u32, b: u32, kind| {
        if b > a && (out.len() < 10_000 || out.contains_key(&a)) {
            let slot = out.entry(a).or_insert((b, kind));
            slot.0 = slot.0.max(b);
        }
    };
    for (i, &m) in f.mate.iter().enumerate() {
        if m != NONE && m as usize > i {
            let a = line(f.tokens[i].start);
            // Keep the closing bracket's own line visible.
            add(a, line(f.tokens[m as usize].start).saturating_sub(1), None);
        }
    }
    let scopes = f.scopes[1..]
        .iter()
        .filter(|_| matches!(f.lang, Lang::Python | Lang::Ruby | Lang::Lua))
        .map(|c| c.span);
    for (a, b) in scopes.chain(f.folds.iter().copied()) {
        let text = &s.text[a as usize..(b as usize).min(s.text.len())];
        add(line(a), line(a + text.trim_end().len() as u32), None);
    }
    let mut group: Option<(u32, u32)> = None;
    for &(a, b) in &f.comments {
        let (a, b) = (line(a), line(b));
        group = match group {
            Some((x, y)) if a <= y + 1 => Some((x, b.max(y))),
            _ => {
                if let Some((x, y)) = group {
                    add(x, y, Some("comment"));
                }
                Some((a, b))
            }
        };
    }
    if let Some((x, y)) = group {
        add(x, y, Some("comment"));
    }
    out.into_iter()
        .map(|(a, (b, kind))| {
            let mut v = json!({"startLine":a,"endLine":b});
            if let Some(kind) = kind {
                v["kind"] = kind.into();
            }
            v
        })
        .collect()
}

fn selection(s: &Source, params: &Value) -> Answer {
    let f = &s.file;
    let Some(positions) = params["positions"].as_array() else {
        return Err((INVALID, "Expected positions".into()));
    };
    if positions.len() > 64 {
        return Err((INVALID, "Too many selection positions".into()));
    }
    Ok(positions
        .iter()
        .map(|p| {
            let offset = Lines::offset(
                &s.lines,
                &s.text,
                p["line"].as_u64().unwrap_or(0),
                p["character"].as_u64().unwrap_or(0),
            );
            let mut spans = vec![(0, s.text.len() as u32)];
            spans.extend(f.symbols.iter().flat_map(|d| [d.at, d.full]));
            spans.extend(f.scopes[1..].iter().map(|c| c.span));
            spans.extend(f.comments.iter().copied());
            spans.extend(f.tokens.iter().map(|t| (t.start, t.end)));
            for (i, &m) in f.mate.iter().enumerate() {
                if m != NONE && m as usize > i {
                    let (a, b) = (f.tokens[i], f.tokens[m as usize]);
                    spans.extend([(a.start, b.end), (a.end, b.start)]);
                }
            }
            spans.retain(|a| a.0 <= offset && offset <= a.1 && a.0 < a.1);
            spans.sort_by_key(|a| (std::cmp::Reverse(a.1 - a.0), a.0));
            spans.dedup();
            let mut chain = Vec::new();
            let mut outer = (0, u32::MAX);
            for a in spans {
                if outer.0 <= a.0 && a.1 <= outer.1 {
                    chain.push(a);
                    outer = a;
                }
            }
            // Keep the closest parents, not a Value nested one level per
            // bracket. Deep malformed/valid files cannot overflow serialization.
            let mut out = Value::Null;
            for a in chain.iter().skip(chain.len().saturating_sub(64)) {
                let mut next = json!({"range":span(range_of(s, *a))});
                if !out.is_null() {
                    next["parent"] = out;
                }
                out = next;
            }
            if out.is_null() {
                out = json!({"range":span(range_of(s, (offset, offset)))});
            }
            out
        })
        .collect())
}

#[cfg(test)]
mod common_safety {
    use super::*;
    #[test]
    fn selection_response_is_bounded_for_deep_brackets_and_many_cursors() {
        let text = format!(
            "package p\nfunc f() {{{}1{}}}",
            "(".repeat(100_000),
            ")".repeat(100_000)
        );
        let s = Source::new("file:///w/deep.go".into(), Lang::Go, text).unwrap();
        let p = json!({"line":1,"character":100_010});
        let params = json!({"positions":[p.clone()]});
        let v = selection(&s, &params).unwrap();
        let mut current = &v[0];
        let mut count = 0;
        while !current.is_null() {
            count += 1;
            current = &current["parent"];
        }
        assert!((1..=64).contains(&count));
        assert!(selection(&s, &json!({"positions":vec![p;65]})).is_err());
    }

    #[test]
    fn grouped_declarations_are_outline_siblings() {
        let uri = "file:///w/group.go";
        let names = (0..1000).map(|i| format!("x{i:05}")).collect::<Vec<_>>();
        let text = format!("package p\nvar {} int", names.join(", "));
        let mut code = Code::default();
        code.update(uri, Lang::Go, text);
        let result = code
            .request(
                "textDocument/documentSymbol",
                &json!({"textDocument":{"uri":uri}}),
            )
            .unwrap()
            .unwrap();
        let symbols = result.as_array().unwrap();
        assert_eq!(symbols.len(), names.len());
        assert!(symbols
            .iter()
            .zip(names)
            .all(|(d, n)| d["name"] == n && d["children"] == json!([])));
    }

    #[test]
    fn newly_created_file_before_watch_refuses_incomplete_global_rename() {
        let dir = std::env::temp_dir().join(format!("rx-lsp-new-file-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let dir = std::fs::canonicalize(dir).unwrap();
        let a = dir.join("a.go");
        let b = dir.join("b.go");
        let text = "package p\nfunc Old(){}\n";
        std::fs::write(&a, text).unwrap();
        let uri = super::super::index::path_to_uri(&a).unwrap();
        let bur = super::super::index::path_to_uri(&b).unwrap();
        let mut code = Code::default();
        code.shared.scan(dir.clone());
        assert!(code.shared.wait(SCAN_WAIT).ready());
        code.update(&uri, Lang::Go, text.into());
        let p = json!({"textDocument":{"uri":uri},"position":{"line":1,"character":6},"newName":"Fresh"});
        let first = code.request("textDocument/rename", &p).unwrap().unwrap();
        assert_eq!(first["changes"].as_object().unwrap().len(), 1);
        std::fs::write(&b, "package p\nfunc useOld(){Old()}\n").unwrap();
        assert_eq!(
            code.request("textDocument/rename", &p)
                .unwrap()
                .unwrap_err()
                .0,
            FAILED
        );
        code.shared.lock().refresh(&bur, false);
        let next = code.request("textDocument/rename", &p).unwrap().unwrap();
        assert_eq!(next["changes"].as_object().unwrap().len(), 2);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn utf8_bom_closed_rename_uses_same_coordinates_as_open_document() {
        for bom in [false, true] {
            let dir = std::env::temp_dir().join(format!(
                "rx-lsp-bom-rename-{}-{bom}", std::process::id()
            ));
            std::fs::create_dir(&dir).unwrap();
            let dir = std::fs::canonicalize(dir).unwrap();
            let a = dir.join("a.go");
            let b = dir.join("b.go");
            let text = "package p\nfunc Old() {}\n";
            // The reference is on the first physical line. Test a normal
            // one-line package and function declaration separated by ';'.
            let body = "package p; func useValue(){Old()}\n";
            let raw = format!("{}{body}", if bom { "\u{feff}" } else { "" });
            std::fs::write(&a, text).unwrap();
            std::fs::write(&b, &raw).unwrap();
            let uri = super::super::index::path_to_uri(&a).unwrap();
            let bur = super::super::index::path_to_uri(&b).unwrap();
            assert_eq!(read_text(&b).as_deref(), Some(body));
            let mut code = Code::default();
            code.shared.scan(dir.clone());
            assert!(code.shared.wait(SCAN_WAIT).ready());
            code.update(&uri, Lang::Go, text.into());
            let params = json!({"textDocument":{"uri":uri},"position":{"line":1,"character":6},"newName":"Fresh"});
            let rename = |code: &Code| code.request("textDocument/rename", &params).unwrap().unwrap();
            let closed = rename(&code);
            let at = body.find("Old()").unwrap();
            assert_eq!(closed["changes"][&bur], json!([{
                "range":{"start":{"line":0,"character":at},"end":{"line":0,"character":at+3}},
                "newText":"Fresh"
            }]));
            code.update(&bur, Lang::Go, body.into());
            assert_eq!(rename(&code), closed);
            code.close(&bur);
            assert_eq!(rename(&code), closed);
            assert_eq!(std::fs::read(&b).unwrap(), raw.as_bytes());
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn stale_closed_file_refuses_partial_rename() {
        let dir = std::env::temp_dir().join(format!("rx-lsp-stale-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let dir = std::fs::canonicalize(dir).unwrap();
        let a = dir.join("a.go");
        let b = dir.join("b.go");
        let text = "package p\nfunc Old() {}\n";
        std::fs::write(&a, text).unwrap();
        std::fs::write(&b, "package p\nfunc useOld(){Old()}\n").unwrap();
        let uri = super::super::index::path_to_uri(&a).unwrap();
        let mut code = Code::default();
        code.shared.scan(dir.clone());
        assert!(code.shared.wait(SCAN_WAIT).ready());
        code.update(&uri, Lang::Go, text.into());
        let params = json!({"textDocument":{"uri":uri},"position":{"line":1,"character":6},"newName":"Fresh"});
        let good = code
            .request("textDocument/rename", &params)
            .unwrap()
            .unwrap();
        assert_eq!(good["changes"].as_object().unwrap().len(), 2);
        // Disk changes after the index was read but before watcher notification.
        std::fs::write(&b, "package p\n// disk edit\nfunc useOld(){Old()}\n").unwrap();
        assert_eq!(
            code.request("textDocument/rename", &params)
                .unwrap()
                .unwrap_err()
                .0,
            FAILED
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(test)]
mod semantic_manifest_marker_tests {
    use super::*;
    #[test]
    fn unsupported_manifest_markers_are_bounded_and_fail_closed() {
        if !WORKSPACE_SEMANTIC_SUPPORTED {
            return;
        }
        let mut c = Code::default();
        c.manifest_lifecycle("file:///manifest/Cargo.toml", true);
        c.manifest_lifecycle("file:///manifest/Cargo.toml", true);
        c.manifest_lifecycle("file:///manifest/%43argo.toml", true);
        c.manifest_lifecycle("file:///manifest/main.rs", true);
        assert_eq!(c.open_manifests.len(), 2);
        c.manifest_lifecycle("file:///manifest/Cargo.toml", false);
        assert_eq!(c.open_manifests.len(), 1);
        c.manifest_lifecycle("file:///manifest/%43argo.toml", false);
        assert!(c.open_manifests.is_empty());
        for i in 0..65 {
            c.manifest_lifecycle(&format!("file:///fixture/{i}/Cargo.toml"), true);
        }
        assert_eq!(c.open_manifests.len(), 64);
        assert!(c.manifest_markers_overflow);
        for i in 0..65 {
            c.manifest_lifecycle(&format!("file:///fixture/{i}/Cargo.toml"), false);
        }
        assert!(c.open_manifests.is_empty());
        assert!(c.manifest_markers_overflow);
    }
}

#[cfg(test)]
mod local_pull_cache_tests {
    use super::*;

    #[test]
    fn local_pull_cache_is_snapshot_exact_and_only_mutated_key_is_evicted() {
        let a = "file:///rx-lsp-cache-unit/a.rs";
        let alias = "file:///rx-lsp-cache-unit/./a.rs";
        let b = "file:///rx-lsp-cache-unit/b.rs";
        let bad = "fn f(){ let value: bool = 1; }";
        let good = "fn f(){ let value: bool = true; }";
        let mut c = Code::default();
        c.update(a, Lang::Rust, bad.into());
        let expected = c.diagnostics(a, false);
        assert_eq!(expected.len(), 1);
        assert!(c.local_pull.borrow().is_empty()); // push does not retain
        assert_eq!(c.diagnostics(a, true), expected);
        assert_eq!(c.diagnostics(a, true), expected);
        assert_eq!(c.local_pull.borrow().back().unwrap().uri.as_ref(), a);
        assert!(c.diagnostics(alias, true).is_empty()); // exact open URI only

        c.update(b, Lang::Rust, good.into());
        assert_eq!(c.local_pull.borrow().len(), 1);
        assert_eq!(c.diagnostics(a, true), expected);
        assert!(c.diagnostics(b, true).is_empty());
        assert_eq!(c.local_pull.borrow().back().unwrap().uri.as_ref(), b);
        c.update(a, Lang::Rust, good.into());
        assert_eq!(c.local_pull.borrow().len(), 1);
        assert_eq!(c.local_pull.borrow().back().unwrap().uri.as_ref(), b);
        assert!(c.diagnostics(a, true).is_empty());
        c.invalidate(a);
        assert_eq!(c.local_pull.borrow().len(), 1);
        assert!(c.diagnostics(a, true).is_empty());

        c.update(a, Lang::Rust, bad.into());
        assert_eq!(c.diagnostics(a, true), expected);
        c.close(a);
        assert_eq!(c.local_pull.borrow().len(), 1);
        assert!(c.diagnostics(a, true).is_empty());
        c.update(a, Lang::Rust, good.into());
        assert!(c.diagnostics(a, true).is_empty());
    }

    #[test]
    fn local_pull_cache_retained_payload_is_bounded() {
        let uri = format!("file:///{}.rs", "x".repeat(16 * 1024 - 24));
        let s = Source::new(uri, Lang::Rust, "fn f(){ let value: bool = 1; }".into())
            .expect("URI below source cap");
        let c = Code::default();
        let result = c.local_semantic(&s, true);
        assert_eq!(result.len(), 1);
        assert!(s.uri.len() + result[0].1.len() > 16 * 1024);
        assert!(c.local_pull.borrow().is_empty());
    }

    #[test]
    fn local_pull_lru_is_bounded_and_push_does_not_touch_recency() {
        let mut c = Code::default();
        let bad = "fn f(){let x:bool=1;}";
        let uris: Vec<_> = (0..9)
            .map(|i| format!("untitled:local-cache-{i}"))
            .collect();
        for u in &uris[..8] {
            c.update(u, Lang::Rust, bad.into());
            assert_eq!(c.diagnostics(u, true).len(), 1);
        }
        assert_eq!(c.local_pull.borrow().len(), 8);
        assert_eq!(c.diagnostics(&uris[0], true).len(), 1);
        assert_eq!(c.diagnostics(&uris[1], false).len(), 1);
        c.update(&uris[8], Lang::Rust, bad.into());
        assert_eq!(c.diagnostics(&uris[8], true).len(), 1);
        let cache = c.local_pull.borrow();
        assert_eq!(cache.len(), 8);
        assert!(!cache.iter().any(|e| e.uri.as_ref() == uris[1]));
        assert!(cache.iter().any(|e| e.uri.as_ref() == uris[0]));
        let retained = cache.capacity() * size_of::<LocalPull>()
            + cache.iter().map(LocalPull::payload_bytes).sum::<usize>();
        assert!(retained <= LOCAL_PULL_BYTES);
    }

    #[test]
    fn local_pull_alias_language_and_same_bytes_new_snapshot_are_not_hits() {
        let mut c = Code::default();
        let a = "file:///rx-lsp-cache-unit/a.rs";
        let encoded = "file:///rx-lsp-cache-unit/%61.rs";
        let bad = "fn f(){let x:bool=1;}";
        let shared = Arc::new(bad.to_owned());
        c.update_shared(a, Lang::Rust, shared.clone());
        assert_eq!(c.diagnostics(a, true).len(), 1);
        let tokens = c.source(a).unwrap().file.tokens.as_ptr();
        c.update_shared(a, Lang::Rust, shared.clone());
        assert_eq!(c.source(a).unwrap().file.tokens.as_ptr(), tokens);
        assert_eq!(c.local_pull.borrow().len(), 1);
        assert_eq!(c.diagnostics(a, true).len(), 1);
        // Equal bytes but a distinct Arc must not reuse the old analysis.
        c.update_shared(a, Lang::Rust, Arc::new(bad.to_owned()));
        assert!(c.local_pull.borrow().is_empty());
        assert_eq!(c.diagnostics(a, true).len(), 1);
        c.update_shared(encoded, Lang::Rust, shared.clone());
        assert!(c.local_pull.borrow().is_empty());
        assert!(c.source(a).is_none());
        assert_eq!(c.diagnostics(encoded, true).len(), 1);
        let former = c.local_pull.borrow().back().unwrap().text.clone();
        c.update_shared(encoded, Lang::Go, shared);
        assert!(c.local_pull.borrow().is_empty());
        assert_eq!(c.source(encoded).map(|s| s.file.lang), Some(Lang::Go));
        assert_eq!(former.strong_count(), 1);
    }

    #[test]
    fn local_pull_combined_capacity_evicts_and_large_rejected_entry_keeps_others() {
        let c = Code::default();
        let bad = "fn f(){let x:bool=1;}";
        let sources: Vec<_> = (0..8)
            .map(|i| {
                Source::new(
                    format!("untitled:{i}{}", "q".repeat(1900)),
                    Lang::Rust,
                    bad.into(),
                )
                .unwrap()
            })
            .collect();
        for s in &sources {
            assert_eq!(c.local_semantic(s, true).len(), 1);
        }
        let retained = {
            let cache = c.local_pull.borrow();
            assert!(!cache.is_empty() && cache.len() < 8);
            assert!(
                cache.capacity() * size_of::<LocalPull>()
                    + cache.iter().map(LocalPull::payload_bytes).sum::<usize>()
                    <= LOCAL_PULL_BYTES
            );
            cache.len()
        };
        let huge = Source::new(
            format!("untitled:{}", "q".repeat(9000)),
            Lang::Rust,
            bad.into(),
        )
        .unwrap();
        assert_eq!(c.local_semantic(&huge, true).len(), 1);
        assert_eq!(c.local_pull.borrow().len(), retained);
        drop(sources);
        let fresh = Source::new("untitled:fresh".into(), Lang::Rust, bad.into()).unwrap();
        assert_eq!(c.local_semantic(&fresh, true).len(), 1);
        assert_eq!(c.local_pull.borrow().len(), 1);
    }
}

#[cfg(test)]
mod rename_soundness_regression {
    use crate::code::testing::Project;

    #[test]
    fn dynamic_members_refuse_unproven_bindings() {
        let py = "class A:\n    def m(self): return 1\nclass B:\n    def m(self): return 2\n";
        let js = "class A { m(){return 1} } class B { m(){return 2} }\n";
        for (file, base, tail) in [
            ("a.py", py, "A = B\nobj = A()\nobj.§m()"),
            ("a.py", py, "obj: A = B()\nobj.§m()"),
            ("a.py", py, "def A(): return B()\nobj=A()\nobj.§m()"),
            ("a.py", py, "obj=A()\n(obj, x)=(B(), 1)\nobj.§m()"),
            (
                "a.py",
                py,
                "obj=A()\ndef f():\n    global obj\n    obj=B()\nf()\nobj.§m()",
            ),
            ("a.py", py, "obj=A()\nfor obj in [B()]: pass\nobj.§m()"),
            ("a.js", js, "let obj=new A(); [obj]=[new B()]; obj.§m()"),
            ("a.py", py, "obj: A = A()\nobj = B()\nobj.§m()"),
            (
                "a.py",
                py,
                "def f():\n    def A(): return B()\n    obj = A()\n    obj.§m()",
            ),
            ("a.js", js, "let obj = new A(); obj = new B(); obj.§m()"),
            (
                "a.js",
                js,
                "let obj=new A(); obj=new B(); const copy=obj; copy.§m()",
            ),
            (
                "a.js",
                js,
                "let obj=new A(); function swap(){obj=new B()} swap(); obj.§m()",
            ),
            ("a.ts", js, "let obj:A = new A(); obj=new B(); obj.§m()"),
        ] {
            let from_use = format!("{base}{tail}");
            let from_decl = from_use.replace('§', "").replacen("def m(", "def §m(", 1);
            let from_decl = if file.ends_with(".py") {
                from_decl
            } else {
                from_decl.replacen(" m(){", " §m(){", 1)
            };
            for src in [&from_use, &from_decl] {
                let result = Project::new(&[(file, src)]).rename("fresh");
                assert!(result.is_err(), "{file}: {src}: {result:?}");
            }
        }
    }

    #[test]
    fn python_names_and_labels_require_proven_edits() {
        for (src, name) in [
            ("§K=42\nprint(K)", "fresh"),
            ("K=42\n§other=3\nprint(K,other)", "K"),
            ("§value=42\nprint(value)", "a²"),
            ("§value=42\nprint(value)", "__debug__"),
            (
                "def func(§value): return value\nalias=func\nprint(alias(value=42))",
                "fresh",
            ),
            (
                "def func(§value): return value\nprint(func(**{'value':42}))",
                "fresh",
            ),
            (
                "class A:\n    def §__init__(self, x): self.x=x\nA(1)",
                "fresh",
            ),
            (
                "class A:\n    def §__len__(self): return 1\nlen(A())",
                "fresh",
            ),
            (
                "class A:\n    def §__private(self): return 1\nA()._A__private()",
                "fresh",
            ),
        ] {
            let result = Project::new(&[("a.py", src)]).rename(name);
            assert!(result.is_err(), "{src}: {result:?}");
        }
    }

    #[test]
    fn python_js_direct_member_and_argument_rename_still_work() {
        for (file, src, want) in [
            (
                "a.py",
                "class A:\n    def §m(self): return 1\nobj=A()\nobj.m()",
                "class A:\n    def fresh(self): return 1\nobj=A()\nobj.fresh()",
            ),
            (
                "a.py",
                "def func(§value): return value\nfunc(value=42)",
                "def func(fresh): return fresh\nfunc(fresh=42)",
            ),
            (
                "a.js",
                "class A { §m(){return 1} } const a=new A(); a.m()",
                "class A { fresh(){return 1} } const a=new A(); a.fresh()",
            ),
            (
                "a.js",
                "class A { §m(){return 1} } let a=new A(); a=new A(); a.m()",
                "class A { fresh(){return 1} } let a=new A(); a=new A(); a.fresh()",
            ),
        ] {
            assert_eq!(
                Project::new(&[(file, src)]).rename("fresh").unwrap(),
                [want],
                "{src}"
            );
        }
    }

    #[test]
    fn further_identifier_and_binding_controls() {
        for (file, src, name) in [
            ("a.php", "<?php function §Maker(){return 1;} echo maker();", "Fresh"),
            ("a.php", "<?php function Foo(){return 1;} function §Bar(){return 2;} echo Bar();", "foo"),
            ("a.java", "class §A {}", "record"),
            ("a.sh", "§value=1\necho $value\n", "café"),
            ("a.py", "class A:\n    def m(self, §value): return value\na=A()\nalias=a.m\nalias(value=42)", "fresh"),
        ] {
            let result = Project::new(&[(file, src)]).rename(name);
            assert!(result.is_err(), "{src}: {result:?}");
        }
        let p = Project::new(&[
            ("a.py", "def func(§value): return value"),
            ("b.py", "from a import func as alias\nalias(value=42)"),
        ]);
        assert!(p.rename("fresh").is_err());
        for (file, src, want) in [
            ("a.php", "<?php function §Maker(){return 1;} echo Maker();", "<?php function Fresh(){return 1;} echo Fresh();"),
            ("a.py", "class a:\n    def §m(self): return 1\nobj=a()\nobj.m()", "class a:\n    def Fresh(self): return 1\nobj=a()\nobj.Fresh()"),
            ("a.js", "class A { §m(){return 1} } class B { m(){return 2} } let obj=new A(); function f(){let obj=new B(); obj.m()} obj.m()", "class A { Fresh(){return 1} } class B { m(){return 2} } let obj=new A(); function f(){let obj=new B(); obj.m()} obj.Fresh()"),
        ] {
            assert_eq!(Project::new(&[(file, src)]).rename("Fresh").unwrap(), [want], "{src}");
        }
    }
}

#[cfg(test)]
mod ordinary_rename_scope_review_tests {
    use crate::code::testing::Project;

    // These are hypothetical ordinary project snippets, not the original
    // third-party review's unavailable exact test inputs. Project::rename
    // applies a proposed edit to a *copy* of in-memory text only.
    // Unsupported/uncertain cases may be refused, but every accepted edit
    // must preserve the identities and other occurrences exactly.
    fn check(file: &str, marked: &str, new: &str, expected: &str, may_refuse: bool) {
        let project = Project::new(&[(file, marked)]);
        let uri = format!("file:///w/{file}");
        let original = marked.replace('§', "");
        let result = project.rename(new);
        assert_eq!(project.code.source(&uri).unwrap().text.as_str(), original,
            "rename must only propose edits");
        match result {
            Ok(files) => assert_eq!(files, [expected], "{file}: incorrect edit set"),
            Err(reason) => assert!(may_refuse, "{file}: ordinary control refused: {reason}"),
        }
    }

    #[test]
    fn ordinary_csharp_initializer_labels_retain_owning_type() {
        check("a.cs",
            "class A { public int §Count; } class B { public int Count; } class C { A a = new A { Count = 1 }; B b = new B { Count = 2 }; }",
            "Amount",
            "class A { public int Amount; } class B { public int Count; } class C { A a = new A { Amount = 1 }; B b = new B { Count = 2 }; }",
            true);
        // Ordinary member access, comparable to the initializer labels.
        check("a.cs",
            "class A { public int §Count; int Read() { return this.Count; } }",
            "Amount",
            "class A { public int Amount; int Read() { return this.Amount; } }",
            false);
    }

    #[test]
    fn ordinary_java_annotation_declaration_and_use_move_together() {
        check("a.java",
            "@interface §Tag {} @Tag class Item {}",
            "Marker",
            "@interface Marker {} @Marker class Item {}",
            true);
        check("a.java",
            "class Item { int §count; int read(){ return this.count; } }",
            "total",
            "class Item { int total; int read(){ return this.total; } }",
            false);
    }

    #[test]
    fn ordinary_java_anonymous_class_has_distinct_method_scope() {
        check("a.java",
            "interface Worker { void runTask(); } class Outer { void §runTask() {} void work(){ Worker w = new Worker(){ public void runTask() {} }; runTask(); } }",
            "outerTask",
            "interface Worker { void runTask(); } class Outer { void outerTask() {} void work(){ Worker w = new Worker(){ public void runTask() {} }; outerTask(); } }",
            true);
    }

    #[test]
    fn ordinary_ruby_operator_method_keeps_instance_variable_references() {
        check("a.rb",
            "class Bag
 def initialize
  §@count=0
 end
 def <<(item)
  @count += item
  self
 end
 def read
  @count
 end
end",
            "@total",
            "class Bag
 def initialize
  @total=0
 end
 def <<(item)
  @total += item
  self
 end
 def read
  @total
 end
end",
            true);
        check("a.rb",
            "def read(§count)
 count
end",
            "total",
            "def read(total)
 total
end",
            false);
    }

    #[test]
    fn ordinary_swift_condition_arguments_preserve_labels() {
        check("a.swift",
            "func valid(count: Int) -> Bool { return count > 0 }
func work() { let §count = 1
 if valid(count: count) { print(count) }
}",
            "total",
            "func valid(count: Int) -> Bool { return count > 0 }
func work() { let total = 1
 if valid(count: total) { print(total) }
}",
            true);
    }

    #[test]
    fn ordinary_kotlin_condition_arguments_preserve_labels() {
        check("a.kt",
            "fun valid(count: Int): Boolean { return count > 0 }
fun work() { val §count = 1
 if (valid(count = count)) { println(count) }
}",
            "total",
            "fun valid(count: Int): Boolean { return count > 0 }
fun work() { val total = 1
 if (valid(count = total)) { println(total) }
}",
            true);
    }

    #[test]
    fn ordinary_swift_computed_property_local_scope_is_separate() {
        check("a.swift",
            "class Item {
 var count: Int = 1
 var computed: Int { let §count = 2
 return count
 }
}",
            "total",
            "class Item {
 var count: Int = 1
 var computed: Int { let total = 2
 return total
 }
}",
            true);
        check("a.swift",
            "func read() { let §count = 1
 print(count)
}",
            "total",
            "func read() { let total = 1
 print(total)
}",
            false);
    }

    #[test]
    fn ordinary_kotlin_computed_property_local_scope_is_separate() {
        check("a.kt",
            "class Item {
 var count: Int = 1
 val computed: Int get() { val §count = 2
 return count
 }
}",
            "total",
            "class Item {
 var count: Int = 1
 val computed: Int get() { val total = 2
 return total
 }
}",
            true);
        check("a.kt",
            "fun read() { val §count = 1
 println(count)
}",
            "total",
            "fun read() { val total = 1
 println(total)
}",
            false);
    }

    #[test]
    fn ordinary_go_switch_cases_keep_distinct_locals() {
        check("a.go",
            "package p
func f(n int) { switch n { case 1: §count := 1; _ = count; case 2: count := 2; _ = count } }",
            "total",
            "package p
func f(n int) { switch n { case 1: total := 1; _ = total; case 2: count := 2; _ = count } }",
            true);
        check("a.go",
            "package p
func f(§count int) { v := count; { count := 2; _ = count }; _ = v }",
            "total",
            "package p
func f(total int) { v := total; { count := 2; _ = count }; _ = v }",
            false);
    }

    #[test]
    fn ordinary_locals_in_disjoint_scopes_remain_renameable() {
        check("a.java",
            "class C { int read(){ int §count=1; return count; } void other(){ Runnable r=new Runnable(){ public void run(){ int count=2; } }; } }",
            "total",
            "class C { int read(){ int total=1; return total; } void other(){ Runnable r=new Runnable(){ public void run(){ int count=2; } }; } }",
            false);
        check("a.rb",
            "def read
 §count=1
 count
end
class Bag
 def <<(item)
 count=item
 count
 end
end",
            "total",
            "def read
 total=1
 total
end
class Bag
 def <<(item)
 count=item
 count
 end
end",
            false);
        check("a.swift",
            "func read() { let §count = 1
 print(count)
}
class Item { var computed: Int { let count = 2
 return count
 } }",
            "total",
            "func read() { let total = 1
 print(total)
}
class Item { var computed: Int { let count = 2
 return count
 } }",
            false);
        check("a.go",
            "package p
func f() { §count := 1; _ = count }
func g(n int){switch n{case 1: count := 2; _ = count}}",
            "total",
            "package p
func f() { total := 1; _ = total }
func g(n int){switch n{case 1: count := 2; _ = count}}",
            false);
    }

    #[test]
    fn swift_condition_argument_value_keeps_read_only_definition_and_hover() {
        use crate::code::testing::goto;
        use serde_json::json;
        let example = [("a.swift",
            "func valid(count: Int) -> Bool { return count > 0 }
func work() { let ¤count = 1
 if valid(count: §count) { print(count) }
}")];
        goto(&example);
        let project = Project::new(&example);
        assert!(!project.ask("hover", json!({})).unwrap().is_null());
    }

    #[test]
    fn kotlin_computed_accessor_does_not_fence_disjoint_local() {
        check("a.kt",
            "fun read() { val §count = 1
 println(count)
}
class Item { val computed: Int get() { val count = 2
 return count
 } }",
            "total",
            "fun read() { val total = 1
 println(total)
}
class Item { val computed: Int get() { val count = 2
 return count
 } }",
            false);
    }

    #[test]
    fn kotlin_condition_argument_value_keeps_read_only_definition_and_hover() {
        use crate::code::testing::goto;
        use serde_json::json;
        let example = [("a.kt",
            "fun valid(count: Int): Boolean { return count > 0 }
fun work() { val ¤count = 1
 if (valid(count = §count)) { println(count) }
}")];
        goto(&example);
        let project = Project::new(&example);
        assert!(!project.ask("hover", json!({})).unwrap().is_null());
    }
}
