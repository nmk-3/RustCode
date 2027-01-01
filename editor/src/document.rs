use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use encoding_rs::SHIFT_JIS;

use crate::editor::UndoState;
use crate::i18n::t;

#[cfg(target_os = "linux")]
#[path = "document/linux_metadata.rs"]
mod linux_metadata;
#[cfg(windows)]
#[path = "document/windows_save.rs"]
mod windows_save;
#[cfg(windows)]
use windows_save::{RecoveryIdentity, SaveTarget, verify_temp_identity};
#[cfg(windows)]
pub(crate) use windows_save::{ReadIdentity, read_identity as read_file_identity};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Encoding {
    Utf8,
    Utf8Bom,
    ShiftJis,
}

impl Encoding {
    pub fn label(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Utf8Bom => "UTF-8 with BOM",
            Self::ShiftJis => "Shift_JIS",
        }
    }
}

/// 開けないサイズのファイルはワークスペース検索からも除く。
pub(crate) const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;

/// Open without waiting on a Linux FIFO, then validate the actual file descriptor.
/// Following links to ordinary documents is intentional.
pub(crate) fn open_regular(path: &Path) -> io::Result<std::fs::File> {
    if !path.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(file)
}

fn size_error() -> io::Error {
    io::Error::other(t("Files larger than 8 MB cannot be opened").into_owned())
}

fn read_limited(mut input: impl Read, limit: u64, mut cancel: impl FnMut() -> bool) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 16 * 1024];
    loop {
        if cancel() { return Err(io::ErrorKind::Interrupted.into()); }
        let count = (limit - bytes.len() as u64).saturating_add(1).min(chunk.len() as u64) as usize;
        match input.read(&mut chunk[..count]) {
            Ok(0) => return Ok(bytes),
            Ok(n) if bytes.len() as u64 + n as u64 > limit => return Err(size_error()),
            Ok(n) => bytes.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
}

fn same_read_metadata(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    let same = a.is_file() && b.is_file() && a.len() == b.len() && a.modified().ok() == b.modified().ok();
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        same && (a.dev(), a.ino(), a.ctime(), a.ctime_nsec()) == (b.dev(), b.ino(), b.ctime(), b.ctime_nsec())
    }
    #[cfg(not(unix))]
    {
        same
    }
}

type DiskStamp = (SystemTime, u64);

// Capture the stamp alongside the exact bytes, not after decoding. A racing
// writer must not leave a partial snapshot bearing a later version's timestamp.
fn read_document_snapshot(path: &Path) -> io::Result<(Vec<u8>, Option<DiskStamp>)> {
    for _ in 0..3 {
        let mut file = open_regular(path)?;
        let before = file.metadata()?;
        if before.len() > MAX_FILE_BYTES { return Err(size_error()); }
        let stamp = before.modified().ok().map(|time| (time, before.len()));
        #[cfg(windows)]
        let identity = windows_save::read_identity(&file);
        let bytes = read_limited(&mut file, MAX_FILE_BYTES, || false)?;
        let after = file.metadata()?;
        let Ok(current) = open_regular(path) else { continue };
        let Ok(current_metadata) = current.metadata() else { continue };
        #[cfg(windows)]
        if identity.is_some() && (identity != windows_save::read_identity(&file)
            || identity != windows_save::read_identity(&current)) { continue; }
        if after.len() == bytes.len() as u64 && same_read_metadata(&before, &after)
            && same_read_metadata(&after, &current_metadata)
        {
            return Ok((bytes, stamp));
        }
    }
    Err(io::Error::other("File changed while it was being read"))
}

/// Fingerprint a bounded regular file without allocating a second copy of its contents.
pub(crate) fn disk_content_digest(path: &Path) -> io::Result<[u8; 32]> {
    let file = open_regular(path)?;
    if file.metadata()?.len() > MAX_FILE_BYTES { return Err(size_error()); }
    bounded_content_digest(file, MAX_FILE_BYTES)
}

