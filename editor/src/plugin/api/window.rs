//! 通知、ステータスバー、パネルと画面、ダイアログ、本文の飾り。
use std::path::{Path, PathBuf};
use std::rc::Rc;

use serde_json::{Value, json};

use super::{CallCx, HostCall, HostError, Outcome, PluginState};
use crate::plugin::contrib::{self, DialogRequest, PendingDialog, StatusItem, view_key};
use crate::plugin::log::{clip, push_plugin_log, truncate};
use crate::plugin::manifest::{display_text, strip_invisible};

const MAX_STATUS_CHARS: usize = 120;
const MAX_STATUS_ITEMS: usize = 8;
const MAX_DIALOGS: usize = 16;
/// 1 つのプラグインが、回答を待たせられる数。1 つのプラグインが枠を使い切って、ほかを出せなくしないため。
const MAX_DIALOGS_PER_PLUGIN: usize = 4;
const MAX_PICK_ITEMS: usize = 5_000;
const MAX_PICK_BYTES: usize = 8 * 1024 * 1024;
const MAX_DECORATIONS: usize = 5_000;
const MAX_DECORATED_FILES: usize = 200;
/// 飾りと指摘を付けるファイルのパスの長さ(覚えておくキーになる)。
const MAX_PATH_BYTES: usize = 4_096;
/// 指摘の行と列の上限。これより大きい値は、行末や末尾と同じに扱う。
const MAX_POSITION: usize = u32::MAX as usize;
const MAX_COMPLETIONS: usize = 5_000;
/// 1 つのプラグインが、飾り・指摘・入力候補として覚えておける合計の大きさ。件数と文字数の上限だけでは、
/// ファイルや言語を変えて繰り返すと、数 GB になって、アプリごとメモリ不足で終了する。
const MAX_RETAINED_BYTES: usize = 32 * 1024 * 1024;

/// `slot` の分として `bytes` を覚えてよいか確かめて、記録する。
fn reserve(state: &mut PluginState, slot: String, bytes: usize) -> Result<(), HostError> {
    let others: usize = state.retained.iter().filter(|(name, _)| **name != slot).map(|(_, size)| size).sum();
    if others.saturating_add(bytes) > MAX_RETAINED_BYTES {
        return Err(HostError::limit(crate::tr!("The decorations, diagnostics and completions are too large in total (up to 32 MB)")));
    }
    state.retained.insert(slot, bytes);
    Ok(())
}

/// 画面の id。"" はカードのパネル。
fn check_view<'a>(cx: &CallCx, view: &'a str) -> Result<&'a str, HostError> {
    if view.is_empty() || cx.info.views.iter().any(|v| v.id == view) {
        Ok(view)
    } else {
        let view = truncate(view, 64);
        Err(HostError::invalid(crate::tr!("The view \"{view}\" is not in views in plugin.toml", view = view)))
    }
}

fn set_widgets(cx: &mut CallCx, view: &str, widgets: Value) -> Result<(), HostError> {
    let info = cx.info;
    let widgets = contrib::parse_widgets(widgets, &|name| info.own_command(name)).map_err(HostError::invalid)?;
    cx.state.views.entry(view.to_owned()).or_default().set_widgets(widgets);
    Ok(())
}

/// 対象のファイル。省略すると表示中のもの。
fn target_file(cx: &CallCx, path: Option<String>) -> Result<PathBuf, HostError> {
    match path {
        Some(path) if path.len() > MAX_PATH_BYTES => Err(HostError::invalid(crate::tr!("The path is too long"))),
        Some(path) => {
            let path = Path::new(&path);
            let target = match &cx.call.workspace_root {
                Some(root) => root.join(path),
                None => path.to_path_buf(),
            };
            // Only the currently open document can supply a verified case alias.
            // Do not probe arbitrary plugin-provided decoration/diagnostic paths.
            #[cfg(windows)]
            if let Some(current) = &cx.call.file_path
                && crate::lsp::current_document_alias(current, &target)
            { return Ok(current.clone()); }
            Ok(target)
        }
        None => cx.call.file_path.clone().ok_or_else(|| HostError::failed(crate::tr!("No file is open"))),
    }
}

