//! The native reader is a decoder, never an installer: it may only list an
//! archive or emit one named file to stdout. All destination names, kinds and
//! permissions come from the release layout below, not from archive metadata.
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ring::digest::{Context, SHA256};
use serde::Deserialize;
use tempfile::NamedTempFile;

use super::archive_release::{ArchiveKind, ArchiveRelease, Failure};
use crate::job::Job;

const MIB: u64 = 1024 * 1024;
const MAX_FILE: u64 = 128 * MIB;
const MAX_TOTAL: u64 = 256 * MIB;
const MAX_LIST: u64 = 64 * 1024;

struct Layout {
    root: String,
    marker: String,
    kind: &'static str,
    executable: String,
    // Includes the complete, case-sensitive archive member names.
    files: BTreeMap<String, u64>,
}

impl Layout {
    fn for_release(version: &str, kind: ArchiveKind) -> Result<Self, Failure> {
        crate::update::identity::parse_version(version).ok_or(Failure::Invalid)?;
        let (root, id, binary, prefix) = match kind {
            ArchiveKind::WindowsZip => (
                format!("RustCode-v{version}-windows-x64"),
                "windows-x64-zip",
                "rustcode.exe",
                "",
            ),
            ArchiveKind::LinuxX64 => (
                format!("RustCode-v{version}-linux-x86_64"),
                "linux-x86_64",
                "rustcode",
                "",
            ),
            ArchiveKind::MacArm64 => (
                "RustCode.app".into(),
                "macos-arm64",
                "Contents/MacOS/rustcode",
                "Contents/Resources/",
            ),
            ArchiveKind::MacX64 => (
                "RustCode.app".into(),
                "macos-x86_64",
                "Contents/MacOS/rustcode",
                "Contents/Resources/",
            ),
        };
        let mut files = BTreeMap::new();
        let mut add = |rel: &str, cap: u64| {
            files.insert(format!("{root}/{rel}"), cap);
        };
        add(binary, MAX_FILE);
        if matches!(kind, ArchiveKind::WindowsZip | ArchiveKind::LinuxX64) {
            add(PAYLOAD_MANIFEST, MAX_MANIFEST);
        }
        let marker = format!("{prefix}rustcode-archive.json");
        add(&marker, 1024);
        add(&format!("{prefix}RELEASE_NOTES.md"), 64 * 1024);
        for rel in [
            "README.md",
            "LICENSE",
            "PLUGINS.md",
            "THIRD-PARTY-NOTICES.txt",
            "docs/plugins-ui.md",
            "docs/plugins-process.md",
        ] {
            add(&format!("{prefix}{rel}"), 16 * MIB);
        }
        for (pack, lang) in [
            ("chinese-simplified", "zh-CN"),
            ("chinese-traditional", "zh-TW"),
            ("french", "fr"),
            ("german", "de"),
            ("japanese", "ja"),
            ("korean", "ko"),
            ("portuguese-brazil", "pt-BR"),
            ("russian", "ru"),
            ("spanish", "es"),
        ] {
            let dir = format!("{prefix}plugins/{pack}-language-pack");
            for name in ["README.md", "plugin.toml", &format!("i18n/{lang}.json")] {
                add(&format!("{dir}/{name}"), 4 * MIB);
            }
        }
        match kind {
            ArchiveKind::WindowsZip => {
                add("rustcode-plugins.sha256", 8 * 1024);
                for rel in [
                    "README.ja.md",
                    "CHANGELOG.md",
                    "docs/i18n-keys.json",
                    "docs/releasing.md",
                    "docs/images/screenshot-en.png",
                    "docs/images/screenshot-ja.png",
                    "sdk/javascript/rustcode.js",
                    "sdk/python/rustcode.py",
                ] {
                    add(rel, 16 * MIB);
                }
                for (sample, ext) in [
                    ("python-todo", "py"),
                    ("python-web-tools", "py"),
                    ("js-json-tools", "js"),
                ] {
                    for name in [
                        "plugin.toml",
                        &format!("main.{ext}"),
                        &format!("rustcode.{ext}"),
                    ] {
                        add(&format!("sdk/examples/{sample}/{name}"), 4 * MIB);
                    }
                }
            }
            ArchiveKind::MacArm64 | ArchiveKind::MacX64 => {
                for rel in [
                    "Contents/Info.plist",
                    "Contents/_CodeSignature/CodeResources",
                    "Contents/Resources/rustcode.icns",
                ] {
                    add(rel, 8 * MIB);
                }
            }
            ArchiveKind::LinuxX64 => {}
        }
        Ok(Self {
            root,
            marker,
            kind: id,
            executable: binary.into(),
            files,
        })
    }

    fn directories(&self) -> BTreeSet<&str> {
        let mut dirs = BTreeSet::new();
        for key in self.files.keys() {
            let mut path = key.as_str();
            while let Some((parent, _)) = path.rsplit_once('/') {
                dirs.insert(parent);
                path = parent;
            }
        }
        dirs
    }