fn bounded_content_digest(mut file: impl Read, limit: u64) -> io::Result<[u8; 32]> {
    let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buffer = [0u8; 16 * 1024];
    let mut total = 0u64;
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => {
                total += n as u64;
                if total > limit { return Err(size_error()); }
                digest.update(&buffer[..n]);
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(digest.finish().as_ref().try_into().expect("SHA-256 has 32 bytes"))
}

#[test]
fn bounded_digest_preserves_document_and_larger_caller_limits() {
    let read = |size| std::io::repeat(42).take(size);
    let larger = 32 * 1024 * 1024;
    assert!(bounded_content_digest(read(MAX_FILE_BYTES), MAX_FILE_BYTES).is_ok());
    assert!(bounded_content_digest(read(MAX_FILE_BYTES + 1), MAX_FILE_BYTES).is_err());
    assert!(bounded_content_digest(read(MAX_FILE_BYTES + 1), larger).is_ok());
    assert!(bounded_content_digest(read(larger), larger).is_ok());
    assert!(bounded_content_digest(read(larger + 1), larger).is_err());
}

pub(crate) fn read_regular(path: &Path, cancel: impl FnMut() -> bool) -> io::Result<Vec<u8>> {
    let file = open_regular(path)?;
    if file.metadata()?.len() > MAX_FILE_BYTES { return Err(size_error()); }
    read_limited(file, MAX_FILE_BYTES, cancel)
}

/// 本文の版。アプリ全体で一意なので、同じ番号なら同じ内容。
fn next_revision() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// A retained buffer whose on-disk copy could not be confirmed. Missing is
/// distinguished from access errors and a non-regular replacement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RecoveryNeeded {
    Missing,
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DiskObservation {
    Present(Option<DiskStamp>),
    Missing,
    Unavailable,
}

const MISSING_SETTLE: Duration = Duration::from_millis(200);

fn observe_disk(path: &Path) -> DiskObservation {
    match path.metadata() {
        Ok(metadata) if metadata.is_file() => DiskObservation::Present(metadata.modified().ok().map(|time| (time, metadata.len()))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => DiskObservation::Missing,
        _ => DiskObservation::Unavailable,
    }
}

/// The original version approved by the editor, or an explicit creation of
/// a missing path. Passing it into the actual replacement prevents a newer
/// outside version from becoming the save transaction's initial baseline.
pub(crate) enum SaveExpectation {
    Existing { physical: PathBuf, digest: [u8; 32] },
    Missing,
}

pub struct Document {
    /// セッション内で一意。egui の Id(カーソルや undo の保存先)に使う。
    pub id: u64,
    pub path: Option<PathBuf>,
    // Physical source of this buffer for LSP disclosure checks; never used to save or rename it.
    pub(crate) lsp_source: Option<PathBuf>,
    pub untitled_name: String,
    /// 改行は常に "\n"。保存時に `crlf` に従って戻す。
    pub text: String,
    saved_text: Arc<String>,
    pub encoding: Encoding,
    pub crlf: bool,
    /// 保存されている文字コードと改行。
    saved_format: Option<(Encoding, bool)>,
    recovery_needed: Option<RecoveryNeeded>,
    missing_since: Option<Instant>,
    /// 利用者が選んだ字下げ (空白か, 幅)。None なら内容から判定する。
    pub indent_override: Option<(bool, usize)>,
    /// 利用者が選んだ言語(色分けとコメントの形)。None なら拡張子から判定する。
    pub language: Option<String>,
    /// 最後に読み書きした時点のディスク上の更新時刻。
    disk_stamp: Option<DiskStamp>,
    // Exact on-disk bytes before decoding or normalizing line endings. Compared only before a save.
    disk_digest: Option<ring::digest::Digest>,
    failed_recoveries: RefCell<Vec<Recovery>>,
    pub undo: UndoState,
    /// 本文が変わるたびに大きくなる(`sync_revision` で更新)。言語サーバーや git の版として使う。
    pub revision: u64,
    /// `revision` を数えたときの本文。
    seen_text: Arc<String>,
    /// Shift_JIS で、書き直すとバイトが変わる行だけを `saved_text` の行番号で持つ。
    original_lines: HashMap<usize, Vec<u8>>,
}

/// 保存時と版の更新時の本文が一致する間は共有する。連続した入力では前回の領域を再利用する。
fn update_snapshot(snapshot: &mut Arc<String>, text: &String, other: &Arc<String>) {
    if text == other.as_ref() {
        snapshot.clone_from(other);
    } else if let Some(buffer) = Arc::get_mut(snapshot) {
        buffer.clone_from(text);
    } else {
        *snapshot = Arc::new(text.clone());
    }
}

/// 先頭・末尾で一致する行の数。末尾は先頭と重複させない。
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct UnchangedLineEdges {
    pub old_len: usize,
    pub new_len: usize,
    pub head: usize,
    pub tail: usize,
}

/// Shift_JIS の元バイトの引き継ぎと LSP 診断の行移動で同じ境界を使う。
pub(crate) fn unchanged_line_edges(old: &str, new: &str) -> UnchangedLineEdges {
    let old = old.split('\n');
    let new = new.split('\n');
    let (old_len, new_len) = (old.clone().count(), new.clone().count());
    let head = old.clone().zip(new.clone()).take_while(|(a, b)| a == b).count();
    let tail = old.rev().zip(new.rev()).take(old_len.min(new_len) - head)
        .take_while(|(a, b)| a == b).count();
    UnchangedLineEdges { old_len, new_len, head, tail }
}

impl Document {
    pub fn untitled(id: u64, number: usize) -> Self {
        Self {
            id,
            path: None,
            lsp_source: None,
            untitled_name: format!("Untitled-{number}"),
            text: String::new(),
            saved_text: Arc::default(),
            encoding: Encoding::Utf8,
            crlf: cfg!(windows),
            saved_format: Some((Encoding::Utf8, cfg!(windows))),
            recovery_needed: None,
            missing_since: None,
            indent_override: None,
            language: None,
            disk_stamp: None,
            disk_digest: None,
            failed_recoveries: RefCell::default(),
            original_lines: HashMap::new(),
            undo: UndoState::default(),
            revision: next_revision(),
            seen_text: Arc::default(),
        }
    }

    pub fn open(id: u64, path: &Path) -> io::Result<Self> {
        // Read the resolved target we record, not a second lookup of the user-facing alias.
        let lsp_source = path.canonicalize().ok();
        let (mut bytes, stamp) = read_document_snapshot(lsp_source.as_deref().unwrap_or(path))?;
        // Keep the digest of the exact disk bytes, even if the buffer is reused below.
        let disk_digest = ring::digest::digest(&ring::digest::SHA256, &bytes);
        let (raw, encoding) = decode(&bytes)
            .ok_or_else(|| io::Error::other(t("Binary files cannot be opened").into_owned()))?;
        let crlf = uses_crlf(&raw);
        let original_lines = match encoding {
            Encoding::ShiftJis => irregular_lines(&bytes),
            _ => HashMap::new(),
        };
        let text = if matches!(encoding, Encoding::Utf8 | Encoding::Utf8Bom) && !raw.contains("\r\n") {
            // The decoder only borrowed valid UTF-8. Reuse the read buffer when no
            // CRLF normalization is needed instead of holding three full copies.
            drop(raw);
            if encoding == Encoding::Utf8Bom {
                bytes.drain(..3);
            }
            let mut text = String::from_utf8(bytes)
                .map_err(|_| io::Error::other(t("Binary files cannot be opened").into_owned()))?;
            text.shrink_to_fit();
            text
        } else {
            let mut text = normalize_lf(raw);
            drop(bytes);
            text.shrink_to_fit();
            text
        };
        let snapshot = Arc::new(text.clone());
        Ok(Self {
            original_lines,
            id,
            path: Some(path.to_path_buf()),
            lsp_source,
            untitled_name: String::new(),
            saved_text: snapshot.clone(),
            seen_text: snapshot,
            undo: UndoState::default(),
            revision: next_revision(),
            text,
            encoding,
            crlf,
            saved_format: Some((encoding, crlf)),
            recovery_needed: None,
            missing_since: None,
            indent_override: None,
            language: None,
            disk_stamp: stamp,
            disk_digest: Some(disk_digest),
            failed_recoveries: RefCell::default(),
        })
    }

    pub(crate) fn begin_undo(&mut self) {
        self.undo.begin(&self.text, &self.seen_text);
    }

    pub(crate) fn matches_disk_digest(&self, digest: &[u8; 32]) -> bool {
        self.disk_digest.as_ref().is_some_and(|stored| stored.as_ref() == digest)
    }

    /// The caller has preflighted the reviewed source and selected files.
    /// This is an unsaved one-step editor edit; never writes to the filesystem.
    pub(crate) fn apply_workspace_edit(&mut self, text: String, time: f64) {
        self.undo.record_external(&self.text, &text, time);
        self.text = text;
        self.sync_revision();
    }

    pub fn is_dirty(&self) -> bool {
        self.recovery_needed.is_some() || self.text != *self.saved_text || Some((self.encoding, self.crlf)) != self.saved_format
    }

    /// 保存に使う改行を変える。ファイルへの反映は次の保存のとき。
    pub fn set_crlf(&mut self, crlf: bool) {
        if self.crlf != crlf {
            self.crlf = crlf;
            // 自動保存が気づけるように、版を進める。
            self.revision = next_revision();
        }
    }

    /// 保存に使う文字コードを変える。ファイルへの反映は次の保存のとき。
    pub fn set_encoding(&mut self, encoding: Encoding) {
        if self.encoding != encoding {
            self.encoding = encoding;
            self.revision = next_revision();
        }
    }

    pub fn display_name(&self) -> Cow<'_, str> {
        match &self.path {
            Some(p) => p.file_name().unwrap_or(p.as_os_str()).to_string_lossy(),
            None => Cow::Borrowed(&self.untitled_name),
        }
    }

    pub fn name(&self) -> String {
        self.display_name().into_owned()
    }

    #[cfg(test)]
    pub fn save_to(&mut self, path: &Path) -> io::Result<()> {
        self.save_to_expected(path, None)
    }

    pub(crate) fn save_to_expected(&mut self, path: &Path, expectation: Option<&SaveExpectation>) -> io::Result<()> {
        let bytes = self.to_bytes()?;
        // Keep the original and the dirty buffer intact if the encoded file could not be reopened.
        if bytes.len() as u64 > MAX_FILE_BYTES {
            return Err(io::Error::new(io::ErrorKind::FileTooLarge,
                t("The encoded document exceeds 8 MiB. Use Save As to export a copy to a new file.").into_owned()));
        }
        write_file_with_expectation(path, &bytes, Some(self.encoding), MAX_FILE_BYTES, Some(&self.failed_recoveries), expectation, create_temp, replace_file)?;
        let digest = ring::digest::digest(&ring::digest::SHA256, &bytes);
        // 保存に失敗したときは元の対応を残す。別の文字コードに変えたら引き継がない。
        if self.encoding != Encoding::ShiftJis {
            self.original_lines.clear();
        } else if !self.original_lines.is_empty() && self.text != *self.saved_text {
            self.original_lines = irregular_lines(&bytes);
        }
        self.path = Some(path.to_path_buf());
        self.lsp_source = path.canonicalize().ok();
        update_snapshot(&mut self.saved_text, &self.text, &self.seen_text);
        self.saved_format = Some((self.encoding, self.crlf));
        self.recovery_needed = None;
        self.missing_since = None;
        self.disk_stamp = disk_stamp(path);
        self.disk_digest = Some(digest);
        Ok(())
    }

    /// Export recovery bytes only to a new destination, without marking the buffer saved.
    pub(crate) fn export_copy(&self, path: &Path) -> io::Result<()> {
        let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let bytes = self.to_bytes()?;
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        tmp.write_all(&bytes)?;
        tmp.as_file().sync_all()?;
        tmp.persist_noclobber(path).map_err(|e| e.error)?;
        Ok(())
    }

    fn to_bytes(&self) -> io::Result<Cow<'_, [u8]>> {
        if self.encoding == Encoding::Utf8 {
            // No transcoding: borrow the buffer for LF, or reuse the converted String allocation.
            return Ok(if self.crlf {
                Cow::Owned(self.text.replace('\n', "\r\n").into_bytes())
            } else {
                Cow::Borrowed(self.text.as_bytes())
            });
        }
        let eol = if self.crlf { "\r\n" } else { "\n" };
        // 元のバイト列は Shift_JIS のもの。文字コードを変えたら使わない。
        if self.original_lines.is_empty() || self.encoding != Encoding::ShiftJis {
            return if self.crlf {
                encode(&self.text.replace('\n', eol), self.encoding)
            } else {
                encode(&self.text, self.encoding)
            }.map(Cow::Owned);
        }
        let preserved = self.preserved_lines();
        let mut bytes = Vec::with_capacity(self.text.len());
        for (i, line) in self.text.split('\n').enumerate() {
            if i != 0 {
                bytes.extend_from_slice(eol.as_bytes());
            }
            if let Some(raw) = preserved.get(&i) {
                bytes.extend_from_slice(raw);
            } else {
                bytes.extend(encode(line, self.encoding)?);
            }
        }
        Ok(Cow::Owned(bytes))
    }

    /// 変更していない行の元のバイト列を、保存後の行番号に対応付ける。
    fn preserved_lines(&self) -> HashMap<usize, &[u8]> {
        let old = self.saved_text.split('\n');
        let new = self.text.split('\n');
        // まず両端を確定する。同じ文字の行の一方だけを編集しても、他方のコードがずれない。
        let UnchangedLineEdges { old_len, new_len, head: prefix, tail: suffix } =
            unchanged_line_edges(&self.saved_text, &self.text);
        let mut kept = HashMap::new();
        let mut middle = HashMap::<&str, (Vec<usize>, Vec<usize>)>::new();
        for (i, line) in old.clone().enumerate() {
            let Some(raw) = self.original_lines.get(&i) else { continue };
            if i < prefix {
                kept.insert(i, raw.as_slice());
            } else if i >= old_len - suffix {
                kept.insert(new_len - (old_len - i), raw.as_slice());
            } else {
                middle.entry(line).or_default();
            }
        }
        if middle.is_empty() {
            return kept;
        }
        // 複数箇所を編集して行が移動したときは、対象の文字列だけを標準コードの行も含めて数える。
        for (i, line) in old.enumerate().take(old_len - suffix).skip(prefix) {
            if let Some((before, _)) = middle.get_mut(line) {
                before.push(i);
            }
        }
        for (i, line) in new.enumerate().take(new_len - suffix).skip(prefix) {
            if let Some((_, after)) = middle.get_mut(line) {
                after.push(i);
            }
        }
        for (before, after) in middle.into_values() {
            for (n, &i) in after.iter().enumerate() {
                // 出現回数が変わった行は、同じ位置に残っているものだけを引き継ぐ。
                let row = if before.len() == after.len() { before[n] } else { i };
                if let Some(raw) = self.original_lines.get(&row)
                    && before.binary_search(&row).is_ok()
                {
                    kept.insert(i, raw.as_slice());
                }
            }
        }
        kept
    }

    /// このエディター以外がファイルを書き換えたか。
    fn changed_on_disk(&self, observed: DiskObservation) -> bool {
        matches!(observed, DiskObservation::Present(Some(now)) if Some(now) != self.disk_stamp)
    }

    /// Leave ordinary redraw/refresh metadata-only. Before overwriting, check raw bytes even if
    /// a copy or sync tool preserved the timestamp and length. Treat unreadable content as a conflict.
    pub fn conflict_before_save(&self) -> bool {
        let Some(path) = self.path.as_deref() else { return false };
        let metadata = match std::fs::metadata(path) {
            Ok(metadata) => metadata,
            Err(error) => return error.kind() != io::ErrorKind::NotFound,
        };
        if self.recovery_needed.is_some() || metadata.modified().ok().map(|time| (time, metadata.len())) != self.disk_stamp {
            return true;
        }
        let Some(expected) = self.disk_digest.as_ref() else { return true };
        !disk_content_digest(path).is_ok_and(|digest| digest.as_slice() == expected.as_ref())
    }

    pub(crate) fn recovery_needed(&self) -> bool {
        self.recovery_needed.is_some()
    }

    pub(crate) fn expected_existing_save(&self, path: &Path) -> io::Result<SaveExpectation> {
        let digest = self.disk_digest.as_ref().ok_or_else(save_changed)?;
        Ok(SaveExpectation::Existing {
            physical: path.canonicalize()?,
            digest: digest.as_ref().try_into().expect("SHA-256 has 32 bytes"),
        })
    }

    pub(crate) fn expected_save(&self, path: &Path) -> io::Result<SaveExpectation> {
        match observe_disk(path) {
            DiskObservation::Missing => Ok(SaveExpectation::Missing),
            DiskObservation::Present(_) => self.expected_existing_save(path),
            DiskObservation::Unavailable => Err(save_changed()),
        }
    }

    /// Probe only when the final tab/window is about to discard this buffer.
    /// Uncertain availability calls for confirmation too, not a claim of
    /// deletion. Unlike ordinary redraw this deliberately checks fresh metadata.
    pub(crate) fn protect_before_close(&mut self) {
        if self.recovery_needed.is_some() { return; }
        let Some(path) = &self.path else { return };
        self.recovery_needed = match observe_disk(path) {
            DiskObservation::Present(_) => None,
            DiskObservation::Missing => Some(RecoveryNeeded::Missing),
            DiskObservation::Unavailable => Some(RecoveryNeeded::Unavailable),
        };
        if self.recovery_needed.is_some() { self.missing_since = None; }
    }

    /// A watcher observation of NotFound may be the gap during an atomic
    /// replacement. Only a second observation after settling commits to
    /// recovery. Failed metadata for other reasons never implies deletion.
    fn observe_availability(&mut self, now: Instant, observed: DiskObservation) {
        if self.recovery_needed.is_some() { return; }
        match observed {
            DiskObservation::Missing => {
                let since = *self.missing_since.get_or_insert(now);
                if now.saturating_duration_since(since) >= MISSING_SETTLE {
                    self.recovery_needed = Some(RecoveryNeeded::Missing);
                    self.missing_since = None;
                }
            }
            _ => self.missing_since = None,
        }
    }

    pub(crate) fn missing_recheck_after(&self, now: Instant) -> Option<Duration> {
        self.missing_since.map(|since| MISSING_SETTLE.saturating_sub(now.saturating_duration_since(since)))
    }

    /// Follow an intentional Explorer rename without inheriting a transient
    /// missing observation for the old path. Confirmed recovery remains.
    pub(crate) fn renamed_path(&mut self, path: PathBuf) {
        self.path = Some(path);
        self.missing_since = None;
    }

    /// 未編集のドキュメントをディスクの内容に更新する。読み直したら true。
    pub fn reload_if_clean(&mut self) -> bool {
        let Some(path) = &self.path else { return false };
        let observed = observe_disk(path);
        let was_recovery = self.recovery_needed();
        self.observe_availability(Instant::now(), observed);
        // Once recovery is required, a new file appearing at the old path
        // cannot silently replace the retained buffer.
        if !was_recovery && self.recovery_needed() { return true; }
        !self.is_dirty() && self.changed_on_disk(observed)
            && self.reload().is_ok()
    }

    /// 未保存の変更があっても、ディスクの内容に置き換える。
    pub fn reload(&mut self) -> io::Result<()> {
        let Some(path) = self.path.clone() else { return Ok(()) };
        let mut new = Self::open(self.id, &path)?;
        // 読み直した内容も undo で戻せるように、履歴は引き継ぐ。版は次の `sync_revision` で進む。
        new.undo = std::mem::take(&mut self.undo);
        new.indent_override = self.indent_override;
        new.language = self.language.take();
        new.revision = self.revision;
        if *new.saved_text != *self.seen_text {
            new.seen_text = std::mem::take(&mut self.seen_text);
        }
        *self = new;
        Ok(())
    }

    /// 本文が前に数えたときから変わっていれば `revision` を進めて true。1 フレームに 1 回呼ぶ。
    pub fn sync_revision(&mut self) -> bool {
        let changed = self.text != *self.seen_text;
        if changed {
            update_snapshot(&mut self.seen_text, &self.text, &self.saved_text);
            self.revision = next_revision();
        }
        changed
    }

    /// ディスク上のファイルが削除されたときに、未保存扱いにする。
    pub fn mark_unsaved(&mut self) {
        self.recovery_needed = Some(RecoveryNeeded::Missing);
        self.missing_since = None;
    }
}