fn dialog(cx: &mut CallCx, request: DialogRequest) -> Result<Outcome, HostError> {
    if cx.services.dialogs.len() >= MAX_DIALOGS {
        return Err(HostError::limit(crate::tr!("Too many dialogs are waiting for an answer")));
    }
    if cx.services.dialogs.iter().filter(|d| d.instance == cx.info.instance).count() >= MAX_DIALOGS_PER_PLUGIN {
        return Err(HostError::limit(crate::tr!("This plugin has too many dialogs waiting for an answer (answer them first)")));
    }
    let task = cx.services.tasks.reserve(cx.info.instance)?;
    cx.services.dialogs.push_back(PendingDialog {
        instance: cx.info.instance,
        plugin_name: cx.info.name.clone(),
        plugin_id: cx.info.id.clone(),
        task,
        request,
    });
    (cx.services.tasks.waker)();
    Ok(Outcome::Pending(task))
}

pub(super) fn handle(cx: &mut CallCx, request: HostCall) -> Result<Outcome, HostError> {
    use HostCall as C;
    Ok(Outcome::Ready(match request {
        C::Notify { message } => {
            cx.call.notify(clip(&strip_invisible(&message), 500, 10))?;
            Value::Null
        }
        C::Log { message } => {
            push_plugin_log(&cx.services.log, &cx.info.id, &message);
            Value::Null
        }
        C::SetStatus { id, text, tooltip, command } => {
            let id = truncate(&id, 64);
            let text = truncate(&strip_invisible(&text.replace(['\r', '\n'], " ")), MAX_STATUS_CHARS);
            if text.is_empty() {
                cx.state.status.remove(&id);
            } else if cx.state.status.len() >= MAX_STATUS_ITEMS && !cx.state.status.contains_key(&id) {
                return Err(HostError::limit(crate::tr!("The status bar allows up to 8 items")));
            } else {
                let command = match command {
                    Some(command) => Some(cx.info.own_command(&command).ok_or_else(|| {
                        HostError::invalid(crate::tr!("A status bar command can only be one of your own commands"))
                    })?),
                    None => None,
                };
                cx.state.status.insert(id, StatusItem { text, tooltip: clip(&strip_invisible(&tooltip), 500, 10), command });
            }
            (cx.services.tasks.waker)();
            Value::Null
        }
        C::SetPanel { widgets } => {
            set_widgets(cx, "", widgets)?;
            (cx.services.tasks.waker)();
            Value::Null
        }
        C::SetView { view, widgets } => {
            let view = check_view(cx, &view)?;
            set_widgets(cx, view, widgets)?;
            (cx.services.tasks.waker)();
            Value::Null
        }
        C::ViewValues { view } => {
            let view = check_view(cx, &view)?;
            let values = cx.state.views.get(view).map(|v| v.values.clone()).unwrap_or_default();
            json!(values)
        }
        C::ShowView { view } => {
            let view = check_view(cx, &view)?;
            if view.is_empty() {
                return Err(HostError::invalid(crate::tr!("Specify the id of the view to show")));
            }
            cx.call.show_view(view_key(&cx.info.id, view))?;
            Value::Null
        }
        C::QuickPick { title, placeholder, mut items, multiple } => {
            if items.len() > MAX_PICK_ITEMS {
                return Err(HostError::limit(crate::tr!("Too many quick pick items")));
            }
            for item in &mut items {
                item.label = truncate(&item.label, 500);
                item.description = truncate(&item.description, 500);
                item.detail = truncate(&item.detail, 500);
            }
            // value は切り詰められない(そのまま返す)ので、全体の大きさで断る。
            let bytes: usize = items
                .iter()
                .map(|i| i.label.len() + i.description.len() + i.detail.len() + i.value.to_string().len())
                .sum();
            if bytes > MAX_PICK_BYTES {
                return Err(HostError::limit(crate::tr!("The value is too large")));
            }
            let title = display_text(&title, 200);
            let placeholder = truncate(&placeholder, 200);
            return dialog(cx, DialogRequest::QuickPick { title, placeholder, items, multiple });
        }
        C::InputBox { title, prompt, value, placeholder, password } => {
            return dialog(
                cx,
                DialogRequest::InputBox {
                    title: display_text(&title, 200),
                    prompt: clip(&strip_invisible(&prompt), 1_000, 10),
                    value: truncate(&value, 20_000),
                    placeholder: truncate(&placeholder, 200),
                    password,
                },
            );
        }
        C::Confirm { title, message, mut buttons } => {
            let default_ok = buttons.is_empty();
            if default_ok {
                buttons = vec!["OK".into()];
            }
            buttons.truncate(4);
            buttons.iter_mut().for_each(|b| *b = display_text(b, 40));
            return dialog(
                cx,
                DialogRequest::Confirm { title: display_text(&title, 200), message: clip(&strip_invisible(&message), 2_000, 30), buttons, default_ok },
            );
        }
        C::EditorSetDecorations { path, mut decorations } => {
            let path = target_file(cx, path)?;
            let key = crate::lsp::path_key(&path);
            decorations.truncate(MAX_DECORATIONS);
            // 1 つの文字列が巨大だと、文字の配置で UI が止まる。
            for decoration in &mut decorations {
                decoration.hover = clip(&decoration.hover, 2_000, 30);
                decoration.text = truncate(&decoration.text, 500);
                decoration.color = truncate(&decoration.color, 32);
            }
            let slot = format!("decorations:{key}");
            if decorations.is_empty() {
                cx.state.decorations.remove(&key);
                cx.state.retained.remove(&slot);
            } else if cx.state.decorations.len() >= MAX_DECORATED_FILES && !cx.state.decorations.contains_key(&key) {
                return Err(HostError::limit(crate::tr!("Too many files have decorations")));
            } else {
                let kept = decorations.iter().map(|d| 64 + d.hover.len() + d.text.len() + d.color.len());
                // キー(パス)は、飾りの表と大きさの記録の両方が持つ。
                let bytes = kept.sum::<usize>() + key.len() + slot.len();
                reserve(cx.state, slot, bytes)?;
                cx.state.decorations.insert(key, Rc::new(decorations));
            }
            (cx.services.tasks.waker)();
            Value::Null
        }
        C::EditorSetDiagnostics { path, mut diagnostics } => {
            let path = target_file(cx, path)?;
            let key = crate::lsp::path_key(&path);
            diagnostics.truncate(MAX_DECORATIONS);
            for diagnostic in &mut diagnostics {
                diagnostic.message = clip(&diagnostic.message, 2_000, 20);
                for position in
                    [&mut diagnostic.line, &mut diagnostic.col, &mut diagnostic.end_line, &mut diagnostic.end_col]
                {
                    *position = (*position).min(MAX_POSITION);
                }
            }
            let slot = format!("diagnostics:{key}");
            if diagnostics.is_empty() {
                cx.state.diagnostics.remove(&key);
                cx.state.retained.remove(&slot);
            } else if cx.state.diagnostics.files().len() >= MAX_DECORATED_FILES && !cx.state.diagnostics.files().contains_key(&key) {
                return Err(HostError::limit(crate::tr!("Too many files have diagnostics")));
            } else {
                let bytes = diagnostics.iter().map(|d| 64 + d.message.len()).sum::<usize>()
                    + path.as_os_str().len()
                    + key.len()
                    + slot.len();
                reserve(cx.state, slot, bytes)?;
                cx.state.diagnostics.insert(key, (path, diagnostics));
            }
            (cx.services.tasks.waker)();
            Value::Null
        }
        C::SetCompletions { language, mut items } => {
            let language = truncate(&language, 32).to_lowercase();
            items.truncate(MAX_COMPLETIONS);
            for item in &mut items {
                item.label = truncate(&item.label, 200);
                item.insert = truncate(&item.insert, 10_000);
                item.detail = truncate(&item.detail, 500);
            }
            let slot = format!("completions:{language}");
            if items.is_empty() {
                cx.state.completions.remove(&language);
                cx.state.retained.remove(&slot);
            } else if cx.state.completions.len() >= 32 && !cx.state.completions.contains_key(&language) {
                return Err(HostError::limit(crate::tr!("Too many languages have completions")));
            } else {
                let bytes = items.iter().map(|i| 64 + i.label.len() + i.insert.len() + i.detail.len()).sum();
                reserve(cx.state, slot, bytes)?;
                cx.state.completions.insert(language, items);
            }
            cx.services.revision += 1;
            Value::Null
        }
        other => return Err(HostError::unavailable(&format!("{other:?}"))),
    }))
}
