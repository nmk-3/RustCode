//! Declarations of every source file in the workspace, and path handling.
use super::{
    analyze, language_of,
    model::{File, Import, Kind, ScopeKind, Symbol, Tk},
};
use crate::scan::Lang;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
    fs,
    hash::{Hash, Hasher},
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard},
    time::Duration,
};

const MAX_FILES: usize = 20_000;
const MAX_INDEXED_SOURCE: usize = 64 * 1024 * 1024;
const MAX_INDEXED_SYMBOLS: usize = 250_000;
const MAX_INDEXED_URI_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_URI_BYTES: usize = 16 * 1024;
pub const MAX_CODE: usize = 1024 * 1024;
const MAX_DEPTH: usize = 32;
const MAX_ROOTS: usize = 16;
const MAX_WALK_ITEMS: usize = 100_000;
const SKIP: [&str; 14] = [
    "node_modules",
    "target",
    "dist",
    "build",
    "out",
    "vendor",
    "venv",
    "__pycache__",
    "bin",
    "obj",
    "coverage",
    "Pods",
    "bower_components",
    "site-packages",
];

/// Line starts of a text, for UTF-16 positions.
pub struct Lines {
    starts: Vec<u32>,
    /// Sparse UTF-16 checkpoints for non-ASCII text. A line with 100,000
    /// columns must not require scanning from its start for each symbol.
    utf16: Vec<(u32, u32)>,
}

impl Lines {
    pub fn new(text: &str) -> Self {
        let bytes = text.as_bytes();
        let mut starts = vec![0];
        for (i, &b) in bytes.iter().enumerate() {
            if b == b'\n' || b == b'\r' && bytes.get(i + 1) != Some(&b'\n') {
                starts.push(i as u32 + 1);
            }
        }
        let mut utf16 = Vec::new();
        if !text.is_ascii() {
            utf16.push((0, 0));
            let (mut last, mut units) = (0, 0u32);
            for (i, c) in text.char_indices() {
                if i - last >= 128 {
                    utf16.push((i as u32, units));
                    last = i;
                }
                units += c.len_utf16() as u32;
            }
        }
        Self { starts, utf16 }
    }
    fn units_before(&self, text: &str, offset: u32) -> u32 {
        if self.utf16.is_empty() {
            return offset;
        }
        let i = self.utf16.partition_point(|&(at, _)| at <= offset) - 1;
        let (at, units) = self.utf16[i];
        units + text[at as usize..offset as usize].encode_utf16().count() as u32
    }
    pub fn position(&self, text: &str, offset: u32) -> (u32, u32) {
        let end = offset.min(text.len() as u32);
        let line = self.starts.partition_point(|&s| s <= end) - 1;
        let start = self.starts[line];
        (
            line as u32,
            self.units_before(text, end) - self.units_before(text, start),
        )
    }
    pub fn offset(&self, text: &str, line: u64, character: u64) -> u32 {
        let Some(&start) = usize::try_from(line).ok().and_then(|n| self.starts.get(n)) else {
            return text.len() as u32;
        };
        let mut left = character;
        for (i, c) in text[start as usize..].char_indices() {
            if left < c.len_utf16() as u64 || c == '\n' || c == '\r' {
                return start + i as u32;
            }
            left -= c.len_utf16() as u64;
        }
        text.len() as u32
    }
    /// A mutation must refer to an actual position, never a clamped line
    /// or a point inside a UTF-16 surrogate pair.
    pub fn checked_offset(&self, text: &str, line: u64, character: u64) -> Option<u32> {
        let start = *self.starts.get(usize::try_from(line).ok()?)?;
        let mut left = character;
        for (i, c) in text[start as usize..].char_indices() {
            if left == 0 {
                return Some(start + i as u32);
            }
            if matches!(c, '\r' | '\n') || left < c.len_utf16() as u64 {
                return None;
            }
            left -= c.len_utf16() as u64;
        }
        (left == 0).then_some(text.len() as u32)
    }
    #[cfg(test)]
    pub fn count(&self) -> usize {
        self.starts.len()
    }
}

/// One analyzed file together with its text.
pub struct Source {
    pub key: String,
    pub uri: String,
    pub text: String,
    pub lines: Lines,
    pub file: File,
}

impl Source {
    pub fn new(uri: String, lang: Lang, text: String) -> Option<Self> {
        if text.len() > MAX_CODE || uri.len() > MAX_URI_BYTES {
            return None;
        }
        let file = analyze(lang, &text)?;
        Some(Self {
            key: key(&uri),
            lines: Lines::new(&text),
            uri,
            text,
            file,
        })
    }
    pub fn read(path: &Path) -> Option<Self> {
        let lang = language_of(path)?;
        let uri = path_to_uri(path)?;
        let text = read_text(path)?;
        Self::new(uri, lang, text)
    }
}