/// Shift_JIS には同じ文字に複数のコードがあり(NEC/IBM の拡張文字など)、書き直すと標準の側に
/// そろってしまう。編集していない行が変わらないように、そういう行の元のバイト列を返す。
fn irregular_lines(bytes: &[u8]) -> HashMap<usize, Vec<u8>> {
    let mut irregular = HashMap::new();
    let mut lines = bytes.split(|&b| b == b'\n').enumerate().peekable();
    while let Some((row, line)) = lines.next() {
        // 末尾の単独の `\r` は改行ではなく本文。
        let line = if lines.peek().is_some() { line.strip_suffix(b"\r").unwrap_or(line) } else { line };
        let (text, _) = SHIFT_JIS.decode_without_bom_handling(line);
        if encode(&text, Encoding::ShiftJis).ok().as_deref() != Some(line) {
            irregular.insert(row, line.to_vec());
        }
    }
    irregular
}

/// 書き込みの途中で失敗(ディスク不足など)しても元の内容が残るように、
/// 同じフォルダーの別ファイルに書いてから入れ替える。
#[cfg(all(test, unix))]
pub(crate) fn write_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_file_with_encoding(path, bytes, None, MAX_FILE_BYTES, None, create_temp, replace_file)
}

/// Text callers that already know the encoded bytes may preserve a matching
/// macOS TextEncoding attribute. Unknown/binary data still uses write_file.
pub(crate) fn write_encoded_file(path: &Path, bytes: &[u8], encoding: Encoding) -> io::Result<()> {
    write_encoded_file_with_content_limit(path, bytes, encoding, MAX_FILE_BYTES)
}

/// The caller's bounded existing-file format read may permit more bytes than
/// an editable Document. Keep that same bound through every save-time digest.
pub(crate) fn write_encoded_file_with_content_limit(
    path: &Path, bytes: &[u8], encoding: Encoding, content_limit: u64,
) -> io::Result<()> {
    write_file_with_encoding(path, bytes, Some(encoding), content_limit, None, create_temp, replace_file)
}

#[cfg(test)]
fn write_file_with(
    requested: &Path,
    bytes: &[u8],
    create: impl FnOnce(&Path) -> io::Result<(PathBuf, std::fs::File)>,
    replace: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    write_file_with_encoding(requested, bytes, None, MAX_FILE_BYTES, None, create, |target, temp, verify, release| {
        verify()?;
        let result = replace(target, temp);
        if result.is_ok() { release(); }
        result
    })
}

fn write_file_with_encoding(
    requested: &Path,
    bytes: &[u8],
    _encoding: Option<Encoding>,
    _content_limit: u64,
    recoveries: Option<&RefCell<Vec<Recovery>>>,
    create: impl FnOnce(&Path) -> io::Result<(PathBuf, std::fs::File)>,
    replace: impl FnOnce(&Path, &Path, &dyn Fn() -> io::Result<()>, &dyn Fn()) -> io::Result<()>,
) -> io::Result<()> {
    write_file_with_expectation(requested, bytes, _encoding, _content_limit, recoveries, None, create, replace)
}

fn save_changed() -> io::Error {
    io::Error::other(t("The file changed during save").into_owned())
}

#[allow(clippy::too_many_arguments)] // Keep the existing save I/O seams and expected version explicit.
fn write_file_with_expectation(
    requested: &Path,
    bytes: &[u8],
    _encoding: Option<Encoding>,
    _content_limit: u64,
    recoveries: Option<&RefCell<Vec<Recovery>>>,
    expectation: Option<&SaveExpectation>,
    create: impl FnOnce(&Path) -> io::Result<(PathBuf, std::fs::File)>,
    replace: impl FnOnce(&Path, &Path, &dyn Fn() -> io::Result<()>, &dyn Fn()) -> io::Result<()>,
) -> io::Result<()> {
    // Resolve an existing symlink to its target. Merely failing to resolve a path does not
    // establish that it is safe to open that path with truncate(true).
    let existing = match requested.canonicalize() {
        Ok(path) => Some(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    match expectation {
        Some(SaveExpectation::Missing) if existing.is_some() => return Err(save_changed()),
        Some(SaveExpectation::Existing { physical, .. }) if existing.as_deref() != Some(physical.as_path()) => return Err(save_changed()),
        _ => {}
    }
    let path = existing.as_deref().unwrap_or(requested);
    #[cfg(unix)]
    let original = existing.as_deref().map(|p| SaveTarget::open(p, _encoding.map(|_| _content_limit))).transpose()?;
    #[cfg(windows)]
    let original = RefCell::new(existing.as_deref().map(|p| SaveTarget::open(p, _content_limit)).transpose()?);
    if let Some(SaveExpectation::Existing { digest, .. }) = expectation {
        #[cfg(unix)]
        {
            let target = original.as_ref().ok_or_else(save_changed)?;
            if target.content_digest.as_ref().map(|(d, _)| d) != Some(digest) { return Err(save_changed()); }
            target.verify(requested, path)?;
        }
        #[cfg(windows)]
        {
            let held = original.borrow();
            let target = held.as_ref().ok_or_else(save_changed)?;
            target.verify(requested, path)?;
            if disk_content_digest(path)? != *digest { return Err(save_changed()); }
            target.verify(requested, path)?;
        }
        #[cfg(not(any(unix, windows)))]
        if disk_content_digest(path)? != *digest { return Err(save_changed()); }
    }
    #[cfg(not(any(unix, windows)))]
    if existing.is_some() && std::fs::metadata(path)?.permissions().readonly() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    #[cfg(target_os = "macos")]
    if let Some(original) = &original {
        original.mac_metadata.validate_text_encoding(_encoding)?;
    }
    let (temp, mut file) = create(path)?;
    #[cfg(target_os = "macos")]
    let mut added_provenance = None;
    let written = (|| {
        #[cfg(unix)]
        if let Some(original) = &original {
            original.check_owner(&file)?;
            #[cfg(target_os = "linux")]
            reject_access_acl(&file)?;
            #[cfg(target_os = "macos")]
            crate::platform::file_metadata::check_access_and_flags(&file)?;
        }
        file.write_all(bytes)?;
        #[cfg(unix)]
        if let Some(original) = &original {
            #[cfg(target_os = "macos")]
            {
                added_provenance = original.mac_metadata.apply_to(&file, _encoding)?;
            }
            #[cfg(target_os = "linux")]
            original.linux_metadata.apply_to(&file)?;
            original.copy_mode(&file)?;
        }
        file.sync_all()
    })();
    if let Err(error) = written {
        #[cfg(any(unix, windows))]
        remove_our_temp(&temp, &file);
        #[cfg(not(any(unix, windows)))]
        let _ = std::fs::remove_file(&temp);
        return Err(error);
    }

    if existing.is_none() {
        // Check the temp name before handing ownership of it to TempPath (including cleanup).
        #[cfg(any(unix, windows))]
        verify_temp_identity(&temp, &file)?;
        #[cfg(windows)]
        let allow_cleanup = windows_save::has_native_temp_identity(&file);
        drop(file);
        // If another writer created the destination meanwhile, it must win.
        let pending = tempfile::TempPath::try_from_path(temp)?;
        #[cfg(windows)]
        let pending = {
            let mut pending = pending;
            // TempPath otherwise automatically unlinks by name on persist failure.
            // Never authorize that cleanup with only a legacy FAT ID.
            pending.disable_cleanup(!allow_cleanup);
            pending
        };
        return pending.persist_noclobber(path).map_err(|e| e.error);
    }
    // Do not fall back to truncating the original, even if replacement fails because another
    // program has the file open. Keep the complete pending copy if the OS did not consume it.
    #[cfg(target_os = "macos")]
    if let Some(original) = &original {
        // Keep both descriptors through the last check. Never publish a recovery
        // copy with uncertain metadata; an actual rename failure still retains it.
        let checked = original.verify_pair(requested, path, &temp, &file, added_provenance.as_deref());
        if let Err(error) = checked {
            remove_our_temp(&temp, &file);
            return Err(error);
        }
    }
    #[cfg(target_os = "linux")]
    if let Some(original) = &original
        && let Err(error) = original.verify_linux_pair(requested, path, &temp, &file)
    {
        remove_our_temp(&temp, &file);
        return Err(error);
    }
    #[cfg(windows)]
    if let Some(original) = original.borrow().as_ref()
        && let Err(error) = verify_temp_identity(&temp, &file).and_then(|()| original.verify(requested, path))
    {
        remove_our_temp(&temp, &file);
        return Err(error);
    }
    // Detach a stable identity before the rename. In particular do not keep a
    // Windows replacement handle open merely to track a failed recovery.
    let recovery_identity = recoveries.and_then(|_| RecoveryIdentity::read(&file).ok());
    #[cfg(not(target_os = "macos"))]
    drop(file);
    // Windows repeats the original descriptor/path check inside its backup callback,
    // immediately before the OS replacement. This narrows but cannot remove the
    // remaining path-based check/replace race (not an atomic compare-and-swap).
    let verify = || {
        #[cfg(windows)]
        if let Some(original) = original.borrow().as_ref() { original.verify(requested, path)?; }
        Ok(())
    };
    // FAT32 (and some Windows filesystems) retain a delete-pending backup name
    // until its last handle closes. Only release the verified original once
    // ReplaceFileW succeeded; on error keep it held through recovery/restore.
    let release = || {
        #[cfg(windows)]
        drop(original.borrow_mut().take());
    };
    replace(path, &temp, &verify, &release).map_err(|error| {
        if temp.is_file() {
            if let (Some(recoveries), Some(identity)) = (recoveries, recovery_identity) {
                let digest = ring::digest::digest(&ring::digest::SHA256, bytes);
                let mut records = recoveries.borrow_mut();
                let new = Recovery { target: path.to_owned(), copy: temp.clone(), identity,
                    digest: digest.as_ref().try_into().expect("SHA-256 has 32 bytes") };
                if let Some(new_file) = new.verified(true) {
                    // Keep the older complete copy; only remove our newly created
                    // identical duplicate. A changed/replaced old copy is never trusted.
                    if let Some((previous, previous_file)) = records.iter()
                        .filter(|old| old.target == new.target && old.digest == new.digest && old.copy != new.copy)
                        .find_map(|old| old.verified(false).map(|file| (old, file)))
                        && verify_recovery_name(&previous.copy, &previous_file)
                        && remove_verified_duplicate(&new.copy, &new_file)
                    {
                        return io::Error::new(error.kind(), format!("{error} → {}", previous.copy.display()));
                    }
                    if records.len() >= 8 { records.remove(0); }
                    records.push(new);
                }
            }
            io::Error::new(error.kind(), format!("{error} → {}", temp.display()))
        } else {
            error
        }
    })
}

#[cfg(unix)]
#[derive(PartialEq, Eq)]
struct RecoveryIdentity {
    dev: u64,
    inode: u64,
    uid: u32,
    gid: u32,
    mode: u32,
}
#[cfg(unix)]
impl RecoveryIdentity {
    fn read(file: &std::fs::File) -> io::Result<Self> {
        use std::os::unix::fs::MetadataExt;
        let m = file.metadata()?;
        if !m.is_file() || m.nlink() != 1 { return Err(io::ErrorKind::InvalidInput.into()); }
        Ok(Self { dev: m.dev(), inode: m.ino(), uid: m.uid(), gid: m.gid(), mode: m.mode() })
    }
}
#[cfg(not(any(unix, windows)))]
#[derive(PartialEq, Eq)]
struct RecoveryIdentity;
#[cfg(not(any(unix, windows)))]
impl RecoveryIdentity {
    fn read(_: &std::fs::File) -> io::Result<Self> { Err(io::ErrorKind::Unsupported.into()) }
}

struct Recovery {
    target: PathBuf,
    copy: PathBuf,
    identity: RecoveryIdentity,
    digest: [u8; 32],
}
impl Recovery {
    /// Reopen the exact ordinary file created by us, with no leaf link traversal.
    /// Missing/modified files simply cause the next complete copy to be retained.
    fn verified(&self, _allow_delete: bool) -> Option<std::fs::File> {
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::{
                FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_DELETE,
            };
            // Hold the prior complete recovery against modification or deletion
            // while the duplicate is removed. The new copy allows handle-delete,
            // but not other writes between content verification and deletion.
            options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .share_mode(FILE_SHARE_READ | if _allow_delete { FILE_SHARE_DELETE } else { 0 });
        }
        let file = options.open(&self.copy).ok()?;
        let before = file.metadata().ok()?;
        #[cfg(windows)]
        let before_id = windows_save::read_identity(&file);
        if RecoveryIdentity::read(&file).ok()? != self.identity
           || bounded_content_digest(&file, MAX_FILE_BYTES).ok()? != self.digest
           || RecoveryIdentity::read(&file).ok()? != self.identity
           || !same_read_metadata(&before, &file.metadata().ok()?)
        { return None; }
        #[cfg(windows)]
        if before_id != windows_save::read_identity(&file) { return None; }
        if !verify_recovery_name(&self.copy, &file) { return None; }
        Some(file)
    }
}

fn verify_recovery_name(path: &Path, file: &std::fs::File) -> bool {
    #[cfg(any(unix, windows))]
    { verify_temp_identity(path, file).is_ok() }
    #[cfg(not(any(unix, windows)))]
    { let _ = (path, file); false }
}

fn remove_verified_duplicate(path: &Path, file: &std::fs::File) -> bool {
    #[cfg(windows)]
    { windows_save::delete_verified_duplicate(path, file).is_ok() }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // Unlink is pathname based on POSIX. Do not add a duplicate cleanup
        // operation in shared writable directories or those not owned by us.
        let Some(parent) = path.parent() else { return false };
        let Ok(meta) = parent.symlink_metadata() else { return false };
        // SAFETY: geteuid has no pointer inputs or side effects.
        if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o022 != 0 {
            return false;
        }
        verify_temp_identity(path, file).is_ok() && std::fs::remove_file(path).is_ok()
    }
    #[cfg(not(any(unix, windows)))]
    { let _ = (path, file); false }
}

