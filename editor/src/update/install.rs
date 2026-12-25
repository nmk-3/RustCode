//! セットアップ版の識別、配布物の検証と通常終了時の引き渡し。
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

use ring::digest::{Context, SHA256};

use super::release::{self, Release};
use super::{CURRENT, Failure};

#[cfg(windows)]
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{FF7ABEB1-9F9B-46F7-8469-BEF3A53259AA}_is1";

#[cfg(windows)]
fn registered_root() -> Option<PathBuf> {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WOW64_64KEY};

    let key = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(UNINSTALL_KEY, KEY_READ | KEY_WOW64_64KEY)
        .ok()?;
    let location: std::ffi::OsString = key.get_value("InstallLocation").ok()?;
    let version: String = key.get_value("DisplayVersion").ok()?;
    if version != CURRENT || std::env::var_os("RUSTCODE_HOME").is_some() {
        return None;
    }
    let root = PathBuf::from(location);
    let exe = std::env::current_exe().ok()?;
    if !root.is_absolute() || root.join("rustcode.exe").canonicalize().ok()? != exe.canonicalize().ok()? {
        return None;
    }
    Some(root)
}

#[cfg(not(windows))]
fn registered_root() -> Option<PathBuf> {
    None
}

/// Map only bundled language IDs to fixed Inno Setup language names.
const SETUP_LANGUAGES: [(&str, &str); 10] = [
    ("en", "en"), ("ja", "ja"), ("zh-CN", "zhCN"), ("zh-TW", "zhTW"),
    ("ko", "ko"), ("fr", "fr"), ("de", "de"), ("es", "es"),
    ("pt-BR", "ptBR"), ("ru", "ru"),
];

fn setup_language(id: &str) -> &'static str {
    SETUP_LANGUAGES.iter().find(|(tag, _)| tag.eq_ignore_ascii_case(id))
        .map_or("en", |(_, setup)| *setup)
}

/// Registry-selected initial language, only for the registered running Setup build.
#[cfg(windows)]
pub(crate) fn selected_language() -> Option<String> {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WOW64_64KEY};

    let root = registered_root()?;
    let key = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(UNINSTALL_KEY, KEY_READ | KEY_WOW64_64KEY).ok()?;
    let id = decode_setup_string(&setup_value(&key, "RustCodeLanguage")?, 32)?;
    if registered_root().as_ref() != Some(&root) {
        return None;
    }
    SETUP_LANGUAGES.iter().find(|(tag, _)| tag.eq_ignore_ascii_case(&id))
        .map(|(tag, _)| (*tag).to_owned())
}

/// The Setup handshake uses only very small, ordinary registry strings.
#[cfg(windows)]
fn setup_value(key: &winreg::RegKey, name: &str) -> Option<winreg::RegValue> {
    // Avoid retrieving very large user-editable values.
    if key.query_info().ok()?.max_value_len > 64 * 1024 {
        return None;
    }
    key.get_raw_value(name).ok()
}

#[cfg(windows)]
fn setup_version(key: &winreg::RegKey, name: &str) -> Option<String> {
    decode_setup_version(&setup_value(key, name)?)
}

#[cfg(windows)]
fn decode_setup_version(raw: &winreg::RegValue) -> Option<String> {
    decode_setup_string(raw, 64).filter(|s| s.bytes().all(|b| b.is_ascii_digit() || b == b'.'))
}

#[cfg(windows)]
fn decode_setup_string(raw: &winreg::RegValue, limit: usize) -> Option<String> {
    use winreg::enums::REG_SZ;
    if raw.vtype != REG_SZ || raw.bytes.len() < 4 || raw.bytes.len() > limit || !raw.bytes.len().is_multiple_of(2) {
        return None;
    }
    let mut words = raw.bytes.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c));
    if words.next_back() != Some(0) {
        return None;
    }
    // Supported IDs and versions are ASCII; reject embedded NULs and malformed UTF-16.
    words.map(|w| u8::try_from(w).ok().filter(u8::is_ascii_graphic).map(char::from)).collect()
}

/// 更新専用の場所だけに書く。ジャンクションやリンクの先は使わない。
fn link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0 // FILE_ATTRIBUTE_REPARSE_POINT
    }
    #[cfg(not(windows))]
    meta.is_symlink()
}

fn directory(root: &Path) -> Result<PathBuf, Failure> {
    let mut dir = root.to_path_buf();
    for part in ["data", "updates"] {
        dir.push(part);
        if let Err(e) = fs::create_dir(&dir)
            && e.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(Failure::Disk);
        }
        let meta = dir.symlink_metadata().map_err(|_| Failure::Disk)?;
        if !meta.is_dir() || link(&meta) {
            return Err(Failure::Disk);
        }
    }
    Ok(dir)
}

