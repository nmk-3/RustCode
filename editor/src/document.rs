use std::collections::HashMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use encoding_rs::SHIFT_JIS;

use crate::editor::UndoState;
use crate::i18n::t;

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

const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;

/// 本文の版。アプリ全体で一意なので、同じ番号なら同じ内容。
fn next_revision() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

pub struct Document {
    /// セッション内で一意。egui の Id(カーソルや undo の保存先)に使う。
    pub id: u64,
    pub path: Option<PathBuf>,
    pub untitled_name: String,
    /// 改行は常に "\n"。保存時に `crlf` に従って戻す。
    pub text: String,
    saved_text: String,
    pub encoding: Encoding,
    pub crlf: bool,
    /// 保存されている文字コードと改行。変えただけでも未保存にする。
    saved_format: (Encoding, bool),
    /// 利用者が選んだ字下げ (空白か, 幅)。None なら内容から判定する。
    pub indent_override: Option<(bool, usize)>,
    /// 利用者が選んだ言語(色分けとコメントの形)。None なら拡張子から判定する。
    pub language: Option<String>,
    /// 最後に読み書きした時点のディスク上の更新時刻。
    disk_mtime: Option<SystemTime>,
    pub undo: UndoState,
    /// 本文が変わるたびに大きくなる(`sync_revision` で更新)。言語サーバーや git の版として使う。
    pub revision: u64,
    /// `revision` を数えたときの本文。
    seen_text: String,
    /// Shift_JIS で、そのまま書き直すとバイトが変わる行の元のバイト列。
    original_lines: HashMap<String, Vec<u8>>,
}

impl Document {
    pub fn untitled(id: u64, number: usize) -> Self {
        Self {
            id,
            path: None,
            untitled_name: format!("Untitled-{number}"),
            text: String::new(),
            saved_text: String::new(),
            encoding: Encoding::Utf8,
            crlf: cfg!(windows),
            saved_format: (Encoding::Utf8, cfg!(windows)),
            indent_override: None,
            language: None,
            disk_mtime: None,
            original_lines: HashMap::new(),
            undo: UndoState::default(),
            revision: next_revision(),
            seen_text: String::new(),
        }
    }

    pub fn open(id: u64, path: &Path) -> io::Result<Self> {
        if std::fs::metadata(path)?.len() > MAX_FILE_BYTES {
            return Err(io::Error::other(t("Files larger than 8 MB cannot be opened").into_owned()));
        }
        let bytes = std::fs::read(path)?;
        let (raw, encoding) = decode(&bytes)?;
        // 混在している場合は多いほうに合わせる(1 行の CRLF で全行を書き換えない)。
        let crlf = raw.matches("\r\n").count() * 2 > raw.matches('\n').count();
        let text = raw.replace("\r\n", "\n");
        let original_lines = match encoding {
            Encoding::ShiftJis => irregular_lines(&bytes),
            _ => HashMap::new(),
        };
        Ok(Self {
            original_lines,
            id,
            path: Some(path.to_path_buf()),
            untitled_name: String::new(),
            saved_text: text.clone(),
            seen_text: text.clone(),
            undo: UndoState::default(),
            revision: next_revision(),
            text,
            encoding,
            crlf,
            saved_format: (encoding, crlf),
            indent_override: None,
            language: None,
            disk_mtime: mtime(path),
        })
    }

