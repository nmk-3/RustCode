//! コマンドの振り分けとショートカット(担当: design エージェント)。
use crate::i18n::{t, tf};
use eframe::egui::{self, Key, KeyboardShortcut, Modifiers};

use super::{App, Dialog, RunKind, TabContent};
use crate::commands::{AppAction, BUILTIN_COMMANDS, EDITOR_KEY_COMMANDS, shortcut_label};
use crate::editor::EditorRequest;
use crate::git::Source;
use crate::palette::{Item, Mode, PaletteEvent, workspace_files};
use crate::paths;
use crate::plugin;
use crate::ui::{BottomTab, PendingInput, SettingsPage, View};

impl App {
    /// `ctx` が None のときはプラグインからの呼び出し。ダイアログを出すコマンドは実行しない。
    pub(crate) fn run_command(&mut self, id: &str, ctx: Option<&egui::Context>) {
        if id.starts_with("plugin.") {
            self.run_plugin_command(id);
            return;
        }
        if let Some(key) = id.strip_prefix("pluginview.").and_then(|key| key.parse().ok()) {
            if ctx.is_some() {
                self.show_plugin_view(key);
            }
            return;
        }
        let Some(ctx) = ctx else {
            // プラグインに許可する組み込みコマンド。
            match id {
                "file.new" => self.new_file(),
                "file.save" => {
                    // イベントから呼ばれるので、削除されたファイルは作り直さない。
                    let exists = |i: usize| self.docs[i].path.as_deref().is_some_and(std::path::Path::is_file);
                    let target = self.active_file_doc().filter(|&i| exists(i));
                    if let Some(i) = target {
                        self.save(i, false, false);
                    }
                }
                "view.toggleSidebar" => self.toggle_sidebar(),
                "view.toggleTerminal" => self.toggle_terminal(),
                _ => self.notify(tf("This command cannot be run from a plugin: {id}", &[("id", &id)])),
            }
            return;
        };
        let handled = self.run_app_command(id, ctx)
            || self.run_editor_command(id)
            || self.run_git_command(id, ctx)
            || self.run_lsp_command(id);
        if !handled {
            self.notify(tf("Unknown command: {id}", &[("id", &id)]));
        }
    }

    /// パレットを描いて、選ばれた項目を実行する。
    pub(crate) fn palette_frame(&mut self, ctx: &egui::Context) {
        let themes = if self.palette.is_open() { self.themes() } else { Vec::new() };
        let event = self.palette.ui(ctx, &self.theme, &themes);
        match event {
            Some(PaletteEvent::Chosen(Mode::Commands, id)) => {
                self.settings.remember_command(&id);
                self.save_settings();
                self.run_command(&id, Some(ctx));
            }
            Some(PaletteEvent::Chosen(Mode::Files, path)) => {
                self.open_file(std::path::Path::new(&path));
            }
            Some(PaletteEvent::Chosen(Mode::Themes, name)) => {
                self.settings.theme = name;
                self.previewing_theme = false;
                self.apply_theme(ctx);
                self.save_settings();
            }
            Some(PaletteEvent::Chosen(Mode::Recent, folder)) => self.open_recent(folder.into()),
            Some(PaletteEvent::Chosen(Mode::Trusted, folder)) => self.revoke_trust(std::path::Path::new(&folder), ctx),
            Some(PaletteEvent::Chosen(Mode::Languages, name)) => self.set_language(name),
            Some(PaletteEvent::Chosen(Mode::DisplayLanguages, id)) => self.set_display_language(&id, ctx),
            Some(PaletteEvent::Preview(name)) => self.preview_theme(&name, ctx),
            Some(PaletteEvent::ShowCommands) => self.run_command("workbench.commandPalette", Some(ctx)),
            Some(PaletteEvent::GotoLine(line)) => self.request(EditorRequest::GotoPosition { line, col: 1 }),
            Some(PaletteEvent::Cancelled(_)) | None => {}
        }
        // 確定せずに閉じたら(Esc、外のクリック、確認ダイアログ)、元のテーマに戻す。
        if self.previewing_theme && !self.palette.is_open() {
            self.previewing_theme = false;
            self.apply_theme(ctx);
            ctx.request_repaint();
        }
    }

