//! The official runtime package format is a small, bounded JSON file table,
//! not an archive extractor. Every installed file is a predeclared source or
//! resource. This module never fetches or executes plugin code.
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use ring::digest::{Context, SHA256};
use serde::Deserialize;
use serde::de::{Deserializer, SeqAccess, Visitor};

use super::manifest::{self, Manifest, RuntimeKind};

pub(super) const MARKER: &str = "rustcode-official.json";
pub(super) const MAX_RECEIPT: u64 = 512 * 1024;
pub(super) const MAX_PAYLOAD: u64 = 24 * 1024 * 1024;
const MAX_FILES: usize = 256;
// Existing manual Rhai installer permits 500 entries including the receipt.
const MAX_ENTRIES: usize = 499;
const MAX_TOTAL: u64 = 16 * 1024 * 1024;
const MAX_DEPTH: usize = 8;
const MAX_PATH: usize = 240;
const MAX_SEGMENT: usize = 96;
const MAX_MANIFEST: u64 = 256 * 1024;

type Result<T> = std::result::Result<T, String>;

fn invalid() -> String {
    "Invalid official plugin bundle".into()
}

fn io_error(err: std::io::Error) -> String {
    err.to_string()
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FileEntry {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Receipt {
    pub id: String,
    pub version: String,
    pub core_version: String,
    pub release_tag: String,
    pub files: Vec<FileEntry>,
}

#[derive(Debug)]
pub(super) struct Bundle {
    pub receipt: Receipt,
    /// Authenticate/retain the exact published receipt, not reserialized JSON.
    pub receipt_bytes: Vec<u8>,
    pub files: BTreeMap<String, Vec<u8>>,
}

// The receipt and payload have independent byte caps. Also bound the file
// table while deserializing; a long array of tiny invalid rows must not cause
// a much larger allocation before its entry count is checked.
fn limited_list<'de, D, T>(d: D) -> std::result::Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct Limited<T>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>> Visitor<'de> for Limited<T> {
        type Value = Vec<T>;
        fn expecting(&self, fmt: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(fmt, "at most {MAX_FILES} files")
        }
        fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> std::result::Result<Vec<T>, S::Error> {
            let mut files = Vec::new();
            while let Some(file) = seq.next_element()? {
                if files.len() == MAX_FILES {
                    return Err(serde::de::Error::custom("too many files"));
                }
                files.push(file);
            }
            Ok(files)
        }
    }
    d.deserialize_seq(Limited(std::marker::PhantomData))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReceiptDocument {
    schema: u8,
    id: String,
    version: String,
    core_version: String,
    release_tag: String,
    #[serde(deserialize_with = "limited_list")]
    files: Vec<FileEntry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PayloadFile<'a> {
    path: &'a str,
    data: &'a str,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PayloadDocument<'a> {
    schema: u8,
    #[serde(borrow, deserialize_with = "limited_list")]
    files: Vec<PayloadFile<'a>>,
}

fn version(text: &str) -> Option<[u16; 3]> {
    let mut parts = text.split('.');
    let mut out = [0; 3];
    for field in &mut out {
        let part = parts.next()?;
        if part.is_empty()
            || part.len() > 5
            || !part.bytes().all(|b| b.is_ascii_digit())
            || (part.len() > 1 && part.starts_with('0'))
        {
            return None;
        }
        *field = part.parse().ok()?;
    }
    parts.next().is_none().then_some(out)
}

fn from_hex(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64
        || !hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    let mut out = [0; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

fn reserved(segment: &str) -> bool {
    let name = segment
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(name.as_str(), "con" | "prn" | "aux" | "nul")
        || (name.len() == 4
            && (name.starts_with("com") || name.starts_with("lpt"))
            && name.as_bytes()[3].is_ascii_digit())
}

fn valid_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= MAX_PATH
        && path.split('/').count() <= MAX_DEPTH
        && path.split('/').all(|segment| {
            !segment.is_empty()
                && segment.len() <= MAX_SEGMENT
                && !segment.starts_with('.')
                && !segment.ends_with('.')
                && segment
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
                && !reserved(segment)
                && !segment.eq_ignore_ascii_case(MARKER)
                && !segment.eq_ignore_ascii_case("__pycache__")
        })
}

fn extension(path: &str) -> &str {
    path.rsplit('/')
        .next()
        .unwrap_or_default()
        .rsplit_once('.')
        .map_or("", |(_, ext)| ext)
}

fn text_asset(path: &str) -> bool {
    matches!(
        extension(path),
        "toml"
            | "rhai"
            | "py"
            | "js"
            | "mjs"
            | "cjs"
            | "ts"
            | "json"
            | "md"
            | "txt"
            | "yaml"
            | "yml"
            | "css"
            | "html"
            | "svg"
    ) || matches!(
        path.rsplit('/').next(),
        Some("LICENSE" | "NOTICE" | "COPYING" | "README")
    )
}

fn supported_file(path: &str) -> bool {
    text_asset(path)
        || matches!(
            extension(path),
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "ico"
        )
}

/// A package must have a byte-exact, sorted portable file table. Check every
/// intermediate directory name too (SRC/a.py + src/b.py is a collision
/// on common Windows and Mac filesystems).
pub(super) fn parse_receipt(bytes: &[u8]) -> Result<Receipt> {
    if bytes.is_empty() || bytes.len() as u64 > MAX_RECEIPT {
        return Err(invalid());
    }
    let document: ReceiptDocument = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    if document.schema != 1
        || version(&document.version).is_none()
        || version(&document.core_version).is_none()
        || document
            .release_tag
            .strip_prefix('v')
            .and_then(version)
            .is_none()
        || super::official_release::locale(&document.id).is_some()
        || document.files.is_empty()
    {
        return Err(invalid());
    }
    manifest::validate_id(&document.id)?;
    let mut aliases: BTreeMap<String, (&str, bool)> = BTreeMap::new();
    let mut previous: Option<&str> = None;
    let mut total = 0u64;
    let mut main = false;
    for entry in &document.files {
        let path = entry.path.as_str();
        if previous.is_some_and(|p| p >= path)
            || !valid_path(path)
            || !supported_file(path)
            || from_hex(&entry.sha256).is_none()
        {
            return Err(invalid());
        }
        if path == manifest::MANIFEST_FILE {
            if !(1..=MAX_MANIFEST).contains(&entry.size) {
                return Err(invalid());
            }
            main = true;
        }
        total = total.checked_add(entry.size).ok_or_else(invalid)?;
        if total > MAX_TOTAL {
            return Err(invalid());
        }
        // Map actual prefix spelling and node type by lowercase name.
        for (name, is_file) in path
            .match_indices('/')
            .map(|(i, _)| (&path[..i], false))
            .chain([(path, true)])
        {
            match aliases.insert(name.to_ascii_lowercase(), (name, is_file)) {
                None => {}
                Some((old, false)) if old == name && !is_file => {}
                Some(_) => return Err(invalid()),
            }
        }
        if aliases.len() > MAX_ENTRIES {
            return Err(invalid());
        }
        previous = Some(path);
    }
    if !main {
        return Err(invalid());
    }
    Ok(Receipt {
        id: document.id,
        version: document.version,
        core_version: document.core_version,
        release_tag: document.release_tag,
        files: document.files,
    })
}

fn file_matches(entry: &FileEntry, bytes: &[u8]) -> bool {
    bytes.len() as u64 == entry.size
        && from_hex(&entry.sha256)
            .is_some_and(|expected| ring::digest::digest(&SHA256, bytes).as_ref() == expected)
        && (!text_asset(&entry.path) || std::str::from_utf8(bytes).is_ok())
}

fn entry<'a>(receipt: &'a Receipt, path: &str) -> Option<&'a FileEntry> {
    receipt
        .files
        .binary_search_by(|f| f.path.as_str().cmp(path))
        .ok()
        .map(|i| &receipt.files[i])
}

// Manifest::parse sanitizes display strings, including version, so separately
// compare the unsanitized TOML version to the authenticated receipt. Interpreter
// choices apply ONLY to official runtime packages, not local third-party plugins.
fn validate_manifest(receipt: &Receipt, bytes: &[u8]) -> Result<()> {
    if bytes.len() as u64 > MAX_MANIFEST {
        return Err(invalid());
    }
    let text = std::str::from_utf8(bytes).map_err(|_| invalid())?;
    let raw: toml::Value = toml::from_str(text).map_err(|_| invalid())?;
    if raw.get("version").and_then(toml::Value::as_str) != Some(receipt.version.as_str()) {
        return Err(invalid());
    }
    let m = Manifest::parse(text)?;
    if m.id != receipt.id || m.version != receipt.version {
        return Err(invalid());
    }
    for theme in &m.themes {
        theme.build()?;
    }
    for translation in &m.contributes.translations {
        if !entry(receipt, &translation.file).is_some_and(|e| {
            extension(&e.path) == "json" && e.size > 0 && e.size <= crate::i18n::MAX_PACK_BYTES
        }) {
            return Err(invalid());
        }
    }
    match m.runtime {
        RuntimeKind::Rhai => {
            let main = m.main.as_deref().unwrap_or("main.rhai");
            if let Some(file) = entry(receipt, main) {
                if extension(main) != "rhai"
                    || !(1..=manifest::MAX_SCRIPT_BYTES).contains(&file.size)
                {
                    return Err(invalid());
                }
            } else {
                let c = &m.contributes;
                let declarative = !m.themes.is_empty()
                    || !c.snippets.is_empty()
                    || !c.languages.is_empty()
                    || !c.translations.is_empty();
                if m.main.is_some() || !m.commands.is_empty() || !declarative {
                    return Err(invalid());
                }
            }
        }
        RuntimeKind::Process => {
            if m.main.is_some() || m.command.len() != 2 {
                return Err(invalid());
            }
            let (program, script) = (m.command[0].as_str(), m.command[1].as_str());
            let matches = match program {
                "python" | "python3" => extension(script) == "py",
                "node" => matches!(extension(script), "js" | "mjs" | "cjs"),
                _ => false,
            };
            // argv[1] must not be interpreted as an interpreter option.
            if !matches
                || script.starts_with('-')
                || !entry(receipt, script).is_some_and(|file| file.size > 0)
            {
                return Err(invalid());
            }
        }
    }
    Ok(())
}

/// Borrow the large encoded JSON strings and decode each one only after the
/// table, name, and encoded length agree with its receipt entry.
pub(super) fn parse_bundle(receipt_bytes: Vec<u8>, payload: &[u8]) -> Result<Bundle> {
    let receipt = parse_receipt(&receipt_bytes)?;
    if receipt.core_version != env!("CARGO_PKG_VERSION")
        || payload.is_empty()
        || payload.len() as u64 > MAX_PAYLOAD
    {
        return Err(invalid());
    }
    let document: PayloadDocument<'_> = serde_json::from_slice(payload).map_err(|_| invalid())?;
    if document.schema != 1 || document.files.len() != receipt.files.len() {
        return Err(invalid());
    }
    let mut files = BTreeMap::new();
    for (file, expected) in document.files.into_iter().zip(&receipt.files) {
        if file.path != expected.path || file.data.len() as u64 != expected.size.div_ceil(3) * 4 {
            return Err(invalid());
        }
        let bytes = STANDARD.decode(file.data).map_err(|_| invalid())?;
        if !file_matches(expected, &bytes) {
            return Err(invalid());
        }
        files.insert(expected.path.clone(), bytes);
    }
    validate_manifest(
        &receipt,
        files.get(manifest::MANIFEST_FILE).ok_or_else(invalid)?,
    )?;
    Ok(Bundle {
        receipt,
        receipt_bytes,
        files,
    })
}

fn link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    meta.is_symlink()
}

pub(super) fn checked(path: &Path, directory: bool) -> Result<()> {
    let meta = fs::symlink_metadata(path).map_err(io_error)?;
    if link(&meta) || (directory && !meta.is_dir()) || (!directory && !meta.is_file()) {
        return Err(invalid());
    }
    if !crate::update::private_data_member(path) {
        return Err(invalid());
    }
    Ok(())
}

pub(super) fn private_root(dir: &Path) -> Result<()> {
    if !dir.is_absolute() || dir.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(invalid());
    }
    #[cfg(windows)]
    {
        use std::path::Prefix;
        if !matches!(dir.components().next(), Some(Component::Prefix(p))
            if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        {
            return Err(invalid());
        }
    }
    let mut ancestors: Vec<_> = dir.ancestors().skip(1).collect();
    ancestors.reverse();
    // Inspect each component before considering paths beneath it. In
    // particular a reparse point must not cause canonicalization to probe
    // an unrelated or network location.
    for ancestor in &ancestors {
        let meta = fs::symlink_metadata(ancestor).map_err(io_error)?;
        if link(&meta) || !meta.is_dir() {
            return Err(invalid());
        }
    }
    // Volume roots may legitimately allow creation of new folders on Windows.
    // Start ACL checks at the trusted canonical OS profile when inside it, as
    // the existing updater does. Still reject links on EVERY ancestor.
    #[cfg(windows)]
    let first = std::env::home_dir()
        .and_then(|p| p.canonicalize().ok())
        .and_then(|home| {
            ancestors
                .iter()
                .position(|p| p.canonicalize().ok().as_ref() == Some(&home))
        })
        .unwrap_or(0);
    #[cfg(unix)]
    let first = 0;
    for (index, ancestor) in ancestors.into_iter().enumerate() {
        let meta = fs::symlink_metadata(ancestor).map_err(io_error)?;
        if link(&meta)
            || !meta.is_dir()
            || (index >= first && !crate::update::trusted_data_ancestor(ancestor))
        {
            return Err(invalid());
        }
    }
    checked(dir, true)
}

fn open_regular(path: &Path, limit: u64) -> Result<File> {
    checked(path, false)?;
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.custom_flags(0x0020_0000).share_mode(1); // open reparse point, allow only other readers
    }
    let file = opts.open(path).map_err(io_error)?;
    let meta = file.metadata().map_err(io_error)?;
    if link(&meta) || !meta.is_file() || meta.len() > limit {
        return Err(invalid());
    }
    fingerprint(&file)?;
    Ok(file)
}