/// Linux では名前を入れ替える権限だけでなく、元のファイルを直接書けることも確かめる。
#[cfg(unix)]
struct SaveTarget {
    handle: std::fs::File,
    initial: std::fs::Metadata,
    // Keep the original digest paired with its caller-specific size bound.
    content_digest: Option<([u8; 32], u64)>,
    #[cfg(target_os = "macos")]
    mac_metadata: crate::platform::file_metadata::SaveMetadata,
    #[cfg(target_os = "linux")]
    linux_metadata: linux_metadata::SaveMetadata,
}

#[cfg(unix)]
fn verify_temp_identity(path: &Path, file: &std::fs::File) -> io::Result<()> {
    if SaveTarget::same_file(&path.symlink_metadata()?, &file.metadata()?) {
        Ok(())
    } else {
        Err(SaveTarget::changed_error())
    }
}

#[cfg(any(unix, windows))]
fn remove_our_temp(path: &Path, file: &std::fs::File) {
    #[cfg(windows)]
    if !windows_save::has_native_temp_identity(file) {
        // A legacy or unavailable identity cannot authorize deletion after a
        // pathname race. Keep this recovery instead of falling back to unlink.
        return;
    }
    if verify_temp_identity(path, file).is_ok() {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(unix)]
impl SaveTarget {
    fn open(path: &Path, content_limit: Option<u64>) -> io::Result<Self> {
        let before = path.symlink_metadata()?;
        if !before.is_file() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // 書き込み用に開いて OS のアクセスチェックを通すが、中身は変更しない。
        let mut options = std::fs::OpenOptions::new();
        options.read(content_limit.is_some()).write(true).truncate(false);
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            use std::os::unix::fs::OpenOptionsExt;
            // 先に確認した通常ファイルを開く。途中で別の種類になっていてもリンクをたどらず、待ち続けない。
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        let handle = options.open(path)?;
        let initial = handle.metadata()?;
        if initial.permissions().readonly() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if !Self::same_file(&before, &initial) {
            return Err(Self::changed_error());
        }
        let content_digest = if let Some(limit) = content_limit {
            if initial.len() > limit { return Err(size_error()); }
            Some((bounded_content_digest(&handle, limit)?, limit))
        } else { None };
        #[cfg(target_os = "linux")]
        let linux_metadata = {
            use std::os::unix::fs::MetadataExt;
            // Special mode bits cannot be safely copied onto newly encoded content.
            if initial.mode() & 0o7000 != 0 { return Err(io::ErrorKind::PermissionDenied.into()); }
            reject_access_acl(&handle)?;
            linux_metadata::SaveMetadata::read(&handle)?
        };
        #[cfg(target_os = "macos")]
        let mac_metadata = crate::platform::file_metadata::SaveMetadata::read(&handle)?;
        if !Self::unchanged(&initial, &handle.metadata()?) { return Err(Self::changed_error()); }
        Ok(Self {
            handle, initial, content_digest,
            #[cfg(target_os = "macos")]
            mac_metadata,
            #[cfg(target_os = "linux")]
            linux_metadata,
        })
    }

    fn same_file(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
        use std::os::unix::fs::MetadataExt;
        a.is_file() && b.is_file() && a.dev() == b.dev() && a.ino() == b.ino()
    }

    fn unchanged(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
        use std::os::unix::fs::MetadataExt;
        Self::same_file(a, b)
            && (a.uid(), a.gid(), a.mode(), a.len()) == (b.uid(), b.gid(), b.mode(), b.len())
            && (a.mtime(), a.mtime_nsec(), a.ctime(), a.ctime_nsec()) == (b.mtime(), b.mtime_nsec(), b.ctime(), b.ctime_nsec())
    }

    fn check_owner(&self, replacement: &std::fs::File) -> io::Result<()> {
        use std::os::unix::fs::MetadataExt;
        let new = replacement.metadata()?;
        // 一時ファイルが同じ所有者・グループにならなければ、権限の意味が変わるため置き換えない。
        if (new.uid(), new.gid()) != (self.initial.uid(), self.initial.gid()) {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, t("Cannot preserve file owner or group").into_owned()));
        }
        Ok(())
    }

    fn copy_mode(&self, replacement: &std::fs::File) -> io::Result<()> {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        // 通常の読み書き・実行ビットを引き継ぐ。macOSの拡張属性は別途処理する。
        replacement.set_permissions(std::fs::Permissions::from_mode(self.initial.mode() & 0o777))
    }

    #[cfg(target_os = "macos")]
    fn verify_pair(
        &self, requested: &Path, path: &Path, temp: &Path, replacement: &std::fs::File, added_provenance: Option<&[u8]>,
    ) -> io::Result<()> {
        use std::os::unix::fs::MetadataExt;
        let before = replacement.metadata()?;
        // Read the potentially expensive attribute snapshots first. Check path
        // identity and both descriptors' current timestamps after those reads.
        self.mac_metadata.verify_with_added_provenance(replacement, added_provenance)?;
        self.mac_metadata.verify(&self.handle)?;
        self.verify(requested, path)?;
        let held = replacement.metadata()?;
        if !Self::same_file(&temp.symlink_metadata()?, &held)
            || (held.uid(), held.gid(), held.mode()) != (self.initial.uid(), self.initial.gid(), self.initial.mode())
            || (held.ctime(), held.ctime_nsec()) != (before.ctime(), before.ctime_nsec())
        {
            return Err(Self::changed_error());
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    fn verify_linux_pair(&self, requested: &Path, path: &Path, temp: &Path, replacement: &std::fs::File) -> io::Result<()> {
        use std::os::unix::fs::MetadataExt;
        let before = replacement.metadata()?;
        reject_access_acl(replacement)?;
        self.linux_metadata.verify(replacement)?;
        self.linux_metadata.verify(&self.handle)?;
        self.verify(requested, path)?;
        let held = replacement.metadata()?;
        if !Self::same_file(&temp.symlink_metadata()?, &held)
            || (held.uid(), held.gid(), held.mode()) != (self.initial.uid(), self.initial.gid(), self.initial.mode())
            || (held.ctime(), held.ctime_nsec()) != (before.ctime(), before.ctime_nsec())
        {
            return Err(Self::changed_error());
        }
        Ok(())
    }

    fn verify(&self, requested: &Path, path: &Path) -> io::Result<()> {
        use std::io::Seek;
        #[cfg(target_os = "linux")]
        reject_access_acl(&self.handle)?;
        if !Self::unchanged(&self.initial, &self.handle.metadata()?) { return Err(Self::changed_error()); }
        // Timestamp resolution can hide an immediate same-size edit. Re-read document
        // bytes from the same open descriptor (bounded, without allocating a copy).
        if let Some((expected, limit)) = self.content_digest {
            let mut reader = &self.handle;
            reader.rewind()?;
            if bounded_content_digest(reader, limit)? != expected { return Err(Self::changed_error()); }
        }
        if requested.canonicalize()? != path { return Err(Self::changed_error()); }
        let visible = path.symlink_metadata()?;
        let held = self.handle.metadata()?;
        if !Self::unchanged(&self.initial, &held) || !Self::same_file(&visible, &held) {
            return Err(Self::changed_error());
        }
        Ok(())
    }

    fn changed_error() -> io::Error {
        io::Error::other(t("The file changed during save").into_owned())
    }
}

/// POSIX ACL を通常のモードに置き換えるとアクセスできる人が変わりうるので、置換保存を断る。
#[cfg(target_os = "linux")]
fn reject_access_acl(file: &std::fs::File) -> io::Result<()> {
    use std::os::fd::AsRawFd;

    // SAFETY: 有効なファイル記述子と NUL 終端の名前を渡す。NULL と長さ 0 はサイズだけの問い合わせ。
    let len = unsafe {
        libc::fgetxattr(file.as_raw_fd(), c"system.posix_acl_access".as_ptr(), std::ptr::null_mut(), 0)
    };
    if len >= 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let error = io::Error::last_os_error();
    match error.raw_os_error() {
        Some(libc::ENODATA | libc::EOPNOTSUPP) => Ok(()),
        _ => Err(error),
    }
}

fn create_temp(target: &Path) -> io::Result<(PathBuf, std::fs::File)> {
    // Use a random exclusive filename; earlier complete recovery copies are
    // evidence and must not be overwritten or deleted to free a fixed slot.
    let parent = target.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut builder = tempfile::Builder::new();
    builder.prefix(".rustcode-recovery-");
    let pending = builder.tempfile_in(parent)?;
    let (file, path) = pending.keep().map_err(|e| e.error)?;
    Ok((path, file))
}

/// 属性やアクセス権を引き継いで、`target` の中身を `temp` に入れ替える。
#[cfg(windows)]
fn replace_file(target: &Path, temp: &Path, verify: &dyn Fn() -> io::Result<()>, release: &dyn Fn()) -> io::Result<()> {
    replace_with_backup(target, temp, |target, temp, backup| {
        use std::ffi::c_void;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn ReplaceFileW(
                replaced: *const u16,
                replacement: *const u16,
                backup: *const u16,
                flags: u32,
                exclude: *mut c_void,
                reserved: *mut c_void,
            ) -> i32;
        }
        let (target, temp, backup) = (wide_path(target), wide_path(temp), wide_path(backup));
        let none = std::ptr::null_mut();
        verify()?;
        // SAFETY: All three paths are live NUL-terminated UTF-16, reserved parameters are NULL.
        let ok = unsafe { ReplaceFileW(target.as_ptr(), temp.as_ptr(), backup.as_ptr(), 0, none, none) };
        if ok == 0 {
            Err(io::Error::last_os_error())
        } else {
            release();
            Ok(())
        }
    })
}

