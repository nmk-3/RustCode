//! Declarations of every source file in the workspace, and path handling.
use super::{
    analyze,
    kotlin_origin::{self, KotlinReturn, KotlinWitnesses},
    language_of,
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
/// The manifest content proof uses verified Linux UAPI open flags.
pub const WORKSPACE_SEMANTIC_SUPPORTED: bool = cfg!(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
));
// Linux UAPI fcntl flags: x86_64 uses asm-generic/fcntl.h, while arm64
// overrides O_DIRECTORY and O_NOFOLLOW in asm/fcntl.h. Keep these values
// shared by the three Linux-only open paths to prevent arch drift.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
const O_DIRECTORY: i32 = 0o200000;
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
const O_DIRECTORY: i32 = 0o40000;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
const O_NOFOLLOW: i32 = 0o400000;
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
const O_NOFOLLOW: i32 = 0o100000;
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
const O_NONBLOCK: i32 = 0o4000;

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
    pub text: Arc<String>,
    pub lines: Lines,
    pub file: File,
}

impl Source {
    pub fn new(uri: String, lang: Lang, text: String) -> Option<Self> {
        Self::from_shared(uri, lang, Arc::new(text))
    }

    pub fn from_shared(uri: String, lang: Lang, text: Arc<String>) -> Option<Self> {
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
    // A disk UTF-8 BOM is an encoding marker, not part of the editable
    // text. Match the editor's opened document coordinates: remove exactly
    // one leading marker only after enforcing the original raw byte limit.
    // Keep other characters and the UTF-8-only decoding policy unchanged.
    if bytes.starts_with(b"\xEF\xBB\xBF") {
        bytes.drain(..3);
    }
    String::from_utf8(bytes).ok()
}

// Semantics-only path evidence. Walk top-down: an ancestor is verified as
// an ordinary directory before even querying its child. The cache is local
// to one bounded proof and never used for rename or across requests.
#[cfg(target_os = "linux")]
#[derive(Clone, Copy)]
enum SemanticPath {
    Directory,
    File,
    Absent,
}

#[cfg(target_os = "linux")]
fn semantic_key_path(k: &str) -> Option<PathBuf> {
    // Keys are decoded; never accidentally decode another percent escape.
    if !k.is_ascii()
        || !k.starts_with("file:///")
        || k.contains(['%', '\\'])
        || k.chars().any(char::is_control)
        || k.strip_prefix("file:///")?.split('/').any(str::is_empty)
    {
        return None;
    }
    let path = uri_to_path(k)?;
    (key(&path_to_uri(&path)?) == k).then_some(path)
}

#[cfg(target_os = "linux")]
fn semantic_path_metadata(
    path: &Path,
    expectation: SemanticPath,
    verified_dirs: &mut HashSet<PathBuf>,
    identities: &mut HashSet<(u64, u64)>,
) -> bool {
    use std::os::unix::fs::MetadataExt;
    if !path.is_absolute() {
        return false;
    }
    let parts: Vec<_> = path
        .ancestors()
        .filter(|p| !p.as_os_str().is_empty())
        .collect();
    if parts.is_empty() || parts.len() > 64 {
        return false;
    }
    for (i, part) in parts.iter().enumerate().rev() {
        let final_component = i == 0;
        if (!final_component || matches!(expectation, SemanticPath::Directory))
            && verified_dirs.contains(*part)
        {
            continue;
        }
        let meta = match fs::symlink_metadata(part) {
            Ok(m) => m,
            Err(e) => {
                return matches!(expectation, SemanticPath::Absent)
                    && e.kind() == ErrorKind::NotFound
            }
        };
        if meta.file_type().is_symlink() {
            return false;
        }
        if final_component {
            match expectation {
                SemanticPath::Absent => return false,
                SemanticPath::File => {
                    return meta.is_file()
                        && meta.nlink() == 1
                        && meta.len() <= MAX_CODE as u64
                        && identities.insert((meta.dev(), meta.ino()))
                }
                SemanticPath::Directory => {}
            }
        }
        if !meta.is_dir() {
            return false;
        }
        verified_dirs.insert((*part).to_path_buf());
    }
    matches!(expectation, SemanticPath::Directory)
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
    // Sparse, open-buffer-only exact Kotlin return identities.
    kotlin_witnesses: Option<Box<KotlinWitnesses>>,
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
            + self.kotlin_witnesses.as_ref().map_or(0, |w| w.items())
    }
    /// Membership of a public-default direct member in this exact open
    /// source's witnessed nominal declarations. Caller holds the same
    /// immutable complete index used to prove the foreign return identity.
    pub(super) fn witnessed_kotlin_member(&self, at: super::model::Span) -> bool {
        self.kotlin_witnesses
            .as_ref()
            .is_some_and(|w| w.members.binary_search(&at).is_ok())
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
            kotlin_witnesses: None,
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

/// One bounded ephemeral source-snapshot budget per document pull. All
/// closed-source attempts (including failures) share this counter.
pub(crate) struct SemanticReadBudget {
    attempts_left: usize,
    bytes_left: usize,
}

impl Default for SemanticReadBudget {
    fn default() -> Self {
        Self {
            attempts_left: 8,
            bytes_left: 256 * 1024,
        }
    }
}

/// Sealed exact one-directory Go membership evidence. Only the inventory
/// builder can construct it; a closed source read consumes its one attempt.
pub(crate) struct SemanticGoInventory {
    root: String,
    caller: String,
    keys: Vec<String>,
    closed: Option<String>,
    attempted: bool,
    directory_stamp: (u64, u64, i64, i64, i64, i64),
    // Bounded exact directory names and identities, including non-Go
    // entries. Ordinary filesystem clocks can have coarse granularity.
    directory_entries: Vec<(String, u64, u64, bool)>,
}

impl SemanticGoInventory {
    pub(crate) fn keys(&self) -> &[String] {
        &self.keys
    }
    pub(crate) fn closed_key(&self) -> Option<&str> {
        self.closed.as_deref()
    }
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
    /// Opportunistic read-only access for additive semantic diagnostics.
    /// Busy or poisoned index state is not evidence of a completed snapshot.
    pub fn try_lock(&self) -> Option<MutexGuard<'_, Index>> {
        self.0 .0.try_lock().ok()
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
    /// Only a fully completed, registered, untruncated index snapshot
    /// may participate in cross-file semantic diagnostics. Existing
    /// indexing, rename and path-safety decisions remain unchanged.
    pub fn complete_for_semantic(&self) -> bool {
        self.ready()
            && self.pending.is_empty()
            && !self.truncated
            && !self.roots.is_empty()
            && !self.has_unanalyzed_open()
    }

    /// Unique registered lexical root whose existing walk coverage includes
    /// the key. Used only as a read-only input to module proof, not as
    /// filesystem identity or a new authorization decision.
    pub fn semantic_root_of(&self, key: &str) -> Option<&str> {
        let mut roots = self.roots.keys().filter(|root| {
            let Some(rest) = key
                .strip_prefix(root.trim_end_matches('/'))
                .and_then(|s| s.strip_prefix('/'))
            else {
                return false;
            };
            let dirs = rest.rsplit_once('/').map_or("", |(dirs, _)| dirs);
            dirs.split('/').filter(|d| !d.is_empty()).count() <= MAX_DEPTH
                && !dirs
                    .split('/')
                    .any(|d| d.starts_with('.') || SKIP.contains(&d))
        });
        let root = roots.next()?;
        roots.next().is_none().then_some(root.as_str())
    }
    #[cfg(target_os = "linux")]
    fn semantic_root_path(&self, root: &str) -> Option<&Path> {
        self.roots.get(root).map(|r| r.path.as_path())
    }
    /// Verify only the exact paths in a lexical module proof. No contents,
    /// canonicalization, scan, workspace mutation or authorization changes.
    /// This is a Linux-only prototype; portable physical identity proof
    /// is not yet available for Windows or macOS.
    #[cfg(target_os = "linux")]
    pub(crate) fn semantic_module_paths(&self, present: &[String], absent: &[String]) -> bool {
        if !self.complete_for_semantic()
            || present.is_empty()
            || present.len() > 12
            || absent.len() > 24
        {
            return false;
        }
        let Some(root) = self.semantic_root_of(&present[0]) else {
            return false;
        };
        if !root.is_ascii() {
            return false;
        }
        let Some(root_path) = self.semantic_root_path(root) else {
            return false;
        };
        let mut dirs = HashSet::new();
        let mut identities = HashSet::new();
        if !semantic_path_metadata(
            root_path,
            SemanticPath::Directory,
            &mut dirs,
            &mut identities,
        ) {
            return false;
        }
        let mut seen = HashSet::new();
        for (paths, expectation) in [
            (present, SemanticPath::File),
            (absent, SemanticPath::Absent),
        ] {
            for k in paths {
                let lower = k.to_ascii_lowercase();
                let ambiguous_root = self.roots.keys().filter(|r| r.as_str() != root).any(|r| {
                    let base = r.to_ascii_lowercase();
                    lower
                        .strip_prefix(base.trim_end_matches('/'))
                        .is_some_and(|suffix| suffix.starts_with('/'))
                });
                let open_alias = self
                    .open
                    .iter()
                    .any(|other| other != k && possible_windows_key_alias(other, k));
                if self.semantic_root_of(k) != Some(root)
                    || !seen.insert(k.as_str())
                    || ambiguous_root
                    || open_alias
                {
                    return false;
                }
                let Some(path) = semantic_key_path(k) else {
                    return false;
                };
                if !path.starts_with(root_path)
                    || !semantic_path_metadata(&path, expectation, &mut dirs, &mut identities)
                {
                    return false;
                }
            }
        }
        true
    }
    #[cfg(not(target_os = "linux"))]
    pub(crate) fn semantic_module_paths(&self, _present: &[String], _absent: &[String]) -> bool {
        false
    }

    /// Read only the selected registered root's conventional Cargo.toml.
    /// Some(None) means the exact manifest was absent; None is uncertain.
    /// No alternate path, process, source inventory or workspace mutation.
    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    pub(crate) fn semantic_manifest(&self, root: &str) -> Option<Option<String>> {
        if !self.complete_for_semantic() || !root.is_ascii() {
            return None;
        }
        let root_path = self.semantic_root_path(root)?;
        if semantic_key_path(root)? != root_path {
            return None;
        }
        Self::read_semantic_manifest_dir(root_path)
    }

    /// Only a member directory derived from the strict explicit workspace
    /// member list is eligible. The caller must prove membership; this
    /// method enforces the registered-root boundary and exact path shape.
    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    fn semantic_member_path(&self, root: &str, member_dir: &str) -> Option<PathBuf> {
        use std::path::Component;
        if !self.complete_for_semantic()
            || !root.is_ascii()
            || member_dir.len() > 1024
            || !member_dir.is_ascii()
        {
            return None;
        }
        let root_path = self.semantic_root_path(root)?;
        if semantic_key_path(root)? != root_path
            || self.semantic_root_of(&format!("{member_dir}/Cargo.toml")) != Some(root)
        {
            return None;
        }
        let member = semantic_key_path(member_dir)?;
        let relative = member.strip_prefix(root_path).ok()?;
        let count = relative.components().count();
        if !(1..=4).contains(&count) {
            return None;
        }
        for component in relative.components() {
            let Component::Normal(name) = component else {
                return None;
            };
            let name = name.to_str()?;
            if name.is_empty()
                || name.len() > 128
                || !name.is_ascii()
                || name.starts_with('.')
                || name.ends_with('.')
                || SKIP.contains(&name)
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
            {
                return None;
            }
        }
        Some(member)
    }
    /// Metadata only on one exact intermediate directory derived from a
    /// parsed member path. Never read either possible configuration file.
    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    fn semantic_intermediate_config_absent(path: &Path) -> bool {
        use std::{
            os::{
                fd::AsRawFd,
                unix::fs::{MetadataExt, OpenOptionsExt},
            },
            path::Component,
        };
        fn same_dir(a: &fs::Metadata, b: &fs::Metadata) -> bool {
            a.is_dir() && b.is_dir() && a.dev() == b.dev() && a.ino() == b.ino()
        }
        fn stable(a: &fs::Metadata, b: &fs::Metadata) -> bool {
            same_dir(a, b)
                && a.mtime() == b.mtime()
                && a.mtime_nsec() == b.mtime_nsec()
                && a.ctime() == b.ctime()
                && a.ctime_nsec() == b.ctime_nsec()
        }
        fn anchor(dir: &fs::File) -> Option<PathBuf> {
            let p = PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd()));
            same_dir(&dir.metadata().ok()?, &fs::metadata(&p).ok()?).then_some(p)
        }
        fn open_dir(path: &Path) -> Option<fs::File> {
            if !path.is_absolute() || path.components().count() > 64 {
                return None;
            }
            let open = |p: &Path| {
                fs::OpenOptions::new()
                    .read(true)
                    .custom_flags(O_DIRECTORY | O_NOFOLLOW | O_NONBLOCK)
                    .open(p)
                    .ok()
            };
            let mut dir = open(Path::new("/"))?;
            for component in path.components() {
                match component {
                    Component::RootDir => {}
                    Component::Normal(name) => {
                        dir = open(&anchor(&dir)?.join(name))?;
                    }
                    _ => return None,
                }
            }
            Some(dir)
        }
        let check = || -> Option<()> {
            let dir = open_dir(path)?;
            let before = dir.metadata().ok()?;
            let p = anchor(&dir)?;
            for leaf in ["Cargo.toml", ".cargo"] {
                match fs::symlink_metadata(p.join(leaf)) {
                    Err(e) if e.kind() == ErrorKind::NotFound => {}
                    _ => return None,
                }
            }
            (stable(&before, &dir.metadata().ok()?)
                && stable(&before, &open_dir(path)?.metadata().ok()?))
            .then_some(())
        };
        check().is_some()
    }