// Identity and write-time checks are in addition to hashing, not substitutes.
#[derive(PartialEq, Eq)]
struct Fingerprint {
    volume: u64,
    identity: u64,
    bytes: u64,
    stamp: [i64; 4],
}

#[cfg(unix)]
fn fingerprint(file: &File) -> Result<Fingerprint> {
    use std::os::unix::fs::MetadataExt;
    let m = file.metadata().map_err(io_error)?;
    if !m.is_file() || m.nlink() != 1 {
        return Err(invalid());
    }
    Ok(Fingerprint {
        volume: m.dev(),
        identity: m.ino(),
        bytes: m.len(),
        stamp: [m.mtime(), m.mtime_nsec(), m.ctime(), m.ctime_nsec()],
    })
}

#[cfg(windows)]
fn fingerprint(file: &File) -> Result<Fingerprint> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file's handle remains open; info is a writable native struct.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0
        || info.nNumberOfLinks != 1
        || info.dwFileAttributes & (0x400 | 0x10) != 0
    {
        return Err(invalid());
    }
    let combine = |high: u32, low: u32| u64::from(high) << 32 | u64::from(low);
    Ok(Fingerprint {
        volume: u64::from(info.dwVolumeSerialNumber),
        identity: combine(info.nFileIndexHigh, info.nFileIndexLow),
        bytes: combine(info.nFileSizeHigh, info.nFileSizeLow),
        stamp: [
            i64::from(info.ftLastWriteTime.dwHighDateTime),
            i64::from(info.ftLastWriteTime.dwLowDateTime),
            0,
            0,
        ],
    })
}