    fn check_listing(&self, names: &[u8], details: &[u8]) -> Result<(), Failure> {
        let dirs = self.directories();

        let mut seen_dirs = BTreeSet::new();
        let mut seen_files = BTreeSet::new();
        let names = std::str::from_utf8(names).map_err(|_| Failure::Invalid)?;
        let mut lines = std::str::from_utf8(details)
            .map_err(|_| Failure::Invalid)?
            .lines();
        for name in names.lines() {
            let info = lines.next().ok_or(Failure::Invalid)?;
            let Some((_, printed)) = info.rsplit_once(' ') else {
                return Err(Failure::Invalid);
            };
            if printed != name || info.contains(" link to ") || info.contains(" -> ") {
                return Err(Failure::Invalid);
            }
            let valid = match info.as_bytes().first() {
                Some(b'-') => self.files.contains_key(name) && seen_files.insert(name),
                Some(b'd') => {
                    let dir = name.strip_suffix('/').unwrap_or(name);
                    dirs.contains(dir) && seen_dirs.insert(dir)
                }
                _ => false,
            };
            if !valid {
                return Err(Failure::Invalid);
            }
        }
        if lines.next().is_some() || seen_files.len() != self.files.len() {
            return Err(Failure::Invalid);
        }
        Ok(())
    }
}

#[cfg(windows)]
fn system_bin() -> Result<PathBuf, Failure> {
    use std::os::windows::ffi::OsStringExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32;
    }
    let mut buf = vec![0u16; 32_768];
    // SAFETY: buf is writable for exactly the supplied number of UTF-16 units.
    let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if len == 0 || len >= buf.len() {
        return Err(Failure::Disk);
    }
    Ok(std::ffi::OsString::from_wide(&buf[..len]).into())
}

