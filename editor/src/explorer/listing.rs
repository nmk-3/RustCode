//! ディレクトリの読み取りと、ファイル名の検証(UI に依存しない部分)。
#[cfg(windows)]
use std::path::Component;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
}

/// フォルダーが先、その中は大文字小文字を区別しない名前順。
pub fn sort_entries(entries: &mut [Entry]) {
    entries.sort_by_cached_key(|e| (!e.is_dir, e.name.to_lowercase(), e.name.clone()));
}

/// `dir` の中身を読む。`.git` は表示しない。
pub fn read_entries(dir: &Path) -> Result<Vec<Entry>, String> {
    let read = std::fs::read_dir(dir).map_err(|e| e.to_string())?;
    let mut entries = Vec::new();
    for item in read.flatten() {
        let raw = item.file_name();
        if is_git(&raw) {
            continue;
        }
        let path = item.path();
        let is_dir = match item.file_type() {
            // リンクは指している先の種類で扱う。
            Ok(t) if t.is_symlink() => path.is_dir(),
            Ok(t) => t.is_dir(),
            Err(_) => false,
        };
        entries.push(Entry { name: raw.to_string_lossy().into_owned(), path, is_dir });
    }
    sort_entries(&mut entries);
    Ok(entries)
}

/// `.git` か。Windows では大文字と小文字を区別しない。
fn is_git(name: &std::ffi::OsStr) -> bool {
    if cfg!(any(windows, target_os = "macos")) { name.eq_ignore_ascii_case(".git") } else { name == ".git" }
}

/// ルートからの相対パスが `.git` の中か。
pub fn under_git(relative: &Path) -> bool {
    relative.components().next().is_some_and(|c| is_git(c.as_os_str()))
}

/// ファイル名として使えるかを調べる(存在確認はしない)。
pub fn validate_name(name: &str) -> Result<(), String> {
    if name.trim().is_empty() {
        return Err(crate::i18n::t("Enter a name").into_owned());
    }
    if name == "." || name == ".." {
        return Err(crate::i18n::t("\".\" and \"..\" cannot be used").into_owned());
    }
    if name.contains('/') || (cfg!(windows) && name.contains('\\')) {
        return Err(crate::i18n::t("A name cannot contain path separators (/ \\)").into_owned());
    }
    if name.chars().any(|c| c.is_control() || (cfg!(windows) && "<>:\"|?*".contains(c))) {
        return Err(crate::i18n::t("The name contains invalid characters (< > : \" | ? *)").into_owned());
    }
    #[cfg(windows)]
    validate_windows_name(name)?;
    Ok(())
}

#[cfg(windows)]
fn validate_windows_name(name: &str) -> Result<(), String> {
    if name.ends_with('.') || name.ends_with(' ') {
        return Err(crate::i18n::t("A name cannot end with a period or space").into_owned());
    }
    let stem = name.split('.').next().unwrap_or(name).trim_end().to_ascii_uppercase();
    let numbered = |prefix: &str| {
        stem.strip_prefix(prefix)
            .is_some_and(|n| n.len() == 1 && n.chars().all(|c| matches!(c, '1'..='9')))
    };
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") || numbered("COM") || numbered("LPT") {
        return Err(crate::i18n::t("This is a reserved name in Windows").into_owned());
    }
    Ok(())
}

/// Windows は末尾のピリオドと空白を取り除くので、そういう名前を含むパスは別の項目を指してしまう。
#[cfg(windows)]
pub fn windows_would_trim(path: &Path) -> bool {
    path.components().any(|c| match c {
        Component::Normal(name) => {
            let bytes = name.as_encoded_bytes();
            bytes.ends_with(b".") || bytes.ends_with(b" ")
        }
        _ => false,
    })
}

#[cfg(not(windows))]
pub fn windows_would_trim(_path: &Path) -> bool {
    false
}