pub(super) fn read_checked(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let mut file = open_regular(path, limit)?;
    let identity = fingerprint(&file)?;
    let mut bytes = Vec::new();
    (&mut file)
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(io_error)?;
    if bytes.len() as u64 != identity.bytes
        || fingerprint(&file)? != identity
        || fingerprint(&open_regular(path, limit)?)? != identity
    {
        return Err(invalid());
    }
    Ok(bytes)
}

pub(super) fn local_receipt(dir: &Path) -> Result<(Receipt, Vec<u8>)> {
    private_root(dir)?;
    let bytes = read_checked(&dir.join(MARKER), MAX_RECEIPT)?;
    let receipt = parse_receipt(&bytes)?;
    Ok((receipt, bytes))
}

pub(super) fn verify_file(path: &Path, expected: &FileEntry) -> Result<()> {
    let mut file = open_regular(path, expected.size)?;
    let identity = fingerprint(&file)?;
    if identity.bytes != expected.size {
        return Err(invalid());
    }
    let mut digest = Context::new(&SHA256);
    let mut left = expected.size;
    let mut buf = [0u8; 32 * 1024];
    while left > 0 {
        let n = left.min(buf.len() as u64) as usize;
        file.read_exact(&mut buf[..n]).map_err(io_error)?;
        digest.update(&buf[..n]);
        left -= n as u64;
    }
    if file.read(&mut buf[..1]).map_err(io_error)? != 0
        || digest.finish().as_ref() != from_hex(&expected.sha256).ok_or_else(invalid)?
        || fingerprint(&file)? != identity
        || fingerprint(&open_regular(path, expected.size)?)? != identity
    {
        return Err(invalid());
    }
    Ok(())
}