#[cfg(windows)]
fn wide_path(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain([0]).collect()
}

#[cfg(windows)]
fn restore_without_replacing(backup: &Path, target: &Path) -> io::Result<()> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileW(from: *const u16, to: *const u16) -> i32;
    }
    let (from, to) = (wide_path(backup), wide_path(target));
    // SAFETY: Both pointers remain valid. MoveFileW never replaces an existing destination.
    let ok = unsafe { MoveFileW(from.as_ptr(), to.as_ptr()) };
    if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

#[cfg(windows)]
fn replace_with_backup(
    target: &Path,
    temp: &Path,
    replace: impl FnOnce(&Path, &Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    // ReplaceFileW may move the original before reporting an error (1176/1177).
    // Reserve an empty sibling directory atomically, never a guessed backup filename.
    let parent = target.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let dir = tempfile::Builder::new().prefix(".rustcode-recovery-").tempdir_in(parent)?.keep();
    let backup = dir.join("original");
    // Do not use recursive TempDir cleanup: an original that could not be restored must survive.
    match replace(target, temp, &backup) {
        Ok(()) => {
            let _ = std::fs::remove_file(&backup);
            let _ = std::fs::remove_dir(&dir);
            Ok(())
        }
        Err(error) => {
            let missing = |p: &Path| {
                std::fs::symlink_metadata(p).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
            };
            if missing(&backup) || (missing(target) && restore_without_replacing(&backup, target).is_ok()) {
                let _ = std::fs::remove_dir(&dir);
                Err(error)
            } else {
                // Another writer may have created target, or the volume may refuse the restore.
                // Both the original backup here and the new pending copy in write_file_with survive.
                Err(io::Error::new(error.kind(), format!("{error}; original: {}", backup.display())))
            }
        }
    }
}

#[cfg(not(windows))]
fn replace_file(target: &Path, temp: &Path, verify: &dyn Fn() -> io::Result<()>, release: &dyn Fn()) -> io::Result<()> {
    verify()?;
    std::fs::rename(temp, target)?;
    release();
    Ok(())
}

/// 更新時刻と大きさ。時刻の刻みが同じうちの書き換えは、大きさで気づく。
fn disk_stamp(path: &Path) -> Option<DiskStamp> {
    std::fs::metadata(path).and_then(|m| Ok((m.modified()?, m.len()))).ok()
}

pub(crate) fn encode(text: &str, encoding: Encoding) -> io::Result<Vec<u8>> {
    Ok(match encoding {
        Encoding::Utf8 => text.as_bytes().to_vec(),
        Encoding::Utf8Bom => [b"\xEF\xBB\xBF".as_slice(), text.as_bytes()].concat(),
        Encoding::ShiftJis => {
            let mut bytes = Vec::with_capacity(text.len());
            let mut rest = text;
            loop {
                // 外字 (U+E000〜U+E757) は読めるが encoding_rs では書けないので、自分で変換する。
                let user = |c: char| ('\u{E000}'..='\u{E757}').contains(&c);
                let end = rest.find(user).unwrap_or(rest.len());
                let (part, _, unmappable) = SHIFT_JIS.encode(&rest[..end]);
                // 符号化できても、読み直すと `\`、`~`、全角ハイフンに変わる文字は断る。
                if unmappable || rest[..end].contains(['\u{A5}', '\u{203E}', '\u{2212}']) {
                    return Err(io::Error::other(t("Contains characters that cannot be represented in Shift_JIS").into_owned()));
                }
                bytes.extend_from_slice(&part);
                let mut chars = rest[end..].chars();
                let Some(c) = chars.next() else { break };
                let n = u32::from(c) - 0xE000;
                let trail = (n % 188) as u8;
                bytes.push(0xF0 + (n / 188) as u8);
                bytes.push(trail + if trail < 0x3F { 0x40 } else { 0x41 });
                rest = chars.as_str();
            }
            bytes
        }
    })
}

/// 改行を保って読み、UTF-8 の場合は元のバイト列を借りる。バイナリは対象外。
pub fn decode(bytes: &[u8]) -> Option<(Cow<'_, str>, Encoding)> {
    if bytes.contains(&0) {
        return None;
    }
    // UTF-8 の BOM があれば、壊れた UTF-8 を Shift_JIS として読み直さない。
    if let Some(rest) = bytes.strip_prefix(b"\xEF\xBB\xBF") {
        return Some((Cow::Borrowed(std::str::from_utf8(rest).ok()?), Encoding::Utf8Bom));
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return Some((Cow::Borrowed(text), Encoding::Utf8));
    }
    // UTF-16 の BOM による自動切り替えも防ぐ。
    let (text, had_errors) = SHIFT_JIS.decode_without_bom_handling(bytes);
    (!had_errors).then_some((text, Encoding::ShiftJis))
}

/// 改行が混在する場合は過半数のときだけ CRLF にそろえる。
pub fn uses_crlf(text: &str) -> bool {
    text.matches("\r\n").count() * 2 > text.matches('\n').count()
}

fn normalize_lf(text: Cow<'_, str>) -> String {
    if text.contains("\r\n") { text.replace("\r\n", "\n") } else { text.into_owned() }
}

pub fn decode_lf(bytes: &[u8]) -> Option<String> {
    decode(bytes).map(|(text, _)| normalize_lf(text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::TempDir;

    #[test]
    fn missing_observations_settle_and_keep_original_format_and_digest() {
        let dir = TempDir::new("missing-observation");
        let path = dir.file("note.txt", "original");
        let mut doc = Document::open(1, &path).unwrap();
        let digest = doc.disk_digest.as_ref().unwrap().as_ref().to_vec();
        let now = Instant::now();
        // Establish that a transient absence and an access error do not make
        // a clean document unsaved or start a confirmed-deletion recovery.
        doc.observe_availability(now, DiskObservation::Missing);
        assert!(!doc.is_dirty());
        doc.observe_availability(now + MISSING_SETTLE / 2, DiskObservation::Unavailable);
        assert!(!doc.is_dirty() && doc.missing_since.is_none());
        doc.observe_availability(now + MISSING_SETTLE, DiskObservation::Missing);
        doc.observe_availability(now + MISSING_SETTLE * 2, DiskObservation::Present(doc.disk_stamp));
        assert!(!doc.is_dirty() && doc.missing_since.is_none());
        doc.observe_availability(now + MISSING_SETTLE * 3, DiskObservation::Missing);
        doc.observe_availability(now + MISSING_SETTLE * 4, DiskObservation::Missing);
        assert!(doc.is_dirty() && doc.recovery_needed());
        assert_eq!(doc.recovery_needed, Some(RecoveryNeeded::Missing));
        assert_eq!(doc.text, "original");
        assert_eq!(doc.disk_digest.as_ref().unwrap().as_ref(), digest.as_slice());
        assert!(doc.saved_format.is_some());
        // The path may reappear, but automatic reload may not discard recovery.
        std::fs::write(&path, "replacement").unwrap();
        assert!(!doc.reload_if_clean());
        assert_eq!(doc.text, "original");
        assert!(doc.conflict_before_save());
        doc.reload().unwrap();
        assert_eq!(doc.text, "replacement");
        assert!(!doc.is_dirty());
    }

    #[test]
    fn missing_and_unavailable_close_checks_preserve_the_buffer() {
        let dir = TempDir::new("missing-before-close");
        let path = dir.file("note.txt", "original");
        let mut doc = Document::open(1, &path).unwrap();
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        doc.protect_before_close();
        assert_eq!(doc.recovery_needed, Some(RecoveryNeeded::Unavailable));
        assert_eq!(doc.text, "original");
        std::fs::remove_dir(&path).unwrap();
        // A fresh document with the old path missing is detected on close.
        let mut missing = Document::untitled(2, 1);
        missing.path = Some(path);
        missing.protect_before_close();
        assert_eq!(missing.recovery_needed, Some(RecoveryNeeded::Missing));
    }

    #[test]
    fn expected_save_refuses_later_versions_and_recreated_paths() {
        let dir = TempDir::new("expected-save");
        let path = dir.file("note.txt", "initial");
        let mut doc = Document::open(1, &path).unwrap();
        doc.text = "editor".into();
        let expected = doc.expected_existing_save(&path).unwrap();
        std::fs::write(&path, "outside").unwrap();
        assert!(doc.save_to_expected(&path, Some(&expected)).is_err());
        assert!(doc.is_dirty());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "outside");
        std::fs::remove_file(&path).unwrap();
        assert!(doc.save_to_expected(&path, Some(&expected)).is_err());
        assert!(!path.exists(), "an existing-version save must not create the file");
        let missing = doc.expected_save(&path).unwrap();
        std::fs::write(&path, "new file").unwrap();
        assert!(doc.save_to_expected(&path, Some(&missing)).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new file");
        std::fs::remove_file(&path).unwrap();
        doc.save_to_expected(&path, Some(&missing)).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "editor");
        assert!(!doc.is_dirty());
        doc.text = "updated".into();
        let expected = doc.expected_existing_save(&path).unwrap();
        doc.save_to_expected(&path, Some(&expected)).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "updated");
    }

    #[test]
    fn unchanged_line_edges_match_allocating_reference() {
        let texts = [
            "", "\n", "\r", "a", "a\n", "\na", "a\r\nb", "a\nb", "a\nb\n",
            "x\nx\ny", "x\nx\nx\ny", "日本\n😀\n", "日本\n変更\n😀\n",
        ];
        for old in texts {
            for new in texts {
                let a: Vec<_> = old.split('\n').collect();
                let b: Vec<_> = new.split('\n').collect();
                let head = a.iter().zip(&b).take_while(|(a, b)| a == b).count();
                let tail = a.iter().rev().zip(b.iter().rev()).take(a.len().min(b.len()) - head)
                    .take_while(|(a, b)| a == b).count();
                assert_eq!(unchanged_line_edges(old, new), UnchangedLineEdges {
                    old_len: a.len(), new_len: b.len(), head, tail,
                }, "{old:?} -> {new:?}");
            }
        }
    }

    #[test]
    fn actual_read_limit_and_cancel_are_enforced() {
        assert_eq!(read_limited(&b"1234"[..], 4, || false).unwrap(), b"1234");
        assert!(read_limited(&b"12345"[..], 4, || false).is_err());
        assert_eq!(read_limited(&b"123"[..], 4, || true).unwrap_err().kind(), io::ErrorKind::Interrupted);
        let dir = TempDir::new("document-regular");
        assert!(Document::open(1, &dir.0).is_err());
    }

    #[test]
    fn utf8_lf_open_preserves_original_digest_and_bom() {
        let dir = TempDir::new("utf8-open");
        let path = dir.0.join("unicode.txt");
        let content = "日本語\r単独CR\n最後\n";
        for bom in [false, true] {
            let mut bytes = Vec::new();
            if bom { bytes.extend_from_slice(b"\xEF\xBB\xBF"); }
            bytes.extend_from_slice(content.as_bytes());
            std::fs::write(&path, &bytes).unwrap();
            let doc = Document::open(1, &path).unwrap();
            assert_eq!(doc.text, content);
            assert_eq!(doc.encoding, if bom { Encoding::Utf8Bom } else { Encoding::Utf8 });
            assert!(!doc.crlf && !doc.is_dirty());
            assert_eq!(doc.saved_text.as_str(), content);
            assert!(Arc::ptr_eq(&doc.saved_text, &doc.seen_text));
            assert_eq!(doc.disk_digest.as_ref().unwrap().as_ref(), ring::digest::digest(&ring::digest::SHA256, &bytes).as_ref());
            assert_eq!(doc.to_bytes().unwrap().as_ref(), bytes.as_slice());
            assert!(!doc.conflict_before_save());
            // A same-size change must be detected by the original digest even
            // when the timestamp is treated as identical.
            let mut edited = bytes.clone();
            *edited.last_mut().unwrap() = b'!';
            std::fs::write(&path, &edited).unwrap();
            let mut doc = doc;
            doc.disk_stamp = disk_stamp(&path);
            assert!(doc.conflict_before_save());
        }
        std::fs::write(&path, b"\xEF\xBB\xBF\xff").unwrap();
        assert!(Document::open(1, &path).is_err());
    }

    #[test]
    fn utf8_save_bytes_borrow_lf_and_preserve_line_endings_and_bom() {
        let mut doc = Document::untitled(1, 1);
        doc.text = "a\r日本\n\nend\n".into();
        doc.crlf = false;
        assert!(matches!(doc.to_bytes().unwrap(), Cow::Borrowed(b) if std::ptr::eq(b, doc.text.as_bytes())));
        doc.crlf = true;
        let crlf = "a\r日本\r\n\r\nend\r\n";
        assert_eq!(doc.to_bytes().unwrap().as_ref(), crlf.as_bytes());
        doc.encoding = Encoding::Utf8Bom;
        assert_eq!(doc.to_bytes().unwrap().as_ref(), [b"\xEF\xBB\xBF".as_slice(), crlf.as_bytes()].concat());
    }

    #[test]
    fn oversized_encoded_save_preserves_original_and_dirty_state() {
        let dir = TempDir::new("saved-limit");
        let path = dir.file("doc.txt", "before");
        let mut doc = Document::open(1, &path).unwrap();
        doc.text = "x".repeat(MAX_FILE_BYTES as usize);
        doc.set_encoding(Encoding::Utf8Bom);
        assert!(doc.save_to(&path).is_err());
        assert!(doc.is_dirty());
        assert!(doc.export_copy(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"before");
        let copy = dir.0.join("recovered.txt");
        doc.export_copy(&copy).unwrap();
        assert_eq!(std::fs::metadata(&copy).unwrap().len(), MAX_FILE_BYTES + 3);
        assert_eq!(doc.path.as_deref(), Some(path.as_path()));
        assert!(doc.is_dirty());
    }

    #[test]
    fn utf8_is_borrowed_and_only_crlf_is_normalized() {
        let bytes = "\u{feff}あ\r\nb\rc\n".as_bytes();
        assert!(matches!(decode(bytes), Some((Cow::Borrowed("あ\r\nb\rc\n"), Encoding::Utf8Bom))));
        assert!(matches!(decode(b"abc"), Some((Cow::Borrowed("abc"), Encoding::Utf8))));
        assert_eq!(decode_lf(bytes).as_deref(), Some("あ\nb\rc\n"));
        assert!(decode_lf(b"a\0b").is_none());
    }

    #[test]
    fn shift_jis_user_defined_characters_can_be_saved() {
        // 外字の領域(0xF040〜0xF9FC)すべてと、前後の普通の文字。
        let mut bytes = "前".bytes().collect::<Vec<_>>();
        bytes = SHIFT_JIS.encode(std::str::from_utf8(&bytes).unwrap()).0.into_owned();
        for lead in 0xF0..=0xF9u8 {
            for trail in (0x40..=0xFCu8).filter(|&t| t != 0x7F) {
                bytes.extend([lead, trail]);
            }
        }
        bytes.extend_from_slice(&SHIFT_JIS.encode("後\n").0);
        let (text, encoding) = decode(&bytes).unwrap();
        assert_eq!(encoding, Encoding::ShiftJis);
        assert_eq!(encode(&text, encoding).unwrap(), bytes);
        assert!(encode("😀\u{E000}", encoding).is_err());
    }

    #[test]
    fn saving_and_tracking_edits_can_share_text_in_either_order() {
        let dir = TempDir::new("snapshot");
        let path = dir.file("memo.txt", "初期");
        let mut doc = Document::open(1, &path).unwrap();
        assert!(Arc::ptr_eq(&doc.saved_text, &doc.seen_text));
        doc.text.push('A');
        assert!(doc.sync_revision() && doc.is_dirty());
        doc.text.push('B');
        assert!(doc.sync_revision() && doc.is_dirty());
        doc.save_to(&path).unwrap();
        assert!(!doc.sync_revision() && !doc.is_dirty());
        assert!(Arc::ptr_eq(&doc.saved_text, &doc.seen_text));

        // 同じフレームで先に保存しても、変更の通知は 1 回だけ必要。
        doc.text.pop();
        doc.save_to(&path).unwrap();
        assert!(doc.sync_revision() && !doc.is_dirty());
        assert!(!doc.sync_revision());
        assert!(Arc::ptr_eq(&doc.saved_text, &doc.seen_text));
        std::fs::write(&path, "外部変更").unwrap();
        doc.reload().unwrap();
        assert!(doc.sync_revision() && !doc.is_dirty());
        assert_eq!(doc.text, "外部変更");
    }

    #[test]
    fn one_stray_crlf_does_not_convert_the_whole_file() {
        let dir = TempDir::new("doc-eol");
        let path = dir.0.join("eol.txt");
        for (content, crlf) in [("a\nb\nc\r\nd\n", false), ("a\r\nb\r\nc\n", true), ("a\r\n", true), ("a", false)] {
            std::fs::write(&path, content).unwrap();
            assert_eq!(Document::open(1, &path).unwrap().crlf, crlf, "{content:?}");
        }
    }

    #[test]
    fn utf16_without_nul_bytes_is_not_silently_converted() {
        // BOM を見て UTF-16 として読むと、保存で Shift_JIS に化ける。
        assert!(decode(b"\xFF\xFE\x42\x30\x44\x30").is_none());
    }

    #[test]
    fn shift_jis_duplicate_codes_are_kept_on_save() {
        let dir = TempDir::new("doc-dup");
        let path = dir.0.join("dup.txt");
        // 0xED40 は NEC 選定の IBM 拡張文字。そのまま書き直すと 0xFA5C になる。
        let bytes = b"a\xED\x40\r\nplain\r\n\xED\x40\r\n";
        std::fs::write(&path, bytes).unwrap();
        let mut doc = Document::open(1, &path).unwrap();
        doc.save_to(&path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        // 編集した行は標準のコードになり、ほかの行は変わらない。
        doc.text = doc.text.replacen('a', "b", 1);
        doc.save_to(&path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"b\xFA\x5C\r\nplain\r\n\xED\x40\r\n");
    }

    #[test]
    fn saving_replaces_the_file_and_keeps_it_on_failure() {
        let dir = TempDir::new("doc-save");
        let path = dir.0.join("a.txt");
        let entries = || std::fs::read_dir(&dir.0).unwrap().count();
        std::fs::write(&path, "old").unwrap();
        let mut doc = Document::open(1, &path).unwrap();
        doc.text = "new".into();
        doc.save_to(&path).unwrap();
        assert_eq!((std::fs::read_to_string(&path).unwrap().as_str(), entries()), ("new", 1));
        assert!(!doc.changed_on_disk(observe_disk(&path)));

        // 読み取り専用のファイルは書き換えず、一時ファイルも残さない。
        let mut permissions = std::fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&path, permissions.clone()).unwrap();
        doc.text = "newer".into();
        assert!(doc.save_to(&path).is_err());
        assert!(doc.is_dirty());
        assert_eq!((std::fs::read_to_string(&path).unwrap().as_str(), entries()), ("new", 1));
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        std::fs::set_permissions(&path, permissions).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn save_through_symlink_preserves_link_and_target_mode() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

        let dir = TempDir::new("doc-link");
        let path = dir.file("script.sh", "old");
        let link = dir.0.join("alias.sh");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o751)).unwrap();
        symlink("script.sh", &link).unwrap();
        let before = std::fs::metadata(&path).unwrap();

        write_file(&link, b"new").unwrap();

        let after = std::fs::metadata(&path).unwrap();
        assert_eq!(std::fs::read_link(&link).unwrap(), Path::new("script.sh"));
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert_eq!(after.mode() & 0o777, 0o751);
        assert_eq!((after.uid(), after.gid()), (before.uid(), before.gid()));
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn a_newer_atomic_replacement_is_not_overwritten() {
        let dir = TempDir::new("doc-concurrent-edit");
        let path = dir.file("memo.txt", "original");
        let newer = dir.file("other-edit.txt", "newer version");
        let result = write_file_with(&path, b"my version", |target| {
            let temp = create_temp(target)?;
            std::fs::rename(newer, target)?;
            Ok(temp)
        }, |_, _| panic!("the original is no longer at the destination"));
        assert!(result.is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "newer version");
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn in_place_edit_during_staging_is_not_overwritten() {
        let dir = TempDir::new("doc-in-place");
        let path = dir.file("memo.txt", "original");
        let result = write_file_with(&path, b"my version", |target| {
            let temp = create_temp(target)?;
            std::fs::write(target, "new external edit")?;
            Ok(temp)
        }, |_, _| panic!("a changed original must not be replaced"));
        assert!(result.is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "new external edit");
        assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn same_size_document_edit_with_original_mtime_is_not_overwritten() {
        let dir = TempDir::new("doc-same-size");
        let path = dir.file("memo.txt", "original");
        let previous = std::fs::metadata(&path).unwrap().modified().unwrap();
        let result = write_file_with_encoding(&path, b"my version", Some(Encoding::Utf8), MAX_FILE_BYTES, None, |target| {
            let temp = create_temp(target)?;
            std::fs::write(target, "changed!")?;
            let handle = std::fs::OpenOptions::new().write(true).open(target)?;
            handle.set_times(std::fs::FileTimes::new().set_modified(previous))?;
            Ok(temp)
        }, |_, _, _, _| panic!("a same-size external document edit must not be replaced"));
        assert!(result.is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "changed!");
        assert_eq!(std::fs::metadata(path).unwrap().modified().unwrap(), previous);
        assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 1);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn late_linux_attribute_change_prevents_replacement() {
        use std::os::fd::AsRawFd;
        let dir = TempDir::new("doc-linux-xattr");
        let path = dir.file("memo.txt", "original");
        let result = write_file_with(&path, b"edited", |target| {
            let file = std::fs::File::open(target)?;
            // SAFETY: live test descriptor, NUL-terminated name, readable value.
            let rc = unsafe { libc::fsetxattr(file.as_raw_fd(), c"user.rustcode.changed".as_ptr(), b"x".as_ptr().cast(), 1, 0) };
            assert_eq!(rc, 0, "{}", io::Error::last_os_error());
            create_temp(target)
        }, |_, _| panic!("an independently changed attribute must not be discarded"));
        assert!(result.is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "original");
        assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 1);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn new_document_requires_matching_temp_descriptor_before_publish() {
        let dir = TempDir::new("doc-mac-new-temp");
        let dest = dir.0.join("new.txt");
        let other = dir.file("other.txt", "unchanged");
        // The test storage provider returns an unrelated name and an anonymous owned fd.
        let result = write_file_with(&dest, b"edited", |_| {
            Ok((other.clone(), tempfile::tempfile_in(&dir.0)?))
        }, |_, _| panic!("a new document does not replace an existing file"));
        assert!(result.is_err());
        assert!(!dest.exists());
        assert_eq!(std::fs::read(&other).unwrap(), b"unchanged");
        write_file(&dest, b"edited").unwrap();
        assert_eq!(std::fs::read(dest).unwrap(), b"edited");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn late_xattr_change_leaves_the_original_and_no_unverified_recovery() {
        use std::os::fd::AsRawFd;
        let dir = TempDir::new("doc-mac-metadata-change");
        let path = dir.file("memo.txt", "original");
        let result = write_file_with(&path, b"edited", |target| {
            let original = std::fs::File::open(target)?;
            // SAFETY: live fd/name/value, this simulates an independent metadata edit.
            let rc = unsafe { libc::fsetxattr(original.as_raw_fd(), c"com.rustcode.changed".as_ptr(), b"x".as_ptr().cast(), 1, 0, 0) };
            assert_eq!(rc, 0, "{}", io::Error::last_os_error());
            create_temp(target)
        }, |_, _| panic!("a changed file must not be replaced"));
        assert!(result.is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"original");
        assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn new_document_starts_with_owner_only_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new("doc-owner-only");
        let path = dir.0.join("new.txt");
        write_file(&path, b"private").unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o077, 0);
    }

    #[test]
    fn failed_temp_creation_never_touches_the_existing_file() {
        let dir = TempDir::new("doc-temp-denied");
        let path = dir.file("a.txt", "original");
        let error = write_file_with(&path, b"new", |_| Err(io::ErrorKind::PermissionDenied.into()), |_, _| {
            panic!("without a temporary file, replacement must not run")
        }).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(std::fs::read(&path).unwrap(), b"original");
    }

    #[test]
    fn prior_recovery_copies_do_not_exhaust_a_fixed_slot_count() {
        let dir = TempDir::new("doc-recovery-many");
        let path = dir.file("a.txt", "original");
        let mut copies = Vec::new();
        for _ in 0..105 {
            let (pending, file) = create_temp(&path).unwrap();
            copies.push(pending);
            drop(file);
        }
        copies.sort();
        copies.dedup();
        assert_eq!(copies.len(), 105);
    }

    #[cfg(unix)]
    #[test]
    fn read_snapshot_detects_same_length_and_mtime_different_inode() {
        let dir = TempDir::new("doc-read-inode");
        let target = dir.file("a.txt", "old");
        let other = dir.file("b.txt", "new");
        let before = std::fs::metadata(&target).unwrap();
        let replacement = std::fs::OpenOptions::new().write(true).open(&other).unwrap();
        replacement.set_times(std::fs::FileTimes::new().set_modified(before.modified().unwrap())).unwrap();
        let new_meta = replacement.metadata().unwrap();
        assert_eq!(before.len(), new_meta.len());
        assert_eq!(before.modified().unwrap(), new_meta.modified().unwrap());
        assert!(!same_read_metadata(&before, &new_meta));
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn unchanged_failed_save_reuses_the_verified_recovery_but_changed_content_survives() {
        let dir = TempDir::new("doc-recovery-retry");
        let target = dir.file("a.txt", "original");
        let other = dir.file("b.txt", "other");
        let records = RefCell::new(Vec::new());
        let fail = |target: &Path, bytes: &[u8]| {
            write_file_with_encoding(target, bytes, Some(Encoding::Utf8), MAX_FILE_BYTES, Some(&records),
                create_temp, |_, _, _, _| Err(io::Error::other("locked"))).unwrap_err()
        };
        let first = fail(&target, b"unsaved");
        let first_copy = records.borrow()[0].copy.clone();
        for _ in 0..5 {
            let error = fail(&target, b"unsaved");
            assert!(error.to_string().contains(first_copy.display().to_string().as_str()));
            assert_eq!(records.borrow().len(), 1);
        }
        assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 3);
        fail(&target, b"different");
        fail(&other, b"unsaved");
        assert_eq!(records.borrow().len(), 3);
        assert_eq!(std::fs::read(&first_copy).unwrap(), b"unsaved");
        assert!(first.to_string().contains(first_copy.display().to_string().as_str()));
        assert_eq!(std::fs::read(&target).unwrap(), b"original");
        // A user-edited old recovery is not trusted, erased, or reused.
        std::fs::write(&first_copy, b"user edit").unwrap();
        fail(&target, b"unsaved");
        assert_eq!(records.borrow().len(), 4);
        assert_eq!(std::fs::read(&first_copy).unwrap(), b"user edit");
        assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 6);
    }

    #[test]
    fn failed_replacement_keeps_both_original_and_complete_recovery() {
        let dir = TempDir::new("doc-recovery");
        let path = dir.file("a.txt", "original");
        let mut recovery = PathBuf::new();
        let error = write_file_with(&path, b"new content", create_temp, |_, temp| {
            recovery = temp.to_owned();
            Err(io::Error::other("replacement failed"))
        }).unwrap_err();
        assert_eq!(std::fs::read(&path).unwrap(), b"original");
        assert_eq!(std::fs::read(&recovery).unwrap(), b"new content");
        assert!(error.to_string().contains(recovery.display().to_string().as_str()));
    }

    #[test]
    fn new_file_save_never_clobbers_a_destination_created_during_save() {
        let dir = TempDir::new("doc-race");
        let path = dir.0.join("new.txt");
        let error = write_file_with(&path, b"mine", |requested| {
            let temp = create_temp(requested)?;
            std::fs::write(requested, "theirs")?;
            Ok(temp)
        }, |_, _| panic!("new files must not replace an existing entry")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&path).unwrap(), b"theirs");
        assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 1);
    }

    #[test]
    #[cfg(windows)]
    fn final_windows_check_runs_inside_backup_callback() {
        let dir = TempDir::new("doc-final-windows-check");
        let target = dir.file("memo.txt", "original").canonicalize().unwrap();
        let staged = dir.file("pending", "new");
        let original = SaveTarget::open(&target, MAX_FILE_BYTES).unwrap();
        let result = replace_file(&target, &staged, &|| {
            // A normal independent edit after the backup directory was reserved.
            assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 3);
            std::fs::write(&target, "external edit")?;
            original.verify(&target, &target)
        }, &|| {});
        assert!(result.is_err());
        assert_eq!(std::fs::read_to_string(target).unwrap(), "external edit");
        assert_eq!(std::fs::read_to_string(staged).unwrap(), "new");
        assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 2);
    }

    #[test]
    #[cfg(windows)]
    fn partial_windows_replace_restores_original_without_clobbering_other_writers() {
        for another_writer in [false, true] {
            let dir = TempDir::new("doc-partial-replace");
            let target = dir.file("a.txt", "original");
            let temp = dir.file("pending", "new contents");
            let unrelated = dir.file(".rustcode-recovery-unrelated", "leave me alone");
            let mut backup_path = PathBuf::new();
            let error = replace_with_backup(&target, &temp, |target, _temp, backup| {
                backup_path = backup.to_owned();
                // Model the documented 1177 result: old file lives at lpBackupFileName.
                std::fs::rename(target, backup)?;
                if another_writer {
                    std::fs::write(target, "concurrent writer")?;
                }
                Err(io::Error::from_raw_os_error(1177))
            }).unwrap_err();
            assert_eq!(std::fs::read(&temp).unwrap(), b"new contents");
            assert_eq!(std::fs::read(&unrelated).unwrap(), b"leave me alone");
            if another_writer {
                assert_eq!(std::fs::read(&target).unwrap(), b"concurrent writer");
                assert_eq!(std::fs::read(&backup_path).unwrap(), b"original");
                assert!(error.to_string().contains(backup_path.display().to_string().as_str()));
                assert!(restore_without_replacing(&backup_path, &target).is_err());
                assert_eq!(std::fs::read(&target).unwrap(), b"concurrent writer");
                assert_eq!(std::fs::read(&backup_path).unwrap(), b"original");
            } else {
                assert_eq!(std::fs::read(&target).unwrap(), b"original");
                assert!(!backup_path.parent().unwrap().exists());
            }
        }
    }

    #[test]
    fn unchanged_timestamp_and_size_do_not_hide_a_conflict_before_save() {
        let dir = TempDir::new("doc-same-stamp");
        let path = dir.file("a.txt", "old");
        let mut doc = Document::open(1, &path).unwrap();
        let stamp = std::fs::metadata(&path).unwrap().modified().unwrap();
        doc.text = "mine".into();
        assert!(!doc.conflict_before_save());
        std::fs::write(&path, "new").unwrap();
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(stamp).unwrap();
        assert!(!doc.changed_on_disk(observe_disk(&path)));
        assert!(doc.conflict_before_save());
        doc.reload().unwrap();
        assert!(!doc.conflict_before_save());
        let rev = doc.revision;
        doc.sync_revision();
        assert_ne!(doc.revision, rev);
        doc.reload().unwrap();
        assert!(Arc::ptr_eq(&doc.saved_text, &doc.seen_text));
        assert!(!doc.sync_revision());
    }

    /// 隠しファイルは `fs::write` では開けないので、入れ替えで保存できていることも分かる。
    #[cfg(windows)]
    #[test]
    fn saving_keeps_file_attributes() {
        use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
        const HIDDEN: u32 = 2;
        let dir = TempDir::new("doc-attr");
        let path = dir.0.join("hidden.txt");
        std::fs::OpenOptions::new().write(true).create_new(true).attributes(HIDDEN).open(&path).unwrap();
        let mut doc = Document::open(1, &path).unwrap();
        doc.text = "内容".into();
        doc.save_to(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "内容");
        assert_ne!(std::fs::metadata(&path).unwrap().file_attributes() & HIDDEN, 0);
    }

    #[test]
    fn changing_the_format_marks_unsaved_and_converts_on_save() {
        let dir = TempDir::new("doc-format");
        let path = dir.0.join("f.txt");
        // 書き直すとバイトが変わる行(NEC 選定の IBM 拡張文字)を含む Shift_JIS。
        std::fs::write(&path, b"a\xED\x40\nb\n").unwrap();
        let mut doc = Document::open(1, &path).unwrap();
        let revision = doc.revision;

        doc.set_crlf(true);
        assert!(doc.is_dirty() && doc.revision != revision);
        assert!(!doc.changed_on_disk(observe_disk(&path)), "外で変更されたとは扱わない");
        doc.set_crlf(false);
        assert!(!doc.is_dirty(), "元に戻せば未保存ではない");

        doc.set_encoding(Encoding::Utf8Bom);
        doc.set_crlf(true);
        doc.save_to(&path).unwrap();
        assert!(!doc.is_dirty());
        let expected = [b"\xEF\xBB\xBF".as_slice(), doc.text.replace('\n', "\r\n").as_bytes()].concat();
        assert_eq!(std::fs::read(&path).unwrap(), expected);
    }

    #[test]
    fn roundtrip_keeps_encoding_and_line_endings() {
        let dir = TempDir::new("doc");
        let path = dir.0.join("sjis.txt");
        let (bytes, _, _) = SHIFT_JIS.encode("日本語\r\nテスト\r\n");
        std::fs::write(&path, &bytes).unwrap();
        let mut doc = Document::open(1, &path).unwrap();
        assert_eq!(doc.encoding, Encoding::ShiftJis);
        assert_eq!(doc.text, "日本語\nテスト\n");
        assert!(!doc.is_dirty());
        doc.save_to(&path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), bytes.into_owned());
    }
}

