//! フォルダー内(`workspace.*`)と PC 全体(`fs.*`)のファイル操作。
//!
//! `workspace.*` のパスは `guard::within` で開いているフォルダーの中に限る。書き込みは
//! `PathGuard::writable`、削除と名前の変更は `PathGuard::removable` を通し、戻り値を使う。
//! 走査・検索・削除は別スレッドで行う。
use std::io::Read;
use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::path::{Component, Prefix};
use std::time::UNIX_EPOCH;

use ignore::WalkBuilder;
use ignore::overrides::{Override, OverrideBuilder};
use serde_json::{Value, json};

use super::{CallCx, HostCall, HostError, Outcome};
use crate::document::{Encoding, decode, decode_lf, encode, uses_crlf, write_encoded_file_with_content_limit};
use crate::plugin::guard::{inside, on_other_network_drive, within};
use crate::plugin::log::truncate;
use crate::plugin::tasks::{RELOAD_EVERYTHING, TaskSink};

const MAX_READ_BYTES: u64 = 16 * 1024 * 1024;
const MAX_WRITE_BYTES: usize = 32 * 1024 * 1024;
/// 一覧で返す項目の数。
const MAX_ENTRIES: usize = 20_000;
const DEFAULT_RESULTS: usize = 1_000;
const MAX_RESULTS: usize = 20_000;
/// 1 回の走査で調べる項目の数。
const MAX_VISITED: usize = 200_000;
/// 検索の結果(行の文字列)の合計。
const MAX_RESULT_BYTES: usize = 8 * 1024 * 1024;
const MAX_SEARCH_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_LINE_CHARS: usize = 500;
const MAX_PATTERN_CHARS: usize = 1_000;

fn io_error(action: &str, path: &Path, error: &std::io::Error) -> HostError {
    let path = display_path(path);
    HostError::io(match action {
        "open" => crate::tr!("Cannot open {path}: {error}", path = path, error = error),
        "read" => crate::tr!("Cannot read {path}: {error}", path = path, error = error),
        "write" => crate::tr!("Cannot write {path}: {error}", path = path, error = error),
        "create" => crate::tr!("Cannot create {path}: {error}", path = path, error = error),
        "list" => crate::tr!("Cannot list {path}: {error}", path = path, error = error),
        _ => crate::tr!("Cannot move {path}: {error}", path = path, error = error),
    })
}

/// 画面やプラグインに見せる形(`\\?\` を除く)。
pub(super) fn display_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\UNC\") {
        Some(rest) => format!(r"\\{rest}"),
        None => text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned(),
    }
}

/// `root` からの相対パス(区切りは `/`)。
fn relative(root: &Path, path: &Path) -> String {
    let rest = path.strip_prefix(root).unwrap_or(path);
    rest.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/")
}

fn workspace(cx: &CallCx) -> Result<PathBuf, HostError> {
    cx.call.workspace_root.clone().ok_or_else(|| HostError::failed(crate::tr!("No folder is open")))
}

/// 開いているフォルダーの中の実際の場所と、フォルダー自体の実際の場所。
fn in_workspace(cx: &CallCx, path: &str) -> Result<(PathBuf, PathBuf), HostError> {
    let root = workspace(cx)?;
    let real_root = root.canonicalize().map_err(|_| HostError::failed(crate::tr!("Cannot resolve the folder")))?;
    let full = if path.is_empty() || path == "." { real_root.clone() } else { within(&root, path)? };
    Ok((full, real_root))
}

/// `fs.*` のパス。ドライブ名で始まる絶対パスに限る(ネットワークは `network` の対象)。
fn anywhere(cx: &CallCx, path: &str) -> Result<PathBuf, HostError> {
    let path = Path::new(path);
    #[cfg(windows)]
    let local = matches!(path.components().next(), Some(Component::Prefix(p))
        if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)));
    #[cfg(windows)]
    if !(local && path.is_absolute()) {
        return Err(HostError::invalid(crate::tr!("fs paths must be absolute, like \"C:\\...\"")));
    }
    #[cfg(not(windows))]
    if !crate::plugin::guard::probe_is_safe(path, None) {
        return Err(HostError::invalid(crate::tr!("An absolute path is required")));
    }
    // つながらないネットワークドライブを調べると、UI が長い間止まる。
    if on_other_network_drive(path, cx.call.workspace_root.as_deref()) {
        return Err(HostError::failed(crate::tr!("Network drive paths cannot be used (only the drive of the open folder is allowed)")));
    }
    Ok(path.to_path_buf())
}