/// Read regular files within a strict byte budget, including if the file grows
/// after the metadata check. Do not read links or devices.
pub fn read_text(path: &Path) -> Option<String> {
    // Checking all path components prevents following an index/watch path
    // through a directory link. Ordinary open buffers do not use this path.
    for part in path.ancestors() {
        if !part.as_os_str().is_empty() && fs::symlink_metadata(part).ok()?.file_type().is_symlink()
        {
            return None;
        }
    }
    let info = fs::symlink_metadata(path).ok()?;
    if !info.is_file() || info.len() > MAX_CODE as u64 {
        return None;
    }
    let file = fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_CODE as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > MAX_CODE {
        return None;
    }
    String::from_utf8(bytes).ok()
}

pub fn text_stamp(text: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

/// Go's package clause is the identity within a directory. External tests
/// may be in `package p_test` alongside files in `package p`. Missing or
/// malformed clauses cannot establish a cross-file identity.
pub fn go_package(source: &Source) -> Option<&str> {
    let f = &source.file;
    if f.lang != Lang::Go
        || f.text(&source.text, 0) != "package"
        || f.tokens.first()?.kind != Tk::Ident
        || f.tokens.get(1)?.kind != Tk::Ident
    {
        return None;
    }
    let name = f.text(&source.text, 1);
    if name == "_" || super::keywords(Lang::Go).contains(&name) {
        return None;
    }
    if let Some(next) = f.tokens.get(2) {
        let gap = &source.text[f.tokens[1].end as usize..next.start as usize];
        if !gap.contains(['\n', '\r']) && f.text(&source.text, 2) != ";" {
            return None;
        }
    }
    Some(name)
}

pub fn same_go_package(source: &Source, key: &str, entry: &Entry) -> bool {
    entry.lang == Lang::Go
        && source.key.starts_with("file://")
        && key.starts_with("file://")
        && source.key.rsplit_once('/').map(|(d, _)| d) == key.rsplit_once('/').map(|(d, _)| d)
        && go_package(source).is_some_and(|name| entry.go_package.as_deref() == Some(name))
}

pub fn go_test_file(key: &str) -> bool {
    key.ends_with("_test.go")
}

/// What other files can see of a file.
pub struct Entry {
    pub uri: String,
    pub lang: Lang,
    pub rename_incomplete: bool,
    pub rename_member_incomplete: bool,
    pub html_anchor_incomplete: bool,
    pub namespace: Box<str>,
    pub go_package: Option<Box<str>>,
    pub symbols: Vec<Symbol>,
    /// Start and end of each symbol's name: line, character, line, character.
    pub ranges: Vec<[u32; 4]>,
    pub default_export: Box<str>,
    /// Names that lead on to another module, as in `export { a } from "b"`.
    pub reexports: Vec<(Box<str>, Import)>,
    /// Modules of which everything is passed on.
    pub globs: Vec<Box<str>>,
    pub imports: Vec<Symbol>,
    pub rust_imports: Vec<(Box<str>, Box<str>, Import)>,
    pub hidden: Vec<Symbol>,
    // Change detection, not authorization; actual edits are still client-side.
    pub stamp: u64,
    // A conservative input-size budget plus a distinct declaration budget;
    // not an exact allocator/heap accounting method.
    source_bytes: usize,
}

impl Entry {
    fn uri_charge(&self, key: &str) -> usize {
        self.uri.len().saturating_add(
            key.len()
                .saturating_mul(self.symbols.len().saturating_add(1)),
        )
    }

    fn indexed_items(&self) -> usize {
        self.symbols.len()
            + self.reexports.len()
            + self.globs.len()
            + self.imports.len()
            + self.rust_imports.len()
            + self.hidden.len()
    }
    pub fn new(source: &Source) -> Self {
        let f = &source.file;
        let outer = |s: &Symbol| {
            matches!(
                f.scopes[s.scope as usize].kind,
                ScopeKind::File | ScopeKind::Type
            )
        };
        let reexports = f.symbols.iter().filter(|s| {
            matches!(f.lang, Lang::JS | Lang::Jsx | Lang::Html)
                && outer(s)
                && s.container.is_empty()
        });
        let reexports = reexports.filter_map(|s| Some((s.name.clone(), s.import.clone()?)));
        let shared = |s: &&Symbol| outer(s) && !matches!(s.kind, Kind::Import | Kind::TypeParam);
        let symbols: Vec<Symbol> = f.symbols.iter().filter(shared).cloned().collect();
        let ranges = symbols
            .iter()
            .map(|s| {
                let a = source.lines.position(&source.text, s.at.0);
                let b = source.lines.position(&source.text, s.at.1);
                [a.0, a.1, b.0, b.1]
            })
            .collect();
        Self {
            uri: source.uri.clone(),
            lang: f.lang,
            rename_incomplete: f.rename_incomplete,
            rename_member_incomplete: f.rename_member_incomplete,
            html_anchor_incomplete: f.html_anchor_incomplete,
            namespace: f.namespace.clone(),
            go_package: go_package(source).map(Into::into),
            symbols,
            ranges,
            default_export: f.default_export.clone(),
            reexports: reexports.collect(),
            hidden: (f.symbols.iter())
                .filter(|s| f.lang == Lang::Lua && s.scope == 1 && s.kind.is_type())
                .cloned()
                .collect(),
            imports: (f.symbols.iter())
                // The locals of a Lua file have a scope of their own.
                .filter(|_| {
                    matches!(
                        f.lang,
                        Lang::Python | Lang::Php | Lang::Lua | Lang::Bash | Lang::Ruby
                    )
                })
                .filter(|s| s.scope == 0 || f.lang == Lang::Lua && s.scope == 1)
                .filter(|s| s.import.is_some())
                .cloned()
                .collect(),
            rust_imports: f
                .symbols
                .iter()
                .filter(|s| {
                    f.lang == Lang::Rust && f.scopes[s.scope as usize].kind == ScopeKind::File
                })
                .filter_map(|s| Some((s.container.clone(), s.name.clone(), s.import.clone()?)))
                .collect(),
            globs: f.globs.clone(),
            stamp: text_stamp(&source.text),
            source_bytes: source.text.len(),
        }
    }
}

struct Root {
    path: PathBuf,
    generation: u64,
}

fn root_key(key: &str) -> &str {
    key.trim_end_matches('/')
}

/// Visit eligible regular source files with a finite item budget. Hidden
/// and generated directories are intentionally excluded; unreadable,
/// too-deep or otherwise incomplete traversal returns false.
fn walk_sources(
    root: &Path,
    budget: &mut usize,
    mut active: impl FnMut() -> bool,
    mut visit: impl FnMut(&Path) -> bool,
) -> bool {
    // Do not follow directory links, including components of the root.
    if root.ancestors().any(|p| {
        !p.as_os_str().is_empty()
            && !fs::symlink_metadata(p).is_ok_and(|m| !m.file_type().is_symlink())
    }) || !fs::symlink_metadata(root).is_ok_and(|m| m.is_dir())
    {
        return false;
    }
    let mut pending = vec![(root.to_owned(), 0usize)];
    let mut complete = true;
    while let Some((dir, depth)) = pending.pop() {
        if !active() {
            return false;
        }
        let Ok(list) = fs::read_dir(dir) else {
            complete = false;
            continue;
        };
        for result in list {
            if *budget == 0 {
                return false;
            }
            *budget -= 1;
            // Poll every 256 entries, without raising the minimum Rust version.
            if *budget & 255 == 0 && !active() {
                return false;
            }
            let Ok(item) = result else {
                complete = false;
                continue;
            };
            let Ok(kind) = item.file_type() else {
                complete = false;
                continue;
            };
            let name = item.file_name();
            let name = name.to_str();
            if (kind.is_dir() || kind.is_file()) && name.is_none() {
                // A non-UTF8 path cannot be represented unambiguously in a
                // URI. Do not collapse it onto an existing U+FFFD filename.
                complete = false;
                continue;
            }
            if kind.is_dir() {
                let name = name.unwrap();
                if !name.starts_with('.') && !SKIP.contains(&name) {
                    if depth < MAX_DEPTH {
                        pending.push((item.path(), depth + 1));
                    } else {
                        complete = false;
                    }
                }
            } else if kind.is_file() && language_of(&item.path()).is_some() && !visit(&item.path())
            {
                return false;
            }
        }
    }
    complete
}

#[derive(Default)]
pub struct Index {
    pub entries: BTreeMap<String, Entry>,
    /// Files that declare a name.
    names: HashMap<Box<str>, BTreeSet<String>>,
    /// Scans still running.
    scanning: usize,
    /// Files currently open in the editor; the scanner must not replace them.
    open: HashSet<String>,
    pub truncated: bool,
    indexed_source: usize,
    indexed_symbols: usize,
    indexed_uri_bytes: usize,
    /// Registered roots and generation of each scan.
    roots: BTreeMap<String, Root>,
    pending: VecDeque<(String, u64)>,
    next_generation: u64,
}

#[derive(Default, Clone)]
pub struct Shared(Arc<(Mutex<Index>, Condvar)>);

impl Shared {
    pub fn lock(&self) -> MutexGuard<'_, Index> {
        self.0 .0.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// The index once the initial scan is over, or whatever there is by then.
    pub fn wait(&self, limit: Duration) -> MutexGuard<'_, Index> {
        let guard = self.lock();
        self.0
             .1
            .wait_timeout_while(guard, limit, |i| i.scanning > 0)
            .unwrap_or_else(|e| e.into_inner())
            .0
    }
    pub fn scan(&self, root: PathBuf) {
        let Some(uri) = path_to_uri(&root) else {
            self.lock().truncated = true;
            return;
        };
        let root = if let Some(path) = uri_to_path(&uri) {
            path
        } else {
            self.lock().truncated = true;
            return;
        };
        let name = root_key(&key(&uri)).to_owned();
        let launch = {
            let mut index = self.lock();
            if index.roots.contains_key(&name) {
                return;
            }
            if cfg!(windows)
                && index
                    .roots
                    .keys()
                    .any(|r| possible_windows_key_alias(r, &name))
            {
                index.truncated = true;
                return;
            }
            if index.roots.len() >= MAX_ROOTS {
                index.truncated = true;
                return;
            }
            let Some(generation) = index.next_generation.checked_add(1) else {
                index.truncated = true;
                return;
            };
            index.next_generation = generation;
            index.roots.insert(
                name.clone(),
                Root {
                    path: root,
                    generation,
                },
            );
            index.pending.push_back((name, generation));
            if index.scanning == 0 {
                index.scanning = 1;
                true
            } else {
                false
            }
        };
        if launch {
            let shared = self.clone();
            if std::thread::Builder::new()
                .name("rx-lsp-index".into())
                .spawn(move || shared.worker())
                .is_err()
            {
                let mut index = self.lock();
                index.scanning = 0;
                index.pending.clear();
                index.truncated = true;
                self.0 .1.notify_all();
            }
        }
    }

    /// One worker serves the bounded root queue. A removed/readded root gets
    /// a new generation, so a retired job cannot repopulate it.
    fn worker(&self) {
        loop {
            let next = {
                let mut index = self.lock();
                let job = index.pending.pop_front();
                match job {
                    Some((name, generation)) => index
                        .roots
                        .get(&name)
                        .filter(|r| r.generation == generation)
                        .map(|r| (name, generation, r.path.clone())),
                    None => {
                        index.scanning = 0;
                        self.0 .1.notify_all();
                        return;
                    }
                }
            };
            if let Some((name, generation, path)) = next {
                self.walk(&name, generation, &path);
            }
        }
    }

    fn walk(&self, name: &str, generation: u64, root: &Path) {
        let active = || self.lock().active(name, generation);
        let mut incomplete = false;
        let mut budget = MAX_WALK_ITEMS;
        let complete = walk_sources(root, &mut budget, active, |path| {
            let Some(uri) = path_to_uri(path) else {
                incomplete = true;
                return true;
            };
            let k = key(&uri);
            {
                let index = self.lock();
                if !index.active(name, generation) {
                    return false;
                }
                if index.open.contains(&k) {
                    return true;
                }
                if index.has_possible_open_alias(&k) {
                    incomplete = true;
                    return true;
                }
                if index.entries.len() >= MAX_FILES && !index.entries.contains_key(&k) {
                    return false;
                }
            }
            let Some(source) = Source::read(path) else {
                incomplete = true;
                return true;
            };
            let entry = Entry::new(&source);
            let mut index = self.lock();
            if !index.active(name, generation) {
                return false;
            }
            if index.open.contains(&source.key) || !index.covers(&source.key) {
                return true;
            }
            if index.has_possible_open_alias(&source.key) {
                incomplete = true;
                return true;
            }
            index.insert(source.key, entry)
        });
        if !complete || incomplete {
            let mut index = self.lock();
            if index.active(name, generation) {
                index.truncated = true;
            }
        }
    }
}

