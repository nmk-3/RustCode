//! Git と言語サーバーが共有する実行ファイルとパスの扱い。
use std::path::{Path, PathBuf};

/// 作業フォルダー相対の PATH は、エディターから起動するツールの探索には使わない。
pub(crate) fn tool_path() -> Vec<PathBuf> {
    std::env::split_paths(&tool_path_env().unwrap_or_default())
        .filter(|dir| dir.is_absolute())
        .collect()
}

/// Finder-launched apps normally do not inherit interactive shell setup.
pub(crate) fn tool_path_env() -> Option<std::ffi::OsString> {
    #[cfg(target_os = "macos")]
    {
        let inherited = std::env::var_os("PATH").unwrap_or_default();
        macos_tool_path(&inherited, std::env::home_dir().as_deref())
    }
    #[cfg(not(target_os = "macos"))]
    std::env::var_os("PATH")
}

#[cfg(target_os = "macos")]
fn macos_tool_path(inherited: &std::ffi::OsStr, home: Option<&Path>) -> Option<std::ffi::OsString> {
    let mut dirs: Vec<_> = std::env::split_paths(inherited).filter(|dir| dir.is_absolute()).collect();
    // A colon is legal in a home directory's name, but cannot represent a single PATH entry.
    let cargo = home
        .filter(|p| p.is_absolute() && !p.as_os_str().as_encoded_bytes().contains(&b':'))
        .map(|p| p.join(".cargo/bin"));
    let defaults = ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin", "/usr/sbin", "/sbin"];
    for dir in cargo.into_iter().chain(defaults.map(PathBuf::from)) {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    std::env::join_paths(dirs).ok()
}

pub(crate) fn executables_on_path<'a>(
    dirs: &'a [PathBuf],
    name: &'a str,
    windows_extensions: &'a [&'a str],
) -> impl Iterator<Item = PathBuf> + 'a {
    let extensions = if cfg!(windows) { windows_extensions } else { &[""] };
    dirs.iter()
        .filter(|dir| dir.is_absolute())
        .flat_map(move |dir| extensions.iter().map(move |ext| dir.join(format!("{name}{ext}"))))
        .filter(|path| is_executable(path))
}

fn is_executable(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            meta.is_file() && meta.permissions().mode() & 0o111 != 0
        }
        #[cfg(not(unix))]
        meta.is_file()
    })
}

#[cfg(unix)]
fn push_encoded(out: &mut String, bytes: &[u8]) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for &b in bytes {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push('%');
            out.push(char::from(HEX[(b >> 4) as usize]));
            out.push(char::from(HEX[(b & 15) as usize]));
        }
    }
}

/// Unix では、文字列に変換できない名前や逆斜線を含む名前も区別する。
#[cfg(unix)]
pub(crate) fn native_path_key(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut key = String::new();
    push_encoded(&mut key, path.as_os_str().as_bytes());
    key
}

#[cfg(unix)]
pub(crate) fn path_to_uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut uri = String::from("file://");
    let bytes = path.as_os_str().as_bytes();
    if !bytes.starts_with(b"/") {
        uri.push('/');
    }
    push_encoded(&mut uri, bytes);
    uri
}

#[cfg(unix)]
pub(crate) fn uri_to_path(uri: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.split(['?', '#']).next()?;
    let slash = rest.find('/')?;
    let (host, path) = rest.split_at(slash);
    if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
        return None;
    }
    let mut path = path.bytes();
    let mut decoded = Vec::new();
    while let Some(b) = path.next() {
        let b = if b == b'%' {
            let high = char::from(path.next()?).to_digit(16)?;
            let low = char::from(path.next()?).to_digit(16)?;
            (high * 16 + low) as u8
        } else {
            b
        };
        if b == 0 {
            return None;
        }
        decoded.push(b);
    }
    Some(PathBuf::from(std::ffi::OsString::from_vec(decoded)))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[cfg(target_os = "macos")]
    #[test]
    fn finder_path_adds_absolute_tool_roots_but_not_workspace_relative_entries() {
        let dir_list = |home: &str| {
            let inherited = std::ffi::OsStr::new(":/usr/bin:.:tools:/bin:");
            let path = macos_tool_path(inherited, Some(Path::new(home))).unwrap();
            std::env::split_paths(&path).collect::<Vec<_>>()
        };
        let paths = dir_list("/Users/test");
        let expected = ["/usr/bin", "/bin", "/Users/test/.cargo/bin", "/opt/homebrew/bin", "/usr/local/bin", "/usr/sbin", "/sbin"];
        assert_eq!(paths, expected.map(PathBuf::from));
        for home in ["relative", "/Users/a:b"] {
            let paths = dir_list(home);
            assert!(paths.iter().all(|p| p.is_absolute()));
            assert!(!paths.iter().any(|p| p.ends_with(".cargo/bin")));
            assert!(paths.contains(&PathBuf::from("/opt/homebrew/bin")));
        }
    }

    #[test]
    fn executable_discovery_skips_relative_and_non_executable_candidates() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().canonicalize().unwrap();
        let path = dir.join("rustcode-test-tool");
        std::fs::write(&path, b"").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let dirs = [PathBuf::from("."), dir];
        assert_eq!(executables_on_path(&dirs, "rustcode-test-tool", &[]).next(), None);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(executables_on_path(&dirs, "rustcode-test-tool", &[]).next(), Some(path));
    }
}