    pub fn is_dirty(&self) -> bool {
        self.text != self.saved_text || (self.encoding, self.crlf) != self.saved_format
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

    pub fn name(&self) -> String {
        match &self.path {
            Some(p) => p.file_name().unwrap_or(p.as_os_str()).to_string_lossy().into_owned(),
            None => self.untitled_name.clone(),
        }
    }

    pub fn save_to(&mut self, path: &Path) -> io::Result<()> {
        write_file(path, &self.to_bytes()?)?;
        self.path = Some(path.to_path_buf());
        self.saved_text = self.text.clone();
        self.saved_format = (self.encoding, self.crlf);
        self.disk_mtime = mtime(path);
        Ok(())
    }

    fn to_bytes(&self) -> io::Result<Vec<u8>> {
        let eol = if self.crlf { "\r\n" } else { "\n" };
        // 元のバイト列は Shift_JIS のもの。文字コードを変えたら使わない。
        if self.original_lines.is_empty() || self.encoding != Encoding::ShiftJis {
            return encode(&self.text.replace('\n', eol), self.encoding);
        }
        let lines = self.text.split('\n').map(|line| match self.original_lines.get(line) {
            Some(bytes) => Ok(bytes.clone()),
            None => encode(line, self.encoding),
        });
        Ok(lines.collect::<io::Result<Vec<_>>>()?.join(eol.as_bytes()))
    }

    /// このエディター以外がファイルを書き換えたか。
    pub fn changed_on_disk(&self) -> bool {
        match &self.path {
            Some(p) => mtime(p).is_some_and(|now| Some(now) != self.disk_mtime),
            None => false,
        }
    }

    /// 未編集のドキュメントをディスクの内容に更新する。
    pub fn reload_if_clean(&mut self) {
        if self.is_dirty() || !self.changed_on_disk() {
            return;
        }
        // 読めない(消えた、書き込み中など)場合は、今の内容を残す。
        let _ = self.reload();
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
        new.seen_text = std::mem::take(&mut self.seen_text);
        *self = new;
        Ok(())
    }

    /// 本文が前に数えたときから変わっていれば `revision` を進めて true。1 フレームに 1 回呼ぶ。
    pub fn sync_revision(&mut self) -> bool {
        let changed = self.text != self.seen_text;
        if changed {
            self.seen_text.clone_from(&self.text);
            self.revision = next_revision();
        }
        changed
    }

    /// ディスク上のファイルが削除されたときに、未保存扱いにする。
    pub fn mark_unsaved(&mut self) {
        self.saved_text = format!("{}\u{0}", self.text);
        self.disk_mtime = None;
    }
}

/// Shift_JIS には同じ文字に複数のコードがあり(NEC/IBM の拡張文字など)、書き直すと標準の側に
/// そろってしまう。編集していない行が変わらないように、そういう行の元のバイト列を返す。
fn irregular_lines(bytes: &[u8]) -> HashMap<String, Vec<u8>> {
    bytes
        .split(|&b| b == b'\n')
        .filter_map(|line| {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            let (text, _) = SHIFT_JIS.decode_without_bom_handling(line);
            let changes = encode(&text, Encoding::ShiftJis).ok().as_deref() != Some(line);
            changes.then(|| (text.into_owned(), line.to_vec()))
        })
        .collect()
}

/// 書き込みの途中で失敗(ディスク不足など)しても元の内容が残るように、
/// 同じフォルダーの別ファイルに書いてから入れ替える。
fn write_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    // 新しいファイルは失うものがないので直接書く。リンクはリンク先を書き換える。
    let Ok(target) = path.canonicalize() else { return std::fs::write(path, bytes) };
    let temp = target.with_file_name(format!(".rustcode-save-{}.tmp", std::process::id()));
    // フォルダーに書けない場合などは、直接書くしかない。
    let Ok(mut file) = std::fs::File::create_new(&temp) else { return std::fs::write(path, bytes) };
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(e) = written {
        let _ = std::fs::remove_file(&temp);
        return Err(e);
    }
    if replace_file(&target, &temp).is_ok() {
        return Ok(());
    }
    // ほかのプロセスが開いているなどで入れ替えられないときは、直接書く。
    write_directly(&target, &temp, bytes, |file, bytes| file.write_all(bytes).and_then(|()| file.sync_all()))
}