#[cfg(test)]
mod regression_tests {
    use super::*;
    use crate::paths::TempDir;

    #[test]
    fn saving_unedited_shift_jis_keeps_both_codes_of_one_character() {
        let dir = TempDir::new("sjis");
        let path = dir.0.join("a.txt");
        // 同じ文字の標準のコードと重複コード、末尾の単独の CR。
        let bytes = b"\xFA\x5C\n\xED\x40\n\xFA\x5C\n\xED\x40\r";
        std::fs::write(&path, bytes).unwrap();
        let mut doc = Document::open(1, &path).unwrap();
        assert_eq!(doc.encoding, Encoding::ShiftJis);
        doc.save_to(&path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }

    #[test]
    fn editing_one_of_two_equal_lines_keeps_the_other_shift_jis_code() {
        let dir = TempDir::new("sjis-edit");
        let path = dir.0.join("a.txt");
        for (first, second) in [([0xFA, 0x5C], [0xED, 0x40]), ([0xED, 0x40], [0xFA, 0x5C])] {
            let input = [first.as_slice(), b"\n", &second, b"\n"].concat();
            for edit_first in [true, false] {
                std::fs::write(&path, &input).unwrap();
                let mut doc = Document::open(1, &path).unwrap();
                let line = doc.text.lines().next().unwrap();
                let (text, expected) = if edit_first {
                    (format!("edited\n{line}\n"), [b"edited\n".as_slice(), &second, b"\n"].concat())
                } else {
                    (format!("{line}\nedited\n"), [first.as_slice(), b"\nedited\n"].concat())
                };
                doc.text = text;
                doc.save_to(&path).unwrap();
                assert_eq!(std::fs::read(&path).unwrap(), expected);
                doc.save_to(&path).unwrap();
                assert_eq!(std::fs::read(&path).unwrap(), expected);
            }
        }
    }

    #[test]
    fn shifted_lines_keep_their_codes_across_saves() {
        let dir = TempDir::new("sjis-shift");
        let path = dir.0.join("shift.txt");
        std::fs::write(&path, b"top\r\n\xED\x40\r\nbottom\r\n").unwrap();
        let mut doc = Document::open(1, &path).unwrap();
        doc.text.insert_str(0, "extra\n");
        doc.text = doc.text.replace("bottom", "end");
        doc.save_to(&path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"extra\r\ntop\r\n\xED\x40\r\nend\r\n");
        doc.text = doc.text.replacen("extra\n", "", 1);
        doc.mark_unsaved();
        doc.set_crlf(false);
        doc.save_to(&path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"top\n\xED\x40\nend\n");
        assert!(!doc.is_dirty());
    }

    #[test]
    fn characters_that_shift_jis_would_change_are_refused() {
        for text in ["\u{A5}", "\u{203E}", "\u{2212}"] {
            assert!(encode(text, Encoding::ShiftJis).is_err());
        }
        assert_eq!(encode("\u{FF0D}", Encoding::ShiftJis).unwrap(), b"\x81\x7c");
    }

    #[test]
    fn a_lossy_minus_does_not_overwrite_the_file_or_mark_it_saved() {
        let dir = TempDir::new("sjis-minus");
        let path = dir.0.join("minus.txt");
        let original = b"\xED\x40\n1";
        std::fs::write(&path, original).unwrap();
        let mut doc = Document::open(1, &path).unwrap();
        doc.text = doc.text.replace('1', "\u{2212}1");
        assert!(doc.save_to(&path).is_err());
        assert!(doc.is_dirty());
        assert_eq!(std::fs::read(&path).unwrap(), original);
        doc.text = doc.text.replace('\u{2212}', "-");
        doc.save_to(&path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"\xED\x40\n-1");
    }

    #[test]
    fn a_left_over_temporary_file_does_not_stop_safe_saving() {
        let dir = TempDir::new("temp");
        let target = dir.0.join("a.txt");
        let left = dir.0.join(format!(".rustcode-recovery-{}-0", std::process::id()));
        std::fs::write(&left, "old").unwrap();
        let (temp, file) = create_temp(&target).unwrap();
        assert_ne!(temp, left);
        drop(file);
    }

    #[test]
    fn a_change_of_size_is_noticed_even_with_the_same_time() {
        let dir = TempDir::new("stamp");
        let path = dir.0.join("a.txt");
        std::fs::write(&path, "a").unwrap();
        let doc = Document::open(1, &path).unwrap();
        let time = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::fs::write(&path, "ab").unwrap();
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(time).unwrap();
        assert!(doc.changed_on_disk(observe_disk(&path)));
    }
}

#[cfg(test)]
#[test]
fn normalized_open_trims_slack_and_preserves_disk_format() {
    use crate::paths::TempDir;
    let dir = TempDir::new("compact-decode");
    for (name, bytes, text, encoding, crlf) in [
        ("crlf.txt", b"alpha beta gamma\r\n".repeat(70_001),
         "alpha beta gamma\n".repeat(70_001), Encoding::Utf8, true),
        ("sjis.txt", b"\x82\xa0alpha\n".repeat(110_003),
         "あalpha\n".repeat(110_003), Encoding::ShiftJis, false),
        ("bare-cr.txt", b"alpha\r\nline\r\nbare\rsafe\r\n".repeat(1001),
         "alpha\nline\nbare\rsafe\n".repeat(1001), Encoding::Utf8, true),
    ] {
        let path = dir.0.join(name);
        std::fs::write(&path, &bytes).unwrap();
        let baseline_capacity = normalize_lf(decode(&bytes).unwrap().0).capacity();
        let mut doc = Document::open(1, &path).unwrap();
        assert_eq!(doc.text, text);
        assert_eq!(doc.encoding, encoding);
        assert_eq!(doc.crlf, crlf);
        assert!(!doc.is_dirty());
        println!("normalized {name}: {} text bytes; original capacity {baseline_capacity}, new capacity {}", doc.text.len(), doc.text.capacity());
        assert!(doc.text.capacity() <= doc.text.len() + 4096);
        // Test the actual document save pipeline, not just encoding helpers.
        doc.save_to(&path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        assert_eq!(Document::open(2, &path).unwrap().text, text);
    }
}