/// 削除や移動の対象が、リンクやジャンクションでないことを確かめる
/// (行き先のほうを消してしまわないように)。
fn refuse_link(path: &Path) -> Result<(), HostError> {
    // 末尾に区切りがあると、Windows はリンクの先を調べるので取り除く。
    let path: PathBuf = path.components().collect();
    if path.symlink_metadata().is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(HostError::failed(crate::tr!("Links and junctions cannot be deleted or renamed")));
    }
    Ok(())
}

fn read_bytes(path: &Path, max: u64) -> Result<Vec<u8>, HostError> {
    // デバイスやパイプを開くと戻らなくなるので、実際の場所の普通のファイルだけを読む。
    let real = path.canonicalize().map_err(|e| io_error("open", path, &e))?;
    let meta = real.metadata().map_err(|e| io_error("open", path, &e))?;
    if !meta.is_file() {
        return Err(HostError::failed(crate::tr!("{path} is not a file", path = display_path(path))));
    }
    let too_large = || HostError::limit(crate::tr!("Files larger than {mb} MB cannot be read", mb = max / 1024 / 1024));
    if meta.len() > max {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    let file = std::fs::File::open(&real).map_err(|e| io_error("open", path, &e))?;
    file.take(max + 1).read_to_end(&mut bytes).map_err(|e| io_error("read", path, &e))?;
    if bytes.len() as u64 > max { Err(too_large()) } else { Ok(bytes) }
}

/// エディターと同じ読み方(UTF-8 / BOM 付き / Shift_JIS、改行は `\n`)。
fn read_text(path: &Path) -> Result<String, HostError> {
    let bytes = read_bytes(path, MAX_READ_BYTES)?;
    decode_lf(&bytes).ok_or_else(|| HostError::failed(crate::tr!("Files that are not text cannot be read")))
}

/// 既存のファイルの文字コードと改行を保って書く。新しいファイルは UTF-8 で、渡された改行のまま。
fn write_text(path: &Path, text: &str) -> Result<(), HostError> {
    if text.len() > MAX_WRITE_BYTES {
        return Err(HostError::limit(crate::tr!("The content to write is too large")));
    }
    let mut format = None;
    if let Ok(meta) = path.metadata() {
        if !meta.is_file() {
            return Err(HostError::failed(crate::tr!("{path} is not a file", path = display_path(path))));
        }
        // 元の文字コードと改行が分からないまま UTF-8 で上書きすると、ファイルが壊れる。
        // 読めない、大きすぎる、テキストでない場合は、書かずに失敗にする。
        let old = read_bytes(path, MAX_WRITE_BYTES as u64)?;
        let (old, encoding) = decode(&old).ok_or_else(|| {
            let binary = std::io::Error::other(crate::tr!("Files that are not text cannot be read").into_owned());
            io_error("write", path, &binary)
        })?;
        format = Some((encoding, uses_crlf(&old)));
    } else if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| io_error("create", parent, &e))?;
    }
    let (encoding, crlf) = format.unwrap_or((Encoding::Utf8, false));
    let converted;
    let text = if crlf {
        converted = text.replace("\r\n", "\n").replace('\n', "\r\n");
        &converted
    } else {
        text
    };
    let bytes = match encoding {
        Encoding::Utf8 => text.as_bytes().to_vec(),
        Encoding::Utf8Bom => [b"\xEF\xBB\xBF".as_slice(), text.trim_start_matches('\u{feff}').as_bytes()].concat(),
        // エディターの保存と同じ変換(外字も書ける)。
        Encoding::ShiftJis => encode(text, encoding).map_err(|_| {
            HostError::failed(
                crate::tr!("This file is Shift_JIS and contains characters it cannot represent, so it was not written"),
            )
        })?,
    };
    // 途中で失敗しても元の内容が残るように書く。
    write_encoded_file_with_content_limit(path, &bytes, encoding, MAX_WRITE_BYTES as u64).map_err(|e| io_error("write", path, &e))
}