/// 入れ替えに失敗したあとの直接の書き込み。元のファイルを壊したかもしれないときは、
/// 書き終えてある `temp` を別の名前で残し、その場所をエラーに添える。
fn write_directly(
    target: &Path,
    temp: &Path,
    bytes: &[u8],
    write: impl FnOnce(&mut std::fs::File, &[u8]) -> io::Result<()>,
) -> io::Result<()> {
    let existed = target.exists();
    let error = match std::fs::OpenOptions::new().write(true).create(true).truncate(true).open(target) {
        // 開けなければ、元のファイルはそのまま。
        Err(e) if existed && target.exists() => {
            let _ = std::fs::remove_file(temp);
            return Err(e);
        }
        Err(e) => e,
        Ok(mut file) => match write(&mut file, bytes) {
            Ok(()) => {
                let _ = std::fs::remove_file(temp);
                return Ok(());
            }
            Err(e) => e,
        },
    };
    // 同じ名前のままだと、次の保存が一時ファイルを作れず、直接の書き込みになってしまう。
    let name = target.file_name().unwrap_or_default().to_string_lossy();
    let kept = (1..1000)
        .map(|n| target.with_file_name(format!("{name}.rustcode-recovery-{n}")))
        .find(|p| !p.exists())
        .filter(|p| std::fs::rename(temp, p).is_ok())
        .unwrap_or_else(|| temp.to_path_buf());
    Err(io::Error::new(error.kind(), format!("{error} → {}", kept.display())))
}

/// 属性やアクセス権を引き継いで、`target` の中身を `temp` に入れ替える。
#[cfg(windows)]
fn replace_file(target: &Path, temp: &Path) -> io::Result<()> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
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
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<u16>>();
    let (target, temp) = (wide(target), wide(temp));
    let (backup, none) = (std::ptr::null(), std::ptr::null_mut());
    // SAFETY: 2 つのパスは NUL で終わる UTF-16 で、呼び出しの間は生きている。残りは省略できる引数。
    let ok = unsafe { ReplaceFileW(target.as_ptr(), temp.as_ptr(), backup, 0, none, none) };
    if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

#[cfg(not(windows))]
fn replace_file(target: &Path, temp: &Path) -> io::Result<()> {
    std::fs::rename(temp, target)
}

fn mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