fn tool(name: &str) -> Result<Command, Failure> {
    #[cfg(windows)]
    let dir = system_bin()?;
    #[cfg(not(windows))]
    let dir = PathBuf::from("/usr/bin");
    #[cfg(windows)]
    let path = dir.join(format!("{name}.exe"));
    #[cfg(not(windows))]
    let path = dir.join(name);
    if !path.is_file() {
        return Err(Failure::Disk);
    }
    let mut cmd = Command::new(path);
    cmd.env_clear()
        .current_dir(&dir)
        .env("LC_ALL", "C")
        .env("PATH", &dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    cmd.env("SystemRoot", dir.parent().ok_or(Failure::Disk)?);
    Ok(cmd)
}

fn check(stop: &AtomicBool, deadline: Instant) -> Result<(), Failure> {
    if stop.load(Ordering::Relaxed) {
        Err(Failure::Cancelled)
    } else if Instant::now() >= deadline {
        Err(Failure::Invalid)
    } else {
        Ok(())
    }
}

/// Reads at most limit bytes, even when a malformed entry lies about its size.
fn copy_limited(mut src: impl Read, mut dest: impl Write, limit: u64) -> Result<u64, Failure> {
    let mut buf = [0u8; 32 * 1024];
    let mut total = 0;
    loop {
        let n = src.read(&mut buf).map_err(|_| Failure::Disk)?;
        if n == 0 {
            return Ok(total);
        }
        total += n as u64;
        if total > limit {
            return Err(Failure::Invalid);
        }
        dest.write_all(&buf[..n]).map_err(|_| Failure::Disk)?;
    }
}

fn decode(
    cmd: &mut Command,
    dst: impl Write + Send,
    cap: u64,
    stop: &AtomicBool,
    deadline: Instant,
) -> Result<u64, Failure> {
    check(stop, deadline)?;
    let (mut child, job) = Job::spawn(cmd).map_err(|_| Failure::Disk)?;
    let stdout = child.stdout.take().expect("decoder stdout is piped");
    std::thread::scope(|scope| {
        let reader = scope.spawn(move || copy_limited(stdout, dst, cap));
        let status = loop {
            if let Err(err) = check(stop, deadline) {
                break Err(err);
            }
            match job.try_wait(&mut child) {
                Ok(Some(status)) if status.success() => break Ok(()),
                Ok(Some(_)) => break Err(Failure::Invalid),
                Err(_) => break Err(Failure::Disk),
                Ok(None) => std::thread::sleep(Duration::from_millis(15)),
            }
        };
        if status.is_err() {
            job.terminate();
            let _ = job.wait(&mut child);
        }
        let result = reader.join().map_err(|_| Failure::Disk)?;
        status?;
        result
    })
}

// Keep a verified snapshot in the private staging directory; the native reader
// later reopens this name, never the caller's possibly movable archive path.
fn snapshot(
    archive: &Path,
    stage: &Path,
    release: &ArchiveRelease,
    stop: &AtomicBool,
    deadline: Instant,
) -> Result<NamedTempFile, Failure> {
    if !(1..=128 * MIB).contains(&release.size) {
        return Err(Failure::Invalid);
    }
    let mut src = File::open(archive).map_err(|_| Failure::Disk)?;
    let meta = src.metadata().map_err(|_| Failure::Disk)?;
    if !meta.is_file() || meta.len() != release.size {
        return Err(Failure::Invalid);
    }
    let mut dest = tempfile::Builder::new().prefix("archive-snapshot-").tempfile_in(stage).map_err(|_| Failure::Disk)?;
    let mut digest = Context::new(&SHA256);
    let mut buf = [0u8; 32 * 1024];
    let mut left = release.size;
    while left > 0 {
        check(stop, deadline)?;
        let want = left.min(buf.len() as u64) as usize;
        let n = src.read(&mut buf[..want]).map_err(|_| Failure::Disk)?;
        if n == 0 {
            return Err(Failure::Invalid);
        }
        dest.write_all(&buf[..n]).map_err(|_| Failure::Disk)?;
        digest.update(&buf[..n]);
        left -= n as u64;
    }
    if src.read(&mut buf[..1]).map_err(|_| Failure::Disk)? != 0
        || digest.finish().as_ref() != release.sha256
    {
        return Err(Failure::Invalid);
    }
    dest.flush().map_err(|_| Failure::Disk)?;
    Ok(dest)
}

fn tar(verb: &str, archive: &Path) -> Result<Command, Failure> {
    let mut cmd = tool("tar")?;
    #[cfg(target_os = "macos")]
    if verb == "-xOf" {
        // Darwin bsdtar rejects this extraction-only option in listing mode.
        // Listings never write files; extraction still suppresses Mac metadata.
        cmd.arg("--no-mac-metadata");
    }
    cmd.arg("--numeric-owner").arg(verb).arg(archive);
    Ok(cmd)
}

fn check_magic(path: &Path, sig: &[u8], offset: u64) -> Result<(), Failure> {
    use std::io::{Seek, SeekFrom};
    let mut file = File::open(path).map_err(|_| Failure::Disk)?;
    let mut data = [0u8; 8];
    file.seek(SeekFrom::Start(offset))
        .map_err(|_| Failure::Disk)?;
    if file.read_exact(&mut data[..sig.len()]).is_err() || &data[..sig.len()] != sig {
        return Err(Failure::Invalid);
    }
    Ok(())
}

// The native reader still validates/decodes the actual ZIP contents. In addition
// to its listings, check the raw directory (which may normalize a malformed
// name or DOS attributes). The release writers produce simple single-disk ZIPs.
fn check_zip_attributes(path: &Path, layout: &Layout) -> Result<(), Failure> {
    use std::io::{Seek, SeekFrom};
    let mut f = File::open(path).map_err(|_| Failure::Disk)?;
    let size = f.metadata().map_err(|_| Failure::Disk)?.len();
    let mut end = [0; 22];
    if size < 22 {
        return Err(Failure::Invalid);
    }
    f.seek(SeekFrom::End(-22)).map_err(|_| Failure::Disk)?;
    f.read_exact(&mut end).map_err(|_| Failure::Invalid)?;
    let word = |b: &[u8], i: usize| usize::from(u16::from_le_bytes([b[i], b[i + 1]]));
    let dword = |b: &[u8], i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
    let count = word(&end, 10);
    let len = u64::from(dword(&end, 12));
    let pos = u64::from(dword(&end, 16));
    if &end[..8] != b"PK\x05\x06\0\0\0\0"
        || word(&end, 20) != 0
        || count != word(&end, 8)
        || !(1..=256).contains(&count)
        || len > MAX_LIST
        || pos + len != size - 22
    {
        return Err(Failure::Invalid);
    }
    f.seek(SeekFrom::Start(pos)).map_err(|_| Failure::Disk)?;
    let mut buf = vec![0; len as usize];
    f.read_exact(&mut buf).map_err(|_| Failure::Invalid)?;
    let mut records = buf.as_slice();
    let dirs = layout.directories();
    let mut seen = BTreeSet::new();
    let mut regular = 0usize;
    let mut total = 0u64;
    // (local record start, end of compressed bytes, optional data descriptor)
    let mut spans = Vec::with_capacity(count);
    for _ in 0..count {
        let rec = records.get(..46).ok_or(Failure::Invalid)?;
        if &rec[..4] != b"PK\x01\x02" || word(rec, 34) != 0 {
            return Err(Failure::Invalid);
        }
        let attrs = dword(rec, 38);
        let mode = (attrs >> 16) & 0o170000;
        if attrs & (0x40 | 0x400) != 0 || !matches!(mode, 0 | 0o040000 | 0o100000) {
            return Err(Failure::Invalid);
        }
        let name_len = word(rec, 28);
        if !(1..=256).contains(&name_len) {
            return Err(Failure::Invalid);
        }
        let raw = records.get(46..46 + name_len).ok_or(Failure::Invalid)?;
        let name = std::str::from_utf8(raw).map_err(|_| Failure::Invalid)?;
        // Older Windows .NET writers used backslashes. Only the exact known
        // Windows paths are accepted after separator conversion.
        let name = if layout.kind == "windows-x64-zip" {
            name.replace('\\', "/")
        } else {
            name.to_owned()
        };
        let dir = name.ends_with('/') || mode == 0o040000 || attrs & 0x10 != 0;
        let canonical = if dir {
            name.strip_suffix('/').unwrap_or(&name)
        } else {
            &name
        };
        if !seen.insert(canonical.to_owned()) {
            return Err(Failure::Invalid);
        }
        let uncompressed = u64::from(dword(rec, 24));
        if dir {
            if mode == 0o100000 || uncompressed != 0 || !dirs.contains(canonical) {
                return Err(Failure::Invalid);
            }
        } else {
            let cap = layout.files.get(canonical).ok_or(Failure::Invalid)?;
            if !(1..=*cap).contains(&uncompressed) {
                return Err(Failure::Invalid);
            }
            total += uncompressed;
            regular += 1;
        }
        if total > MAX_TOTAL {
            return Err(Failure::Invalid);
        }
        let flags = word(rec, 8);
        let method = word(rec, 10);
        if flags & !0x080e != 0 || !matches!(method, 0 | 8) {
            return Err(Failure::Invalid);
        }
        let start = u64::from(dword(rec, 42));
        if start + 30 > pos {
            return Err(Failure::Invalid);
        }
        f.seek(SeekFrom::Start(start)).map_err(|_| Failure::Disk)?;
        let mut local = [0; 30];
        f.read_exact(&mut local).map_err(|_| Failure::Invalid)?;
        if &local[..4] != b"PK\x03\x04"
            || word(&local, 6) != flags
            || word(&local, 8) != method
            || word(&local, 26) != name_len
        {
            return Err(Failure::Invalid);
        }
        let mut local_name = [0; 256];
        f.read_exact(&mut local_name[..name_len])
            .map_err(|_| Failure::Invalid)?;
        if raw != &local_name[..name_len] {
            return Err(Failure::Invalid);
        }
        let data_end =
            start + 30 + name_len as u64 + word(&local, 28) as u64 + u64::from(dword(rec, 20));
        if data_end > pos {
            return Err(Failure::Invalid);
        }
        let mut descriptor = [0; 12];
        descriptor.copy_from_slice(&rec[16..28]);
        if flags & 8 == 0 && local[14..26] != descriptor {
            return Err(Failure::Invalid);
        }
        spans.push((start, data_end, (flags & 8 != 0).then_some(descriptor)));
        let next = 46 + name_len + word(rec, 30) + word(rec, 32);
        records = records.get(next..).ok_or(Failure::Invalid)?;
    }
    if !records.is_empty() || regular != layout.files.len() {
        return Err(Failure::Invalid);
    }
    // Disallow hidden local entries and overlapping members. Streaming writers
    // may put a 12-byte data descriptor after deflate data (16 with signature).
    spans.sort_unstable_by_key(|x| x.0);
    let mut next = 0;
    for (i, (start, end, descriptor)) in spans.iter().enumerate() {
        if *start != next {
            return Err(Failure::Invalid);
        }
        next = spans.get(i + 1).map_or(pos, |entry| entry.0);
        match descriptor {
            None if *end == next => {}
            Some(expected) if matches!(next.checked_sub(*end), Some(12 | 16)) => {
                let mut buffer = [0; 16];
                let len = (next - end) as usize;
                f.seek(SeekFrom::Start(*end)).map_err(|_| Failure::Disk)?;
                f.read_exact(&mut buffer[..len])
                    .map_err(|_| Failure::Invalid)?;
                if (len == 16 && &buffer[..4] != b"PK\x07\x08")
                    || &buffer[len - 12..len] != expected
                {
                    return Err(Failure::Invalid);
                }
            }
            _ => return Err(Failure::Invalid),
        }
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Marker {
    version: String,
    kind: String,
}

const PAYLOAD_MANIFEST: &str = "rustcode-payload.sha256";
const MAX_MANIFEST: u64 = 16 * 1024;

/// Static package-root-relative allowlist, independent of any on-disk receipt.
pub(super) fn managed_names(kind: ArchiveKind, version: &str) -> Result<BTreeSet<String>, Failure> {
    let layout = Layout::for_release(version, kind)?;
    let prefix = format!("{}/", layout.root);
    layout
        .files
        .keys()
        .map(|key| {
            key.strip_prefix(&prefix)
                .map(str::to_owned)
                .ok_or(Failure::Invalid)
        })
        .collect()
}

#[cfg(target_os = "macos")]
pub(super) fn mac_managed_files(
    kind: ArchiveKind,
    version: &str,
) -> Result<BTreeSet<String>, Failure> {
    if !matches!(kind, ArchiveKind::MacArm64 | ArchiveKind::MacX64) {
        return Err(Failure::Invalid);
    }
    managed_names(kind, version)
}

/// Parse the entire expected set, not merely a collection of valid-looking
/// names. The apply layer can use this for the OLD installed baseline before
/// comparing local files; it must establish that root/ancestors are plain.
pub(super) fn payload_manifest(
    root: &Path,
    kind: ArchiveKind,
    version: &str,
) -> Result<BTreeMap<String, [u8; 32]>, Failure> {
    let layout = Layout::for_release(version, kind)?;
    if !matches!(kind, ArchiveKind::WindowsZip | ArchiveKind::LinuxX64) {
        return Err(Failure::Invalid);
    }
    let path = root.join(PAYLOAD_MANIFEST);
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    // Don't follow a substituted link or block on a substituted FIFO while
    // inspecting the previous on-disk manifest.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let file = opts.open(path).map_err(|_| Failure::Disk)?;
    let meta = file.metadata().map_err(|_| Failure::Disk)?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_MANIFEST {
        return Err(Failure::Invalid);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(Failure::Invalid);
        }
    }
    let mut bytes = Vec::new();
    file.take(MAX_MANIFEST + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Failure::Disk)?;
    parse_payload(&layout, &bytes)
}

fn parse_payload(layout: &Layout, bytes: &[u8]) -> Result<BTreeMap<String, [u8; 32]>, Failure> {
    if bytes.len() as u64 > MAX_MANIFEST || !bytes.ends_with(b"\n") {
        return Err(Failure::Invalid);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| Failure::Invalid)?;
    let mut entries = text.split_terminator('\n');
    let mut result = BTreeMap::new();
    let prefix = format!("{}/", layout.root);
    for key in layout.files.keys() {
        let rel = key.strip_prefix(&prefix).ok_or(Failure::Invalid)?;
        if rel == layout.marker || rel == PAYLOAD_MANIFEST {
            continue;
        }
        let line = entries.next().ok_or(Failure::Invalid)?;
        let (hex, path) = line.split_once("  ").ok_or(Failure::Invalid)?;
        if path != rel {
            return Err(Failure::Invalid);
        }
        let digest = crate::update::identity::lower_hex(hex).ok_or(Failure::Invalid)?;
        result.insert(rel.to_owned(), digest);
    }
    if entries.next().is_some() {
        return Err(Failure::Invalid);
    }
    Ok(result)
}

/// The new tree was created by us in a private staging directory. Bind
/// each manifest entry to the actual bytes before handing it to the updater.
/// At most one 32 KiB buffer is used regardless of executable size.
fn verify_payload(
    root: &Path,
    release: &ArchiveRelease,
    layout: &Layout,
    stop: &AtomicBool,
    deadline: Instant,
) -> Result<(), Failure> {
    if matches!(release.kind, ArchiveKind::MacArm64 | ArchiveKind::MacX64) {
        return Ok(());
    }
    let manifest = payload_manifest(root, release.kind, &release.version)?;
    let mut buf = [0; 32 * 1024];
    for (rel, expected) in &manifest {
        check(stop, deadline)?;
        let key = format!("{}/{rel}", layout.root);
        let cap = *layout.files.get(&key).ok_or(Failure::Invalid)?;
        let mut src = File::open(root.join(rel))
            .map_err(|_| Failure::Disk)?
            .take(cap + 1);
        let mut digest = Context::new(&SHA256);
        let mut size = 0u64;
        loop {
            check(stop, deadline)?;
            let n = src.read(&mut buf).map_err(|_| Failure::Disk)?;
            if n == 0 {
                break;
            }
            size += n as u64;
            if size > cap {
                return Err(Failure::Invalid);
            }
            digest.update(&buf[..n]);
        }
        if size == 0 || digest.finish().as_ref() != expected {
            return Err(Failure::Invalid);
        }
    }
    Ok(())
}

// The private staging parent is 0700, but this known stock tree is moved
// into the original installation path. Never inherit group-write from the
// host umask or archive headers. A stricter umask may still narrow these modes.
pub(super) fn create_stock_dir(path: &Path, recursive: bool) -> std::io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(recursive);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o755);
    }
    builder.create(path)
}