pub(super) fn directories(receipt: &Receipt) -> BTreeSet<&str> {
    receipt
        .files
        .iter()
        .flat_map(|file| file.path.match_indices('/').map(|(i, _)| &file.path[..i]))
        .collect()
}

/// Exact old-tree check. A modified file, unrecorded file/directory, link or
/// receipt is never automatically overwritten even if a developer created it.
pub(super) fn verify_tree(dir: &Path, receipt: &Receipt, raw_receipt: &[u8]) -> Result<()> {
    if parse_receipt(raw_receipt)? != *receipt {
        return Err(invalid());
    }
    private_root(dir)?;
    let mut dirs = directories(receipt);
    let mut files: BTreeMap<&str, &FileEntry> = receipt
        .files
        .iter()
        .map(|entry| (entry.path.as_str(), entry))
        .collect();
    let mut marker_seen = false;
    let mut pending = vec![(dir.to_path_buf(), String::new())];
    while let Some((current, relative)) = pending.pop() {
        checked(&current, true)?;
        for item in fs::read_dir(&current).map_err(io_error)? {
            let item = item.map_err(io_error)?;
            let name = item.file_name();
            let name = name.to_str().ok_or_else(invalid)?;
            let path = item.path();
            let rel = if relative.is_empty() {
                name.to_owned()
            } else {
                format!("{relative}/{name}")
            };
            if rel == MARKER {
                if marker_seen || read_checked(&path, MAX_RECEIPT)? != raw_receipt {
                    return Err(invalid());
                }
                marker_seen = true;
            } else if dirs.remove(rel.as_str()) {
                checked(&path, true)?;
                pending.push((path, rel));
            } else if let Some(entry) = files.remove(rel.as_str()) {
                verify_file(&path, entry)?;
            } else {
                return Err(invalid());
            }
        }
        checked(&current, true)?;
    }
    if !marker_seen || !dirs.is_empty() || !files.is_empty() {
        return Err(invalid());
    }
    let entry = entry(receipt, manifest::MANIFEST_FILE).ok_or_else(invalid)?;
    let text = read_checked(&dir.join(manifest::MANIFEST_FILE), MAX_MANIFEST)?;
    if !file_matches(entry, &text) {
        return Err(invalid());
    }
    validate_manifest(receipt, &text)
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path).map_err(io_error)?;
    file.write_all(bytes).map_err(io_error)?;
    file.sync_all().map_err(io_error)?;
    checked(path, false)
}