fn stat(path: &Path) -> Value {
    let meta = path.canonicalize().and_then(|real| real.metadata());
    let Ok(meta) = meta else {
        return json!({ "exists": false, "isFile": false, "isDir": false, "size": 0, "modifiedMs": 0 });
    };
    let modified = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok());
    json!({
        "exists": true,
        "isFile": meta.is_file(),
        "isDir": meta.is_dir(),
        "size": meta.len(),
        "modifiedMs": modified.map_or(0, |d| d.as_millis() as u64),
    })
}

/// `.gitignore` の対象と `.git` を除いてたどる。リンクはたどらない。
fn walk(dir: &Path, private: Vec<PathBuf>) -> impl Iterator<Item = ignore::DirEntry> {
    WalkBuilder::new(dir)
        .hidden(false)
        .require_git(false)
        .filter_entry(move |e| !e.file_name().eq_ignore_ascii_case(".git") && !private.iter().any(|dir| inside(e.path(), dir)))
        .sort_by_file_name(|a, b| a.cmp(b))
        .build()
        .filter_map(Result::ok)
        .filter(|e| e.depth() > 0)
        .take(MAX_VISITED)
}

fn entry(name: String, path: String, meta: Option<std::fs::Metadata>) -> Value {
    let is_dir = meta.as_ref().is_some_and(std::fs::Metadata::is_dir);
    let size = meta.filter(|_| !is_dir).map_or(0, |m| m.len());
    json!({ "name": name, "path": path, "isDir": is_dir, "size": size })
}

/// 直下の一覧(フォルダーが先、名前順)。`path_of` は返すパスを作る。
fn list_directory(dir: &Path, path_of: impl Fn(&str) -> String) -> Result<Value, HostError> {
    let read = std::fs::read_dir(dir).map_err(|e| io_error("list", dir, &e))?;
    let mut entries: Vec<(bool, String, Value)> = read
        .filter_map(Result::ok)
        .take(MAX_ENTRIES)
        .filter_map(|e| {
            // JSON paths must be reversible. Do not hand out a different sibling's name.
            let name = e.file_name().into_string().ok()?;
            let meta = e.metadata().ok();
            let is_file = !meta.as_ref().is_some_and(std::fs::Metadata::is_dir);
            Some((is_file, name.to_lowercase(), entry(name.clone(), path_of(&name), meta)))
        })
        .collect();
    entries.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    Ok(Value::Array(entries.into_iter().map(|e| e.2).collect()))
}

pub(super) fn json_relative<'a>(root: &Path, path: &'a Path) -> Option<&'a str> {
    path.strip_prefix(root).ok()?.to_str()
}

fn list_recursive(dir: &Path, root: &Path, private: Vec<PathBuf>, sink: &TaskSink) -> Value {
    let entries = walk(dir, private)
        .take_while(|_| !sink.cancelled())
        .take(MAX_ENTRIES)
        .filter_map(|e| {
            json_relative(root, e.path())?;
            let name = e.file_name().to_str()?.to_owned();
            Some(entry(name, relative(root, e.path()), e.metadata().ok()))
        })
        .collect();
    Value::Array(entries)
}

fn glob(root: &Path, pattern: &str) -> Result<Override, HostError> {
    let invalid = |e: &dyn std::fmt::Display| HostError::invalid(crate::tr!("Invalid glob: {error}", error = e));
    if pattern.is_empty() || pattern.len() > MAX_PATTERN_CHARS || pattern.starts_with('!') {
        return Err(invalid(&crate::tr!("Use a pattern like \"*.rs\" or \"src/**/*.ts\"")));
    }
    let mut builder = OverrideBuilder::new(root);
    builder.add(pattern).map_err(|e| invalid(&e))?;
    builder.build().map_err(|e| invalid(&e))
}

