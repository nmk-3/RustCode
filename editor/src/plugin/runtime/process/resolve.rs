//! `command[0]` から、起動するファイルを決める。
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use crate::plugin::guard::{inside, probe_is_safe};
#[cfg(windows)]
use crate::plugin::guard::reject_python_launcher;

/// 拡張子を省略したときに、順に試すもの。
#[cfg(windows)]
const EXTENSIONS: [&str; 4] = ["exe", "com", "cmd", "bat"];

#[cfg(windows)]
fn existing_file(path: &Path) -> Option<PathBuf> {
    let has_extension = path
        .extension()
        .is_some_and(|e| EXTENSIONS.iter().any(|known| e.eq_ignore_ascii_case(known)));
    let candidates = std::iter::once(path.to_path_buf())
        .filter(|_| has_extension)
        .chain(EXTENSIONS.iter().filter(|_| !has_extension).map(|extension| {
            let mut name = path.as_os_str().to_owned();
            name.push(".");
            name.push(extension);
            PathBuf::from(name)
        }));
    // Microsoft Store の python.exe のような別名は、リンクをたどると開けないので、たどらない。
    candidates.into_iter().find(|p| p.symlink_metadata().is_ok_and(|m| !m.is_dir()))
}

/// 区切り文字を含めばプラグインフォルダー基準、名前だけなら PATH(`search`)から探す。
///
/// 名前だけの指定では、プラグインフォルダーや今のフォルダーにある同名のファイルを拾わない。
/// 確認の画面に "python" と出したものが、同梱の python.exe にすり替わらないようにするため。
///
/// 起動は UI スレッドで行うので、ネットワークの場所(`\\サーバー\共有` や、プラグインと別の
/// ネットワークドライブ)は調べも起動もしない。つながらないと、アプリ全体が何十秒も止まる。
#[cfg(windows)]
pub(super) fn program(name: &str, dir: &Path, search: Option<&OsStr>) -> Result<PathBuf, String> {
    let dir = std::path::absolute(dir).map_err(|e| crate::tr!("Cannot resolve the plugin folder: {error}", error = e))?;
    if name.contains(['/', '\\']) {
        let path = dir.join(name);
        // "D:sub/tool.exe" はプラグインのフォルダーにつながらず、ドライブの「今のフォルダー」を指す。
        if !path.is_absolute() || !probe_is_safe(&path, Some(&dir)) {
            return Err(crate::tr!(
                "Programs on network locations or on paths without a drive cannot be started: {path}",
                path = path.display()
            ));
        }
        let program = existing_file(&path).ok_or_else(|| crate::tr!("The program does not exist: {path}", path = path.display()))?;
        reject_python_launcher(&program)?;
        return Ok(program);
    }
    let missing = || crate::tr!("The program \"{name}\" was not found in PATH (check that it is installed)", name = name);
    if name.contains(':') {
        return Err(missing());
    }
    let search = search.unwrap_or_default();
    // 大文字小文字、短い名前、リンクの違いで、同梱のファイルを拾わないように、実際の場所でも比べる。
    let real_dir = dir.canonicalize().unwrap_or_else(|_| dir.clone());
    let program = std::env::split_paths(search)
        // 相対の項目は、今のフォルダーしだいで別の場所になる。ネットワークの項目は、調べると待たされる。
        .filter(|entry| entry.is_absolute() && !inside(entry, &dir) && probe_is_safe(entry, None))
        .filter(|entry| !entry.canonicalize().is_ok_and(|real| inside(&real, &real_dir)))
        .find_map(|entry| existing_file(&entry.join(name)))
        .ok_or_else(missing)?;
    reject_python_launcher(&program)?;
    Ok(program)
}

#[cfg(not(windows))]
pub(super) fn program(name: &str, dir: &Path, search: Option<&OsStr>) -> Result<PathBuf, String> {
    if name.contains('/') {
        return linux_program(name, dir, search, None)
            .ok_or_else(|| crate::tr!("The program does not exist: {path}", path = name));
    }
    linux_program(name, dir, search, None).ok_or_else(|| {
        crate::tr!("The program \"{name}\" was not found in PATH (check that it is installed)", name = name)
    })
}

#[cfg(not(windows))]
pub(in crate::plugin) fn linux_program(
    name: &str, dir: &Path, search: Option<&OsStr>, workspace: Option<&Path>,
) -> Option<PathBuf> {
    let dir = dir.canonicalize().ok();
    let workspace = workspace.and_then(|path| path.canonicalize().ok());
    let name_path = Path::new(name);
    if name.contains('/') {
        let target = if name_path.is_absolute() { name_path.to_path_buf() } else { dir?.join(name_path) };
        return executable(&target, &[]);
    }
    if name.is_empty() || name == "." || name == ".." {
        return None;
    }
    let forbidden = [dir.as_deref(), workspace.as_deref()].into_iter().flatten().collect::<Vec<_>>();
    let search = search?;
    // Linux の標準的な Python 3 の名前も、同じ条件で探す。
    let names = [Some(name), (name == "python").then_some("python3")];
    for program in names.into_iter().flatten() {
        for entry in std::env::split_paths(search).filter(|p| probe_is_safe(p, None)) {
            let Ok(entry) = entry.canonicalize() else { continue };
            if !probe_is_safe(&entry, None) || forbidden.iter().any(|root| inside(&entry, root)) {
                continue;
            }
            if let Some(found) = executable(&entry.join(program), &forbidden) {
                return Some(found);
            }
        }
    }
    None
}

#[cfg(not(windows))]
fn executable(path: &Path, forbidden: &[&Path]) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;

    if !probe_is_safe(path, None) {
        return None;
    }
    let parent = path.parent()?.canonicalize().ok()?;
    let candidate = parent.join(path.file_name()?);
    let real = candidate.canonicalize().ok()?;
    if !probe_is_safe(&real, None) || forbidden.iter().any(|root| inside(&real, root)) {
        return None;
    }
    let meta = real.metadata().ok()?;
    // 仮想環境の Python などは、実体だけでなく起動時のリンク名も必要とする。
    (meta.is_file() && meta.permissions().mode() & 0o111 != 0).then_some(candidate)
}
