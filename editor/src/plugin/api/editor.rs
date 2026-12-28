//! エディターの読み取りと操作。
use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::path::{Component, Prefix};

use serde_json::{Value, json};

use super::{CallCx, HostCall, HostError, Outcome};
use crate::plugin::guard::{on_other_network_drive, within};
use crate::plugin::permission::Permission;

const MAX_PATH_CHARS: usize = 4_096;
/// エディターが開ける大きさ(`Document::open` と同じ)。
const MAX_DOCUMENT_BYTES: usize = 8 * 1024 * 1024;

fn text(path: Option<&Path>) -> String {
    path.map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
}

/// 開く対象の引数を、アプリに渡すパスにする。
fn resolve_open_path(root: Option<&Path>, path: &str) -> Result<PathBuf, &'static str> {
    let path = Path::new(path);
    let full = root.map_or_else(|| path.to_path_buf(), |root| root.join(path));
    // "\??\UNC\…" は接頭辞とみなされないが、Windows はそのまま別の名前空間として開く。
    #[cfg(windows)]
    if full.components().any(|c| matches!(c, Component::Normal(name) if name == "??")) {
        return Err(crate::i18n::mark("Network and device paths cannot be opened"));
    }
    // ネットワーク上やデバイスのパスは、存在を調べるだけで外部に接続してしまう。
    #[cfg(windows)]
    if let Some(Component::Prefix(prefix)) = full.components().next()
        && !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        && !root.is_some_and(|root| full.starts_with(root))
    {
        return Err(crate::i18n::mark("Network and device paths cannot be opened"));
    }
    // 大文字小文字などの表記が違うと、同じファイルを何度でも「新しく開ける」ため、
    // on_open からの open_file が終わらなくなる。実際の表記にそろえる。
    if let Some(root) = root
        && let (Ok(real_root), Ok(real)) = (root.canonicalize(), full.canonicalize())
        && let Ok(rest) = real.strip_prefix(&real_root)
    {
        return Ok(root.join(rest));
    }
    Ok(path.to_path_buf())
}

/// フォルダーの外にあるファイルなら、その実際の場所(ローカルのドライブだけ)。
fn outside_workspace(root: Option<&Path>, path: &Path) -> Option<PathBuf> {
    let full = root.map_or_else(|| path.to_path_buf(), |root| root.join(path));
    #[cfg(windows)]
    if !matches!(full.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))) {
        return None;
    }
    #[cfg(not(windows))]
    if !crate::plugin::guard::probe_is_safe(&full, root) {
        return None;
    }
    let real = full.canonicalize().ok()?;
    let inside = root.and_then(|r| r.canonicalize().ok()).is_some_and(|r| real.starts_with(r));
    (!inside).then_some(full)
}

/// 本文を書き換える前の確認。
fn check_target(cx: &CallCx, expected: Option<&str>) -> Result<(), HostError> {
    let current = cx.call.file_path.as_deref();
    if let Some(expected) = expected
        && !current.is_some_and(|c| {
            let expected = Path::new(expected);
            if expected.is_absolute() {
                return crate::lsp::path_key(c) == crate::lsp::path_key(expected);
            }
            if !expected.components().all(|part| matches!(part, std::path::Component::Normal(_) | std::path::Component::CurDir)) {
                return false;
            }
            cx.call.workspace_root.as_ref().is_some_and(|root|
                crate::lsp::path_key(c) == crate::lsp::path_key(&root.join(expected)))
        })
    {
        return Err(HostError::failed(crate::tr!("The file on screen changed, so nothing was edited")));
    }
    if let Some(current) = current {
        cx.guard().editable(current)?;
    }
    // プラグインが開いたファイルは、書き込みの権限がなければ書き換えさせない。書き換えた本文は、自動保存や
    // 利用者の保存でディスクに書かれるので、`workspace.write` を通さない書き込みの道になってしまう。
    if cx.call.plugin_opened && !cx.info.permissions.contains(&Permission::Fs) {
        // フォルダーの外のファイルは、`file.save` と同じく `fs` が要る。
        let outside = current.is_some_and(|path| {
            let root = cx.call.workspace_root.as_deref();
            !root.is_some_and(|root| within(root, &path.to_string_lossy()).is_ok())
        });
        cx.require(if outside { Permission::Fs } else { Permission::WorkspaceWrite })?;
    }
    Ok(())
}