    /// Read only the explicit canonical member-directory allowlist obtained
    /// from the verified root manifest parser. Bound the full set, reject
    /// missing members or aliases, and never enumerate directories.
    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    pub(crate) fn semantic_member_manifests(
        &self,
        root: &str,
        members: &[String],
    ) -> Option<Vec<(String, String)>> {
        const MAX_MEMBERS: usize = 8;
        const MAX_MEMBER_BYTES: usize = 512 * 1024;
        if !self.complete_for_semantic() || members.is_empty() || members.len() > MAX_MEMBERS {
            return None;
        }
        let root_path = self.semantic_root_path(root)?;
        let mut seen = HashSet::new();
        let mut prefixes: HashMap<String, PathBuf> = HashMap::new();
        let mut members_paths = Vec::with_capacity(members.len());
        for member in members {
            if !member.is_ascii() || !seen.insert(member.to_ascii_lowercase()) {
                return None;
            }
            let path = self.semantic_member_path(root, member)?;
            let mut p = root_path.to_owned();
            let relative = path.strip_prefix(root_path).ok()?;
            let depth = relative.components().count();
            for (i, component) in relative.components().enumerate() {
                p.push(component.as_os_str());
                if i + 1 == depth {
                    break;
                }
                let folded = p.to_str()?.to_ascii_lowercase();
                if let Some(old) = prefixes.get(&folded) {
                    if old != &p {
                        return None;
                    }
                } else {
                    if prefixes.len() >= 24 {
                        return None;
                    }
                    prefixes.insert(folded, p.clone());
                }
            }
            members_paths.push((member, path));
        }
        // Nested declarations cannot overlap another member. Exact shared
        // intermediate directories are allowed, casefold collisions are not.
        if members_paths.iter().any(|(_, p)| {
            p.to_str()
                .is_none_or(|path| prefixes.contains_key(&path.to_ascii_lowercase()))
        }) {
            return None;
        }
        if prefixes
            .values()
            .any(|p| !Self::semantic_intermediate_config_absent(p))
        {
            return None;
        }
        let mut bytes = 0usize;
        let mut manifests = Vec::with_capacity(members.len());
        for (member, path) in members_paths {
            let text = Self::read_semantic_manifest_dir(&path)??;
            bytes = bytes.checked_add(text.len())?;
            if bytes > MAX_MEMBER_BYTES {
                return None;
            }
            manifests.push((member.clone(), text));
        }
        Some(manifests)
    }
    #[cfg(not(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )))]
    pub(crate) fn semantic_member_manifests(
        &self,
        _root: &str,
        _members: &[String],
    ) -> Option<Vec<(String, String)>> {
        None
    }