/// `dir` 以下の、条件に合うファイル: (実際の場所, 相対パス)。`private` の中は、見つからないことにする。
fn files<'a>(
    root: &'a Path,
    filter: Option<Override>,
    private: Vec<PathBuf>,
) -> impl Iterator<Item = (PathBuf, String)> + 'a {
    walk(root, private)
        .filter(|e| e.file_type().is_some_and(|t| t.is_file()))
        .filter_map(move |e| {
            json_relative(root, e.path())?;
            let path = relative(root, e.path());
            filter.as_ref().is_none_or(|f| f.matched(&path, false).is_whitelist()).then(|| (e.into_path(), path))
        })
}

fn search(
    root: &Path,
    needle: &regex::Regex,
    include: Option<Override>,
    private: Vec<PathBuf>,
    limit: usize,
    sink: &TaskSink,
) -> Value {
    let mut found = Vec::new();
    let mut bytes = 0;
    for (full, path) in files(root, include, private) {
        if sink.cancelled() || found.len() >= limit || bytes > MAX_RESULT_BYTES {
            break;
        }
        let Ok(content) = read_bytes(&full, MAX_SEARCH_FILE_BYTES) else { continue };
        let Some((text, _)) = decode(&content) else { continue };
        for (number, line) in text.lines().enumerate() {
            let room = limit - found.len();
            if room == 0 || bytes > MAX_RESULT_BYTES {
                break;
            }
            let mut shown = None;
            let (mut previous_byte, mut next_col) = (0, 1);
            for hit in needle.find_iter(line).filter(|m| !m.is_empty()).take(room) {
                let col = next_col + line[previous_byte..hit.start()].chars().count();
                let end = col + hit.as_str().chars().count();
                (previous_byte, next_col) = (hit.end(), end);
                let shown = shown.get_or_insert_with(|| truncate(line, MAX_LINE_CHARS));
                bytes += shown.len() + path.len();
                found.push(json!({ "path": path, "line": number + 1, "col": col, "endCol": end, "text": shown }));
                if bytes > MAX_RESULT_BYTES {
                    break;
                }
            }
        }
    }
    Value::Array(found)
}

fn spawn(cx: &mut CallCx, work: impl FnOnce(TaskSink) + Send + 'static) -> Result<Outcome, HostError> {
    Ok(Outcome::Pending(cx.services.tasks.spawn(cx.info.instance, work)?))
}

fn create_dir(path: &Path) -> Result<(), HostError> {
    std::fs::create_dir_all(path).map_err(|e| io_error("create", path, &e))
}

/// 名前の変更と移動。移動先があれば失敗する。
fn rename(cx: &CallCx, from: &Path, to: &Path) -> Result<(), HostError> {
    let guard = cx.guard();
    let source = guard.removable(from)?;
    let mut target = guard.writable(to)?;
    if !source.exists() {
        return Err(HostError::failed(crate::tr!("{path} does not exist", path = display_path(&source))));
    }
    if target == source {
        // 大文字小文字だけの変更は、実際の場所に直すと元の名前に戻ってしまう。
        if let (Some(parent), Some(name)) = (source.parent(), to.file_name()) {
            target = parent.join(name);
        }
    } else if target.symlink_metadata().is_ok() {
        return Err(HostError::failed(crate::tr!("The destination {path} already exists", path = display_path(&target))));
    }
    if let Some(parent) = target.parent() {
        create_dir(parent)?;
    }
    std::fs::rename(&source, &target).map_err(|e| io_error("move", &source, &e))
}

