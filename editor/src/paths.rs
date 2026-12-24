use std::path::{Path, PathBuf};

// Only these native root-level system symlinks are interchangeable. Verify the
// link once; never resolve child entries, which may be moved, deleted, linked,
// or have distinct names on a case-sensitive volume.
#[cfg(target_os = "macos")]
pub(crate) fn mac_system_alias(path: &Path) -> Option<PathBuf> {
    const ALIASES: [(&str, &str); 3] =
        [("/tmp", "/private/tmp"), ("/var", "/private/var"), ("/etc", "/private/etc")];
    static VERIFIED: std::sync::OnceLock<[bool; ALIASES.len()]> = std::sync::OnceLock::new();
    for (index, (short, physical)) in ALIASES.into_iter().enumerate() {
        let (other, rest) = if let Ok(rest) = path.strip_prefix(short) {
            (physical, rest)
        } else if let Ok(rest) = path.strip_prefix(physical) {
            (short, rest)
        } else { continue };
        let verified = VERIFIED.get_or_init(|| ALIASES.map(|(short, physical)| {
            std::fs::read_link(short).is_ok_and(|target| Path::new("/").join(target) == Path::new(physical))
        }));
        return verified[index].then(|| Path::new(other).join(rest));
    }
    None
}

// A lexical relative path for Explorer entries, not a workspace-trust or
// filesystem access check. Keep every child component, including its case and
// symlink spelling, and accept the two verified system spellings on macOS.
pub(crate) fn explorer_relative<'a>(path: &'a Path, base: &Path) -> Option<&'a Path> {
    let relative = path.strip_prefix(base).ok();
    #[cfg(target_os = "macos")]
    let relative = relative.or_else(|| {
        let alias = mac_system_alias(base)?;
        path.strip_prefix(alias).ok()
    }).filter(|relative| !relative.components().any(|c| matches!(c, std::path::Component::ParentDir)));
    relative
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn explorer_relative_matches_only_the_verified_system_prefix() {
    for (short, physical) in [("/tmp", "/private/tmp"), ("/var", "/private/var"), ("/etc", "/private/etc")] {
        let short = Path::new(short);
        let physical = Path::new(physical);
        if mac_system_alias(short).is_none() { continue; }
        for (root, alias) in [(short, physical), (physical, short)] {
            let base = root.join("Workspace");
            let alternate = alias.join("Workspace");
            let file = alternate.join("Sub/Note.txt");
            assert_eq!(explorer_relative(&file, &base), Some(Path::new("Sub/Note.txt")));
            assert_eq!(explorer_relative(&alternate, &base), Some(Path::new("")));
            assert!(explorer_relative(&alias.join("Workspace-other/Note.txt"), &base).is_none());
            assert!(explorer_relative(&alias.join("workspace/Note.txt"), &base).is_none());
            assert!(explorer_relative(&alternate.join("../outside.txt"), &base).is_none());
            assert!(explorer_relative(&base.join("../outside.txt"), &base).is_none());
        }
    }
    assert!(mac_system_alias(Path::new("/private/tmp-other/Note.txt")).is_none());
    assert!(explorer_relative(Path::new("/Users/elsewhere/Note.txt"), Path::new("/private/tmp/work")).is_none());
}

/// 読み取り用の配布資材の場所。
#[cfg(target_os = "linux")]
pub fn app_root() -> PathBuf {
    crate::platform::paths::linux::roots().assets.clone()
}

#[cfg(target_os = "macos")]
pub fn app_root() -> PathBuf {
    crate::platform::paths::macos::roots().assets.clone()
}