pub(super) struct Installation {
    root: PathBuf,
    pub cache: PathBuf,
    /// 設定がオフのウィンドウも含めて、実行中は共有ロックを取る。
    windows: File,
}

impl Installation {
    pub fn detect() -> Option<Self> {
        let installation = Self::open(registered_root()?).ok()?;
        // セットアップ自身の実行中には消せないため、更新後の初回起動で片付ける。
        cleanup_old(&installation.cache, CURRENT);
        Some(installation)
    }

    pub(super) fn open(root: PathBuf) -> Result<Self, Failure> {
        let cache = directory(&root)?;
        let windows = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(cache.join("windows.lock"))
            .map_err(|_| Failure::Disk)?;
        windows.try_lock_shared().map_err(|_| Failure::Disk)?;
        Ok(Self { root, cache, windows })
    }

    /// Read release notes only for a successfully installed, registered older-to-newer update.
    #[cfg(windows)]
    pub(super) fn release_notes(&self) -> super::super::archive::Notes {
        use super::super::archive::Notes;
        use winreg::RegKey;
        use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WOW64_64KEY};
        let read_evidence = || {
            let key = RegKey::predef(HKEY_CURRENT_USER)
                .open_subkey_with_flags(UNINSTALL_KEY, KEY_READ | KEY_WOW64_64KEY).ok()?;
            let prior = setup_version(&key, "RustCodeUpdatedFrom")?;
            let target = setup_version(&key, "RustCodeUpdateVersion")?;
            // Recheck the same registered executable/root after reading the event.
            (registered_root().as_ref() == Some(&self.root)
                && directory(&self.root).is_ok_and(|cache| cache == self.cache))
                .then_some((prior, target))
        };
        let pair = read_evidence();
        Notes::open_setup(&self.cache, &self.root.join("RELEASE_NOTES.md"),
            pair.as_ref().map(|(prior, target)| (prior.as_str(), target.as_str())))
    }

    pub(super) fn last_window(&self) -> bool {
        self.windows.unlock().is_ok() && self.windows.try_lock().is_ok()
    }

    pub fn apply(self, ready: Ready) {
        if !self.last_window()
            || registered_root().as_ref() != Some(&self.root)
            || !directory(&self.root).is_ok_and(|cache| cache == self.cache)
            || ready.path != self.cache.join(release::filename(&ready.version))
        {
            return;
        }
        // 開いている間に別ウィンドウでオフにされた場合も適用しない。
        let settings = self.root.join("data/settings.json");
        if !settings
            .try_exists()
            .is_ok_and(|exists| !exists || crate::settings::Settings::read(&settings).is_some_and(|s| s.auto_update))
        {
            return;
        }
        // シェルを経由しない。既存のインストール先とバージョンはセットアップ側でも確認する。
        // Only update a currently active bundled language. English is built in;
        // a third-party language pack is user data and must not select another bundle.
        let language = crate::i18n::effective_language();
        let _ = installer(&self.root, &ready.path, &language).spawn();
    }
}

fn installer(root: &Path, path: &Path, language: &str) -> Command {
    let mut setup = Command::new(path);
    setup
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .args([
            "/VERYSILENT",
            "/SUPPRESSMSGBOXES",
            "/SP-",
            "/NORESTART",
            "/NOCLOSEAPPLICATIONS",
            "/NORESTARTAPPLICATIONS",
            concat!("/RUSTCODEUPDATE=", env!("CARGO_PKG_VERSION")),
        ])
        .arg(format!("/LANG={}", setup_language(language)));
    setup
}

#[cfg(test)]
mod language_tests {
    use super::*;

    #[test]
    fn updater_selects_only_a_fixed_bundled_language() {
        for (tag, expected) in SETUP_LANGUAGES {
            let command = installer(Path::new("."), Path::new("setup.exe"), tag);
            let expected = format!("/LANG={expected}");
            assert!(command.get_args().any(|arg| arg == expected.as_str()));
        }
        assert_eq!(setup_language("ZH-cn"), "zhCN");
        assert_eq!(setup_language("custom-pack"), "en");
        assert_eq!(setup_language("ja /DIR=C:\\elsewhere"), "en");
    }
}

/// 適用済みや飛び越えた旧版のセットアップを片付ける。新しい版のキャッシュは残す。
pub(super) fn cleanup_old(cache: &Path, current: &str) {
    let Some(current) = release::numbers(current) else {
        return;
    };
    let Ok(entries) = fs::read_dir(cache) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(version) = release::version_of_filename(name).and_then(release::numbers) else { continue };
        if version > current {
            continue;
        }
        let path = entry.path();
        if path.symlink_metadata().is_ok_and(|m| m.is_file() && !link(&m)) {
            let _ = fs::remove_file(path);
        }
    }
}

