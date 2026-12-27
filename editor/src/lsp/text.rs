//! 位置と URI の変換。LSP は行が 0 始まり・列が UTF-16 単位、アプリは行も列も 1 始まりの文字数。
use std::path::{Path, PathBuf};

use super::Pos;
use crate::document::{UnchangedLineEdges, unchanged_line_edges};

/// 本文の行の切れ目。位置の変換を何度も行うときに 1 回だけ作る。
pub struct LineIndex<'a> {
    text: &'a str,
    /// 各行の先頭のバイト位置。本文が分からないときは空。
    starts: Vec<usize>,
}

impl<'a> LineIndex<'a> {
    pub fn new(text: &'a str) -> Self {
        let mut starts = vec![0];
        starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
        Self { text, starts }
    }

    /// 本文が読めないファイル用。列を UTF-16 の位置のまま使う。
    pub fn unknown() -> Self {
        Self { text: "", starts: Vec::new() }
    }

    pub fn count(&self) -> usize {
        self.starts.len()
    }

    /// 0 始まりの行の内容(改行を除く)。範囲外は空。
    pub fn line(&self, line: usize) -> &'a str {
        let Some(&start) = self.starts.get(line) else { return "" };
        let end = self.starts.get(line + 1).map_or(self.text.len(), |next| next - 1);
        let line = &self.text[start..end];
        line.strip_suffix('\r').unwrap_or(line)
    }

    /// LSP の位置をアプリの位置にする。範囲外は端に丸める。
    pub fn pos(&self, line: u32, utf16: u32) -> Pos {
        let line = line as usize;
        if self.starts.is_empty() {
            return Pos { line: line + 1, col: utf16 as usize + 1 };
        }
        if line >= self.count() {
            let last = self.count() - 1;
            return Pos { line: last + 1, col: self.line(last).chars().count() + 1 };
        }
        Pos { line: line + 1, col: chars_of_utf16(self.line(line), utf16) + 1 }
    }

    /// アプリの位置を LSP の (行, 列) にする。
    pub fn lsp(&self, pos: Pos) -> (u32, u32) {
        let line = pos.line.saturating_sub(1).min(self.count().saturating_sub(1));
        let utf16: usize = self.line(line).chars().take(pos.col.saturating_sub(1)).map(char::len_utf16).sum();
        (line as u32, utf16 as u32)
    }
}

/// 行の中の UTF-16 の位置が何文字目か。サロゲートペアの途中はその文字の手前に丸める。
pub fn chars_of_utf16(line: &str, utf16: u32) -> usize {
    let mut units = 0;
    let mut chars = 0;
    for c in line.chars() {
        units += c.len_utf16() as u32;
        if units > utf16 {
            break;
        }
        chars += 1;
    }
    chars
}

/// 本文の書き換えで行がずれる分を、診断などの位置に反映するための情報(行は 0 始まり)。
pub struct LineShift {
    /// 変わっていない先頭の行数。
    head: usize,
    /// 書き換え前・後の、変わった範囲の終わり。
    old_end: usize,
    new_end: usize,
}

impl LineShift {
    pub fn between(old: &str, new: &str) -> Self {
        let UnchangedLineEdges { old_len, new_len, head, tail } = unchanged_line_edges(old, new);
        Self { head, old_end: old_len - tail, new_end: new_len - tail }
    }

    /// 1 始まりの位置をずらす。
    pub fn apply(&self, pos: Pos) -> Pos {
        let line = pos.line.saturating_sub(1);
        let line = if line < self.head {
            line
        } else if line >= self.old_end {
            line - self.old_end + self.new_end
        } else {
            line.min(self.new_end.saturating_sub(1).max(self.head))
        };
        Pos { line: line + 1, col: pos.col }
    }
}

