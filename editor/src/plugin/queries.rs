//! 画面が読む内容(担当: UI)。

use std::path::{Path, PathBuf};
use std::rc::Rc;

use serde_json::{Value, json};

use super::contrib::{
    Decoration, DialogRequest, EditorContributions, Menus, PendingDialog, PluginDiagnostic, SettingSpec, Severity,
    StatusItem, UiEvent, UiEventKind, ViewInfo, ViewState,
};
use super::{EditorContext, PluginEffect, PluginEvent, PluginHost};
use crate::lsp;

/// 列の指定がない指摘は、行末まで。
const TO_LINE_END: usize = u32::MAX as usize;

fn as_diagnostic(source: &str, diagnostic: &PluginDiagnostic) -> lsp::Diagnostic {
    let start = lsp::Pos { line: diagnostic.line.max(1), col: diagnostic.col.max(1) };
    let end_line = if diagnostic.end_line == 0 { start.line } else { diagnostic.end_line.max(start.line) };
    let end_col = match diagnostic.end_col {
        0 if diagnostic.col > 0 && end_line == start.line => start.col.saturating_add(1),
        0 => TO_LINE_END,
        col => col,
    };
    lsp::Diagnostic {
        span: lsp::Span { start, end: lsp::Pos { line: end_line, col: end_col } },
        severity: match diagnostic.severity {
            Severity::Error => lsp::Severity::Error,
            Severity::Warning => lsp::Severity::Warning,
            Severity::Info => lsp::Severity::Info,
            Severity::Hint => lsp::Severity::Hint,
        },
        message: diagnostic.message.clone(),
        source: source.to_owned(),
        code: String::new(),
        unnecessary: false,
    }
}

/// ステータスバーの 1 区画。
#[derive(Clone, Debug)]
pub(crate) struct StatusEntry {
    pub plugin: String,
    pub item: StatusItem,
}

/// 設定画面の、プラグイン 1 個ぶん。
pub(crate) struct SettingsSection {
    pub plugin: String,
    pub name: String,
    /// (宣言, 今の値)。
    pub settings: Vec<(SettingSpec, Value)>,
}

impl PluginHost {
    /// ステータスバーに出す区画。
    pub fn status_entries(&self) -> Vec<StatusEntry> {
        let mut entries = Vec::new();
        for plugin in &self.plugins {
            entries.extend(plugin.state.borrow().status.values().map(|item| StatusEntry {
                plugin: plugin.id.clone(),
                item: item.clone(),
            }));
        }
        entries
    }

    /// ステータスバーの文字列だけ。
    #[cfg(test)]
    pub fn status_items(&self) -> Vec<String> {
        self.status_entries().into_iter().map(|e| e.item.text).collect()
    }

    /// プラグインが足した画面の一覧。
    pub fn views(&self) -> &[ViewInfo] {
        &self.views
    }

    pub fn view(&self, key: u64) -> Option<&ViewInfo> {
        self.views.iter().find(|v| v.key == key)
    }

    /// 画面の現在の内容。部品は共有されるので、複製は軽い。
    pub fn view_state(&self, plugin: &str, view: &str) -> ViewState {
        self.plugins
            .iter()
            .find(|p| p.id == plugin)
            .and_then(|p| p.state.borrow().views.get(view).cloned())
            .unwrap_or_default()
    }

    /// 画面が動いていない理由: (権限の承認待ちか, 説明)。
    pub fn view_problem(&self, plugin: &str) -> Option<(bool, String)> {
        let plugin = self.plugins.iter().find(|p| p.id == plugin)?;
        if plugin.awaiting_approval() {
            return Some((true, crate::tr!("Waiting for permission approval.").into_owned()));
        }
        // 読み込みの失敗か、途中で終了した(外部プロセスなど)。
        let stopped = plugin.error.as_ref().or(plugin.runtime_error.as_ref().filter(|_| plugin.runtime.is_none()));
        stopped.map(|e| (false, e.clone()))
    }