/// アプリのルート。`RUSTCODE_HOME`、なければ exe から親をたどって `plugins` を持つフォルダー。
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn app_root() -> PathBuf {
    if let Some(home) = std::env::var_os("RUSTCODE_HOME") {
        return home.into();
    }
    let exe = std::env::current_exe().unwrap_or_default();
    exe.ancestors()
        .skip(1)
        .find(|dir| dir.join("plugins").is_dir())
        .or_else(|| exe.parent())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// ユーザーがプラグインを入れる場所。
pub fn plugins_dir() -> PathBuf {
    #[cfg(target_os = "linux")]
    return crate::platform::paths::linux::roots().user_plugins.clone();
    #[cfg(target_os = "macos")]
    return crate::platform::paths::macos::roots().user_plugins.clone();
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    app_root().join("plugins")
}

/// 同梱されたプラグインの読み取り場所。
pub fn bundled_plugins_dir() -> PathBuf {
    app_root().join("plugins")
}

/// 設定ファイルを保存する場所。Windows の既存の場所は変えない。
pub fn config_dir() -> PathBuf {
    #[cfg(target_os = "linux")]
    return crate::platform::paths::linux::roots().config.clone();
    #[cfg(target_os = "macos")]
    return crate::platform::paths::macos::roots().config.clone();
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    data_dir()
}

pub fn data_dir() -> PathBuf {
    #[cfg(target_os = "linux")]
    return crate::platform::paths::linux::roots().data.clone();
    #[cfg(target_os = "macos")]
    return crate::platform::paths::macos::roots().data.clone();
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    app_root().join("data")
}

// Return the stored basename without following the entry or conflating hard links.
// An inode alone is ambiguous when the same directory has two hard links to it.
#[cfg(target_os = "macos")]
pub(crate) fn mac_entry_name(path: &std::path::Path, meta: &std::fs::Metadata) -> Option<std::ffi::OsString> {
    use std::os::unix::fs::{DirEntryExt, MetadataExt};
    if !meta.file_type().is_symlink() && (meta.is_dir() || meta.nlink() == 1) {
        return path.canonicalize().ok()?.file_name().map(std::ffi::OsStr::to_owned);
    }
    let requested = path.file_name()?;
    let mut candidate = None;
    let mut ambiguous = false;
    for e in std::fs::read_dir(path.parent()?).ok()? {
        let e = e.ok()?;
        if e.ino() != meta.ino() { continue; }
        let name = e.file_name();
        if name == requested { return Some(name); }
        ambiguous |= candidate.is_some();
        candidate = Some(name);
    }
    if ambiguous { None } else { candidate }
}

/// The invalid-name serialization logic is tested even where the kernel refuses the fixture.
#[cfg(all(unix, test))]
pub(crate) fn write_non_utf8_fixture(path: &std::path::Path, contents: &str) -> bool {
    match std::fs::write(path, contents) {
        Ok(()) => true,
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        Err(e) if matches!(e.raw_os_error(), Some(libc::EINVAL | libc::EILSEQ)) => false,
        Err(e) => panic!("cannot create test fixture: {e}"),
    }
}

/// テストごとに新しい場所を確保し、失敗で途中から抜けた場合も後片付けする。
#[cfg(test)]
pub struct TempDir(pub PathBuf);

#[cfg(test)]
impl TempDir {
    pub fn new(tag: &str) -> Self {
        let dir = tempfile::Builder::new().prefix(&format!("rustcode-{tag}-")).tempdir().unwrap();
        // Windows では一時的にロックされることがあるので、下の Drop で削除を再試行する。
        Self(dir.keep())
    }

    pub fn file(&self, relative: &str, text: &str) -> PathBuf {
        let path = self.0.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }
}

#[cfg(test)]
impl Drop for TempDir {
    fn drop(&mut self) {
        remove_dir_retrying(&self.0);
    }
}

/// テストの一時フォルダーを消す。ウイルス対策ソフトなどが一瞬つかんでいて消せないことがあるので、
/// 少し待って何度かやり直す(消し残しが %TEMP% に増えないように)。
#[cfg(test)]
pub fn remove_dir_retrying(dir: &std::path::Path) {
    for _ in 0..100 {
        if std::fs::remove_dir_all(dir).is_ok() || !dir.exists() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}
