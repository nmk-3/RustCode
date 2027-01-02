//! プラグインと配色テーマの橋渡し(担当: host API)。
use crate::i18n::{t, t_dyn, tf};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui;
use serde_json::{Value, json};

use super::{App, Dialog};
use crate::editor::EditorRequest;
use crate::paths;
use crate::plugin::{EditorContext, PluginEffect, PluginEvent};
use crate::theme::Theme;

/// プラグインが RunCommand や open_file を連鎖させられる段数の上限。
const MAX_PLUGIN_DEPTH: u8 = 4;
/// 連鎖全体に使える時間。1 回ごとの上限が積み重なって、長く固まらないようにする。
const CHAIN_BUDGET: Duration = Duration::from_secs(5);
pub(super) const CHANGE_DEBOUNCE: Duration = Duration::from_millis(200);
/// 1 フレームで処理する非同期の結果や依頼の数と時間。残りは次のフレームで処理する。
const MAX_DELIVERIES: usize = 64;
const DELIVERY_BUDGET: Duration = Duration::from_millis(10);

impl App {
    pub(crate) fn themes(&self) -> Vec<Theme> {
        let mut themes = Theme::builtin();
        themes.extend(self.plugins.themes());
        themes
    }

    pub(crate) fn apply_theme(&mut self, ctx: &egui::Context) {
        self.theme = self
            .themes()
            .into_iter()
            .find(|t| t.name == self.settings.theme)
            .unwrap_or_else(Theme::dark_modern);
        self.theme.apply(ctx);
    }

    /// テーマを一時的に表示する(設定は変えない)。
    pub(crate) fn preview_theme(&mut self, name: &str, ctx: &egui::Context) {
        if let Some(theme) = self.themes().into_iter().find(|t| t.name == name) {
            self.theme = theme;
            self.theme.apply(ctx);
            self.previewing_theme = true;
            ctx.request_repaint();
        }
    }

    /// 起動時の準備。承認と実行時データの保存先をそれぞれ渡す。
    pub(crate) fn start_plugins(&mut self, ctx: &egui::Context) {
        self.plugins.set_paths(&paths::config_dir(), &paths::data_dir());
        self.plugins.set_workspace_trust(self.trust.clone());
        let waker = ctx.clone();
        self.plugins.set_waker(Arc::new(move || waker.request_repaint()));
        if self.settings_broken {
            self.plugins_load_deferred = true;
            return;
        }
        self.load_plugins();
        // The production startup path may check the official repository;
        // UI and harness tests must never start external network work.
        if !cfg!(test) {
            self.plugins.start_official_updates();
        }
        // 起動時は確認の画面を出さず、知らせるだけにする。
        for (_, name) in self.plugins.awaiting() {
            self.notify(tf("\"{name}\" is waiting for permission approval. Check the Extensions view.", &[("name", &name)]));
        }
    }

    pub(crate) fn load_plugins(&mut self) -> bool {
        // A fallback settings snapshot has no reliable disabled-plugin list.
        // Do not scan, activate, or retire plugin owners until settings recover.
        if self.settings_broken { return false; }
        // On macOS establish the mutable roots before scanning plugins. Native
        // directory identity is needed for case-insensitive filesystem guards.
        #[cfg(target_os = "macos")]
        for dir in [paths::config_dir(), paths::data_dir(), paths::plugins_dir()] {
            if let Err(error) = std::fs::create_dir_all(&dir) {
                let error = format!("{}: {error}", dir.display());
                self.plugins.record_scan_error(error.clone());
                self.notify(tf("Cannot read the plugins folder: {error}", &[("error", &error)]));
                return false;
            }
        }
        self.sync_shortcut_reservations();
        self.plugins.load_with_bundled(
            &paths::plugins_dir(),
            &paths::bundled_plugins_dir(),
            &self.settings.disabled_plugins,
        );
        if let Some(error) = self.plugins.scan_error().map(str::to_owned) {
            self.notify(tf("Cannot read the plugins folder: {error}", &[("error", &error)]));
        }
        self.plugins.scan_finished()
    }