    /// 画面を初めて表示するときは、そのイベントを返す。
    pub fn open_view(&mut self, key: u64) -> Option<UiEvent> {
        let view = self.views.iter().find(|v| v.key == key)?;
        if !self.opened_views.insert(key) {
            return None;
        }
        Some(UiEvent {
            plugin: view.plugin.clone(),
            view: view.spec.id.clone(),
            widget: String::new(),
            kind: UiEventKind::Open,
            value: Value::Null,
            command: None,
            arg: Value::Null,
        })
    }

    pub fn menus(&self) -> Menus {
        self.menus.clone()
    }

    /// 回答を待っている一番古いダイアログ。
    pub fn front_dialog(&self) -> Option<PendingDialog> {
        self.services.borrow().dialogs.front().cloned()
    }

    /// 回答を待っている一番古いダイアログの番号(中身を複製しない)。
    pub fn front_dialog_task(&self) -> Option<u64> {
        self.services.borrow().dialogs.front().map(|d| d.task)
    }

    /// 読み込み番号から、プラグインの ID。
    pub fn plugin_of_instance(&self, instance: u64) -> Option<String> {
        self.plugins.iter().find(|p| p.info.instance == instance).map(|p| p.id.clone())
    }

    pub fn has_dialog(&self) -> bool {
        !self.services.borrow().dialogs.is_empty()
    }

    /// 一番古いダイアログに答える。取り消しは null。結果は次の `next_delivery` で届く。
    pub fn answer_dialog(&mut self, answer: Value) {
        let mut services = self.services.borrow_mut();
        let Some(dialog) = services.dialogs.pop_front() else { return };
        // 画面にない値は受け付けない。
        let valid = answer.is_null()
            || match &dialog.request {
                DialogRequest::QuickPick { items, multiple, .. } => match (&answer, multiple) {
                    (Value::Array(values), true) => values.iter().all(|v| items.iter().any(|i| i.value == *v)),
                    (value, false) => items.iter().any(|i| i.value == *value),
                    _ => false,
                },
                DialogRequest::InputBox { .. } => answer.is_string(),
                DialogRequest::Confirm { buttons, .. } => buttons.iter().any(|b| answer == json!(b)),
            };
        services.tasks.resolve(dialog.task, Ok(if valid { answer } else { Value::Null }));
    }

    /// そのファイルに付ける飾り(プラグインごと。複製しない)。
    pub fn decoration_lists(&self, path: &Path) -> Vec<Rc<Vec<Decoration>>> {
        let key = crate::lsp::path_key(path);
        self.plugins.iter().filter_map(|p| p.state.borrow().decorations.get(&key).cloned()).collect()
    }

    /// そのファイルに付ける飾り。
    #[cfg(test)]
    pub fn decorations(&self, path: &Path) -> Vec<Decoration> {
        let key = crate::lsp::path_key(path);
        self.plugins
            .iter()
            .filter_map(|p| p.state.borrow().decorations.get(&key).cloned())
            .flat_map(|list| list.iter().cloned().collect::<Vec<_>>())
            .collect()
    }

    /// そのファイルの指摘を、言語サーバーの診断と同じ形にする。
    pub fn file_diagnostics(&self, path: &Path) -> Vec<lsp::Diagnostic> {
        let key = lsp::path_key(path);
        let mut all = Vec::new();
        for plugin in &self.plugins {
            if let Some((_, list)) = plugin.state.borrow().diagnostics.files().get(&key) {
                all.extend(list.iter().map(|d| as_diagnostic(&plugin.name, d)));
            }
        }
        all
    }

    /// 指摘のある (ファイル, 診断) の一覧。
    pub fn all_file_diagnostics(&self) -> Vec<(PathBuf, Vec<lsp::Diagnostic>)> {
        let mut files: std::collections::BTreeMap<String, (PathBuf, Vec<lsp::Diagnostic>)> = Default::default();
        for plugin in &self.plugins {
            for (key, (path, list)) in plugin.state.borrow().diagnostics.files() {
                let file = files.entry(key.clone()).or_insert_with(|| (path.clone(), Vec::new()));
                file.1.extend(list.iter().map(|d| as_diagnostic(&plugin.name, d)));
            }
        }
        files.into_values().collect()
    }