pub(super) struct Ready {
    pub version: String,
    path: PathBuf,
    /// Windows では検証開始から CreateProcess が終わるまで上書きと削除を拒む。
    _verified: File,
}

fn cancelled(stop: &AtomicBool) -> Result<(), Failure> {
    if stop.load(Ordering::Relaxed) {
        Err(Failure::Cancelled)
    } else {
        Ok(())
    }
}

/// 読み取る量を実際に制限する。HTTP の Content-Length だけには頼らない。
fn verify(
    mut source: impl Read,
    mut destination: impl Write,
    release: &Release,
    stop: &AtomicBool,
) -> Result<(), Failure> {
    let mut hash = Context::new(&SHA256);
    let mut left = release.size;
    let mut buf = vec![0; 64 * 1024];
    loop {
        cancelled(stop)?;
        let count = source.read(&mut buf).map_err(|_| Failure::Network)?;
        if count == 0 {
            break;
        }
        left = left.checked_sub(count as u64).ok_or(Failure::Invalid)?;
        hash.update(&buf[..count]);
        destination.write_all(&buf[..count]).map_err(|_| Failure::Disk)?;
    }
    if left != 0 || hash.finish().as_ref() != release.sha256 {
        return Err(Failure::Invalid);
    }
    Ok(())
}

fn checked(path: &Path, release: &Release, stop: &AtomicBool) -> Result<Ready, Failure> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1).custom_flags(0x0020_0000); // FILE_SHARE_READ | FILE_FLAG_OPEN_REPARSE_POINT
    }
    let file = options.open(path).map_err(|_| Failure::Disk)?;
    let meta = file.metadata().map_err(|_| Failure::Disk)?;
    if !meta.is_file() || link(&meta) || meta.len() != release.size {
        return Err(Failure::Invalid);
    }
    verify(&file, std::io::sink(), release, stop)?;
    Ok(Ready {
        version: release.version.clone(),
        path: path.into(),
        _verified: file,
    })
}

pub(super) fn prepare<R: Read>(
    cache: &Path,
    release: &Release,
    stop: &AtomicBool,
    fetch: impl FnOnce() -> Result<R, Failure>,
) -> Result<Ready, Failure> {
    cancelled(stop)?;
    let path = cache.join(release::filename(&release.version));
    // キャッシュも毎回 GitHub の最新応答と照合する。ローカルの情報だけで実行することはない。
    if let Ok(ready) = checked(&path, release, stop) {
        return Ok(ready);
    }
    cancelled(stop)?;
    let mut tmp = tempfile::NamedTempFile::new_in(cache).map_err(|_| Failure::Disk)?;
    verify(fetch()?, &mut tmp, release, stop)?;
    tmp.as_file().sync_all().map_err(|_| Failure::Disk)?;
    cancelled(stop)?;
    // ほかのウィンドウが同じものを先に用意した場合も、最終的に使うファイルを検証する。
    if tmp.persist(&path).is_err() && !path.is_file() {
        return Err(Failure::Disk);
    }
    checked(&path, release, stop)
}

#[cfg(all(windows, test))]
mod setup_notes_tests {
    #[test]
    fn setup_version_values_are_bounded_typed_and_unambiguous() {
        use super::{decode_setup_string, decode_setup_version};
        use winreg::{RegValue, enums::{REG_SZ, REG_BINARY}};
        let value = |s: &str| RegValue { bytes: s.encode_utf16().flat_map(u16::to_le_bytes).collect(), vtype: REG_SZ };
        assert_eq!(decode_setup_version(&value("0.2.1\0")), Some("0.2.1".into()));
        assert_eq!(decode_setup_string(&value("pt-BR\0"), 32), Some("pt-BR".into()));
        assert!(decode_setup_string(&value("ja\0extra\0"), 32).is_none());
        assert!(decode_setup_string(&value(&format!("{}\0", "x".repeat(16))), 32).is_none());
        for bad in ["0.2.1", "0.2.1\0\0", "0.2.1\0extra\0", "0.２.1\0", "0.2.1-beta\0"] {
            assert!(decode_setup_version(&value(bad)).is_none(), "{bad:?}");
        }
        let mut binary = value("0.2.1\0");
        binary.vtype = REG_BINARY;
        assert!(decode_setup_version(&binary).is_none());
        assert!(decode_setup_version(&value(&format!("{}\0", "0".repeat(64)))).is_none());
        let mut odd = value("0.2.1\0");
        odd.bytes.pop();
        assert!(decode_setup_version(&odd).is_none());
    }
}