impl Index {
    fn active(&self, name: &str, generation: u64) -> bool {
        self.roots
            .get(name)
            .is_some_and(|r| r.generation == generation)
    }

    /// Re-enumerate the bounded eligible workspace membership immediately
    /// before returning a global edit. A file newly created before any
    /// watched-file notification must not be silently omitted.
    pub fn inventory_current(&self) -> bool {
        let mut budget = MAX_WALK_ITEMS;
        let mut potential_aliases: HashMap<String, String> = HashMap::new();
        self.roots.values().all(|root| {
            walk_sources(
                &root.path,
                &mut budget,
                || true,
                |path| {
                    let Some(uri) = path_to_uri(path) else {
                        return false;
                    };
                    let k = key(&uri);
                    if cfg!(windows) {
                        let folded = k.to_lowercase();
                        if let Some(old) = potential_aliases.get(&folded) {
                            if old != &k {
                                return false;
                            }
                        } else {
                            potential_aliases.insert(folded, k.clone());
                        }
                    }
                    self.entries.contains_key(&k)
                },
            )
        })
    }

    pub fn files_with(&self, name: &str) -> impl Iterator<Item = &String> {
        self.names.get(name).into_iter().flatten()
    }
    fn insert(&mut self, key: String, entry: Entry) -> bool {
        self.remove(&key);
        let uri_charge = entry.uri_charge(&key);
        if self.entries.len() >= MAX_FILES
            || self.indexed_source.saturating_add(entry.source_bytes) > MAX_INDEXED_SOURCE
            || self.indexed_symbols.saturating_add(entry.indexed_items()) > MAX_INDEXED_SYMBOLS
            || self.indexed_uri_bytes.saturating_add(uri_charge) > MAX_INDEXED_URI_BYTES
        {
            self.truncated = true;
            return false;
        }
        self.indexed_source += entry.source_bytes;
        self.indexed_symbols += entry.indexed_items();
        self.indexed_uri_bytes += uri_charge;
        for s in &entry.symbols {
            let files = self.names.entry(s.name.clone()).or_default();
            if !files.contains(&key) {
                files.insert(key.clone());
            }
        }
        self.entries.insert(key, entry);
        true
    }
    fn remove(&mut self, key: &str) {
        let Some(old) = self.entries.remove(key) else {
            return;
        };
        self.indexed_source -= old.source_bytes;
        self.indexed_symbols -= old.indexed_items();
        self.indexed_uri_bytes -= old.uri_charge(key);
        for s in &old.symbols {
            if let Some(files) = self.names.get_mut(&s.name) {
                files.remove(key);
                if files.is_empty() {
                    self.names.remove(&s.name);
                }
            }
        }
    }
    pub fn ready(&self) -> bool {
        self.scanning == 0
    }
    /// An open buffer that cannot currently be analyzed must never expose
    /// declarations from an earlier version or from disk.
    fn has_possible_open_alias(&self, k: &str) -> bool {
        cfg!(windows)
            && self
                .open
                .iter()
                .any(|o| o != k && possible_windows_key_alias(o, k))
    }
    fn note_open(&mut self, k: &str) {
        if self.open.insert(k.to_owned())
            && cfg!(windows)
            && self
                .entries
                .keys()
                .any(|o| o != k && possible_windows_key_alias(o, k))
        {
            self.truncated = true;
        }
    }
    pub fn invalidate(&mut self, uri: &str) {
        if uri.len() > MAX_URI_BYTES {
            self.truncated = true;
            return;
        }
        let key = key(uri);
        self.note_open(&key);
        self.remove(&key);
    }
    pub fn has_unanalyzed_open(&self) -> bool {
        self.open.iter().any(|k| !self.entries.contains_key(k))
    }
    pub fn put(&mut self, source: &Source) {
        self.note_open(&source.key);
        self.insert(source.key.clone(), Entry::new(source));
    }
    /// Re-read a file that changed on disk or is no longer open.
    pub fn refresh(&mut self, uri: &str, closed: bool) {
        if uri.len() > MAX_URI_BYTES {
            self.truncated = true;
            return;
        }
        let key = key(uri);
        if closed {
            self.open.remove(&key);
        } else if self.open.contains(&key) {
            return;
        }
        if self.has_possible_open_alias(&key) {
            self.truncated = true;
            return;
        }
        let path = uri_to_path(uri).filter(|_| self.covers(&key));
        let incomplete = path.as_ref().is_some_and(|p| {
            language_of(p).is_some()
                && match fs::symlink_metadata(p) {
                    Ok(m) => m.is_file(),
                    Err(e) => e.kind() != ErrorKind::NotFound,
                }
        });
        match path.and_then(|p| Source::read(&p)) {
            Some(source) => {
                self.insert(key, Entry::new(&source));
            }
            None => {
                self.remove(&key);
                self.truncated |= incomplete;
            }
        }
    }
    /// Whether the initial scan would have visited this file.
    fn covers(&self, key: &str) -> bool {
        let below = |root: &String| {
            let rest = key.strip_prefix(root.trim_end_matches('/'))?;
            rest.strip_prefix('/')
        };
        self.roots.keys().filter_map(below).any(|rest| {
            let dirs = rest.rsplit_once('/').map_or("", |(dirs, _)| dirs);
            dirs.split('/').filter(|d| !d.is_empty()).count() <= MAX_DEPTH
                && !dirs
                    .split('/')
                    .any(|d| d.starts_with('.') || SKIP.contains(&d))
        })
    }
    pub fn forget_under(&mut self, root: &str) {
        if root.len() > MAX_URI_BYTES {
            self.truncated = true;
            return;
        }
        let gone = key(root);
        let gone = root_key(&gone);
        self.roots.remove(gone);
        self.pending.retain(|(r, _)| r != gone);
        let prefix = format!("{gone}/");
        let gone: Vec<String> = self
            .entries
            .keys()
            .filter(|k| k.starts_with(&prefix) && !self.open.contains(*k) && !self.covers(k))
            .cloned()
            .collect();
        for key in gone {
            self.remove(&key);
        }
    }
}