/// `dir` の下に `name` を作る(または改名する)ときのパス。
/// `renaming` は改名元。大文字小文字だけの変更は許可する。
pub fn target_path(dir: &Path, name: &str, renaming: Option<&Path>) -> Result<PathBuf, String> {
    validate_name(name)?;
    // そういう名前を改名すると、別の項目が対象になる。
    if renaming.is_some_and(windows_would_trim) {
        return Err(crate::i18n::t("Items ending in a period or space cannot be renamed here").into_owned());
    }
    let target = dir.join(name);
    #[cfg(windows)]
    let source = renaming.and_then(Path::file_name);
    #[cfg(windows)]
    let same_file = renaming.is_some_and(|from| {
        crate::lsp::resolved_path_key(from) == crate::lsp::resolved_path_key(&target)
            // 小文字化が同じでも別のファイルのことがある(区別するフォルダーや K と U+212A)。
            // 改名は上書きするので、指定どおりの名前が他にないことを確かめる。
            && (source == Some(name.as_ref()) || !has_exact_name(dir, name))
            // When a remote filesystem cannot resolve the stored spelling,
            // allow the case-only attempt; native rename is still no-replace.
            || source.is_some_and(|old| old.eq_ignore_ascii_case(std::ffi::OsStr::new(name)))
                && !has_exact_name(dir, name)
    });
    #[cfg(target_os = "macos")]
    let same_file = renaming.is_some_and(|from| from == target || same_directory_entry(from, &target));
    #[cfg(not(any(windows, target_os = "macos")))]
    let same_file = renaming == Some(target.as_path());
    if !same_file && std::fs::symlink_metadata(&target).is_ok() {
        return Err(crate::i18n::tf("\"{name}\" already exists", &[("name", &name)]));
    }
    Ok(target)
}

// Equality of inodes alone is not equality of directory entries (hard links).
// Confirm the stored basename without following symlinks or merging sibling hard links.
#[cfg(target_os = "macos")]
fn same_directory_entry(from: &Path, to: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let (Ok(a), Ok(b)) = (from.symlink_metadata(), to.symlink_metadata()) else { return false };
    if a.dev() != b.dev() || a.ino() != b.ino() { return false; }
    from.parent() == to.parent()
        && crate::paths::mac_entry_name(from, &a).is_some_and(|name| crate::paths::mac_entry_name(to, &b) == Some(name))
}