    /// エクスプローラー用。診断の本文・出どころを複製せず、ファイルごとの件数だけ返す。
    /// all_file_diagnostics と同じキーと先頭のパスを使う。
    pub(crate) fn file_diagnostic_counts(&self) -> Vec<(PathBuf, (usize, usize))> {
        let mut files: std::collections::BTreeMap<String, (PathBuf, (usize, usize))> = Default::default();
        for plugin in &self.plugins {
            for (key, (path, list)) in plugin.state.borrow().diagnostics.files() {
                let (_, counts) = files.entry(key.clone()).or_insert_with(|| (path.clone(), (0, 0)));
                for diagnostic in list {
                    match diagnostic.severity {
                        Severity::Error => counts.0 += 1,
                        Severity::Warning => counts.1 += 1,
                        Severity::Info | Severity::Hint => {}
                    }
                }
            }
        }
        files.into_values().collect()
    }

    /// 指摘の (エラー数, 警告数)。
    pub fn diagnostic_counts(&self) -> (usize, usize) {
        let mut counts = (0, 0);
        for plugin in &self.plugins {
            let (errors, warnings) = plugin.state.borrow().diagnostics.counts();
            counts.0 += errors;
            counts.1 += warnings;
        }
        counts
    }

    /// すべてのファイルの指摘: (ファイル, プラグインの名前, 指摘)。
    #[cfg(test)]
    pub fn diagnostics(&self) -> Vec<(std::path::PathBuf, String, PluginDiagnostic)> {
        let mut all = Vec::new();
        for plugin in &self.plugins {
            for (path, list) in plugin.state.borrow().diagnostics.files().values() {
                all.extend(list.iter().map(|d| (path.clone(), plugin.name.clone(), d.clone())));
            }
        }
        all
    }

    /// エディターが使う言語、スニペット、候補。内容が変わるまで同じものを返す。
    pub fn editor_contributions(&self) -> Rc<EditorContributions> {
        let revision = self.services.borrow().revision;
        if let Some((cached, value)) = &*self.contributions.borrow()
            && *cached == revision
        {
            return value.clone();
        }
        let mut all = EditorContributions { revision, ..Default::default() };
        for plugin in self.plugins.iter().filter(|p| p.enabled && p.error.is_none()) {
            if let Some(manifest) = &plugin.manifest {
                all.languages.extend(manifest.contributes.languages.iter().cloned());
                all.snippets.extend(manifest.contributes.snippets.iter().cloned());
            }
            let state = plugin.state.borrow();
            all.completions.extend(state.completions.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        let all = Rc::new(all);
        *self.contributions.borrow_mut() = Some((revision, all.clone()));
        all
    }

    /// 設定を宣言しているプラグイン。
    pub fn settings_sections(&self) -> Vec<SettingsSection> {
        let services = self.services.borrow();
        self.plugins
            .iter()
            .filter(|p| p.enabled)
            .filter_map(|p| {
                let manifest = p.manifest.as_ref().filter(|m| !m.settings.is_empty())?;
                let settings = manifest
                    .settings
                    .iter()
                    .map(|s| (s.clone(), services.settings.get(&p.id, s)))
                    .collect();
                Some(SettingsSection { plugin: p.id.clone(), name: p.name.clone(), settings })
            })
            .collect()
    }

    /// 設定画面で値を変えた。保存して、プラグインに知らせる。
    pub fn set_setting(
        &mut self,
        plugin: &str,
        key: &str,
        value: Value,
        ctx: &EditorContext,
    ) -> Result<Vec<PluginEffect>, String> {
        let spec = self
            .plugins
            .iter()
            .find(|p| p.id == plugin)
            .and_then(|p| p.manifest.as_ref()?.settings.iter().find(|s| s.key == key).cloned())
            .ok_or_else(|| crate::tr!("The setting {plugin}.{key} does not exist", plugin = plugin, key = key))?;
        self.services.borrow_mut().settings.set(plugin, &spec, value.clone())?;
        Ok(self.emit_to(plugin, PluginEvent::Config, &json!({ "key": key, "value": value }), ctx))
    }
}