pub(super) fn create_stock_file(path: &Path) -> std::io::Result<File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o644).custom_flags(libc::O_NOFOLLOW);
    }
    options.open(path)
}

/// The caller owns a new, private staging directory on the install volume;
/// partial trees are never installed and are cleaned up by the caller.
pub(super) fn unpack(
    archive: &Path,
    stage: &Path,
    release: &ArchiveRelease,
    stop: &AtomicBool,
) -> Result<PathBuf, Failure> {
    let deadline = Instant::now() + Duration::from_secs(180);
    check(stop, deadline)?;
    let layout = Layout::for_release(&release.version, release.kind)?;
    let stage = std::path::absolute(stage).map_err(|_| Failure::Disk)?;
    let archive = snapshot(archive, &stage, release, stop, deadline)?;
    let archive = if release.kind == ArchiveKind::LinuxX64 {
        // Decompress once, not once per file, and cap the xz dictionary.
        check_magic(archive.path(), b"\xfd7zXZ\0", 0)?;
        let mut file = tempfile::Builder::new().prefix("archive-expanded-").tempfile_in(&stage).map_err(|_| Failure::Disk)?;
        let mut cmd = tool("xz")?;
        cmd.args([
            "--format=xz",
            "--decompress",
            "--stdout",
            "--threads=1",
            "--memlimit-decompress=96MiB",
            "--",
        ])
        .arg(archive.path());
        decode(
            &mut cmd,
            file.as_file_mut(),
            MAX_TOTAL + MIB,
            stop,
            deadline,
        )?;
        check_magic(file.path(), b"ustar", 257)?;
        // All subsequent readers use the bounded decompressed tar snapshot.
        // Release the verified compressed copy now, rather than at scope exit.
        drop(archive);
        file
    } else {
        check_magic(archive.path(), b"PK\x03\x04", 0)?;
        check_zip_attributes(archive.path(), &layout)?;
        archive
    };
    let mut names = Vec::new();
    let mut details = Vec::new();
    decode(
        &mut tar("-tf", archive.path())?,
        &mut names,
        MAX_LIST,
        stop,
        deadline,
    )?;
    decode(
        &mut tar("-tvf", archive.path())?,
        &mut details,
        MAX_LIST,
        stop,
        deadline,
    )?;
    layout.check_listing(&names, &details)?;
    let root = stage.join(&layout.root);
    let exe = root.join(&layout.executable);
    create_stock_dir(&root, false).map_err(|_| Failure::Disk)?;
    #[cfg(unix)]
    let mut executable_file = None;
    let mut left = MAX_TOTAL;
    for (member, cap) in &layout.files {
        let out = stage.join(member);
        create_stock_dir(out.parent().ok_or(Failure::Invalid)?, true).map_err(|_| Failure::Disk)?;
        let mut file = create_stock_file(&out).map_err(|_| Failure::Disk)?;
        let mut cmd = tar("-xOf", archive.path())?;
        cmd.arg("--").arg(member);
        let n = decode(&mut cmd, &mut file, left.min(*cap), stop, deadline)?;
        if n == 0 {
            return Err(Failure::Invalid);
        }
        left -= n;
        file.flush().map_err(|_| Failure::Disk)?;
        #[cfg(unix)]
        if out == exe {
            // Keep the create-new FD for the eventual executable mode change;
            // never chmod a path that could have been substituted meanwhile.
            executable_file = Some(file);
        }
    }
    let bytes = fs::read(root.join(&layout.marker)).map_err(|_| Failure::Disk)?;
    let marker: Marker = serde_json::from_slice(&bytes).map_err(|_| Failure::Invalid)?;
    if marker.version != release.version || marker.kind != layout.kind {
        return Err(Failure::Invalid);
    }
    verify_payload(&root, release, &layout, stop, deadline)?;
    match release.kind {
        ArchiveKind::WindowsZip => {
            use std::io::{Seek, SeekFrom};
            check_magic(&exe, b"MZ", 0)?;
            let mut file = File::open(&exe).map_err(|_| Failure::Disk)?;
            file.seek(SeekFrom::Start(0x3c))
                .map_err(|_| Failure::Disk)?;
            let mut offset = [0; 4];
            file.read_exact(&mut offset).map_err(|_| Failure::Invalid)?;
            let pe = u64::from(u32::from_le_bytes(offset));
            if !(64..=MIB).contains(&pe) {
                return Err(Failure::Invalid);
            }
            check_magic(&exe, b"PE\0\0\x64\x86", pe)?;
            check_magic(&exe, &0x020bu16.to_le_bytes(), pe + 24)?;
        }
        ArchiveKind::LinuxX64 => {
            check_magic(&exe, b"\x7fELF\x02\x01", 0)?;
            check_magic(&exe, &62u16.to_le_bytes(), 18)?;
        }
        ArchiveKind::MacArm64 | ArchiveKind::MacX64 => {
            check_magic(&exe, &[0xcf, 0xfa, 0xed, 0xfe], 0)?;
            let cpu = if release.kind == ArchiveKind::MacArm64 {
                0x0100000cu32
            } else {
                0x01000007u32
            };
            check_magic(&exe, &cpu.to_le_bytes(), 4)?;
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let file = executable_file.ok_or(Failure::Invalid)?;
        let opened = file.metadata().map_err(|_| Failure::Disk)?;
        let named = exe.symlink_metadata().map_err(|_| Failure::Disk)?;
        if !opened.is_file() || !named.is_file()
            || opened.dev() != named.dev() || opened.ino() != named.ino()
            || opened.nlink() != 1 || named.nlink() != 1
        {
            return Err(Failure::Invalid);
        }
        file.set_permissions(fs::Permissions::from_mode(0o755)).map_err(|_| Failure::Disk)?;
    }
    #[cfg(target_os = "macos")]
    {
        let mut cmd = tool("codesign")?;
        cmd.args(["--verify", "--strict"]).arg(&root);
        decode(&mut cmd, std::io::sink(), MAX_LIST, stop, deadline)?;
    }
    check(stop, deadline)?;
    Ok(root)
}

#[cfg(test)]
pub(super) fn fixture_paths(kind: ArchiveKind, version: &str) -> Vec<String> {
    managed_names(kind, version).unwrap().into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listing<'a>(items: impl IntoIterator<Item = (&'a str, char)>) -> (Vec<u8>, Vec<u8>) {
        let mut names = Vec::new();
        let mut details = Vec::new();
        for (name, ty) in items {
            writeln!(names, "{name}").unwrap();
            writeln!(details, "{ty}rw------- 1 0 0 160 Jan 01 00:00 {name}").unwrap();
        }
        (names, details)
    }

    #[test]
    fn permitted_layout_has_exact_files_and_optional_directories() {
        for kind in [
            ArchiveKind::WindowsZip,
            ArchiveKind::LinuxX64,
            ArchiveKind::MacArm64,
            ArchiveKind::MacX64,
        ] {
            let layout = Layout::for_release("1.2.3", kind).unwrap();
            let dir = format!("{}/", layout.root);
            let (names, details) = listing(
                layout
                    .files
                    .keys()
                    .map(|k| (k.as_str(), '-'))
                    .chain([(dir.as_str(), 'd')]),
            );
            assert_eq!(layout.check_listing(&names, &details), Ok(()));
            let file = layout.files.first_key_value().unwrap().0;
            for (extra, ty) in [(file.as_str(), '-'), ("README.old", '-'), ("", 'd')] {
                let (mut n, mut d) = (names.clone(), details.clone());
                let (more_n, more_d) = listing([(extra, ty)]);
                n.extend(more_n);
                d.extend(more_d);
                assert_eq!(layout.check_listing(&n, &d), Err(Failure::Invalid));
            }
            for ty in ['l', 'h', 'c', 'p', 'b'] {
                let (names, details) = listing(
                    layout
                        .files
                        .keys()
                        .map(|k| (k.as_str(), if k == file { ty } else { '-' })),
                );
                assert_eq!(
                    layout.check_listing(&names, &details),
                    Err(Failure::Invalid)
                );
            }
        }
        assert!(Layout::for_release("01.0.0", ArchiveKind::WindowsZip).is_err());
    }

    #[test]
    fn decode_bytes_cannot_exceed_budget() {
        let data = vec![0u8; 64 * 1024];
        assert_eq!(
            copy_limited(data.as_slice(), std::io::sink(), 33_000),
            Err(Failure::Invalid)
        );
        assert_eq!(
            copy_limited(data.as_slice(), std::io::sink(), 65_536),
            Ok(65_536)
        );
    }

    fn make_payload_fixture(layout: &Layout, root: &Path) -> String {
        let mut manifest = String::new();
        use std::fmt::Write as _;
        let prefix = format!("{}/", layout.root);
        for key in layout.files.keys() {
            let rel = key.strip_prefix(&prefix).unwrap();
            if rel == layout.marker || rel == PAYLOAD_MANIFEST {
                continue;
            }
            let digest = ring::digest::digest(&SHA256, &fs::read(root.join(rel)).unwrap());
            for &b in digest.as_ref() {
                write!(manifest, "{b:02x}").unwrap();
            }
            writeln!(manifest, "  {rel}").unwrap();
        }
        manifest
    }

    #[test]
    fn payload_manifest_needs_every_expected_path_in_ordinal_order() {
        let layout = Layout::for_release("1.2.3", ArchiveKind::LinuxX64).unwrap();
        let temp = tempfile::tempdir().unwrap();
        let prefix = format!("{}/", layout.root);
        for key in layout.files.keys() {
            let path = temp.path().join(key.strip_prefix(&prefix).unwrap());
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"fixture").unwrap();
        }
        let manifest = make_payload_fixture(&layout, temp.path());
        let expected = parse_payload(&layout, manifest.as_bytes()).unwrap();
        assert_eq!(expected.len(), layout.files.len() - 2);
        assert!(!expected.contains_key(PAYLOAD_MANIFEST));
        assert!(!expected.contains_key(&layout.marker));
        for bad in [
            manifest.trim_end().to_string(),
            manifest.replace("README.md", "../README.md"),
            manifest.replace("README.md", "ReadMe.md"),
            manifest.replace("\n", "\r\n"),
            manifest.replace("  ", " "),
            format!("{manifest}{}", manifest.lines().next().unwrap()),
            format!("{:0<16385}", ""),
        ] {
            assert!(parse_payload(&layout, bad.as_bytes()).is_err());
        }
    }

    // Exercise the same native list and extract-to-stdout calls against a real
    // ZIP on macOS. The fixture contains inert text, not executable code.
    #[cfg(target_os = "macos")]
    #[test]
    fn native_mac_zip_listing_and_member_read_use_compatible_tar_options() {
        let temp = tempfile::tempdir().unwrap();
        let layout = Layout::for_release("1.2.3", ArchiveKind::MacArm64).unwrap();
        let source = temp.path().join("input");
        for member in layout.files.keys() {
            let path = source.join(member);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, member).unwrap();
        }
        let archive = temp.path().join("fixture.zip");
        let mut zip = tool("zip").unwrap();
        assert!(
            zip.current_dir(&source)
                .args(["-X", "-q", "-r"])
                .arg(&archive)
                .arg(&layout.root)
                .status()
                .unwrap()
                .success()
        );
        check_zip_attributes(&archive, &layout).unwrap();
        let stop = AtomicBool::new(false);
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut names = Vec::new();
        let mut details = Vec::new();
        decode(
            &mut tar("-tf", &archive).unwrap(),
            &mut names,
            MAX_LIST,
            &stop,
            deadline,
        )
        .unwrap();
        decode(
            &mut tar("-tvf", &archive).unwrap(),
            &mut details,
            MAX_LIST,
            &stop,
            deadline,
        )
        .unwrap();
        layout.check_listing(&names, &details).unwrap();
        let member = format!("{}/{}", layout.root, layout.marker);
        let mut cmd = tar("-xOf", &archive).unwrap();
        assert!(cmd.get_args().any(|arg| arg == "--no-mac-metadata"));
        cmd.arg("--").arg(&member);
        let mut bytes = Vec::new();
        decode(&mut cmd, &mut bytes, 1024, &stop, deadline).unwrap();
        assert_eq!(bytes, member.as_bytes());
        // Listing/extract-to-stdout must not create a destination tree.
        assert!(!temp.path().join(&layout.root).exists());
    }

    // Exercise platform tools and actual extraction, without installing or launching
    // anything: the source contains only a small PE/ELF header and text.
    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn native_unpack_keeps_files_separate_and_binds_marker() {
        let temp = tempfile::tempdir().unwrap();
        #[cfg(windows)]
        let (kind, filename) = (ArchiveKind::WindowsZip, "fixture.zip");
        #[cfg(target_os = "linux")]
        let (kind, filename) = (ArchiveKind::LinuxX64, "fixture.tar.xz");
        let layout = Layout::for_release("1.2.3", kind).unwrap();
        let marker = format!("{}/{}", layout.root, layout.marker);
        let binary = format!("{}/{}", layout.root, layout.executable);
        let source = temp.path().join("input");
        fs::create_dir(&source).unwrap();
        for member in layout.files.keys() {
            let path = source.join(member);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            if member == &marker {
                let json = serde_json::json!({"kind":layout.kind,"version":"1.2.3"});
                fs::write(path, json.to_string()).unwrap();
            } else if member == &binary {
                let mut bytes = [0u8; 128];
                match kind {
                    ArchiveKind::WindowsZip => {
                        bytes[..2].copy_from_slice(b"MZ");
                        bytes[0x3c] = 64;
                        bytes[64..70].copy_from_slice(b"PE\0\0\x64\x86");
                        bytes[88..90].copy_from_slice(&0x020bu16.to_le_bytes());
                    }
                    ArchiveKind::LinuxX64 => {
                        bytes[..6].copy_from_slice(b"\x7fELF\x02\x01");
                        bytes[18..20].copy_from_slice(&62u16.to_le_bytes());
                    }
                    _ => unreachable!(),
                }
                fs::write(path, bytes).unwrap();
            } else {
                fs::write(path, member).unwrap();
            }
        }
        let package = source.join(&layout.root);
        let manifest = make_payload_fixture(&layout, &package);
        fs::write(package.join(PAYLOAD_MANIFEST), manifest).unwrap();
        let archive = temp.path().join(filename);
        let mut cmd = tool("tar").unwrap();
        assert!(
            cmd.args(["-a", "-cf"])
                .arg(&archive)
                .arg("-C")
                .arg(&source)
                .arg(&layout.root)
                .status()
                .unwrap()
                .success()
        );
        let bytes = fs::read(&archive).unwrap();
        let release = ArchiveRelease {
            version: "1.2.3".into(),
            size: bytes.len() as u64,
            sha256: ring::digest::digest(&SHA256, &bytes)
                .as_ref()
                .try_into()
                .unwrap(),
            kind,
        };
        let stage = temp.path().join("stage");
        fs::create_dir(&stage).unwrap();
        let (yes, no) = (AtomicBool::new(true), AtomicBool::new(false));
        assert_eq!(
            unpack(&archive, &stage, &release, &yes),
            Err(Failure::Cancelled)
        );
        let root = unpack(&archive, &stage, &release, &no).unwrap();
        assert_eq!(root, stage.join(&layout.root));
        assert_eq!(
            fs::read_to_string(root.join("README.md")).unwrap(),
            format!("{}/README.md", layout.root)
        );
        // The marker and manifest can be syntactically correct while a file
        // differs from the expected payload. Bind the actual bytes.
        fs::write(root.join("README.md"), "changed fixture").unwrap();
        assert_eq!(
            verify_payload(
                &root,
                &release,
                &layout,
                &no,
                Instant::now() + Duration::from_secs(30)
            ),
            Err(Failure::Invalid)
        );
    }
}