    /// Inventory one exact selected Go package directory, names/metadata
    /// only. No source contents, recursion, or workspace mutation.
    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    pub(crate) fn semantic_go_package_inventory(
        &self,
        caller_key: &str,
    ) -> Option<SemanticGoInventory> {
        use std::{
            os::{
                fd::AsRawFd,
                unix::fs::{MetadataExt, OpenOptionsExt},
            },
            path::Component,
        };
        const MAX_DIRECTORY_ENTRIES: usize = 128;
        const MAX_PACKAGE_FILES: usize = 32;
        const FOREIGN: &[&str] = &[
            "c", "h", "s", "cc", "cpp", "cxx", "m", "mm", "f", "f90", "for", "swig", "swigcxx",
            "syso", "hh", "hpp", "hxx", "f95", "f03", "f08",
        ];
        fn same_dir(a: &fs::Metadata, b: &fs::Metadata) -> bool {
            a.is_dir() && b.is_dir() && a.dev() == b.dev() && a.ino() == b.ino()
        }
        fn unchanged_dir(a: &fs::Metadata, b: &fs::Metadata) -> bool {
            same_dir(a, b)
                && a.mtime() == b.mtime()
                && a.mtime_nsec() == b.mtime_nsec()
                && a.ctime() == b.ctime()
                && a.ctime_nsec() == b.ctime_nsec()
        }
        fn anchor(dir: &fs::File) -> Option<PathBuf> {
            let p = PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd()));
            same_dir(&dir.metadata().ok()?, &fs::metadata(&p).ok()?).then_some(p)
        }
        fn open_dir(path: &Path) -> Option<fs::File> {
            if !path.is_absolute() || path.components().count() > 64 {
                return None;
            }
            let open = |p: &Path| {
                fs::OpenOptions::new()
                    .read(true)
                    .custom_flags(O_DIRECTORY | O_NOFOLLOW | O_NONBLOCK)
                    .open(p)
                    .ok()
            };
            let mut dir = open(Path::new("/"))?;
            for component in path.components() {
                match component {
                    Component::RootDir => {}
                    Component::Normal(name) => {
                        dir = open(&anchor(&dir)?.join(name))?;
                        if !dir.metadata().ok()?.is_dir() {
                            return None;
                        }
                    }
                    _ => return None,
                }
            }
            Some(dir)
        }
        if !self.complete_for_semantic()
            || !self.open.contains(caller_key)
            || self.entries.get(caller_key)?.lang != Lang::Go
        {
            return None;
        }
        let root = self.semantic_root_of(caller_key)?;
        let lower = caller_key.to_ascii_lowercase();
        if self.roots.keys().filter(|r| r.as_str() != root).any(|r| {
            let base = r.to_ascii_lowercase();
            lower
                .strip_prefix(base.trim_end_matches('/'))
                .is_some_and(|suffix| suffix.starts_with('/'))
        }) {
            return None;
        }
        let root_path = self.semantic_root_path(root)?;
        let caller = semantic_key_path(caller_key)?;
        let dir_path = caller.parent()?;
        if semantic_key_path(root)? != root_path || !dir_path.starts_with(root_path) {
            return None;
        }
        let dir = open_dir(dir_path)?;
        let before = dir.metadata().ok()?;
        let dir_anchor = anchor(&dir)?;
        let mut names = HashSet::new();
        let mut identities = HashSet::new();
        let mut directory_entries = Vec::new();
        let mut files = Vec::new();
        let mut closed = None;
        for (i, entry) in fs::read_dir(&dir_anchor).ok()?.enumerate() {
            if i >= MAX_DIRECTORY_ENTRIES {
                return None;
            }
            let entry = entry.ok()?;
            let name = entry.file_name();
            let name = name.to_str()?;
            if name.is_empty()
                || name.len() > 255
                || !name.is_ascii()
                || name.contains(['%', '\\'])
                || name.chars().any(char::is_control)
                || !names.insert(name.to_ascii_lowercase())
            {
                return None;
            }
            let info = fs::symlink_metadata(dir_anchor.join(name)).ok()?;
            if info.file_type().is_symlink() || !(info.is_file() || info.is_dir()) {
                return None;
            }
            directory_entries.push((name.to_owned(), info.dev(), info.ino(), info.is_dir()));
            let lower = name.to_ascii_lowercase();
            let extension = lower.rsplit_once('.').map(|(_, ext)| ext);
            if extension.is_some_and(|ext| FOREIGN.contains(&ext)) {
                return None;
            }
            if extension != Some("go") {
                continue;
            }
            let stem = name.strip_suffix(".go")?;
            // Decline platform/test/ignored filename forms (and unusual
            // punctuation) rather than guessing the Go build selection.
            if stem.is_empty()
                || !stem.as_bytes()[0].is_ascii_alphabetic()
                || !stem.bytes().all(|b| b.is_ascii_alphanumeric())
                || files.len() >= MAX_PACKAGE_FILES
                || !info.is_file()
                || info.nlink() != 1
                || !identities.insert((info.dev(), info.ino()))
            {
                return None;
            }
            let file_key = key(&path_to_uri(&dir_path.join(name))?);
            if self.semantic_root_of(&file_key) != Some(root)
                || self
                    .open
                    .iter()
                    .any(|o| o != &file_key && possible_windows_key_alias(o, &file_key))
                || self.entries.get(&file_key)?.lang != Lang::Go
            {
                return None;
            }
            if !self.open.contains(&file_key) {
                if closed.is_some()
                    || !self.semantic_closed_candidate_for_lang(root, &file_key, Lang::Go)
                {
                    return None;
                }
                closed = Some(file_key.clone());
            }
            files.push(file_key);
        }
        if !unchanged_dir(&before, &dir.metadata().ok()?)
            || !unchanged_dir(&before, &open_dir(dir_path)?.metadata().ok()?)
        {
            return None;
        }
        files.sort();
        directory_entries.sort_unstable();
        files
            .iter()
            .any(|k| k == caller_key)
            .then_some(SemanticGoInventory {
                root: root.to_owned(),
                caller: caller_key.to_owned(),
                keys: files,
                closed,
                attempted: false,
                directory_stamp: (
                    before.dev(),
                    before.ino(),
                    before.mtime(),
                    before.mtime_nsec(),
                    before.ctime(),
                    before.ctime_nsec(),
                ),
                directory_entries,
            })
    }

    #[cfg(not(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )))]
    pub(crate) fn semantic_go_package_inventory(
        &self,
        _caller_key: &str,
    ) -> Option<SemanticGoInventory> {
        None
    }

    /// Revalidate the bounded directory inventory rather than relying on
    /// directory timestamps alone. Reuses the same anchored directory
    /// proof, limits, and index eligibility; no extra file contents.
    fn semantic_go_inventory_current(&self, inventory: &SemanticGoInventory) -> bool {
        self.semantic_go_package_inventory(&inventory.caller)
            .is_some_and(|now| {
                now.root == inventory.root
                    && now.keys == inventory.keys
                    && now.closed == inventory.closed
                    && now.directory_stamp == inventory.directory_stamp
                    && now.directory_entries == inventory.directory_entries
            })
    }

    /// One fresh exact ordinary indexed Go file from the private inventory
    /// seal. No caller-provided key, no broad scanning, no open fallback.
    pub(crate) fn semantic_closed_go_source(
        &self,
        inventory: &mut SemanticGoInventory,
    ) -> Option<Source> {
        if inventory.attempted {
            return None;
        }
        inventory.attempted = true;
        let k = inventory.closed.as_deref()?;
        if !inventory.keys.iter().any(|key| key == k) {
            return None;
        }
        if !self.semantic_go_inventory_current(inventory) {
            return None;
        }
        let mut remaining = 256 * 1024;
        let source =
            self.read_semantic_indexed_source(&inventory.root, k, Lang::Go, &mut remaining)?;
        self.semantic_go_inventory_current(inventory)
            .then_some(source)
    }

    /// Eligibility only; the lexical module graph must independently prove
    /// this exact indexed path and relevant alternate paths before reading.
    pub(crate) fn semantic_closed_candidate(&self, root: &str, k: &str) -> bool {
        self.semantic_closed_candidate_for_lang(root, k, Lang::Rust)
    }

    fn semantic_closed_candidate_for_lang(&self, root: &str, k: &str, lang: Lang) -> bool {
        self.complete_for_semantic()
            && WORKSPACE_SEMANTIC_SUPPORTED
            && k.is_ascii()
            && match lang {
                Lang::Rust => k.ends_with(".rs"),
                Lang::Go => k.ends_with(".go"),
                _ => false,
            }
            && self.semantic_root_of(k) == Some(root)
            && !self
                .open
                .iter()
                .any(|o| o == k || possible_windows_key_alias(o, k))
            && self
                .entries
                .get(k)
                .is_some_and(|e| e.lang == lang && key(&e.uri) == k && e.source_bytes <= 256 * 1024)
    }

    /// Only an exact current-path graph proof can authorize a snapshot.
    /// The proof type has no public constructor. A single per-pull budget
    /// accounts for all attempts, including failed reads and parser checks.
    pub(crate) fn semantic_proven_rust_source(
        &self,
        proof: &super::semantic::project::ProvenSourcePath,
        budget: &mut SemanticReadBudget,
    ) -> Option<Source> {
        if budget.attempts_left == 0 || budget.bytes_left == 0 {
            return None;
        }
        budget.attempts_left -= 1;
        self.read_semantic_indexed_rust(proof.root(), proof.key(), &mut budget.bytes_left)
    }

    fn read_semantic_indexed_rust(
        &self,
        root: &str,
        k: &str,
        remaining: &mut usize,
    ) -> Option<Source> {
        self.read_semantic_indexed_source(root, k, Lang::Rust, remaining)
    }

    /// Fresh, ephemeral evidence only; never mutates the index.
    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    fn read_semantic_indexed_source(
        &self,
        root: &str,
        k: &str,
        lang: Lang,
        remaining: &mut usize,
    ) -> Option<Source> {
        if !self.semantic_closed_candidate_for_lang(root, k, lang) || *remaining > 256 * 1024 {
            return None;
        }
        let entry = self.entries.get(k)?;
        if entry.source_bytes > *remaining {
            return None;
        }
        let root_path = self.semantic_root_path(root)?;
        let path = semantic_key_path(k)?;
        if semantic_key_path(root)? != root_path || !path.starts_with(root_path) {
            return None;
        }
        let leaf = path.file_name()?.to_str()?;
        let text = Self::read_semantic_regular_dir(path.parent()?, leaf, remaining)??;
        if text.len() != entry.source_bytes || text_stamp(&text) != entry.stamp {
            return None;
        }
        Source::new(entry.uri.clone(), lang, text)
    }
    #[cfg(not(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )))]
    fn read_semantic_indexed_source(
        &self,
        _root: &str,
        _k: &str,
        _lang: Lang,
        _remaining: &mut usize,
    ) -> Option<Source> {
        None
    }

    // Shared exact Cargo.toml reader. Only the registered-root and explicit
    // member APIs above can supply a verified ordinary directory path.
    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    fn read_semantic_manifest_dir(root_path: &Path) -> Option<Option<String>> {
        let mut remaining = 64 * 1024;
        Self::read_semantic_regular_dir(root_path, "Cargo.toml", &mut remaining)
    }

    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    fn read_semantic_regular_dir(
        root_path: &Path,
        leaf: &str,
        remaining: &mut usize,
    ) -> Option<Option<String>> {
        use std::{
            os::{
                fd::AsRawFd,
                unix::fs::{MetadataExt, OpenOptionsExt},
            },
            path::Component,
        };
        fn same_dir(a: &fs::Metadata, b: &fs::Metadata) -> bool {
            a.is_dir() && b.is_dir() && a.dev() == b.dev() && a.ino() == b.ino()
        }
        // The only descriptor-link traversed is our own already verified
        // directory handle. Without a functioning proc-fd view, decline.
        fn descriptor_path(dir: &fs::File) -> Option<PathBuf> {
            let anchor = PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd()));
            same_dir(&dir.metadata().ok()?, &fs::metadata(&anchor).ok()?).then_some(anchor)
        }
        fn open_verified_dir(path: &Path) -> Option<fs::File> {
            if !path.is_absolute() || path.components().count() > 64 {
                return None;
            }
            let open_dir = |p: &Path| {
                fs::OpenOptions::new()
                    .read(true)
                    .custom_flags(O_DIRECTORY | O_NOFOLLOW | O_NONBLOCK)
                    .open(p)
                    .ok()
            };
            let mut dir = open_dir(Path::new("/"))?;
            for component in path.components() {
                match component {
                    Component::RootDir => {}
                    Component::Normal(name) => {
                        let next = descriptor_path(&dir)?.join(name);
                        // O_NOFOLLOW applies to this one component; ancestors
                        // are the actual held parent, not a re-followed path.
                        dir = open_dir(&next)?;
                        if !dir.metadata().ok()?.is_dir() {
                            return None;
                        }
                    }
                    _ => return None,
                }
            }
            Some(dir)
        }
        fn same_file(a: &fs::Metadata, b: &fs::Metadata) -> bool {
            a.is_file()
                && b.is_file()
                && a.nlink() == 1
                && b.nlink() == 1
                && a.dev() == b.dev()
                && a.ino() == b.ino()
                && a.len() == b.len()
                && a.mtime() == b.mtime()
                && a.mtime_nsec() == b.mtime_nsec()
                && a.ctime() == b.ctime()
                && a.ctime_nsec() == b.ctime_nsec()
        }
        let directory = open_verified_dir(root_path)?;
        let observed_root = directory.metadata().ok()?;
        if Path::new(leaf).components().count() != 1
            || !matches!(
                Path::new(leaf).components().next(),
                Some(Component::Normal(_))
            )
        {
            return None;
        }
        let path = descriptor_path(&directory)?.join(leaf);
        let root_still_current = || {
            open_verified_dir(root_path)
                .and_then(|d| d.metadata().ok())
                .is_some_and(|m| same_dir(&observed_root, &m))
        };
        let before = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                return root_still_current().then_some(None)
            }
            Err(_) => return None,
        };
        if before.file_type().is_symlink()
            || !before.is_file()
            || before.nlink() != 1
            || before.len() > *remaining as u64
        {
            return None;
        }
        // Refuse a symlink or a special-file swap before reading any bytes;
        // check the opened descriptor against the observed regular inode.
        let mut file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(O_NOFOLLOW | O_NONBLOCK)
            .open(&path)
            .ok()?;
        if !same_file(&before, &file.metadata().ok()?) {
            return None;
        }
        let mut bytes = Vec::new();
        let result = (&mut file).take(*remaining as u64).read_to_end(&mut bytes);
        *remaining -= bytes.len();
        result.ok()?;
        if bytes.len() as u64 != before.len() || !same_file(&before, &file.metadata().ok()?) {
            return None;
        }
        // Re-open the ordinary registered root using the same descriptor
        // walk, and check its identity before accepting the observation.
        if !root_still_current() {
            return None;
        }
        let after = fs::symlink_metadata(&path).ok()?;
        if after.file_type().is_symlink() || !same_file(&before, &after) {
            return None;
        }
        Some(Some(String::from_utf8(bytes).ok()?))
    }
    #[cfg(not(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )))]
    pub(crate) fn semantic_manifest(&self, _root: &str) -> Option<Option<String>> {
        None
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
        let mut entry = Entry::new(source);
        entry.kotlin_witnesses = kotlin_origin::witnesses(source);
        self.insert(source.key.clone(), entry);
    }

    /// A return witness belongs only to a current analyzed open buffer.
    /// Invalidation removes the indexed entry before any deferred update;
    /// closing/re-reading a file installs an entry without this evidence.
    pub(super) fn current_kotlin_return(
        &self,
        k: &str,
        callable: super::model::Span,
    ) -> Option<KotlinReturn> {
        if !self.complete_for_semantic() || !self.open.contains(k) {
            return None;
        }
        let e = self.entries.get(k)?;
        if e.lang != Lang::Kotlin || key(&e.uri) != k {
            return None;
        }
        let mut found = e
            .kotlin_witnesses
            .as_ref()?
            .returns
            .iter()
            .filter(|p| p.callable == callable);
        let proof = *found.next()?;
        found.next().is_none().then_some(proof)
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

    #[test]
    fn bounded_utf8_bom_read_preserves_raw_byte_limit_and_other_markers() {
        let dir = std::env::temp_dir().join(format!(
            "rx-lsp-bom-read-{}", std::process::id()
        ));
        fs::create_dir(&dir).unwrap();
        let dir = fs::canonicalize(&dir).unwrap();
        let path = dir.join("file.go");

        // One leading marker is removed; an additional or interior U+FEFF
        // remains literal document content, just as in the editor.
        for (raw, expected) in [
            ("plain", "plain"),
            ("\u{feff}plain", "plain"),
            ("\u{feff}\u{feff}plain", "\u{feff}plain"),
            ("pl\u{feff}ain", "pl\u{feff}ain"),
            ("\u{feff}pl\u{feff}ain", "pl\u{feff}ain"),
        ] {
            fs::write(&path, raw).unwrap();
            assert_eq!(read_text(&path).as_deref(), Some(expected));
        }

        // Check the raw cap, not the decoded text length: a BOM cannot
        // grant an extra three bytes of disk input.
        for bom in [false, true] {
            let mut raw = if bom { b"\xEF\xBB\xBF".to_vec() } else { Vec::new() };
            let removed = raw.len();
            raw.resize(MAX_CODE, b'x');
            fs::write(&path, &raw).unwrap();
            let accepted = read_text(&path).unwrap();
            assert_eq!(accepted.len(), MAX_CODE - removed);
            assert!(accepted.bytes().all(|byte| byte == b'x'));
            raw.push(b'x');
            fs::write(&path, &raw).unwrap();
            assert!(read_text(&path).is_none());
        }

        // The reader remains UTF-8-only even with a BOM.
        fs::write(&path, b"\xEF\xBB\xBF\xFF").unwrap();
        assert!(read_text(&path).is_none());
        fs::remove_dir_all(dir).unwrap();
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

    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    #[test]
    fn semantic_native_open_flags_accept_ordinary_directory_and_file() {
        use std::os::unix::fs::OpenOptionsExt;

        let dir = std::env::temp_dir().join(format!("rx-lsp-native-open-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("Cargo.toml");
        fs::write(&path, "[workspace]\n").unwrap();

        let opened_dir = fs::OpenOptions::new()
            .read(true)
            .custom_flags(O_DIRECTORY | O_NOFOLLOW | O_NONBLOCK)
            .open(&dir)
            .unwrap();
        assert!(opened_dir.metadata().unwrap().is_dir());

        let mut opened_file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(O_NOFOLLOW | O_NONBLOCK)
            .open(&path)
            .unwrap();
        let mut text = String::new();
        opened_file.read_to_string(&mut text).unwrap();
        assert!(opened_file.metadata().unwrap().is_file());
        assert_eq!(text, "[workspace]\n");

        drop(opened_file);
        drop(opened_dir);
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn semantic_snapshot_lock_is_opportunistic() {
        let shared = Shared::default();
        let guard = shared.lock();
        assert!(shared.try_lock().is_none());
        assert!(!guard.complete_for_semantic());
        drop(guard);
        assert!(shared.try_lock().is_some());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn semantic_module_path_proofs_decline_links_alternates_and_ambiguous_roots() {
        use std::os::unix::fs::symlink;
        let dir =
            std::env::temp_dir().join(format!("rx-lsp-semantic-paths-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        // Fixture-only normalization, never performed by the production proof.
        let dir = fs::canonicalize(&dir).unwrap();
        let src = dir.join("src");
        fs::create_dir(&src).unwrap();
        let main = src.join("main.rs");
        let math = src.join("math.rs");
        fs::write(&main, "mod math;").unwrap();
        fs::write(&math, "pub fn take() {}").unwrap();
        let root = key(&path_to_uri(&dir).unwrap());
        let mut index = Index::default();
        index.roots.insert(
            root.clone(),
            Root {
                path: dir.clone(),
                generation: 1,
            },
        );
        let present = [
            key(&path_to_uri(&main).unwrap()),
            key(&path_to_uri(&math).unwrap()),
        ];
        let alternate = src.join("math/mod.rs");
        let alternate_root = src.join("lib.rs");
        let absent = [
            key(&path_to_uri(&alternate).unwrap()),
            key(&path_to_uri(&alternate_root).unwrap()),
        ];
        assert!(index.semantic_module_paths(&present, &absent));
        let alias = Source::new(
            path_to_uri(&src.join("MATH.rs")).unwrap(),
            Lang::Rust,
            "pub fn take() {}".into(),
        )
        .unwrap();
        index.put(&alias);
        assert!(index.complete_for_semantic());
        assert!(!index.semantic_module_paths(&present, &absent));
        index.open.remove(&alias.key);
        index.remove(&alias.key);
        assert!(index.semantic_module_paths(&present, &absent));
        symlink(src.join("missing.rs"), &alternate_root).unwrap();
        assert!(!index.semantic_module_paths(&present, &absent));
        fs::remove_file(&alternate_root).unwrap();
        fs::hard_link(&math, src.join("alias.rs")).unwrap();
        assert!(!index.semantic_module_paths(&present, &absent));
        fs::remove_file(src.join("alias.rs")).unwrap();
        // Absence below a symlink ancestor isn't a proved ordinary path.
        symlink(src.join("missing-dir"), src.join("math")).unwrap();
        assert!(!index.semantic_module_paths(&present, &absent));
        fs::remove_file(src.join("math")).unwrap();
        assert!(index.semantic_module_paths(&present, &absent));
        index.roots.insert(
            key(&path_to_uri(&src).unwrap()),
            Root {
                path: src.clone(),
                generation: 2,
            },
        );
        assert!(!index.semantic_module_paths(&present, &absent));
        index.roots.remove(&key(&path_to_uri(&src).unwrap()));
        index.truncated = true;
        assert!(!index.semantic_module_paths(&present, &absent));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    #[test]
    fn go_package_inventory_accepts_only_one_fresh_exact_closed_member() {
        let dir = std::env::temp_dir().join(format!(
            "rx-lsp-go-package-inventory-{}",
            std::process::id()
        ));
        fs::create_dir(&dir).unwrap();
        let dir = fs::canonicalize(dir).unwrap();
        let root = key(&path_to_uri(&dir).unwrap());
        let mut index = Index::default();
        index.roots.insert(
            root.clone(),
            Root {
                path: dir.clone(),
                generation: 1,
            },
        );
        let caller_path = dir.join("caller.go");
        let target_path = dir.join("target.go");
        fs::write(&caller_path, "package p\nfunc main(){take(1)}").unwrap();
        fs::write(&target_path, "package p\nfunc take(a,b int){}").unwrap();
        let caller = Source::read(&caller_path).unwrap();
        let target = Source::read(&target_path).unwrap();
        index.put(&caller);
        index.insert(target.key.clone(), Entry::new(&target));
        let mut inventory = index.semantic_go_package_inventory(&caller.key).unwrap();
        assert_eq!(inventory.closed_key(), Some(target.key.as_str()));
        assert_eq!(
            index
                .semantic_closed_go_source(&mut inventory)
                .unwrap()
                .text,
            target.text
        );
        assert!(index.semantic_closed_go_source(&mut inventory).is_none());
        // Same-length content changes invalidate the indexed stamp until
        // the ordinary watcher/refresh updates it.
        fs::write(&target_path, "package p\nfunc take(a,b any){}").unwrap();
        let mut stale = index.semantic_go_package_inventory(&caller.key).unwrap();
        assert!(index.semantic_closed_go_source(&mut stale).is_none());
        assert!(index.semantic_closed_go_source(&mut stale).is_none());
        index.refresh(&target.uri, false);
        let mut fresh = index.semantic_go_package_inventory(&caller.key).unwrap();
        assert!(index.semantic_closed_go_source(&mut fresh).is_some());
        let extra_path = dir.join("extra.go");
        fs::write(&extra_path, "package p\nfunc extra(){}").unwrap();
        let extra = Source::read(&extra_path).unwrap();
        index.insert(extra.key.clone(), Entry::new(&extra));
        assert!(index.semantic_go_package_inventory(&caller.key).is_none());
        fs::remove_file(extra_path).unwrap();
        index.refresh(&extra.uri, false);
        let mut seal = index.semantic_go_package_inventory(&caller.key).unwrap();
        let mut same_stamp_fixture = index.semantic_go_package_inventory(&caller.key).unwrap();
        fs::write(dir.join("note.md"), "ordinary fixture").unwrap();
        assert!(index.semantic_closed_go_source(&mut seal).is_none());
        // Model a coarse filesystem timestamp independently of the
        // granularity of the real test machine: the directory membership
        // still differs, so equal timestamps alone cannot establish it.
        same_stamp_fixture.directory_stamp = index
            .semantic_go_package_inventory(&caller.key)
            .unwrap()
            .directory_stamp;
        assert!(index
            .semantic_closed_go_source(&mut same_stamp_fixture)
            .is_none());
        // Rebuilding after the ordinary directory update yields usable
        // evidence again; a subsequent removal needs another fresh proof.
        let mut current = index.semantic_go_package_inventory(&caller.key).unwrap();
        assert!(index.semantic_closed_go_source(&mut current).is_some());
        let mut removed = index.semantic_go_package_inventory(&caller.key).unwrap();
        fs::remove_file(dir.join("note.md")).unwrap();
        assert!(index.semantic_closed_go_source(&mut removed).is_none());
        let mut renewed = index.semantic_go_package_inventory(&caller.key).unwrap();
        assert!(index.semantic_closed_go_source(&mut renewed).is_some());
        index.put(&target);
        let live = index.semantic_go_package_inventory(&caller.key).unwrap();
        assert_eq!(live.keys(), &[caller.key.clone(), target.key.clone()]);
        assert_eq!(live.closed_key(), None);
        fs::create_dir(dir.join("subdir")).unwrap();
        fs::write(dir.join("README.md"), "fixture").unwrap();
        assert!(index.semantic_go_package_inventory(&caller.key).is_some());
        let test = dir.join("helper_test.go");
        fs::write(&test, "package p").unwrap();
        assert!(index.semantic_go_package_inventory(&caller.key).is_none());
        fs::remove_file(test).unwrap();
        let foreign = dir.join("native.c");
        fs::write(&foreign, "/* fixture */").unwrap();
        assert!(index.semantic_go_package_inventory(&caller.key).is_none());
        fs::remove_file(foreign).unwrap();
        fs::write(dir.join("unknown.go"), "package p").unwrap();
        assert!(index.semantic_go_package_inventory(&caller.key).is_none());
        fs::remove_file(dir.join("unknown.go")).unwrap();
        assert!(index.semantic_go_package_inventory(&caller.key).is_some());
        for i in 0..128 {
            fs::write(dir.join(format!("note{i}.txt")), "").unwrap();
        }
        assert!(index.semantic_go_package_inventory(&caller.key).is_none());
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    #[test]
    fn semantic_manifest_reads_only_fresh_bounded_ordinary_registered_root_file() {
        use std::os::unix::fs::symlink;
        let dir =
            std::env::temp_dir().join(format!("rx-lsp-semantic-manifest-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let dir = fs::canonicalize(dir).unwrap();
        let root = key(&path_to_uri(&dir).unwrap());
        let mut index = Index::default();
        index.roots.insert(
            root.clone(),
            Root {
                path: dir.clone(),
                generation: 1,
            },
        );
        let manifest = dir.join("Cargo.toml");
        assert_eq!(index.semantic_manifest(&root), Some(None));
        let valid = "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
        fs::write(&manifest, valid).unwrap();
        assert_eq!(index.semantic_manifest(&root), Some(Some(valid.into())));
        fs::write(&manifest, "[workspace]\n").unwrap();
        assert_eq!(
            index.semantic_manifest(&root),
            Some(Some("[workspace]\n".into()))
        );
        fs::write(&manifest, vec![b'x'; 64 * 1024 + 1]).unwrap();
        assert_eq!(index.semantic_manifest(&root), None);
        fs::write(&manifest, [0xff]).unwrap();
        assert_eq!(index.semantic_manifest(&root), None);
        fs::write(&manifest, valid).unwrap();
        fs::hard_link(&manifest, dir.join("alias.toml")).unwrap();
        assert_eq!(index.semantic_manifest(&root), None);
        fs::remove_file(dir.join("alias.toml")).unwrap();
        fs::remove_file(&manifest).unwrap();
        fs::write(dir.join("decoy.toml"), valid).unwrap();
        symlink(dir.join("decoy.toml"), &manifest).unwrap();
        assert_eq!(index.semantic_manifest(&root), None);
        fs::remove_file(&manifest).unwrap();
        assert_eq!(index.semantic_manifest(&root), Some(None));
        assert_eq!(index.semantic_manifest("file:///not-registered"), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    #[test]
    fn closed_semantic_source_requires_current_index_and_byte_budget() {
        let dir =
            std::env::temp_dir().join(format!("rx-lsp-semantic-closed-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let dir = fs::canonicalize(&dir).unwrap();
        let root = key(&path_to_uri(&dir).unwrap());
        let src = dir.join("src");
        fs::create_dir(&src).unwrap();
        let leaf = src.join("math.rs");
        let initial = "pub fn take(n:bool){}";
        fs::write(&leaf, initial).unwrap();
        let source = Source::read(&leaf).unwrap();
        let mut index = Index::default();
        index.roots.insert(
            root.clone(),
            Root {
                path: dir.clone(),
                generation: 1,
            },
        );
        let k = source.key.clone();
        index.insert(k.clone(), Entry::new(&source));
        let mut bytes = 256 * 1024;
        assert!(index.semantic_closed_candidate(&root, &k));
        let fresh = index
            .read_semantic_indexed_rust(&root, &k, &mut bytes)
            .unwrap();
        assert_eq!(fresh.text.as_str(), initial);
        assert_eq!(bytes, 256 * 1024 - initial.len());
        let mut small = initial.len() - 1;
        assert!(index
            .read_semantic_indexed_rust(&root, &k, &mut small)
            .is_none());
        assert_eq!(small, initial.len() - 1);
        // A same-length ordinary edit also invalidates the current stamp.
        let changed = "pub fn take(n:char){}";
        assert_eq!(initial.len(), changed.len());
        fs::write(&leaf, changed).unwrap();
        let before = bytes;
        assert!(index
            .read_semantic_indexed_rust(&root, &k, &mut bytes)
            .is_none());
        assert_eq!(bytes, before - changed.len());
        index.refresh(&source.uri, false);
        assert_eq!(
            index
                .read_semantic_indexed_rust(&root, &k, &mut bytes)
                .unwrap()
                .text
                .as_str(),
            changed
        );
        index.put(&source);
        assert!(!index.semantic_closed_candidate(&root, &k));
        assert!(index
            .read_semantic_indexed_rust(&root, &k, &mut bytes)
            .is_none());
        index.refresh(&source.uri, true);
        assert!(index.semantic_closed_candidate(&root, &k));
        let main = src.join("main.rs");
        fs::write(&main, "fn main() {}").unwrap();
        let main_source = Source::read(&main).unwrap();
        index.insert(main_source.key.clone(), Entry::new(&main_source));
        assert_eq!(
            index
                .read_semantic_indexed_rust(&root, &main_source.key, &mut bytes)
                .unwrap()
                .text,
            main_source.text
        );
        assert!(index
            .read_semantic_indexed_rust("file:///not-registered", &k, &mut bytes)
            .is_none());
        fs::remove_file(&leaf).unwrap();
        assert!(index
            .read_semantic_indexed_rust(&root, &k, &mut bytes)
            .is_none());
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    #[test]
    fn explicit_member_manifest_allowlist_is_bounded_and_root_contained() {
        let dir =
            std::env::temp_dir().join(format!("rx-lsp-semantic-members-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let dir = fs::canonicalize(dir).unwrap();
        let root = key(&path_to_uri(&dir).unwrap());
        let mut index = Index::default();
        index.roots.insert(
            root.clone(),
            Root {
                path: dir.clone(),
                generation: 1,
            },
        );
        let app = dir.join("app");
        let math = dir.join("math");
        fs::create_dir_all(&app).unwrap();
        fs::create_dir_all(&math).unwrap();
        let app_text = "[package]\nname=\"app\"\nversion=\"0.1.0\"\nedition=\"2021\"\n";
        let math_text = "[package]\nname=\"math\"\nversion=\"0.1.0\"\nedition=\"2021\"\n";
        fs::write(app.join("Cargo.toml"), app_text).unwrap();
        fs::write(math.join("Cargo.toml"), math_text).unwrap();
        let app_key = key(&path_to_uri(&app).unwrap());
        let math_key = key(&path_to_uri(&math).unwrap());
        assert_eq!(
            index.semantic_member_manifests(&root, &[app_key.clone(), math_key.clone()]),
            Some(vec![
                (app_key.clone(), app_text.into()),
                (math_key.clone(), math_text.into())
            ])
        );
        assert!(index
            .semantic_member_manifests(&root, &[app_key.clone(), app_key.clone()])
            .is_none());
        assert!(index
            .semantic_member_manifests(&root, &[app_key.clone(), format!("{root}/APP")])
            .is_none());
        assert!(index
            .semantic_member_manifests(&root, std::slice::from_ref(&root))
            .is_none());
        assert!(index
            .semantic_member_manifests(&root, &["file:///not-registered/member".into()])
            .is_none());
        assert!(index
            .semantic_member_manifests(&root, &[format!("{root}/missing")])
            .is_none());
        assert!(index
            .semantic_member_manifests(&root, &[format!("{root}/a/b/c/d/e")])
            .is_none());
        let nested = dir.join("crates/nested");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("Cargo.toml"), math_text).unwrap();
        let nested_key = key(&path_to_uri(&nested).unwrap());
        assert_eq!(
            index.semantic_member_manifests(&root, std::slice::from_ref(&nested_key)),
            Some(vec![(nested_key.clone(), math_text.into())])
        );
        // Intermediate configuration is metadata-only and must be absent.
        let middle = dir.join("crates");
        fs::write(middle.join("Cargo.toml"), "[package]\nname=\"fixture\"\n").unwrap();
        assert!(index
            .semantic_member_manifests(&root, std::slice::from_ref(&nested_key))
            .is_none());
        fs::remove_file(middle.join("Cargo.toml")).unwrap();
        fs::create_dir(middle.join(".cargo")).unwrap();
        assert!(index
            .semantic_member_manifests(&root, std::slice::from_ref(&nested_key))
            .is_none());
        fs::remove_dir(middle.join(".cargo")).unwrap();
        assert!(index
            .semantic_member_manifests(&root, std::slice::from_ref(&nested_key))
            .is_some());
        // Even if an existing path has no manifest, overlapping ancestor
        // member declarations cannot establish disjoint member identities.
        assert!(index
            .semantic_member_manifests(&root, &[key(&path_to_uri(&middle).unwrap()), nested_key])
            .is_none());
        assert!(index
            .semantic_member_manifests(
                &root,
                &(0..9)
                    .map(|i| format!("{root}/member{i}"))
                    .collect::<Vec<_>>()
            )
            .is_none());
        fs::write(math.join("Cargo.toml"), vec![b'x'; 64 * 1024 + 1]).unwrap();
        assert!(index
            .semantic_member_manifests(&root, &[app_key, math_key])
            .is_none());
        fs::remove_dir_all(dir).unwrap();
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