    /// コマンドの一覧。`only_keys` はキーのあるものだけ(ショートカットの一覧)。
    fn open_command_list(&mut self, only_keys: bool) {
        let mut items: Vec<Item> = BUILTIN_COMMANDS
            .iter()
            .filter(|c| c.0 != "workbench.commandPalette")
            .map(|&(id, title, _)| Item {
                label: crate::i18n::t_dyn(title),
                detail: shortcut_label(id).into(),
                value: id.into(),
            })
            .collect();
        if only_keys {
            items.retain(|i| !i.detail.is_empty());
        }
        // プラグインのコマンドには、組み込みのコマンドと見分けられるように、プラグインの ID を先頭に付ける
        // (すでに「ID: 」で始まるものは、そのまま)。
        let plugin_of = |id: &str| id.strip_prefix("plugin.").and_then(|rest| rest.split('.').next()).unwrap_or("").to_owned();
        items.extend(self.plugins.commands().iter().filter(|c| !only_keys || !c.keybinding.is_empty()).map(|c| {
            let owner = plugin_of(&c.id);
            let label = if owner.is_empty() || c.title.starts_with(&format!("{owner}:")) {
                c.title.clone()
            } else {
                format!("{owner}: {}", c.title)
            };
            Item { label, detail: c.keybinding.clone(), value: c.id.clone() }
        }));
        self.palette.open(Mode::Commands, items);
        if !only_keys {
            self.palette.set_recent(self.settings.recent_commands.clone());
        }
    }