    pub(crate) fn reload_plugins(&mut self, ctx: &egui::Context) -> bool {
        if self.settings_broken {
            self.plugins_reload_requested = false;
            return false;
        }
        let completed = self.load_plugins();
        if !self.plugins.scan_retry_pending() {
            self.apply_theme(ctx);
            // A failed scan leaves the old running owners untouched. Do not
            // emit their startup event again as if a reload succeeded.
            if completed {
                self.emit(PluginEvent::Startup);
            }
        }
        self.finish_requested_plugin_reload(completed, self.plugins.scan_retry_pending());
        completed
    }

    /// One explicit Reload may finish on a later frame. Only successful scans
    /// request the regular consent reviews; a failed scan never queues them.
    pub(super) fn finish_requested_plugin_reload(&mut self, completed: bool, deferred: bool) {
        if deferred { return; }
        if std::mem::take(&mut self.plugins_reload_requested) && completed {
            self.plugins.review_all();
            self.notify(t("Plugins reloaded"));
        }
    }

    pub(crate) fn editor_context(&self) -> EditorContext {
        let cursor = &self.group().cursor;
        let save_path = self.active_file_doc().and_then(|i| self.docs[i].path.clone());
        let mut context = EditorContext {
            save_path,
            workspace_root: self.explorer.root().map(Path::to_path_buf),
            workspace_trusted: self.explorer.root().is_some_and(|root| self.trust.trusted(root)),
            line: cursor.line.max(1),
            col: cursor.col.max(1),
            language: cursor.language.clone(),
            ..Default::default()
        };
        if let Some(doc) = self.active_text_doc().map(|i| &self.docs[i]) {
            context.file_path = doc.path.clone();
            context.plugin_opened = self.plugin_opened.contains(&doc.id);
            context.text = doc.text.clone();
            let range = if context.language.is_empty() {
                // A newly activated tab resets CursorInfo until the next paint.
                // Restored tabs use their saved committed caret; new ones use 1,1.
                context.language = crate::editor::document_language(doc, &self.plugins.editor_contributions());
                let (line, col, range) = self.group().editor.saved_cursor(doc);
                context.line = line;
                context.col = col;
                range
            } else { cursor.selection.clone() };
            context.selection = doc.text.chars().skip(range.start).take(range.len()).collect();
            context.selection_range = Some(range);
        }
        context
    }

    pub(crate) fn emit(&mut self, event: PluginEvent) {
        self.emit_with(event, Value::Null);
    }

    pub(crate) fn emit_with(&mut self, event: PluginEvent, payload: Value) {
        if event == PluginEvent::Workspace { self.plugins.workspace_changed(); }
        // プラグインの操作で起きたイベント(open_file → on_open など)も、連鎖の上限に数える。
        if self.plugin_depth > 0 && !self.may_chain() {
            return;
        }
        // 本文の写しは大きいので、受け取るプラグインがあるときだけ作る。
        if !self.plugins.wants(event) {
            return;
        }
        let context = self.editor_context();
        let effects = self.plugins.emit_with(event, &payload, &context, self.plugin_depth > 0);
        let origin = self.active_text_doc().map(|i| self.docs[i].id);
        // GotoPosition is drawn next frame. For a change handler, suppress
        // exactly its resulting caret state, not any intervening user edits.
        let expected = if event == PluginEvent::Change
            && !effects.iter().any(|effect| matches!(effect, PluginEffect::OpenFile(_) | PluginEffect::OpenAnyFile(_)
                | PluginEffect::NewDocument { .. } | PluginEffect::RunCommand(_) | PluginEffect::RunCommandWith { .. }))
        {
            effects.iter().rev().find_map(|effect| match effect {
                PluginEffect::GotoPosition { line, col } => Some((*line, *col)),
                _ => None,
            })
        } else { None };
        self.apply_effects(effects, false);
        if event == PluginEvent::Change {
            self.change_seen = self.change_state();
            self.change_expected = expected.and_then(|(line, col)| {
                let doc = self.active_text_doc().map(|i| &self.docs[i])?;
                if Some(doc.id) != origin { return None; }
                let at = crate::editor::index_of_line_col(&doc.text, line, col);
                Some((self.change_seen.0, self.change_seen.1, at, at))
            });
        }
    }