pub(super) fn handle(cx: &mut CallCx, request: HostCall) -> Result<Outcome, HostError> {
    use HostCall as C;
    Ok(Outcome::Ready(match request {
        C::EditorGet {} => {
            let (line, col) = cx.call.line_col();
            let selection = cx.call.shown_selection().to_owned();
            let body = cx.call.shown_text().to_owned();
            let file = cx.call.file_path.as_deref();
            json!({
                "path": text(file),
                "name": file.and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                "language": cx.call.language,
                "line": line,
                "col": col,
                "selection": selection,
                "text": body,
                "workspace": text(cx.call.workspace_root.as_deref()),
            })
        }
        C::EditorGetText {} => Value::from(cx.call.shown_text()),
        C::EditorGetSelection {} => Value::from(cx.call.shown_selection()),
        C::EditorSetText { text, path } => {
            check_target(cx, path.as_deref())?;
            cx.call.set_text(&text)?;
            Value::Null
        }
        C::EditorReplaceSelection { text, path } => {
            check_target(cx, path.as_deref())?;
            cx.call.replace_selection(&text)?;
            Value::Null
        }
        C::EditorGoto { line, col } => {
            cx.call.goto(line, col)?;
            Value::Null
        }
        C::EditorOpen { path } => {
            if path.is_empty() {
                return Err(HostError::invalid(crate::tr!("The path passed to open_file is empty")));
            }
            if path.len() > MAX_PATH_CHARS {
                return Err(HostError::invalid(crate::tr!("The path passed to open_file is too long")));
            }
            let root = cx.call.workspace_root.clone();
            // つながらないネットワークドライブを調べると、UI が長い間止まる。
            let wanted = root.as_deref().map_or_else(|| PathBuf::from(&path), |root| root.join(&path));
            if on_other_network_drive(&wanted, root.as_deref()) {
                return Err(HostError::failed(crate::tr!("Files on network drives cannot be opened")));
            }
            // ネットワークやデバイスのパスは、ここで先に拒む(`readable` は場所を調べに行くので、後にする)。
            let resolved = resolve_open_path(root.as_deref(), &path)?;
            // 開いたファイルの中身は、あとで `get_text` で読めてしまうので、読ませない場所は開かせない。
            cx.guard().readable(&root.as_deref().map_or_else(|| resolved.clone(), |root| root.join(&resolved)))?;
            let anywhere = cx.info.permissions.contains(&Permission::Fs);
            match outside_workspace(root.as_deref(), &resolved).filter(|_| anywhere) {
                Some(outside) => cx.call.open_any_file(outside)?,
                None => cx.call.open_file(resolved)?,
            }
            Value::Null
        }
        C::EditorNewDocument { text, language } => {
            if text.len() > MAX_DOCUMENT_BYTES {
                return Err(HostError::limit(crate::tr!("The content passed to new_document is too large (up to 8 MB)")));
            }
            if language.as_deref().is_some_and(|l| l.chars().count() > 64) {
                return Err(HostError::invalid(crate::tr!("The language name passed to new_document is too long")));
            }
            cx.call.new_document(text, language)?;
            Value::Null
        }
        C::WorkspaceRoot {} => Value::from(text(cx.call.workspace_root.as_deref())),
        other => return Err(HostError::unavailable(&format!("{other:?}"))),
    }))
}

#[cfg(all(test, windows))]
mod open_path_tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn verbatim_spellings_of_outside_files_are_recognized() {
        // canonicalize は "\\?\C:\..." の形を返す。
        let file = std::env::current_exe().unwrap().canonicalize().unwrap();
        assert!(outside_workspace(None, &file).is_some(), "{}", file.display());
    }

    #[cfg(windows)]
    #[test]
    fn network_and_device_spellings_are_refused_without_looking_at_them() {
        for path in [r"\\192.0.2.1\share\a", "//192.0.2.1/share/a", r"\\.\pipe\x", r"\\?\UNC\h\s", r"\??\UNC\h\s"] {
            assert!(resolve_open_path(None, path).is_err(), "{path}");
        }
    }
}