/// `\\?\` を外し、ドライブ文字を大文字にする。
#[cfg(windows)]
pub fn normalize(path: &Path) -> PathBuf {
    let Some(text) = path.to_str() else { return path.to_path_buf() };
    let text = match text.strip_prefix(r"\\?\UNC\") {
        Some(rest) => format!(r"\\{rest}"),
        None => text.strip_prefix(r"\\?\").unwrap_or(text).to_owned(),
    };
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some(drive), Some(':')) if drive.is_ascii_alphabetic() => {
            PathBuf::from(format!("{}{}", drive.to_ascii_uppercase(), &text[1..]))
        }
        _ => PathBuf::from(text),
    }
}

/// Win32 can normalize trailing dots/spaces, dot segments, and device names
/// differently from the verbatim namespace. Never erase that distinction.
#[cfg(windows)]
fn plain_windows_spelling(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    let Some(text) = path.to_str() else { return false };
    let mut parts = path.components();
    if let Some(Component::Prefix(prefix)) = parts.next()
        && !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_) | Prefix::UNC(_, _) | Prefix::VerbatimUNC(_, _))
    {
        return false;
    }
    // Examine raw segments too: ordinary Path components may remove `.` segments.
    let literal = text.strip_prefix(r"\\?\").unwrap_or(text);
    if text.starts_with(r"\\?\") && literal.contains('/') { return false; }
    literal.split(['\\', '/']).filter(|part| !part.is_empty()).enumerate().all(|(i, part)| {
        if i == 0 && part.len() == 2 && part.as_bytes()[0].is_ascii_alphabetic() && part.ends_with(':') { return true; }
        if part.ends_with(['.', ' ']) || part.contains([':', '"', '<', '>', '|', '?', '*']) { return false; }
        let stem = part.split('.').next().unwrap_or(part).trim_end().to_ascii_uppercase();
        let numbered = |prefix: &str| stem.strip_prefix(prefix).is_some_and(|n| matches!(n, "1"|"2"|"3"|"4"|"5"|"6"|"7"|"8"|"9"|"¹"|"²"|"³"));
        !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") && !numbered("COM") && !numbered("LPT")
    })
}

/// Exact lexical spelling, escaping otherwise lossy Windows UTF-16 units.
#[cfg(windows)]
pub(crate) fn lexical_key(path: &Path) -> String {
    use std::os::windows::ffi::OsStrExt;
    let normalized = if plain_windows_spelling(path) { normalize(path) } else { path.to_path_buf() };
    let mut out = String::new();
    for c in char::decode_utf16(normalized.as_os_str().encode_wide()) {
        match c {
            Ok('\\' | '/') => out.push('/'),
            Ok('%') => out.push_str("%25"),
            Ok(c) => out.push(c),
            Err(e) => out.push_str(&format!("%u{:04X}", e.unpaired_surrogate())),
        }
    }
    out
}

/// Resolve an existing directory entry's stored spelling, not its file ID.
/// Opening a reparse point itself keeps leaf links and sibling hard links distinct.
#[cfg(windows)]
pub(crate) fn entry_spelling(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() || !plain_windows_spelling(path) { return None; }
    use std::path::{Component, Prefix};
    use std::os::windows::{ffi::OsStringExt, fs::{MetadataExt, OpenOptionsExt}, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_NAME_NORMALIZED, GetDriveTypeW, GetFinalPathNameByHandleW, VOLUME_NAME_DOS,
    };
    // A key lookup must not connect to an arbitrary UNC or mapped network drive.
    // Unsupported/nonlocal namespaces retain the exact spelling instead.
    let Component::Prefix(prefix) = path.components().next()? else { return None };
    let (Prefix::Disk(drive) | Prefix::VerbatimDisk(drive)) = prefix.kind() else { return None };
    let root = [u16::from(drive), u16::from(b':'), u16::from(b'\\'), 0];
    // SAFETY: root is a valid terminated drive path. FIXED, REMOVABLE, RAMDISK only.
    if !matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3 | 6) { return None; }
    // Avoid traversing observable parent reparse points (such as junctions to
    // remote storage). Check from drive root outwards, never leaf-first.
    // This is an observational precaution, not race-free authorization.
    let parents: Vec<_> = path.ancestors().skip(1).filter(|p| p.is_absolute()).collect();
    for parent in parents.into_iter().rev() {
        if std::fs::symlink_metadata(parent).ok()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 { return None; }
    }
    let file = std::fs::OpenOptions::new().access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path).ok()?;
    let mut buf = vec![0u16; 512];
    loop {
        // SAFETY: the file keeps the handle alive; buf is writable for its declared length.
        let len = unsafe { GetFinalPathNameByHandleW(file.as_raw_handle(), buf.as_mut_ptr(),
            buf.len() as u32, FILE_NAME_NORMALIZED | VOLUME_NAME_DOS) } as usize;
        if len == 0 || len > 32768 { return None; }
        if len < buf.len() {
            return Some(PathBuf::from(std::ffi::OsString::from_wide(&buf[..len])));
        }
        buf.resize(len + 1, 0);
    }
}