    /// パスを内容に持つイベント。
    pub(crate) fn emit_path(&mut self, event: PluginEvent, path: Option<&Path>) {
        let path = path.map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        self.emit_with(event, json!({ "path": path }));
    }

    fn may_chain(&self) -> bool {
        self.plugin_depth <= MAX_PLUGIN_DEPTH && Instant::now() < self.chain_deadline
    }

    pub(crate) fn run_plugin_command(&mut self, id: &str) {
        self.run_plugin_command_with(id, Value::Null);
    }

    pub(crate) fn run_plugin_command_with(&mut self, id: &str, arg: Value) {
        let context = self.editor_context();
        let effects = self.plugins.run_command_with(id, arg, &context);
        self.apply_effects(effects, true);
    }

    pub(crate) fn apply_effects(&mut self, effects: Vec<PluginEffect>, take_focus: bool) {
        if self.plugin_depth == 0 {
            self.chain_deadline = Instant::now() + CHAIN_BUDGET;
        }
        self.plugin_depth += 1;
        for effect in effects {
            let doc = self.active_text_doc();
            match effect {
                PluginEffect::Notify(m) => self.notify(m),
                PluginEffect::ReplaceSelection(s) => {
                    if doc.is_some() {
                        self.request_from_plugin(EditorRequest::ReplaceSelection(s), take_focus);
                    } else {
                        self.notify(t("The editor is not open"));
                    }
                }
                PluginEffect::SetText(s) => {
                    if let Some(i) = doc {
                        // 変換中は、確定してから置き換える。
                        if self.is_composing() {
                            self.request_from_plugin(EditorRequest::SetText(s), take_focus);
                        } else {
                            self.docs[i].text = s.replace("\r\n", "\n");
                        }
                    }
                }
                PluginEffect::GotoPosition { line, col } => {
                    self.request_from_plugin(EditorRequest::GotoPosition { line, col }, take_focus);
                }
                PluginEffect::OpenFile(path) => {
                    // サンドボックス: プラグインはワークスペース内のファイルだけを開ける。
                    let allowed = self.explorer.root().and_then(|root| {
                        let real_root = root.canonicalize().ok()?;
                        let real = root.join(&path).canonicalize().ok()?;
                        real.starts_with(&real_root).then(|| root.join(&path))
                    });
                    match allowed {
                        Some(p) => {
                            self.open_file_for_plugin(&p);
                        }
                        None => self.notify(tf(
                            "Plugins cannot open files outside the workspace: {path}",
                            &[("path", &path.display())],
                        )),
                    }
                }
                // `fs` 権限は `api::dispatch` で確認済み。
                PluginEffect::OpenAnyFile(path) => {
                    self.open_file_for_plugin(&path);
                }
                PluginEffect::NewDocument { text, language } => {
                    self.new_file();
                    if let Some(i) = self.active_text_doc() {
                        self.docs[i].text = text.replace("\r\n", "\n");
                        self.docs[i].language = language.as_deref().and_then(crate::editor::language_of_token);
                    }
                }
                PluginEffect::RunCommand(id) => self.run_chained(&id, Value::Null),
                PluginEffect::RunCommandWith { id, arg } => self.run_chained(&id, arg),
                PluginEffect::SaveFile => {
                    let exists = |i: &usize| self.docs[*i].path.as_deref().is_some_and(Path::is_file);
                    if let Some(i) = self.active_file_doc().filter(exists)
                        && self.plugin_may_save(i)
                    {
                        let before = std::mem::replace(&mut self.quiet_save, true);
                        self.save(i, false, false);
                        self.quiet_save = before;
                    }
                }
                PluginEffect::CopyText(text) => self.plugin_clipboard = Some(text),
                PluginEffect::ShowView(key) => self.show_plugin_view(key),
                PluginEffect::FilesChanged => self.plugin_files_changed = true,
                // 別のプラグインから呼ばれたものでは、確認の画面を出さない。出させ続けられると、
                // 断ったあとも繰り返し出て、押し間違いを待ててしまう(利用者の操作だけが出せる)。
                PluginEffect::RequestPermission(id) if self.plugin_depth > 1 => {
                    let name = self.plugins.awaiting().into_iter().find(|(i, _)| *i == id).map_or(id, |(_, n)| n);
                    self.notify(tf("\"{name}\" is waiting for permission approval, so other plugins cannot run it", &[("name", &name)]));
                }
                PluginEffect::RequestPermission(id) => self.plugins.request_review(&id),
            }
        }
        self.plugin_depth -= 1;
    }