pub(super) fn decode(uri: &str) -> Option<String> {
    let b = uri.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |n: usize| b.get(n).and_then(|c| (*c as char).to_digit(16));
        match (b[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(a), Some(c)) => {
                out.push((a * 16 + c) as u8);
                i += 3;
            }
            (b'%', _, _) => return None,
            _ => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

fn encoded_separator(uri: &str) -> bool {
    uri.as_bytes().windows(3).any(|w| {
        w[0] == b'%'
            && (w[1] == b'2' && w[2].eq_ignore_ascii_case(&b'f')
                || w[1] == b'5' && w[2].eq_ignore_ascii_case(&b'c'))
    })
}

/// Editors spell one file differently: `file:///c%3A/a` and `file:///C:/a`.
pub fn key(uri: &str) -> String {
    if uri.len() > MAX_URI_BYTES {
        // All retained URI ingress is checked before this normalization.
        // A direct malformed lookup cannot allocate an enormous key.
        return "\0oversize".into();
    }
    let mut s = if uri.starts_with("file://") {
        let Some(decoded) = decode(uri).filter(|d| !d.contains('\0') && !encoded_separator(uri))
        else {
            return format!("\0{uri}");
        };
        decoded
    } else {
        return uri.to_owned();
    };
    let drive = s.strip_prefix("file:///").is_some_and(|p| {
        let b = p.as_bytes();
        b.len() > 1 && b[0].is_ascii_alphabetic() && b[1] == b':'
    });
    if drive {
        s[8..9].make_ascii_lowercase();
    }
    s
}

/// Case variants may alias on Windows even though case-sensitive folders
/// also exist. Never merge them by casefolding; only decline potentially
/// ambiguous edits. This is not physical filesystem identity.
fn possible_windows_key_alias(a: &str, b: &str) -> bool {
    a.starts_with("file://")
        && b.starts_with("file://")
        && (a.eq_ignore_ascii_case(b)
            || (!a.is_ascii() || !b.is_ascii()) && a.to_lowercase() == b.to_lowercase())
}

pub fn possible_document_alias(a: &str, b: &str) -> bool {
    let a = key(a);
    let b = key(b);
    a == b || cfg!(windows) && possible_windows_key_alias(&a, &b)
}

/// Accept only absolute drive paths or explicit UNC authority/share paths.
fn windows_path_string(path: &str) -> Option<String> {
    if path.contains('\\') {
        return None;
    }
    if let Some(local) = path.strip_prefix('/') {
        let b = local.as_bytes();
        if b.len() < 3 || !b[0].is_ascii_alphabetic() || b[1] != b':' || b[2] != b'/' {
            return None;
        }
        if local[2..].contains(':') {
            return None;
        }
        Some(local.replace('/', "\\"))
    } else {
        let (host, tail) = path.split_once('/')?;
        let share = tail.split('/').next()?;
        if host.is_empty()
            || share.is_empty()
            || host.contains([':', '?', '#', '@'])
            || tail.contains(':')
        {
            return None;
        }
        Some(format!("\\\\{}\\{}", host, tail.replace('/', "\\")))
    }
}

pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    if uri.len() > MAX_URI_BYTES {
        return None;
    }
    let s = decode(uri)?;
    let path = s.strip_prefix("file://")?;
    // Exclude lexical traversal, non-file URI decorations, and embedded NUL.
    // A literal # or ? encoded in a filename remains valid.
    if uri.contains(['?', '#'])
        || encoded_separator(uri)
        || path.contains('\0')
        || path
            .split(['/', '\\'])
            .any(|part| matches!(part, "." | ".."))
    {
        return None;
    }
    if cfg!(windows) {
        windows_path_string(path).map(PathBuf::from)
    } else {
        path.starts_with('/').then(|| PathBuf::from(path))
    }
}

pub fn path_to_uri(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    if text.len() > MAX_URI_BYTES {
        return None;
    }
    let mut s = text.to_owned();
    let mut uri = String::from("file://");
    if cfg!(windows) {
        s = s.replace('\\', "/");
        // canonicalize() may return a trusted Windows verbatim path. Its
        // ordinary absolute URI must not expose the device prefix.
        if let Some(unc) = s.strip_prefix("//?/UNC/") {
            s = format!("//{unc}");
        } else if let Some(local) = s.strip_prefix("//?/") {
            if local.as_bytes().get(1) == Some(&b':') {
                s = local.to_owned();
            }
        }
        match s.strip_prefix("//") {
            Some(share) => s = share.to_owned(),
            None => uri.push('/'),
        }
    }
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~:".contains(&b) {
            uri.push(b as char);
        } else {
            uri.push_str(&format!("%{b:02X}"));
        }
        if uri.len() > MAX_URI_BYTES {
            return None;
        }
    }
    Some(uri)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_round_trip_in_utf16() {
        let text = "a🌱b\r\nc\rd\n";
        let lines = Lines::new(text);
        assert_eq!(lines.count(), 4);
        for (i, _) in text.char_indices() {
            let (line, col) = lines.position(text, i as u32);
            let back = lines.offset(text, line.into(), col.into());
            // The LF of a CRLF pair is addressed as the end of its line.
            assert!(back as usize == i || text[..=i].ends_with("\r\n"), "{i}");
        }
        assert_eq!(lines.offset(text, 0, 99), 6);
        assert_eq!(lines.offset(text, 99, 0) as usize, text.len());
    }

    #[test]
    fn go_package_clause_rejects_unknown_or_malformed_identity() {
        for (text, expected) in [
            ("// comment\npackage p\nfunc f(){}", Some("p")),
            ("package p; func f(){}", Some("p")),
            ("package p\n", Some("p")),
            ("func f(){}", None),
            ("package _\n", None),
            ("package for\n", None),
            ("package p junk\n", None),
        ] {
            let source = Source::new("file:///w/a.go".into(), Lang::Go, text.into()).unwrap();
            assert_eq!(go_package(&source), expected, "{text}");
        }
    }

    #[test]
    fn long_line_utf16_checkpoints_keep_exact_offsets() {
        let text = format!("{}\r\n{}\n", "x🌱日本".repeat(500), "éa".repeat(500));
        let lines = Lines::new(&text);
        let mut wanted = (0, 0);
        for (i, c) in text.char_indices() {
            assert_eq!(lines.position(&text, i as u32), wanted);
            if c == '\n' {
                wanted = (wanted.0 + 1, 0);
            } else {
                wanted.1 += c.len_utf16() as u32;
            }
        }
        assert_eq!(lines.position(&text, text.len() as u32), wanted);
    }

    #[test]
    fn excludes_lexical_traversal_and_uri_decorations() {
        assert!(uri_to_path("file:///w/dir/../other.go").is_none());
        assert!(uri_to_path("file:///w/%2e%2e/other.go").is_none());
        assert!(uri_to_path("file:///w/a.go#fragment").is_none());
        assert!(uri_to_path("file:///w/a.go?query").is_none());
        assert!(uri_to_path("file:///w/a%00.go").is_none());
        assert!(uri_to_path("file:///w/a%FF.go").is_none());
        assert!(uri_to_path("file:///w/a%ZZ.go").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn bounded_read_rejects_directory_symlinks_and_nonregular() {
        use std::os::unix::fs::symlink;
        let dir = std::env::temp_dir().join(format!("rx-lsp-audit-read-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let dir = fs::canonicalize(&dir).unwrap();
        fs::write(dir.join("file.go"), "package p").unwrap();
        symlink(&dir, dir.join("link")).unwrap();
        assert!(read_text(&dir.join("file.go")).is_some());
        assert!(read_text(&dir).is_none());
        assert!(read_text(&dir.join("link/file.go")).is_none());
        fs::write(dir.join("big.go"), vec![b'x'; MAX_CODE + 1]).unwrap();
        assert!(read_text(&dir.join("big.go")).is_none());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn exact_mutation_positions_reject_surrogates_and_missing_lines() {
        let t = "a🌱b\r\n";
        let l = Lines::new(t);
        assert_eq!(l.checked_offset(t, 0, 0), Some(0));
        assert_eq!(l.checked_offset(t, 0, 1), Some(1));
        assert_eq!(l.checked_offset(t, 0, 2), None);
        assert_eq!(l.checked_offset(t, 0, 3), Some(5));
        assert_eq!(l.checked_offset(t, 0, 4), Some(6));
        assert_eq!(l.checked_offset(t, 0, 5), None);
        assert_eq!(l.checked_offset(t, 1, 0), Some(t.len() as u32));
        assert_eq!(l.checked_offset(t, 99, 0), None);
    }

    #[test]
    fn windows_absolute_lexical_paths_and_potential_aliases() {
        assert_eq!(windows_path_string("/C:/Foo"), Some("C:\\Foo".into()));
        assert_eq!(
            windows_path_string("server/share/f"),
            Some("\\\\server\\share\\f".into())
        );
        for invalid in [
            "/C:relative",
            "//server/share",
            "/dir",
            "server/",
            "server/C:/file",
            "?/C:/file",
            "/C:/x:y",
            "/C:/a\\b",
        ] {
            assert!(windows_path_string(invalid).is_none(), "{invalid}");
        }
        assert!(uri_to_path("file:///w/a%2fb").is_none());
        assert!(uri_to_path("file:///w/a%5Cb").is_none());
        assert!(possible_windows_key_alias(
            "file:///c:/Foo",
            "file:///c:/foo"
        ));
        assert!(!possible_windows_key_alias("untitled:Foo", "untitled:foo"));
        assert!(possible_document_alias(
            "file:///w/%61.go",
            "file:///w/a.go"
        ));
    }

    #[test]
    fn bounded_scanner_deduplicates_and_retires_root_generations() {
        let path = std::env::temp_dir().join(format!("rx-lsp-scan-roots-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        let path = fs::canonicalize(path).unwrap();
        for i in 0..=MAX_ROOTS {
            fs::create_dir(path.join(format!("r{i}"))).unwrap();
        }
        let shared = Shared::default();
        let r = path.join("r0");
        let uri = path_to_uri(&r).unwrap();
        for _ in 0..20 {
            shared.scan(r.clone());
        }
        let old = {
            let idx = shared.lock();
            assert_eq!(idx.roots.len(), 1);
            assert!(idx.scanning <= 1);
            idx.roots[root_key(&key(&uri))].generation
        };
        shared.lock().forget_under(&uri);
        shared.scan(r);
        for i in 1..=MAX_ROOTS {
            shared.scan(path.join(format!("r{i}")));
        }
        {
            let idx = shared.wait(Duration::from_secs(5));
            assert!(idx.ready());
            assert_eq!(idx.roots.len(), MAX_ROOTS);
            assert!(idx.pending.is_empty());
            assert!(idx.truncated);
            assert!(!idx.active(root_key(&key(&uri)), old));
        }
        fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn unreadable_depth_and_entry_budget_fail_closed() {
        let path = std::env::temp_dir().join(format!("rx-lsp-scan-depth-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        let path = fs::canonicalize(path).unwrap();
        fs::write(path.join("a.go"), "package p").unwrap();
        fs::write(path.join("b.go"), "package p").unwrap();
        assert!(!walk_sources(&path, &mut 1, || true, |_| true));
        assert!(!walk_sources(
            &path.join("missing"),
            &mut 10,
            || true,
            |_| true
        ));
        let mut deeper = path.clone();
        for _ in 0..=MAX_DEPTH {
            deeper.push("x");
            fs::create_dir(&deeper).unwrap();
        }
        fs::write(deeper.join("deep.go"), "package p").unwrap();
        let mut budget = MAX_WALK_ITEMS;
        assert!(!walk_sources(&path, &mut budget, || true, |_| true));
        let shared = Shared::default();
        shared.scan(path.clone());
        assert!(shared.wait(Duration::from_secs(5)).truncated);
        fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn uri_budget_charges_per_symbol_path_copies() {
        let mut index = Index::default();
        let uri = format!("file:///w/{}.go", "x".repeat(16_000));
        let text = format!(
            "package p\n{}",
            (0..3000)
                .map(|i| format!("var Item{i} int\n"))
                .collect::<String>()
        );
        let source = Source::new(uri, Lang::Go, text).unwrap();
        index.put(&source);
        assert!(index.truncated);
        assert!(index.entries.is_empty());
        assert_eq!(index.indexed_uri_bytes, 0);
        assert!(Source::new("x".repeat(MAX_URI_BYTES + 1), Lang::Go, "package p".into()).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_path_is_never_collapsed_to_replacement_character() {
        use std::os::unix::ffi::OsStringExt;
        let dir = std::env::temp_dir().join(format!("rx-lsp-raw-path-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let dir = fs::canonicalize(dir).unwrap();
        let invalid = dir.join(std::ffi::OsString::from_vec(b"bad\xff.go".to_vec()));
        let valid = dir.join("bad�.go");
        // Conversion must never collapse the raw byte to U+FFFD, even on
        // filesystems that refuse to create the non-UTF-8 name.
        assert!(path_to_uri(&invalid).is_none());
        assert!(uri_to_path("file:///bad%FF.go").is_none());
        let raw_exists = match fs::write(&invalid, "package p\nfunc Hidden(){}") {
            Ok(()) => true,
            // macOS APFS rejects invalid UTF-8 filenames (EILSEQ). Linux
            // and other filesystems which support raw names still exercise
            // the actual index truncation branch.
            Err(e) if cfg!(target_os = "macos") && e.raw_os_error() == Some(92) => false,
            Err(e) => panic!("unexpected raw-path fixture failure: {e}"),
        };
        fs::write(&valid, "package p\nfunc Visible(){}").unwrap();
        let valid_uri = path_to_uri(&valid).unwrap();
        assert_eq!(uri_to_path(&valid_uri).unwrap(), valid);
        let shared = Shared::default();
        shared.scan(dir.clone());
        {
            let idx = shared.wait(Duration::from_secs(5));
            assert!(idx.ready());
            assert_eq!(idx.truncated, raw_exists);
            assert_eq!(idx.entries.len(), 1);
            assert!(idx.entries.contains_key(&key(&valid_uri)));
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn uris_and_paths() {
        assert_eq!(key("file:///C%3A/a%20b"), key("file:///c:/a b"));
        let path = if cfg!(windows) {
            "C:\\x y\\日本.rs"
        } else {
            "/x y/日本.rs"
        };
        let uri = path_to_uri(Path::new(path)).unwrap();
        assert!(!uri.contains(' ') && uri.is_ascii());
        assert_eq!(uri_to_path(&uri).unwrap(), Path::new(path));
        assert!(uri_to_path("untitled:Untitled-1").is_none());
    }
}