/// A native Explorer spelling can only lose its verbatim prefix when the
/// stored name itself is representable in the ordinary Win32 namespace.
#[cfg(windows)]
pub(crate) fn explorer_entry_spelling(path: &Path) -> Option<PathBuf> {
    let stored = entry_spelling(path)?;
    plain_windows_spelling(&stored).then(|| normalize(&stored))
}

/// Permit an ASCII case alias of the already-open document only when every
/// actual parent directory proves case-insensitive. Never open the requested
/// (plugin-controlled) spelling; case-sensitive/unknown directories fail closed.
#[cfg(windows)]
pub(crate) fn current_document_alias(current: &Path, requested: &Path) -> bool {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_CASE_SENSITIVE_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FileCaseSensitiveInfo, GetFileInformationByHandleEx};
    use std::os::windows::fs::MetadataExt;
    let current_key = lexical_key(current);
    let requested_key = lexical_key(requested);
    if current_key == requested_key { return true; }
    if !current_key.eq_ignore_ascii_case(&requested_key) || !current.is_absolute()
        || !plain_windows_spelling(current) || !plain_windows_spelling(requested) { return false; }
    let Some(actual) = entry_spelling(current) else { return false };
    let parents: Vec<_> = actual.ancestors().skip(1).filter(|parent| parent.is_absolute()).collect();
    if parents.is_empty() { return false; }
    for parent in parents.into_iter().rev() {
        let Ok(dir) = std::fs::OpenOptions::new().access_mode(0x80)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).open(parent) else { return false };
        if !dir.metadata().is_ok_and(|meta| meta.is_dir() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0) { return false; }
        let mut info = FILE_CASE_SENSITIVE_INFO::default();
        // SAFETY: the directory handle and correctly sized mutable buffer remain live.
        let ok = unsafe { GetFileInformationByHandleEx(dir.as_raw_handle(), FileCaseSensitiveInfo,
            (&raw mut info).cast(), std::mem::size_of_val(&info) as u32) };
        if ok == 0 || info.Flags != 0 { return false; }
    }
    true
}

/// Bounded, short-lived *display-only* proof cache. Diagnostic rows retain their
/// original path for any actual Open action; permission checks, write/rename
/// targets, and current_document_alias itself never consult this cache.
#[cfg(windows)]
pub(crate) fn diagnostic_alias(known: &Path, requested: &Path) -> bool {
    use std::{cell::RefCell, collections::HashMap, time::{Duration, Instant}};
    const TTL: Duration = Duration::from_millis(500);
    const WINDOW: Duration = Duration::from_millis(100);
    const MAX_PROBES: usize = 32;
    const MAX_ENTRIES: usize = 1024;
    struct Cache {
        at: Instant,
        probes: usize,
        results: HashMap<(String, String), (Instant, bool)>,
    }
    thread_local! {
        static CACHE: RefCell<Cache> = RefCell::new(Cache {
            at: Instant::now(), probes: 0, results: HashMap::new(),
        });
    }

    let actual = lexical_key(known);
    let alias = lexical_key(requested);
    if actual == alias { return true; }
    if actual.len() > 4096 || alias.len() > 4096 || !actual.eq_ignore_ascii_case(&alias) {
        return false;
    }
    let pair = (actual, alias);
    let now = Instant::now();
    CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some((checked, matches)) = cache.results.get(&pair)
            && now.duration_since(*checked) < TTL
        { return *matches; }
        if now.duration_since(cache.at) >= WINDOW {
            cache.at = now;
            cache.probes = 0;
            cache.results.retain(|_, (checked, _)| now.duration_since(*checked) < TTL);
        }
        // Never issue unbounded filesystem probes in a paint pass. An unchecked
        // or expired candidate is shown separately until a later proof succeeds.
        if cache.probes >= MAX_PROBES || cache.results.len() >= MAX_ENTRIES { return false; }
        cache.probes += 1;
        let matches = current_document_alias(known, requested);
        cache.results.insert(pair, (now, matches));
        matches
    })
}