    /// プラグインの依頼でファイルを開く。新しく開いたタブは、プラグインが書き換えられないものとして覚える。
    fn open_file_for_plugin(&mut self, path: &Path) {
        let before = std::mem::replace(&mut self.plugin_opening, true);
        self.open_file(path);
        self.plugin_opening = before;
    }

    /// Navigation requested by a diagnostic must not become a user-opened tab.
    /// Do not resolve arbitrary outside paths (in particular network paths).
    pub(crate) fn open_plugin_diagnostic(&mut self, path: &Path) -> bool {
        if self.active_text_doc().is_some_and(|i| self.docs[i].path.as_deref() == Some(path)) {
            // Already displayed by a prior explicit open; caret movement needs no IO.
            return true;
        }
        let Some(root) = self.explorer.root() else {
            self.notify(t("Locations outside the open folder cannot be used"));
            return false;
        };
        let Ok((_, real)) = crate::plugin::verified_under(root, path) else {
            self.notify(t("Locations outside the open folder cannot be used"));
            return false;
        };
        if let Err(error) = self.plugins.may_read(&real) {
            self.notify(t_dyn(error));
            return false;
        }
        #[cfg(windows)]
        let opened_path = {
            use std::path::{Component, Prefix};
            // Only ordinary physical DOS paths, not an opened mapped-drive/
            // UNC alias. Keep verbatim-only names and inaccessible spellings.
            let ordinary = crate::lsp::normalize_path(&real);
            if matches!(real.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::VerbatimDisk(_)))
                && crate::lsp::path_key(&ordinary) == crate::lsp::path_key(&real)
                && ordinary.canonicalize().is_ok_and(|actual| actual == real)
            {
                ordinary
            } else {
                real
            }
        };
        #[cfg(not(windows))]
        let opened_path = real;
        let before = std::mem::replace(&mut self.plugin_opening, true);
        let opened = self.open_file(&opened_path);
        self.plugin_opening = before;
        opened
    }

    fn run_chained(&mut self, id: &str, arg: Value) {
        if !self.may_chain() {
            if Instant::now() >= self.chain_deadline {
                self.notify(t("A plugin took too long and was stopped"));
            }
        } else if id.starts_with("plugin.") {
            self.run_plugin_command_with(id, arg);
        } else if id != "file.save" || self.active_file_doc().is_none_or(|i| self.plugin_may_save(i)) {
            self.run_command(id, None);
        }
    }

    /// プラグインが保存させようとしているファイルが、守る対象でないか。
    fn plugin_may_save(&mut self, index: usize) -> bool {
        let Some(path) = self.docs[index].path.clone() else { return true };
        match self.plugins.may_save(&path) {
            Ok(()) => true,
            Err(e) => {
                self.notify(t_dyn(e));
                false
            }
        }
    }

    /// 毎フレームの処理: 非同期の結果と依頼、画面の切り替え、承認の確認。
    pub(crate) fn plugin_frame(&mut self, ctx: &egui::Context) {
        if self.plugins.scan_retry_due(ctx) {
            self.reload_plugins(ctx);
        }
        if let Some(after) = self.plugins.check_active_permissions() {
            ctx.request_repaint_after(after);
        }
        for path in std::mem::take(&mut self.plugin_closed) {
            self.emit_path(PluginEvent::Close, path.as_deref());
        }
        let active = self.active_file_doc().map(|i| self.docs[i].id);
        if active != self.plugin_active_doc {
            self.plugin_active_doc = active;
            let path = self.active_path().map(Path::to_path_buf);
            if active.is_some() {
                self.emit_path(PluginEvent::ActiveEditor, path.as_deref());
            }
        }
        self.open_plugin_views();
        self.plugin_deliveries(ctx);
        // 非同期のファイル操作やプロセスが終わった。ディスクの内容を読み直す。
        if self.plugins.take_disk_changes() > 0 {
            self.plugin_files_changed = true;
        }
        if let Some(text) = self.plugin_clipboard.take() {
            ctx.copy_text(text);
        }
        if std::mem::take(&mut self.plugin_files_changed) {
            self.reload_from_disk(ctx);
        }
        if self.dialog.is_none()
            && !self.palette.is_open()
            && !self.git.dialog_open()
            && let Some(request) = self.plugins.pending_review()
        {
            self.dialog = Some(Dialog::Permission { request, since: ctx.input(|i| i.time) });
            ctx.request_repaint();
        }
    }

    fn plugin_deliveries(&mut self, ctx: &egui::Context) {
        let started = Instant::now();
        let mut context = None;
        for count in 1.. {
            let Some(delivery) = self.plugins.next_delivery() else { break };
            let current = context.get_or_insert_with(|| self.editor_context());
            let effects = self.plugins.deliver(delivery, current);
            let mut stop = count >= MAX_DELIVERIES || started.elapsed() >= DELIVERY_BUDGET;
            if !effects.is_empty() {
                // カーソル位置の編集は次の描画で反映されるので、続きはそのあとにする。
                stop |= effects
                    .iter()
                    .any(|e| matches!(e, PluginEffect::ReplaceSelection(_) | PluginEffect::GotoPosition { .. }));
                let rewrote = effects.iter().any(|e| matches!(e, PluginEffect::SetText(_)));
                // 非同期の結果から連鎖した保存(自分のコマンド経由の file.save も)は、on_save を呼ばない。
                // 呼ぶと on_save → タイマー → コマンド → 保存 が終わらなくなる。
                let quiet = std::mem::replace(&mut self.quiet_save, true);
                self.apply_effects(effects, false);
                self.quiet_save = quiet;
                context = None;
                // 自分の書き換えで on_change がまた呼ばれないようにする。
                if rewrote {
                    self.change_seen = self.change_state();
                }
            }
            if stop {
                ctx.request_repaint();
                break;
            }
        }
    }

    pub(crate) fn change_events(&mut self, ctx: &egui::Context) {
        // Consume the expected caret at the very next event frame only. A
        // later user edit with the same text/caret is not a plugin-origin edit.
        let expected = self.change_expected.take();
        // IME の変換中に本文を書き換えられると入力が壊れるので、確定を待つ。
        if !self.plugins.wants_change_events() || self.is_composing() {
            return;
        }
        let state = self.change_state();
        if state == self.change_seen {
            return;
        }
        if expected == Some(state) {
            self.change_seen = state;
            return;
        }
        if self.change_sent.elapsed() < CHANGE_DEBOUNCE {
            ctx.request_repaint_after(CHANGE_DEBOUNCE);
            return;
        }
        self.change_sent = Instant::now();
        self.change_seen = state;
        self.emit(PluginEvent::Change);
    }

    fn change_state(&self) -> (u64, u64, usize, usize) {
        use std::hash::{BuildHasher, RandomState};
        static HASHER: std::sync::OnceLock<RandomState> = std::sync::OnceLock::new();
        match self.active_text_doc().map(|i| &self.docs[i]) {
            Some(d) => (
                d.id,
                HASHER.get_or_init(RandomState::new).hash_one(&d.text),
                self.group().cursor.selection.start,
                self.group().cursor.selection.end,
            ),
            None => (0, 0, 0, 0),
        }
    }
}