/// The caller owns a newly created, private, empty directory on the desired
/// filesystem. Incomplete staging remains isolated and is disposed by caller.
pub(super) fn stage(bundle: &Bundle, destination: &Path) -> Result<()> {
    if parse_receipt(&bundle.receipt_bytes)? != bundle.receipt
        || bundle.receipt.core_version != env!("CARGO_PKG_VERSION")
        || bundle.files.len() != bundle.receipt.files.len()
    {
        return Err(invalid());
    }
    for expected in &bundle.receipt.files {
        if !bundle
            .files
            .get(&expected.path)
            .is_some_and(|file| file_matches(expected, file))
        {
            return Err(invalid());
        }
    }
    validate_manifest(
        &bundle.receipt,
        bundle
            .files
            .get(manifest::MANIFEST_FILE)
            .ok_or_else(invalid)?,
    )?;
    private_root(destination)?;
    if fs::read_dir(destination)
        .map_err(io_error)?
        .next()
        .is_some()
    {
        return Err(invalid());
    }
    for relative in directories(&bundle.receipt) {
        let path: PathBuf = destination.join(relative);
        checked(path.parent().ok_or_else(invalid)?, true)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new()
                .mode(0o700)
                .create(&path)
                .map_err(io_error)?;
        }
        #[cfg(windows)]
        fs::create_dir(&path).map_err(io_error)?;
        checked(&path, true)?;
    }
    for (relative, bytes) in &bundle.files {
        let path = destination.join(relative);
        checked(path.parent().ok_or_else(invalid)?, true)?;
        write_new(&path, bytes)?;
    }
    write_new(&destination.join(MARKER), &bundle.receipt_bytes)?;
    verify_tree(destination, &bundle.receipt, &bundle.receipt_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const RHAI: &str = "id='sample'\nname='Sample'\nversion='1.2.3'\nmain='scripts/main.rhai'\n";

    fn hash(bytes: &[u8]) -> String {
        let digest = ring::digest::digest(&SHA256, bytes);
        use std::fmt::Write as _;
        let mut out = String::with_capacity(64);
        for byte in digest.as_ref() {
            write!(out, "{byte:02x}").unwrap();
        }
        out
    }

    fn fixture(manifest: &str, extra: &[(&str, &[u8])]) -> (Vec<u8>, Vec<u8>) {
        let mut files: BTreeMap<_, _> = extra.iter().copied().collect();
        files.insert(manifest::MANIFEST_FILE, manifest.as_bytes());
        let table: Vec<_> = files
            .iter()
            .map(|(path, bytes)| {
                json!({
                    "path": path, "size": bytes.len(), "sha256": hash(bytes)
                })
            })
            .collect();
        let payload: Vec<_> = files
            .iter()
            .map(|(path, bytes)| {
                json!({
                    "path": path, "data": STANDARD.encode(bytes)
                })
            })
            .collect();
        (
            serde_json::to_vec(&json!({
                "schema":1, "id":"sample", "version":"1.2.3",
                "core_version":env!("CARGO_PKG_VERSION"),"release_tag":"v9.0.1","files":table
            }))
            .unwrap(),
            serde_json::to_vec(&json!({"schema":1,"files":payload})).unwrap(),
        )
    }

    fn bundle() -> Bundle {
        let (r, p) = fixture(
            RHAI,
            &[
                ("scripts/main.rhai", b"fn hello() { 42 }"),
                ("LICENSE", b"license"),
            ],
        );
        parse_bundle(r, &p).unwrap()
    }

    #[test]
    fn canonical_runtime_and_exact_plugin_identity() {
        let b = bundle();
        assert_eq!(b.receipt.version, "1.2.3");
        assert_eq!(b.receipt.release_tag, "v9.0.1");
        let command = "id='sample'\nname='Sample'\nversion='1.2.3'\nruntime='process'\npermissions=['process']\n";
        for (program, path) in [
            ("python", "lib/main.py"),
            ("python3", "main.py"),
            ("node", "main.js"),
            ("node", "main.mjs"),
        ] {
            let text = format!("{command}command=['{program}','{path}']");
            let (r, p) = fixture(&text, &[(path, b"source")]);
            assert!(parse_bundle(r, &p).is_ok());
        }
        for bad in [
            "command=['sh','main.py']",
            "command=['python','-c']",
            "command=['python','-evil.py']",
            "command=['python','main.py','extra']",
            "command=['node','main.py']",
            "command=['/usr/bin/python','main.py']",
            "command=['python','main.py']\nmain='main.py'",
        ] {
            let (r, p) = fixture(
                &format!("{command}{bad}"),
                &[("main.py", b"source"), ("-evil.py", b"source")],
            );
            assert!(parse_bundle(r, &p).is_err(), "{bad}");
        }
        for bad in [
            RHAI.replace("version='1.2.3'", "version=' 1.2.3 '"),
            RHAI.replace("id='sample'", "id='other'"),
            RHAI.replace("scripts/main.rhai", "missing.rhai"),
            format!("{RHAI}[[themes]]\nname='bad'\nbase='nonexistent-theme'"),
        ] {
            let (r, p) = fixture(&bad, &[("scripts/main.rhai", b"source")]);
            assert!(parse_bundle(r, &p).is_err(), "{bad}");
        }
    }

    #[test]
    fn package_file_and_directory_count_fits_manual_install_budget() {
        let names: Vec<_> = (0..249).map(|i| format!("d{i:03}/sample.py")).collect();
        let mut files: Vec<_> = names
            .iter()
            .map(|p| (p.as_str(), b"x".as_slice()))
            .collect();
        let (receipt, _) = fixture(RHAI, &files);
        assert!(parse_receipt(&receipt).is_ok()); // 249 dirs + 249 files + manifest
        files.push(("extra.txt", b"x"));
        let (receipt, _) = fixture(RHAI, &files);
        assert!(parse_receipt(&receipt).is_err());
    }

    #[test]
    fn receipt_rejects_ambiguous_paths_types_and_bad_metadata() {
        for bad in [
            "../source.py",
            "a/../source.py",
            "a//source.py",
            "/source.py",
            "a\\source.py",
            "a:source.py",
            "a/.hidden.py",
            "a./source.py",
            "CON.txt",
            "Nul/main.rhai",
            "COM0/main.rhai",
            "LPT9.txt",
            "invalid.EXE",
            "foo.exe",
            "a/rustcode-official.json",
            "__pycache__/module.py",
            "RustCode-Official.json",
            "a/b/c/d/e/f/g/h/main.py",
            "a/日本語.py",
        ] {
            let (r, _) = fixture(RHAI, &[("scripts/main.rhai", b"fn x() {}"), (bad, b"x")]);
            assert!(parse_receipt(&r).is_err(), "{bad}");
        }
        for paths in [
            ["SRC/main.py", "src/other.py"],
            ["folder/Main.py", "folder/main.py"],
            ["x.py", "x.py/hello.py"],
        ] {
            let (r, _) = fixture(RHAI, &[(paths[0], b"x"), (paths[1], b"x")]);
            assert!(parse_receipt(&r).is_err());
        }
        let b = bundle();
        let original: Value = serde_json::from_slice(&b.receipt_bytes).unwrap();
        for (key, value) in [
            ("id", json!("japanese-language-pack")),
            ("id", json!("aux")),
            ("schema", json!(2)),
            ("version", json!("01.2.3")),
            ("version", json!("1.2.65536")),
            ("release_tag", json!("latest")),
            ("core_version", json!("v1.2.3")),
        ] {
            let mut bad = original.clone();
            bad[key] = value;
            assert!(parse_receipt(&serde_json::to_vec(&bad).unwrap()).is_err());
        }
        for value in [json!("A".repeat(64)), json!("xyz")] {
            let mut bad = original.clone();
            bad["files"][0]["sha256"] = value;
            assert!(parse_receipt(&serde_json::to_vec(&bad).unwrap()).is_err());
        }
        let mut bad = original.clone();
        bad["files"][0]["size"] = json!(MAX_TOTAL + 1);
        assert!(parse_receipt(&serde_json::to_vec(&bad).unwrap()).is_err());
        let mut bad = original.clone();
        bad["files"].as_array_mut().unwrap().reverse();
        assert!(parse_receipt(&serde_json::to_vec(&bad).unwrap()).is_err());
        assert!(parse_receipt(&vec![b' '; MAX_RECEIPT as usize + 1]).is_err());
    }

    #[test]
    fn payload_is_exact_sorted_bound_and_rejects_noncanonical_data() {
        let (r, p) = fixture(RHAI, &[("scripts/main.rhai", b"x"), ("LICENSE", b"y")]);
        let original: Value = serde_json::from_slice(&p).unwrap();
        for data in ["eg==", "eQ=", "eQ--", "eR==", "eA==\n"] {
            let mut bad = original.clone();
            // LICENSE's bytes were 'y'. Reject changed content, malformed
            // padding, alphabet, whitespace and noncanonical trailing bits.
            bad["files"][0]["data"] = json!(data);
            assert!(parse_bundle(r.clone(), &serde_json::to_vec(&bad).unwrap()).is_err());
        }
        let mut bad = original.clone();
        bad["files"][0]["path"] = json!("other.txt");
        assert!(parse_bundle(r.clone(), &serde_json::to_vec(&bad).unwrap()).is_err());
        let mut bad = original.clone();
        bad["files"].as_array_mut().unwrap().pop();
        assert!(parse_bundle(r.clone(), &serde_json::to_vec(&bad).unwrap()).is_err());
        let mut old_core: Value = serde_json::from_slice(&r).unwrap();
        old_core["core_version"] = json!("0.0.0");
        let old_core = serde_json::to_vec(&old_core).unwrap();
        assert!(parse_receipt(&old_core).is_ok());
        assert!(parse_bundle(old_core, &p).is_err());
    }

    #[test]
    fn staged_tree_and_manual_local_receipt_have_the_exact_bytes() {
        #[cfg(windows)]
        let tmp = tempfile::Builder::new()
            .prefix("rustcode-official-bundle-test-")
            .tempdir_in(std::env::home_dir().unwrap())
            .unwrap();
        #[cfg(unix)]
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let dir = root.join("sample");
        fs::create_dir(&dir).unwrap();
        let b = bundle();
        stage(&b, &dir).unwrap();
        let (receipt, raw) = local_receipt(&dir).unwrap();
        assert_eq!(receipt, b.receipt);
        assert_eq!(raw, b.receipt_bytes);
        assert!(verify_tree(&dir, &receipt, &raw).is_ok());
        assert!(stage(&b, &dir).is_err());
        fs::create_dir(dir.join("extra")).unwrap();
        assert!(verify_tree(&dir, &receipt, &raw).is_err());
        fs::remove_dir(dir.join("extra")).unwrap();
        let license = dir.join("LICENSE");
        let outside = root.join("other-copy");
        fs::hard_link(&license, &outside).unwrap();
        assert!(verify_tree(&dir, &receipt, &raw).is_err());
        fs::remove_file(&outside).unwrap();
        assert!(verify_tree(&dir, &receipt, &raw).is_ok());
        fs::write(&license, b"mutated").unwrap();
        assert!(verify_tree(&dir, &receipt, &raw).is_err());
    }
}