/// Never assume that a Windows path is case-insensitive. NTFS can have
/// case-sensitive directories, and Rust Unicode folding is not NTFS collation.
/// Cache only exact spellings briefly (never aliases), avoiding repeated file
/// opens in Explorer painting without ever caching a potentially stale merge.
/// Missing/inaccessible entries fall back to their exact lexical spelling.
#[cfg(windows)]
pub fn key(path: &Path) -> String {
    use std::{cell::RefCell, collections::HashSet, time::{Duration, Instant}};
    thread_local! {
        static EXACT: RefCell<(Instant, HashSet<String>)> = RefCell::new((Instant::now(), HashSet::new()));
    }
    let lexical = lexical_key(path);
    if !path.is_absolute() || !plain_windows_spelling(path) { return lexical; }
    let cached = EXACT.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.0.elapsed() >= Duration::from_secs(1) || cache.1.len() >= 4096 {
            cache.0 = Instant::now();
            cache.1.clear();
        }
        cache.1.contains(&lexical)
    });
    if cached { return lexical; }
    let Some(stored) = entry_spelling(path) else { return lexical; };
    let actual = lexical_key(&stored);
    if actual == lexical && lexical.len() <= 4096 {
        EXACT.with(|cache| { cache.borrow_mut().1.insert(lexical.clone()); });
    }
    actual
}

#[cfg(unix)]
pub fn normalize(path: &Path) -> PathBuf {
    path.to_path_buf()
}

#[cfg(unix)]
pub(crate) use crate::platform::vcs_lsp::{path_to_uri, uri_to_path};
#[cfg(unix)]
pub(crate) use crate::platform::vcs_lsp::native_path_key as key;

#[cfg(windows)]
pub fn path_to_uri(path: &Path) -> String {
    let text = normalize(path).to_string_lossy().replace('\\', "/");
    let mut uri = String::from("file://");
    let rest = match text.strip_prefix("//") {
        // UNC はホスト名をそのまま置く。
        Some(unc) => unc,
        None => {
            if !text.starts_with('/') {
                uri.push('/');
            }
            text.as_str()
        }
    };
    for byte in rest.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/:".contains(&byte) {
            uri.push(byte as char);
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

/// file: 以外の URI は None。
#[cfg(windows)]
pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.split(['?', '#']).next().unwrap_or(rest);
    let bytes = rest.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(high), Some(low)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            decoded.push((high * 16 + low) as u8);
            i += 3;
        } else {
            decoded.push(bytes[i]);
            i += 1;
        }
    }
    let decoded = String::from_utf8_lossy(&decoded).into_owned();
    // "localhost" は自分のコンピューター。
    let decoded = match decoded.get(..10) {
        Some(host) if host.eq_ignore_ascii_case("localhost/") => decoded[9..].to_owned(),
        _ => decoded,
    };
    let path = match decoded.strip_prefix('/') {
        Some(local) if local.as_bytes().get(1) == Some(&b':') => local.to_owned(),
        Some(_) => decoded,
        // ホスト名が付いていれば UNC。
        None => format!("//{decoded}"),
    };
    let path = if cfg!(windows) { path.replace('/', "\\") } else { path };
    Some(normalize(Path::new(&path)))
}
