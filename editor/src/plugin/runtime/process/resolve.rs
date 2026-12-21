//! `command[0]` から、起動するファイルを決める。
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use crate::plugin::guard::{inside, probe_is_safe, python_launcher};

/// 拡張子を省略したときに、順に試すもの。
const EXTENSIONS: [&str; 4] = ["exe", "com", "cmd", "bat"];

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
        return existing_file(&path).ok_or_else(|| crate::tr!("The program does not exist: {path}", path = path.display()));
    }
    let missing = || crate::tr!("The program \"{name}\" was not found in PATH (check that it is installed)", name = name);
    if name.contains(':') {
        return Err(missing());
    }
    let search = search.unwrap_or_default();
    // 大文字小文字、短い名前、リンクの違いで、同梱のファイルを拾わないように、実際の場所でも比べる。
    let real_dir = dir.canonicalize().unwrap_or_else(|_| dir.clone());
    std::env::split_paths(search)
        // 相対の項目は、今のフォルダーしだいで別の場所になる。ネットワークの項目は、調べると待たされる。
        .filter(|entry| entry.is_absolute() && !inside(entry, &dir) && probe_is_safe(entry, None))
        .filter(|entry| !entry.canonicalize().is_ok_and(|real| inside(&real, &real_dir)))
        .find_map(|entry| existing_file(&entry.join(name)))
        .map(|program| python_launcher(program, search, &dir))
        .ok_or_else(missing)
}