/// ごみ箱に移す(`permanent` なら完全に削除する)。
fn delete(cx: &mut CallCx, path: &Path, permanent: bool) -> Result<Outcome, HostError> {
    let target = cx.guard().removable(path)?;
    if target.parent().is_none() {
        return Err(HostError::failed(crate::tr!("Drives cannot be deleted")));
    }
    if !target.exists() {
        return Err(HostError::failed(crate::tr!("{path} does not exist", path = display_path(&target))));
    }
    spawn(cx, move |sink| {
        if sink.cancelled() {
            return;
        }
        sink.changes_disk(RELOAD_EVERYTHING);
        let result = if !permanent {
            trash::delete(&target).map_err(|e| crate::tr!("Cannot move to the Recycle Bin: {error}", error = e))
        } else if target.is_dir() {
            std::fs::remove_dir_all(&target).map_err(|e| crate::tr!("Cannot delete: {error}", error = e))
        } else {
            std::fs::remove_file(&target).map_err(|e| crate::tr!("Cannot delete: {error}", error = e))
        };
        sink.finish(result.map(|()| Value::Null).map_err(HostError::io));
    })
}

pub(super) fn handle(cx: &mut CallCx, request: HostCall) -> Result<Outcome, HostError> {
    use HostCall as C;
    match request {
        C::WorkspaceList { path, recursive } => {
            let (dir, root) = in_workspace(cx, &path)?;
            if json_relative(&root, &dir).is_none() {
                return Err(HostError::failed(crate::tr!("Cannot resolve the folder")));
            }
            if !dir.is_dir() {
                return Err(HostError::failed(crate::tr!("{path} is not a folder", path = display_path(&dir))));
            }
            cx.guard().readable(&dir)?;
            let private = cx.guard().private_dirs();
            spawn(cx, move |sink| {
                let result = if recursive {
                    Ok(list_recursive(&dir, &root, private, &sink))
                } else {
                    let parent = relative(&root, &dir);
                    list_directory(&dir, |name| {
                        if parent.is_empty() { name.to_owned() } else { format!("{parent}/{name}") }
                    })
                };
                sink.finish(result);
            })
        }
        C::WorkspaceFindFiles { pattern, limit } => {
            let (_, root) = in_workspace(cx, "")?;
            let filter = glob(&root, &pattern)?;
            let limit = limit.unwrap_or(DEFAULT_RESULTS).min(MAX_RESULTS);
            let private = cx.guard().private_dirs();
            spawn(cx, move |sink| {
                let found = files(&root, Some(filter), private)
                    .take_while(|_| !sink.cancelled())
                    .take(limit)
                    .map(|(_, path)| Value::from(path))
                    .collect();
                sink.finish(Ok(Value::Array(found)));
            })
        }
        C::WorkspaceSearch { query, regex, case_sensitive, include, limit } => {
            let (_, root) = in_workspace(cx, "")?;
            if query.is_empty() || query.len() > MAX_PATTERN_CHARS {
                return Err(HostError::invalid(crate::tr!("The search text must be 1 to 1000 bytes")));
            }
            let pattern = if regex { query } else { regex::escape(&query) };
            let needle = regex::RegexBuilder::new(&pattern)
                .case_insensitive(!case_sensitive)
                .size_limit(1 << 20)
                .build()
                .map_err(|e| HostError::invalid(crate::tr!("Invalid regular expression: {error}", error = e)))?;
            let include = include.filter(|i| !i.is_empty()).map(|i| glob(&root, &i)).transpose()?;
            let limit = limit.unwrap_or(DEFAULT_RESULTS).min(MAX_RESULTS);
            let private = cx.guard().private_dirs();
            spawn(cx, move |sink| {
                let found = search(&root, &needle, include, private, limit, &sink);
                sink.finish(Ok(found));
            })
        }
        C::WorkspaceReadFile { path } => {
            let (full, _) = in_workspace(cx, &path)?;
            cx.guard().readable(&full)?;
            Ok(Outcome::Ready(Value::from(read_text(&full)?)))
        }
        C::WorkspaceStat { path } => {
            let (full, _) = in_workspace(cx, &path)?;
            cx.guard().readable(&full)?;
            Ok(Outcome::Ready(stat(&full)))
        }
        C::WorkspaceWriteFile { path, text } => {
            let (full, _) = in_workspace(cx, &path)?;
            let target = cx.guard().writable(&full)?;
            write_text(&target, &text)?;
            cx.call.files_changed()?;
            Ok(Outcome::none())
        }
        C::WorkspaceCreateDir { path } => {
            let (full, _) = in_workspace(cx, &path)?;
            create_dir(&cx.guard().writable(&full)?)?;
            cx.call.files_changed()?;
            Ok(Outcome::none())
        }
        C::WorkspaceRename { from, to } => {
            let root = workspace(cx)?;
            let (source, real_root) = in_workspace(cx, &from)?;
            let (target, _) = in_workspace(cx, &to)?;
            if source == real_root || target == real_root {
                return Err(HostError::failed(crate::tr!("The open folder itself cannot be moved")));
            }
            refuse_link(&root.join(&from))?;
            // 大文字小文字だけの変更を区別できるように、指定された名前を残す。
            let requested = Path::new(&to).file_name();
            let target = match (target.parent(), requested) {
                (Some(parent), Some(name)) if target == source => parent.join(name),
                _ => target,
            };
            rename(cx, &source, &target)?;
            cx.call.files_changed()?;
            Ok(Outcome::none())
        }
        C::WorkspaceDelete { path, permanent } => {
            let root = workspace(cx)?;
            let (full, real_root) = in_workspace(cx, &path)?;
            if full == real_root {
                return Err(HostError::failed(crate::tr!("The open folder itself cannot be deleted")));
            }
            refuse_link(&root.join(&path))?;
            delete(cx, &full, permanent)
        }
        C::FsReadFile { path } => {
            let path = anywhere(cx, &path)?;
            cx.guard().readable(&path)?;
            Ok(Outcome::Ready(Value::from(read_text(&path)?)))
        }
        C::FsStat { path } => {
            let path = anywhere(cx, &path)?;
            cx.guard().readable(&path)?;
            Ok(Outcome::Ready(stat(&path)))
        }
        C::FsList { path } => {
            let dir = anywhere(cx, &path)?;
            if !dir.is_dir() {
                return Err(HostError::failed(crate::tr!("{path} is not a folder", path = display_path(&dir))));
            }
            cx.guard().readable(&dir)?;
            spawn(cx, move |sink| {
                let result = list_directory(&dir, |name| display_path(&dir.join(name)));
                sink.finish(result);
            })
        }
        C::FsWriteFile { path, text } => {
            let target = cx.guard().writable(&anywhere(cx, &path)?)?;
            write_text(&target, &text)?;
            cx.call.files_changed()?;
            Ok(Outcome::none())
        }
        C::FsCreateDir { path } => {
            create_dir(&cx.guard().writable(&anywhere(cx, &path)?)?)?;
            cx.call.files_changed()?;
            Ok(Outcome::none())
        }
        C::FsRename { from, to } => {
            let (from, to) = (anywhere(cx, &from)?, anywhere(cx, &to)?);
            refuse_link(&from)?;
            rename(cx, &from, &to)?;
            cx.call.files_changed()?;
            Ok(Outcome::none())
        }
        C::FsDelete { path, permanent } => {
            let path = anywhere(cx, &path)?;
            refuse_link(&path)?;
            delete(cx, &path, permanent)
        }
        other => Err(HostError::unavailable(&format!("{other:?}"))),
    }
}

#[cfg(all(test, windows))]
mod link_tests {
    use super::*;

    #[test]
    fn a_trailing_separator_does_not_hide_a_junction() {
        let dir = std::env::temp_dir().join(format!("rustcode-refuse-link-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("real")).unwrap();
        let link = dir.join("link");
        let made = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&link).arg(dir.join("real")).output();
        assert!(made.is_ok_and(|o| o.status.success()));
        for spelled in ["link", "link\\", "link/", "link\\."] {
            assert!(refuse_link(&dir.join(spelled)).is_err(), "{spelled}");
        }
        assert!(refuse_link(&dir.join("real\\")).is_ok());
        std::fs::remove_dir(&link).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