    /// フォルダー内のファイルの一覧は、大きいと時間がかかるので別スレッドで作る。
    fn open_file_list(&mut self, ctx: &egui::Context) {
        let Some(root) = self.explorer.root().map(std::path::Path::to_path_buf) else {
            self.notify(t("Open a folder first"));
            return;
        };
        let (sender, receiver) = std::sync::mpsc::channel();
        self.palette.open_loading(Mode::Files, receiver);
        self.palette.set_recent(self.recent_files.clone());
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            // 先にパレットが閉じられていれば、送り先はもうない。
            if sender.send(workspace_files(&root)).is_ok() {
                ctx.request_repaint();
            }
        });
    }

    /// メニューから本文を編集する。クリックで外れたフォーカスを戻してから送る。
    fn send_to_editor(&mut self, input: PendingInput, ctx: &egui::Context) {
        if self.active_text_doc().is_none() {
            // コピーや貼り付けは、本文のない画面(差分や設定など)の欄にもそのまま送る。
            if matches!(input, PendingInput::Viewport(_)) {
                self.chrome.pending_input = Some((input, 1));
                ctx.request_repaint();
                return;
            }
            self.notify(t("Open a file first"));
            return;
        }
        self.groups[self.focused].editor.grab_focus();
        self.chrome.pending_input = Some((input, 1));
        ctx.request_repaint();
    }

    /// ファイル・表示・プラグインのコマンドなら実行して true。
    fn run_app_command(&mut self, id: &str, ctx: &egui::Context) -> bool {
        match id {
            "workbench.commandPalette" => self.open_command_list(false),
            "help.shortcuts" => self.open_command_list(true),
            "workbench.quickOpen" => self.open_file_list(ctx),
            "preferences.displayLanguage" => self.open_display_language_list(),
            "preferences.theme" => {
                let items = self
                    .themes()
                    .into_iter()
                    .map(|t| Item { label: t.name.clone(), detail: String::new(), value: t.name })
                    .collect();
                self.palette.open(Mode::Themes, items);
                self.palette.set_current(&self.theme.name);
            }
            "edit.undo" | "edit.redo" | "edit.selectAll" => {
                let key = match id {
                    "edit.undo" => Key::Z,
                    "edit.redo" => Key::Y,
                    _ => Key::A,
                };
                let modifiers = Modifiers { ctrl: true, command: true, ..Modifiers::NONE };
                let event =
                    egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers };
                self.send_to_editor(PendingInput::Event(event), ctx);
            }
            "edit.cut" => self.send_to_editor(PendingInput::Viewport(egui::ViewportCommand::RequestCut), ctx),
            "edit.copy" => self.send_to_editor(PendingInput::Viewport(egui::ViewportCommand::RequestCopy), ctx),
            "edit.paste" => self.send_to_editor(PendingInput::Viewport(egui::ViewportCommand::RequestPaste), ctx),
            "workbench.quit" => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            "run.start" => self.run_project(RunKind::Active),
            "run.build" => self.run_project(RunKind::Build),
            "run.test" => self.run_project(RunKind::Test),
            "terminal.new" => {
                self.bottom_open = true;
                self.bottom_tab = BottomTab::Terminal;
                self.terminal.new_terminal();
            }
            "terminal.kill" => {
                self.bottom_open = true;
                self.bottom_tab = BottomTab::Terminal;
                self.terminal.kill_active();
            }
            "help.plugins" => {
                let guide = paths::app_root().join("PLUGINS.md");
                if guide.is_file() {
                    self.open_file(&guide);
                } else {
                    self.notify(t("PLUGINS.md not found"));
                }
            }
            "help.checkUpdates" => {
                let notice = self.updates.check_now(ctx, self.settings.auto_update && !self.settings_broken);
                self.notify(notice);
            }
            "help.about" => self.dialog = Some(Dialog::About),
            "workspace.trust" => match self.explorer.root().map(std::path::Path::to_path_buf) {
                Some(root) if self.trust.trusted(&root) => self.notify(t("This folder is already trusted")),
                Some(root) => self.dialog = Some(Dialog::Trust(root)),
                None => self.notify(t("Open a folder first")),
            },
            "workspace.manageTrust" => self.open_trust_list(),
            "editor.changeLanguage" => self.open_language_list(),
            "preferences.openSettingsJson" => self.open_settings_file(),
            "view.toggleMaximizedPanel" => {
                let maximized = self.bottom_open && self.chrome.panel_maximized;
                self.bottom_open = true;
                self.chrome.panel_maximized = !maximized;
            }
            "preferences.toggleAutoSave" => {
                self.settings.auto_save = !self.settings.auto_save;
                self.save_settings();
                self.notify(if self.settings.auto_save { t("Auto Save turned on") } else { t("Auto Save turned off") });
            }
            "file.new" => self.new_file(),
            "file.open" => {
                if let Some(path) = rfd::FileDialog::new().pick_file() {
                    self.open_file(&path);
                }
            }
            "file.openFolder" => {
                if let Some(path) = rfd::FileDialog::new().pick_folder() {
                    self.open_folder(path);
                }
            }
            "file.openRecent" => {
                let items: Vec<Item> = self
                    .settings
                    .recent_folders
                    .iter()
                    .map(|p| Item {
                        label: p.file_name().unwrap_or(p.as_os_str()).to_string_lossy().into_owned(),
                        detail: p.display().to_string(),
                        value: p.to_string_lossy().into_owned(),
                    })
                    .collect();
                if items.is_empty() {
                    self.notify(t("No recent folders"));
                } else {
                    self.palette.open(Mode::Recent, items);
                }
            }
            "file.closeFolder" => self.close_folder(),
            "file.save" | "file.saveAs" => {
                if let Some(i) = self.active_file_doc() {
                    self.save(i, id == "file.saveAs", false);
                }
            }
            "file.saveAll" => {
                self.save_all();
            }
            "file.close" => {
                if !self.group().tabs.is_empty() {
                    self.request_close_tab(self.focused, self.group().active);
                }
            }
            "file.closeOthers" => self.close_others(),
            "file.closeAll" => self.close_all(),
            "file.reopenClosed" => self.reopen_closed(),
            "view.explorer" => self.sidebar = Some(View::Explorer),
            "view.search" => {
                self.sidebar = Some(View::Search);
                self.search.focus();
            }
            "view.scm" => self.sidebar = Some(View::Scm),
            "view.extensions" => self.sidebar = Some(View::Extensions),
            "view.problems" => self.show_panel(BottomTab::Problems),
            "view.output" => self.show_panel(BottomTab::Output),
            "view.settings" => self.show_tab(TabContent::Settings(SettingsPage::default())),
            "view.welcome" => self.show_tab(TabContent::Welcome),
            "view.splitEditor" => self.split_editor(),
            "view.focusFirstGroup" => {
                self.focus_group(0);
                // すでに選んでいる側でも、サイドバーなどから本文へ戻れるようにする。
                self.groups[0].editor.grab_focus();
            }
            "view.focusSecondGroup" => {
                if self.groups.len() < 2 {
                    self.split_editor();
                } else {
                    self.focus_group(1);
                    self.groups[1].editor.grab_focus();
                }
            }
            "view.closeEditorGroup" => self.close_group(),
            "view.nextTab" => self.cycle_tab(false),
            "view.previousTab" => self.cycle_tab(true),
            "view.toggleSidebar" => self.toggle_sidebar(),
            "view.toggleTerminal" => self.toggle_terminal(),
            "view.togglePanel" => self.bottom_open = !self.bottom_open,
            "view.toggleZenMode" => {
                self.chrome.zen = !self.chrome.zen;
                if self.chrome.zen {
                    self.notify(t("Zen Mode is on. Use the button at the top left to exit."));
                }
            }
            "view.toggleActivityBar" => {
                self.settings.show_activity_bar = !self.settings.show_activity_bar;
                self.save_settings();
            }
            "view.toggleStatusBar" => {
                self.settings.show_status_bar = !self.settings.show_status_bar;
                self.save_settings();
            }
            "view.toggleBreadcrumbs" => {
                self.settings.breadcrumbs = !self.settings.breadcrumbs;
                self.save_settings();
            }
            "view.toggleWordWrap" => {
                self.settings.word_wrap = !self.settings.word_wrap;
                self.save_settings();
            }
            "view.toggleMinimap" => {
                self.settings.minimap = !self.settings.minimap;
                self.save_settings();
            }
            "view.zoomIn" | "view.zoomOut" | "view.zoomReset" => {
                self.settings.font_size = match id {
                    "view.zoomIn" => self.settings.font_size + 1.0,
                    "view.zoomOut" => self.settings.font_size - 1.0,
                    _ => 14.0,
                };
                self.settings.sanitize();
                self.save_settings();
            }
            "plugins.reload" => {
                self.reload_plugins(ctx);
                self.plugins.review_all();
                self.notify(t("Plugins reloaded"));
            }
            "plugins.create" => self.dialog = Some(Dialog::NewPlugin(Default::default())),
            "plugins.install" => {
                if let Some(source) = rfd::FileDialog::new().pick_folder() {
                    match plugin::install_from_folder(&paths::plugins_dir(), &source) {
                        Ok(name) => {
                            // 同じ ID に残っている承認は引き継がない。
                            self.plugins.forget_approval(&name);
                            self.reload_plugins(ctx);
                            self.plugins.request_review(&name);
                            self.notify(tf("Installed plugin {name}", &[("name", &name)]));
                        }
                        Err(e) => self.notify(tf("Cannot install: {error}", &[("error", &e)])),
                    }
                }
            }
            _ => return false,
        }
        true
    }

    /// 表示言語の一覧。今の言語に印を付ける。
    fn open_display_language_list(&mut self) {
        let items = crate::i18n::selectable_languages()
            .into_iter()
            .map(|l| Item { label: l.name, detail: l.id.clone(), value: l.id })
            .collect();
        self.palette.open(Mode::DisplayLanguages, items);
        self.palette.set_current(&crate::i18n::language());
    }

    /// 表示言語を変える。すぐに反映する(再起動は要らない)。
    pub(crate) fn set_display_language(&mut self, id: &str, ctx: &egui::Context) {
        self.settings.language = id.to_owned();
        self.settings.sanitize();
        crate::i18n::set_language(&self.settings.language);
        self.save_settings();
        ctx.request_repaint();
    }

    fn open_language_list(&mut self) {
        let Some(i) = self.active_text_doc() else {
            self.notify(t("Open a file first"));
            return;
        };
        let auto = Item { label: t("Auto Detect").into_owned(), detail: String::new(), value: String::new() };
        let items = std::iter::once(auto)
            .chain(crate::editor::language_names().into_iter().map(|name| Item {
                label: name.into(),
                detail: String::new(),
                value: name.into(),
            }))
            .collect();
        let current = self.docs[i].language.clone().unwrap_or_default();
        self.palette.open(Mode::Languages, items);
        self.palette.set_current(&current);
    }

    /// 表示中のファイルの色分けとコメントの形を、選んだ言語にする。空なら自動。
    pub(crate) fn set_language(&mut self, name: String) {
        if let Some(i) = self.active_text_doc() {
            self.docs[i].language = (!name.is_empty()).then_some(name);
            self.groups[self.focused].editor.focus_if_free();
        }
    }

    pub(crate) fn toggle_sidebar(&mut self) {
        self.sidebar = match self.sidebar {
            Some(_) => None,
            None => Some(View::Explorer),
        };
    }

    pub(crate) fn toggle_terminal(&mut self) {
        let showing = self.bottom_open && self.bottom_tab == BottomTab::Terminal;
        self.bottom_open = !showing;
        self.bottom_tab = BottomTab::Terminal;
        if self.bottom_open {
            self.terminal.focus();
        }
    }

    /// 下部パネルの指定のタブを出す。出ていれば閉じる。
    fn show_panel(&mut self, tab: BottomTab) {
        let showing = self.bottom_open && self.bottom_tab == tab;
        self.bottom_open = !showing;
        self.bottom_tab = tab;
    }

    pub(crate) fn handle_action(&mut self, action: AppAction, ctx: &egui::Context) {
        // ファイルを開く操作は、広げたパネルを戻して見えるようにする。
        use AppAction as A;
        if matches!(action, A::OpenFile(_) | A::OpenFileAt { .. } | A::OpenDiff { .. } | A::OpenCommitDiff { .. }) {
            self.chrome.panel_maximized = false;
        }
        match action {
            AppAction::OpenFile(p) => {
                self.open_file(&p);
            }
            AppAction::OpenFileAt { path, line, col } => {
                if self.open_file(&path) {
                    self.request(EditorRequest::GotoPosition { line, col });
                }
            }
            AppAction::FileRenamed { from, to } => self.file_renamed(&from, &to),
            AppAction::FileDeleted(deleted) => self.file_deleted(&deleted),
            AppAction::RunCommand(id) => self.run_command(&id, Some(ctx)),
            AppAction::Notify(m) => self.notify(m),
            AppAction::SetPluginEnabled { id, enabled } => {
                if enabled {
                    self.settings.disabled_plugins.remove(&id);
                } else {
                    self.settings.disabled_plugins.insert(id.clone());
                }
                self.save_settings();
                self.reload_plugins(ctx);
                if enabled {
                    self.plugins.request_review(&id);
                }
            }
            AppAction::PluginCommand { id, arg } => self.run_plugin_command_with(&id, arg),
            AppAction::PluginUi(event) => self.plugin_ui_event(*event),
            AppAction::PluginDialog(answer) => self.plugin_dialog_answered(answer),
            AppAction::PluginSetting { plugin, key, value } => self.plugin_setting_changed(&plugin, &key, value),
            AppAction::OpenPluginSettings(id) => self.open_plugin_settings(&id),
            AppAction::ReviewPermissions(id) => self.plugins.request_review(&id),
            AppAction::RevokePermissions(id) => match self.plugins.revoke(&id) {
                Ok(()) => self.notify(t("Permissions revoked and plugin stopped")),
                Err(e) => self.notify(e),
            },
            AppAction::OpenDiff { path, staged } => {
                self.open_diff(&path, if staged { Source::Staged } else { Source::Work });
            }
            AppAction::OpenCommitDiff { path, orig, id } => self.open_diff(&path, Source::Commit { id, orig }),
            AppAction::FilesChangedOnDisk => self.reload_from_disk(ctx),
            AppAction::Git(action) => self.git_action(action, ctx),
        }
    }

    pub(crate) fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if self.dialog.is_some() {
            return;
        }
        // エクスプローラーの削除確認のような、ほかのモーダルの下でも効かせない。
        // プラグインのダイアログは、モーダルになる前のフレームでも効かせない。
        if ctx.memory(|m| m.top_modal_layer().is_some()) || self.plugins.has_dialog() {
            return;
        }
        let mut bindings: Vec<(KeyboardShortcut, String)> = BUILTIN_COMMANDS
            .iter()
            .map(|&(id, _, key)| (id, key))
            .chain(self.plugins.keybindings().iter().map(|(key, id)| (id.as_str(), key.as_str())))
            .filter_map(|(id, key)| Some((parse_shortcut(key)?, id.to_owned())))
            .collect();
        // 修飾キーの多いものから判定する(Ctrl+S が Ctrl+Shift+S を奪わないように)。
        bindings.sort_by_key(|(s, _)| std::cmp::Reverse(s.modifiers.shift as u8 + s.modifiers.alt as u8));
        // 別の入力欄にいるときは、本文を編集するキーを渡さない。
        let in_other_field =
            ctx.memory(|m| m.focused()).is_some() && !self.groups.iter().any(|g| g.editor.has_focus(ctx));
        if in_other_field {
            bindings.retain(|(_, id)| !EDITOR_KEY_COMMANDS.contains(&id.as_str()));
        }
        if self.terminal.has_focus() {
            // ターミナル操作中はシェルのキーを奪わない(Ctrl+Shift+V は貼り付け)。
            bindings.retain(|(s, id)| {
                // 本文へ移るコマンドのキー(Shift+F1 など)もシェルに渡す。
                const TO_EDITOR: &[&str] =
                    &["markdown.preview", "editor.showHover", "editor.previousProblem", "git.previousChange"];
                id == "view.toggleTerminal" || (s.modifiers.shift && !TO_EDITOR.contains(&id.as_str()))
            });
        }
        let typed = ctx.input(|i| i.events.iter().position(is_typing));
        let hit = ctx.input_mut(|i| take_shortcut(i, bindings));
        let Some((id, at)) = hit else { return };
        // 同じフレームでショートカットより前に打った文字は、まだ本文に入っていない。先に入れてから
        // 実行する(Ctrl+W で、打ったばかりの文字を確認なしに失わないように)。
        if typed.is_some_and(|typed| typed < at) {
            self.deferred_command = Some(id);
            ctx.request_repaint();
        } else {
            self.run_command(&id, Some(ctx));
        }
    }
}

