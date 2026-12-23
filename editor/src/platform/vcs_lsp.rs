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
        let mut dirs: Vec<_> = std::env::split_paths(&inherited).filter(|p| p.is_absolute()).collect();
        let cargo = std::env::home_dir().filter(|p| p.is_absolute()).map(|p| p.join(".cargo/bin"));
        for dir in cargo.into_iter().chain(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin", "/usr/sbin", "/sbin"].map(PathBuf::from)) {
            if !dirs.contains(&dir) { dirs.push(dir); }
        }
        std::env::join_paths(dirs).ok()
    }
    #[cfg(not(target_os = "macos"))]
    std::env::var_os("PATH")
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