fn encode(text: &str, encoding: Encoding) -> io::Result<Vec<u8>> {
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
                if unmappable {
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

/// ファイルの中身を文字列にする(UTF-8 / BOM 付き / Shift_JIS)。バイナリはエラー。改行はそのまま。
pub fn decode(bytes: &[u8]) -> io::Result<(String, Encoding)> {
    let binary = || io::Error::other(t("Binary files cannot be opened").into_owned());
    if bytes.contains(&0) {
        return Err(binary());
    }
    if let Some(rest) = bytes.strip_prefix(b"\xEF\xBB\xBF") {
        let s = std::str::from_utf8(rest).map_err(|_| binary())?;
        return Ok((s.to_owned(), Encoding::Utf8Bom));
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return Ok((s.to_owned(), Encoding::Utf8));
    }
    // BOM を見て UTF-16 に切り替えられると、保存で中身が化けるので、BOM は扱わせない。
    let (s, had_errors) = SHIFT_JIS.decode_without_bom_handling(bytes);
    if had_errors {
        return Err(binary());
    }
    Ok((s.into_owned(), Encoding::ShiftJis))
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn one_stray_crlf_does_not_convert_the_whole_file() {
        let dir = std::env::temp_dir().join(format!("rustcode-doc-eol-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("eol.txt");
        for (content, crlf) in [("a\nb\nc\r\nd\n", false), ("a\r\nb\r\nc\n", true), ("a\r\n", true), ("a", false)] {
            std::fs::write(&path, content).unwrap();
            assert_eq!(Document::open(1, &path).unwrap().crlf, crlf, "{content:?}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn utf16_without_nul_bytes_is_not_silently_converted() {
        // BOM を見て UTF-16 として読むと、保存で Shift_JIS に化ける。
        assert!(decode(b"\xFF\xFE\x42\x30\x44\x30").is_err());
    }

    #[test]
    fn shift_jis_duplicate_codes_are_kept_on_save() {
        let dir = std::env::temp_dir().join(format!("rustcode-doc-dup-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("dup.txt");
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
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn saving_replaces_the_file_and_keeps_it_on_failure() {
        let dir = std::env::temp_dir().join(format!("rustcode-doc-save-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.txt");
        let entries = || std::fs::read_dir(&dir).unwrap().count();
        std::fs::write(&path, "old").unwrap();
        let mut doc = Document::open(1, &path).unwrap();
        doc.text = "new".into();
        doc.save_to(&path).unwrap();
        assert_eq!((std::fs::read_to_string(&path).unwrap().as_str(), entries()), ("new", 1));
        assert!(!doc.changed_on_disk());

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
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failed_direct_write_keeps_a_complete_copy() {
        let dir = std::env::temp_dir().join(format!("rustcode-doc-recovery-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (path, temp) = (dir.join("a.txt"), dir.join(".rustcode-save.tmp"));
        std::fs::write(&path, "old").unwrap();
        std::fs::write(&temp, "new content").unwrap();
        // 途中まで書いたところで、ディスクがいっぱいになる。
        let error = write_directly(&path, &temp, b"new content", |file, bytes| {
            file.write_all(&bytes[..2])?;
            Err(io::Error::other("disk full"))
        })
        .unwrap_err();
        let kept = dir.join("a.txt.rustcode-recovery-1");
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), "new content");
        assert!(error.to_string().contains("disk full") && error.to_string().contains("recovery-1"), "{error}");
        assert!(!temp.exists());
        // 成功すれば、何も残さない。
        std::fs::write(&temp, "x").unwrap();
        write_directly(&path, &temp, b"x", |file, bytes| file.write_all(bytes)).unwrap();
        assert_eq!((std::fs::read_to_string(&path).unwrap().as_str(), temp.exists()), ("x", false));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 隠しファイルは `fs::write` では開けないので、入れ替えで保存できていることも分かる。
    #[cfg(windows)]
    #[test]
    fn saving_keeps_file_attributes() {
        use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
        const HIDDEN: u32 = 2;
        let dir = std::env::temp_dir().join(format!("rustcode-doc-attr-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("hidden.txt");
        std::fs::OpenOptions::new().write(true).create_new(true).attributes(HIDDEN).open(&path).unwrap();
        let mut doc = Document::open(1, &path).unwrap();
        doc.text = "内容".into();
        doc.save_to(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "内容");
        assert_ne!(std::fs::metadata(&path).unwrap().file_attributes() & HIDDEN, 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn changing_the_format_marks_unsaved_and_converts_on_save() {
        let dir = std::env::temp_dir().join(format!("rustcode-doc-format-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("f.txt");
        // 書き直すとバイトが変わる行(NEC 選定の IBM 拡張文字)を含む Shift_JIS。
        std::fs::write(&path, b"a\xED\x40\nb\n").unwrap();
        let mut doc = Document::open(1, &path).unwrap();
        let revision = doc.revision;

        doc.set_crlf(true);
        assert!(doc.is_dirty() && doc.revision != revision);
        assert!(!doc.changed_on_disk(), "外で変更されたとは扱わない");
        doc.set_crlf(false);
        assert!(!doc.is_dirty(), "元に戻せば未保存ではない");

        doc.set_encoding(Encoding::Utf8Bom);
        doc.set_crlf(true);
        doc.save_to(&path).unwrap();
        assert!(!doc.is_dirty());
        let expected = [b"\xEF\xBB\xBF".as_slice(), doc.text.replace('\n', "\r\n").as_bytes()].concat();
        assert_eq!(std::fs::read(&path).unwrap(), expected);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn roundtrip_keeps_encoding_and_line_endings() {
        let dir = std::env::temp_dir().join(format!("rustcode-doc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sjis.txt");
        let (bytes, _, _) = SHIFT_JIS.encode("日本語\r\nテスト\r\n");
        std::fs::write(&path, &bytes).unwrap();
        let mut doc = Document::open(1, &path).unwrap();
        assert_eq!(doc.encoding, Encoding::ShiftJis);
        assert_eq!(doc.text, "日本語\nテスト\n");
        assert!(!doc.is_dirty());
        doc.save_to(&path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), bytes.into_owned());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