// Do not downgrade to a replacing rename if the mounted filesystem lacks support.
// This is the no-overwrite guarantee; target_path's checks are only for feedback.
#[cfg(target_os = "macos")]
pub(super) fn rename_entry(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both C strings are live and terminated for this call.
    let rc = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
    if rc == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

#[cfg(windows)]
pub(super) fn rename_entry(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
    let wide = |p: &Path| -> std::io::Result<Vec<u16>> {
        let absolute = std::path::absolute(p)?;
        if windows_would_trim(&absolute) { return Err(std::io::ErrorKind::InvalidInput.into()); }
        let mut name: Vec<u16> = absolute.as_os_str().encode_wide().collect();
        // For long normal paths, use Win32 verbatim spelling. Absolute() has
        // normalized path separators and dot components before this conversion.
        if name.len() >= 248 && !name.starts_with(&[92, 92, 63, 92]) {
            use std::path::{Component, Prefix};
            let Some(Component::Prefix(prefix)) = absolute.components().next() else {
                return Err(std::io::ErrorKind::InvalidInput.into());
            };
            match prefix.kind() {
                Prefix::Disk(_) => { drop(name.splice(..0, [92, 92, 63, 92])); }
                Prefix::UNC(_, _) => { drop(name.splice(..2, [92, 92, 63, 92, 85, 78, 67, 92])); }
                _ => return Err(std::io::ErrorKind::InvalidInput.into()),
            };
        }
        if name.is_empty() || name.contains(&0) || name.len() >= 32768 {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        name.push(0);
        Ok(name)
    };
    let from = wide(from)?;
    let to = wide(to)?;
    // SAFETY: terminated, live UTF-16 strings. Flags=0: no replace or cross-volume copy.
    // Native case-only rename may succeed on case-insensitive filesystems; otherwise fail closed.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } != 0 { Ok(()) }
    else { Err(std::io::Error::last_os_error()) }
}

#[cfg(target_os = "linux")]
pub(super) fn rename_entry(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both strings are live and NUL-terminated. No replacing fallback on
    // an older kernel/filesystem that cannot honor RENAME_NOREPLACE.
    let rc = unsafe { libc::renameat2(libc::AT_FDCWD, from.as_ptr(), libc::AT_FDCWD,
        to.as_ptr(), libc::RENAME_NOREPLACE) };
    if rc == 0 { return Ok(()); }
    let error = std::io::Error::last_os_error();
    // NFS/SSHFS and older kernels may not implement the exclusive primitive.
    // Never fall back to a rename that could silently replace another file.
    if matches!(error.raw_os_error(), Some(libc::ENOSYS | libc::EOPNOTSUPP)) {
        return Err(std::io::Error::new(std::io::ErrorKind::Unsupported,
            "This filesystem does not support a safe no-overwrite rename"));
    }
    Err(error)
}


#[cfg(windows)]
fn has_exact_name(dir: &Path, name: &str) -> bool {
    std::fs::read_dir(dir).is_ok_and(|read| read.flatten().any(|item| item.file_name() == name))
}

/// `path` が `from` 以下なら、`to` 以下に置き換えたパスを返す。
pub fn remap(path: &Path, from: &Path, to: &Path) -> Option<PathBuf> {
    let rest = path.strip_prefix(from).ok()?;
    Some(if rest.as_os_str().is_empty() { to.to_path_buf() } else { to.join(rest) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rustcode-explorer-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn folders_first_case_insensitive_and_git_hidden() {
        let dir = temp("sort");
        std::fs::create_dir(dir.join(".git")).unwrap();
        std::fs::create_dir(dir.join("src")).unwrap();
        std::fs::create_dir(dir.join("Docs")).unwrap();
        for name in ["b.txt", "A.txt", ".gitignore", "日本語.md"] {
            std::fs::write(dir.join(name), "").unwrap();
        }
        let names: Vec<String> = read_entries(&dir).unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["Docs", "src", ".gitignore", "A.txt", "b.txt", "日本語.md"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn missing_directory_is_an_error_not_a_panic() {
        let dir = crate::paths::TempDir::new("explorer-missing");
        assert!(read_entries(&dir.0.join("missing")).is_err());
    }

    #[test]
    fn name_validation() {
        for ok in ["main.rs", ".env", "a..b", "日本語 メモ.txt", "console.log", "COM10"] {
            assert!(validate_name(ok).is_ok(), "{ok}");
        }
        for bad in ["", "  ", ".", "..", "a/b", "a\0b"] {
            assert!(validate_name(bad).is_err(), "{bad:?}");
        }
        for name in ["a\\b", "..\\x", "a:b", "x?", "end.", "end ", "nul", "con.txt", "Com1"] {
            assert_eq!(validate_name(name).is_err(), cfg!(windows), "{name:?}");
        }
    }

    #[test]
    fn target_must_not_exist_except_case_change() {
        let dir = temp("target");
        let file = dir.join("readme.md");
        std::fs::write(&file, "").unwrap();
        assert!(target_path(&dir, "readme.md", None).is_err());
        assert_eq!(target_path(&dir, "README.md", Some(&file)).unwrap(), dir.join("README.md"));
        assert_eq!(target_path(&dir, "new.md", None).unwrap(), dir.join("new.md"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn case_only_rename_never_replaces_another_file() {
        let dir = temp("kelvin");
        // Rust の小文字化では同じでも、NTFS では別の名前(U+212A は KELVIN SIGN)。
        let file = dir.join("k.txt");
        std::fs::write(&file, "k").unwrap();
        let kelvin = dir.join("\u{212A}.txt");
        let alias = kelvin.try_exists().unwrap();
        if !alias { std::fs::write(&kelvin, "kelvin").unwrap(); }
        assert_eq!(target_path(&dir, "\u{212A}.txt", Some(&file)).is_ok(), alias);
        assert!(target_path(&dir, "K.txt", Some(&file)).is_ok());
        assert!(target_path(&dir, "k.txt", Some(&file)).is_ok());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn unix_names_are_not_trimmed_or_folded() {
        let dir = crate::paths::TempDir::new("explorer-unix");
        let source = dir.file("readme.", "first");
        let target = dir.0.join("README.");
        let alias = target.try_exists().unwrap();
        if !alias { std::fs::write(&target, "second").unwrap(); }
        assert!(!windows_would_trim(&source));
        assert_eq!(target_path(&dir.0, "README.", Some(&source)).is_ok(), alias);
        assert_eq!(target_path(&dir.0, "readme ", Some(&source)).unwrap(), dir.0.join("readme "));
        assert_eq!(std::fs::read_to_string(&target).unwrap(), if alias { "first" } else { "second" });
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn exclusive_rename_never_replaces_a_destination_appearing_after_preflight() {
        let dir = crate::paths::TempDir::new("exclusive-rename");
        let source = dir.file("source.txt", "source contents");
        let target = target_path(&dir.0, "target.txt", Some(&source)).unwrap();
        std::fs::write(&target, "destination contents").unwrap();
        assert!(rename_entry(&source, &target).is_err());
        assert_eq!(std::fs::read_to_string(&source).unwrap(), "source contents");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "destination contents");
        let free = target_path(&dir.0, "free.txt", Some(&source)).unwrap();
        rename_entry(&source, &free).unwrap();
        assert_eq!(std::fs::read_to_string(&free).unwrap(), "source contents");
        assert!(!source.exists());
        let upper = target_path(&dir.0, "FREE.TXT", Some(&free)).unwrap();
        match rename_entry(&free, &upper) {
            Ok(()) => assert!(std::fs::read_dir(&dir.0).unwrap().any(|e| e.unwrap().file_name() == "FREE.TXT")),
            Err(e) => {
                // Some case-insensitive mounts reject a case-only exclusive rename.
                assert!(upper.exists() && free.exists(), "unexpected failure: {e}");
                assert_eq!(std::fs::read_to_string(&free).unwrap(), "source contents");
            }
        }
        let a = dir.0.join("folder-a");
        let b = dir.0.join("folder-b");
        std::fs::create_dir(&a).unwrap();
        let pending = target_path(&dir.0, "folder-b", Some(&a)).unwrap();
        std::fs::create_dir(&b).unwrap();
        assert!(rename_entry(&a, &pending).is_err());
        assert!(a.is_dir() && b.is_dir());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn exclusive_rename_accepts_equivalent_spellings_but_never_replaces_a_sibling() {
        let dir = crate::paths::TempDir::new("mac-rename");
        for (source, target) in [("Note.txt", "note.txt"), ("caf\u{e9}", "cafe\u{301}")] {
            let from = dir.file(source, "item");
            let to = target_path(&dir.0, target, Some(&from)).unwrap();
            let case_sensitive = !dir.0.join("NOTE.TXT").try_exists().unwrap();
            if let Err(error) = rename_entry(&from, &to) {
                // XNU may deny EXCL for normalization-only aliases on a case-sensitive
                // volume. Fail closed rather than using a replacing rename.
                assert!(case_sensitive && source == "caf\u{e9}" && error.kind() == std::io::ErrorKind::AlreadyExists, "{error}");
                assert_eq!(std::fs::read(&from).unwrap(), b"item");
                continue;
            }
            let names: Vec<_> = std::fs::read_dir(&dir.0).unwrap().map(|e| e.unwrap().file_name()).collect();
            assert!(names.iter().any(|n| n == target), "{names:?}");
            assert!(!names.iter().any(|n| n == source), "{names:?}");
            assert_eq!(std::fs::read(&to).unwrap(), b"item");
        }
        let from = dir.file("source", "keep");
        let hard = dir.0.join("other-entry");
        std::fs::hard_link(&from, &hard).unwrap();
        assert!(target_path(&dir.0, "other-entry", Some(&from)).is_err());
        let later = target_path(&dir.0, "appeared-later", Some(&from)).unwrap();
        std::fs::write(&later, "original").unwrap();
        assert!(rename_entry(&from, &later).is_err());
        assert_eq!(std::fs::read(&from).unwrap(), b"keep");
        assert_eq!(std::fs::read(&later).unwrap(), b"original");
    }

    #[cfg(windows)]
    #[test]
    fn names_windows_would_trim_are_not_renamed() {
        let dir = temp("dotted");
        // `a.` は `\\?\` でしか作れず、普通の API に渡すと隣の `a` を指してしまう。
        let verbatim = PathBuf::from(format!(r"\\?\{}", dir.display()));
        std::fs::write(verbatim.join("a"), "").unwrap();
        std::fs::write(verbatim.join("a."), "").unwrap();
        assert!(target_path(&dir, "b", Some(&dir.join("a."))).is_err());
        assert!(target_path(&dir, "b", Some(&dir.join("a"))).is_ok());
        // 削除も同じ理由で断る。
        assert!(windows_would_trim(&dir.join("a.")) && windows_would_trim(&dir.join("x ").join("a")));
        assert!(!windows_would_trim(&dir.join(".env")));
        std::fs::remove_dir_all(verbatim).unwrap();
    }

    #[test]
    fn remap_follows_renamed_folders() {
        let base = Path::new("workspace");
        let from = base.join("old");
        let to = base.join("new");
        assert_eq!(remap(&from.join("a").join("b"), &from, &to), Some(to.join("a").join("b")));
        assert_eq!(remap(&from, &from, &to), Some(to.clone()));
        assert_eq!(remap(&base.join("older"), &from, &to), None);
    }
}