/// 本文を変える入力。
fn is_typing(event: &egui::Event) -> bool {
    match event {
        egui::Event::Text(text) | egui::Event::Paste(text) => !text.is_empty(),
        egui::Event::Ime(egui::ImeEvent::Commit(text)) => !text.is_empty(),
        egui::Event::Cut => true,
        egui::Event::Key { key: Key::Backspace | Key::Delete | Key::Enter | Key::Tab, pressed: true, modifiers, .. } => {
            !modifiers.command && !modifiers.alt
        }
        _ => false,
    }
}

/// 押されたショートカットをイベントから取り除いて、そのコマンド ID と、何番目のイベントだったかを返す。
fn take_shortcut(input: &mut egui::InputState, bindings: Vec<(KeyboardShortcut, String)>) -> Option<(String, usize)> {
    for (shortcut, id) in bindings {
        let pressed = |event: &egui::Event| {
            matches!(event, egui::Event::Key { key, pressed: true, modifiers, .. }
                if *key == shortcut.logical_key && modifiers.matches_logically(shortcut.modifiers))
        };
        if shortcut.modifiers.alt {
            // Windows では Alt+文字で文字入力も届くので、本文に入らないように取り除く。
            let mut after_key = false;
            input.events.retain(|event| {
                let typed = after_key && matches!(event, egui::Event::Text(_));
                after_key = pressed(event);
                !typed
            });
        }
        let at = input.events.iter().position(pressed);
        if input.consume_shortcut(&shortcut) {
            return Some((id, at.unwrap_or(0)));
        }
    }
    None
}

pub(crate) fn parse_shortcut(text: &str) -> Option<KeyboardShortcut> {
    let mut modifiers = Modifiers::NONE;
    let mut key = None;
    for part in text.split('+').map(str::trim).filter(|p| !p.is_empty()) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" => modifiers |= Modifiers::COMMAND,
            "shift" => modifiers |= Modifiers::SHIFT,
            "alt" => modifiers |= Modifiers::ALT,
            _ => key = Key::from_name(part).or_else(|| Key::from_name(&part.to_ascii_uppercase())),
        }
    }
    let key = key?;
    let name = key.name();
    let is_function_key = name.len() > 1 && name.starts_with('F') && name[1..].parse::<u8>().is_ok();
    // 修飾キーなしの 1 文字は入力を妨げるので認めない。
    (modifiers.command || modifiers.alt || is_function_key).then(|| KeyboardShortcut::new(modifiers, key))
}
