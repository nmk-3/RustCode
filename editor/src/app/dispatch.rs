//! コマンドの振り分けとショートカット(担当: design エージェント)。
use crate::i18n::{t, tf};
use eframe::egui::{self, Key, KeyboardShortcut, Modifiers};

use super::{App, Dialog, RunKind, TabContent};
use crate::commands::{AppAction, BUILTIN_COMMANDS, BUILTIN_SHORTCUTS, EDITOR_KEY_COMMANDS};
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
            || self.run_lsp_command(id, ctx);
        if !handled {
            self.notify(tf("Unknown command: {id}", &[("id", &id)]));
        }
    }

    /// パレットを描いて、選ばれた項目を実行する。
    pub(crate) fn palette_frame(&mut self, ctx: &egui::Context) {
        let themes = if self.palette.choosing_theme() { self.themes() } else { Vec::new() };
        let event = self.palette.ui(ctx, &self.theme, &themes, self.settings.colored_folders);
        match event {
            Some(PaletteEvent::Chosen(Mode::Commands, id)) => {
                self.settings.remember_command(&id);
                self.save_settings();
                self.run_command(&id, Some(ctx));
            }
            Some(PaletteEvent::Chosen(Mode::Files, path)) => {
                if let Ok(path) = crate::settings::decode_path(&path) { self.open_file(&path); }
            }
            Some(PaletteEvent::Chosen(Mode::Themes, name)) => {
                self.settings.theme = name;
                self.previewing_theme = false;
                self.apply_theme(ctx);
                self.save_settings();
            }
            Some(PaletteEvent::Chosen(Mode::Recent, folder)) => {
                if let Ok(path) = crate::settings::decode_path(&folder) { self.open_recent(path); }
            }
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
        let (mut items, titles): (Vec<_>, Vec<_>) = BUILTIN_COMMANDS
            .iter()
            .filter(|c| c.0 != "workbench.commandPalette")
            .filter_map(|&(id, title, _)| {
                let detail = crate::shortcuts::shown(&self.settings.shortcut_overrides, id);
                if only_keys && detail.is_empty() {
                    return None;
                }
                let item = Item { label: crate::i18n::t_dyn(title), detail: detail.into_owned(), value: id.into() };
                Some((item, title))
            })
            .unzip();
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
            Item { label, detail: crate::shortcuts::native_label(&c.keybinding).into_owned(), value: c.id.clone() }
        }));
        self.palette.open_commands(items, titles);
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
        let listing = self.palette.open_loading(Mode::Files, receiver);
        self.palette.set_recent(self.recent_files.clone());
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            // 先にパレットが閉じられていれば、送り先はもうない。
            let items = workspace_files(&root, || listing.strong_count() != 0);
            if let Some(items) = items && sender.send(items).is_ok() {
                ctx.request_repaint();
            }
        });
    }

    /// メニューから本文を編集する。クリックで外れたフォーカスを戻してから送る。
    fn send_to_editor(&mut self, input: PendingInput, ctx: &egui::Context) {
        #[cfg(target_os = "macos")]
        { self.menu_input_target = Some(self.menu_input_destination(ctx)); }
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
            "help.shortcuts" => {
                self.show_tab(TabContent::Settings(SettingsPage::default()));
                let group = &mut self.groups[self.focused];
                if let Some(TabContent::Settings(page)) = group.tabs.get_mut(group.active).map(|tab| &mut tab.content) {
                    page.show_shortcuts();
                }
            }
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
                let modifiers = Modifiers {
                    ctrl: !cfg!(target_os = "macos"), mac_cmd: cfg!(target_os = "macos"),
                    command: true, ..Modifiers::NONE
                };
                let event =
                    egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers };
                self.send_to_editor(PendingInput::Event(event), ctx);
            }
            "edit.cut" => self.send_to_editor(PendingInput::Viewport(egui::ViewportCommand::RequestCut), ctx),
            "edit.copy" => self.send_to_editor(PendingInput::Viewport(egui::ViewportCommand::RequestCopy), ctx),
            "edit.paste" => self.send_to_editor(PendingInput::Viewport(egui::ViewportCommand::RequestPaste), ctx),
            "workbench.quit" => {
                #[cfg(target_os = "macos")]
                self.request_native_menu_close(ctx);
                #[cfg(not(target_os = "macos"))]
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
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
                if self.settings.auto_update && !self.settings_broken {
                    self.plugins.check_official_updates_now();
                }
                self.notify(notice);
            }
            "help.about" => self.dialog = Some(Dialog::About),
            "workspace.trust" => match self.explorer.root().map(std::path::Path::to_path_buf) {
                Some(root) if self.trust.trusted(&root) => self.notify(t("This folder is already trusted")),
                Some(root) => self.review_folder_trust(&root),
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
                if let Some(path) = self.choose_path(rfd::FileDialog::new(), rfd::FileDialog::pick_file) {
                    self.open_file(&path);
                }
            }
            "file.openFolder" => {
                if let Some(path) = self.choose_path(rfd::FileDialog::new(), rfd::FileDialog::pick_folder) {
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
                        value: crate::settings::encode_path(p),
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
            "view.replace" => {
                self.sidebar = Some(View::Search);
                self.search.focus_replace();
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
            "view.toggleActivityBar" => self.toggle_setting(|s| &mut s.show_activity_bar),
            "view.toggleStatusBar" => self.toggle_setting(|s| &mut s.show_status_bar),
            "view.toggleBreadcrumbs" => self.toggle_setting(|s| &mut s.breadcrumbs),
            "view.toggleWordWrap" => self.toggle_setting(|s| &mut s.word_wrap),
            "view.toggleMinimap" => self.toggle_setting(|s| &mut s.minimap),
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
                self.plugins_reload_requested = true;
                if self.settings_broken {
                    // An explicit reload can recover after an external repair.
                    self.settings_edited = true;
                    let reloaded = self.settings_frame(ctx);
                    if self.settings_broken {
                        self.plugins_reload_requested = false;
                        return true;
                    }
                    if !reloaded { self.reload_plugins(ctx); }
                } else {
                    self.reload_plugins(ctx);
                }
            }
            "plugins.create" => self.dialog = Some(Dialog::NewPlugin(Default::default())),
            "plugins.install" => {
                if let Some(source) = self.choose_path(rfd::FileDialog::new(), rfd::FileDialog::pick_folder) {
                    match plugin::install_from_folder_checked(&paths::plugins_dir(), &source, |id| self.plugins.forget_approval(id)) {
                        Ok(name) => {
                            self.reload_plugins(ctx);
                            self.plugins.request_review(&name);
                            self.notify_as(crate::ui::icons::Icon::Info, tf("Installed plugin {name}", &[("name", &name)]));
                        }
                        Err(e) => self.notify_as(crate::ui::icons::Icon::Error, tf("Cannot install: {error}", &[("error", &e)])),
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
                label: if name == "Plain Text" { t("Plain Text").into_owned() } else { name.into() },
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
        if matches!(action, A::OpenFile(_) | A::OpenFileAt { .. } | A::OpenPluginDiagnosticAt { .. } | A::OpenDiff { .. } | A::OpenCommitDiff { .. }) {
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
            AppAction::ApplyWorkspaceReplace(plan) => self.apply_workspace_replace(*plan, ctx),
            AppAction::OpenPluginDiagnosticAt { path, line, col } => {
                if self.open_plugin_diagnostic(&path) {
                    self.request(EditorRequest::GotoPosition { line, col });
                }
            }
            AppAction::FileRenamed { from, to } => self.file_renamed(&from, &to),
            AppAction::FileDeleted(deleted) => self.file_deleted(&deleted),
            AppAction::RunCommand(id) => self.run_command(&id, Some(ctx)),
            AppAction::Notify(m) => self.notify(m),
            AppAction::SetPluginEnabled { id, enabled } => {
                if !self.change_plugin_enabled_with(&id, enabled, Self::try_save_settings) { return; }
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
            AppAction::OpenPluginsFolder => {
                let path = paths::plugins_dir();
                let sender = self.file_manager_errors_tx.clone();
                let repaint = ctx.clone();
                let report_error = move |error| {
                    if sender.try_send(error).is_ok() {
                        repaint.request_repaint();
                    }
                };
                if let Err(e) = crate::explorer::open_directory_in_file_manager(&path, report_error) {
                    self.notify(crate::explorer::file_manager_error(&e));
                }
            }
            AppAction::EditShortcut(id) => self.open_shortcut_dialog(id),
            AppAction::ResetShortcut(id) => self.reset_shortcut(id, ctx),
            AppAction::ResetAllShortcuts => self.dialog = Some(super::Dialog::ResetShortcuts),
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
        let key_down = ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, .. })));
        if !key_down || self.dialog.is_some() || self.lsp_feature_blocks_editor() {
            return;
        }
        // エクスプローラーの削除確認のような、ほかのモーダルの下でも効かせない。
        // プラグインのダイアログは、モーダルになる前のフレームでも効かせない。
        if ctx.memory(|m| m.top_modal_layer().is_some()) || self.plugins.has_dialog() {
            return;
        }
        let in_other_field =
            ctx.memory(|m| m.focused()).is_some() && !self.groups.iter().any(|g| g.editor.has_focus(ctx));
        let in_terminal = self.terminal.has_focus();
        let plugins = self.plugins.keybindings().iter().map(|(key, id)| (*key, id.as_str()));
        let overrides = &self.settings.shortcut_overrides;
        // Do not switch tabs or open suggestions during native composition or panel input.
        #[cfg(target_os = "macos")]
        let native_input_blocked = self.is_composing()
            || ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Ime(_))))
            || self.native_menus.as_ref().is_some_and(|menus| !menus.root_is_interactive());
        #[cfg(not(target_os = "macos"))]
        let native_input_blocked = false;
        let allowed = |key: &KeyboardShortcut, id: &str| {
            !(native_input_blocked && (id == "editor.triggerSuggest" || crate::shortcuts::tab_cycle(id)
                || (key.logical_key == Key::Tab && key.modifiers.ctrl)))
                && shortcut_allowed(key, id, in_other_field, in_terminal)
        };
        let custom = crate::shortcuts::custom_bindings(overrides).filter(|(key, id)| allowed(key, id));
        let defaults = BUILTIN_SHORTCUTS
            .iter()
            .copied()
            .filter(|(_, id)| crate::shortcuts::default_available(overrides, id))
            .chain(plugins)
            .filter(|(key, id)| allowed(key, id));
        let retired = |event: KeyboardShortcut| {
            !overrides.is_empty() && BUILTIN_SHORTCUTS.iter().any(|(key, id)| {
                event.logical_key == key.logical_key
                    && mac_command_control_match(event.modifiers, key.modifiers)
                    && event.modifiers.matches_exact(key.modifiers)
                    && !crate::shortcuts::default_available(overrides, id)
            })
        };
        let chosen = ctx.input_mut(|input| take_shortcut(input, custom, defaults, retired));
        // egui の入力欄は Ctrl+H / K / U / W を「消す」操作にし、Alt の組み合わせは文字入力になる。
        // 割り当てを移した元のキーがコードの入力欄へ届くと本文が変わるので、ここで取り除く
        // (ほかの入力欄はそのまま)。Shift や Alt を足した押し方も、移す前は同じコマンドだった。
        if self.groups.iter().any(|g| g.editor.has_focus(ctx)) {
            let moved = |modifiers: Modifiers, key: Key| {
                BUILTIN_SHORTCUTS.iter().any(|(binding, id)| {
                    binding.logical_key == key
                        && mac_command_control_match(modifiers, binding.modifiers)
                        && (if cfg!(target_os = "macos") && key == Key::Space {
                            modifiers.matches_exact(binding.modifiers)
                        } else {
                            modifiers.matches_logically(binding.modifiers)
                        })
                        && !crate::shortcuts::default_available(overrides, id)
                })
            };
            ctx.input_mut(|input| {
                let mut skip_text = false;
                input.events.retain(|event| {
                    if std::mem::take(&mut skip_text) && matches!(event, egui::Event::Text(_)) {
                        return false;
                    }
                    let egui::Event::Key { key, pressed: true, modifiers, .. } = event else { return true };
                    if overrides.is_empty() || !moved(*modifiers, *key) {
                        return true;
                    }
                    // macOS の Option は文字を打つキーなので、そのまま。
                    if modifiers.alt && !modifiers.ctrl && !cfg!(target_os = "macos") {
                        skip_text = true;
                        return false;
                    }
                    !(modifiers.ctrl && matches!(key, Key::H | Key::K | Key::U | Key::W))
                });
            });
        }
        let Some((id, defer)) = chosen else {
            return;
        };
        // 同じフレームでショートカットより前に打った文字は、まだ本文に入っていない。先に入れてから
        // 実行する(Ctrl+W で、打ったばかりの文字を確認なしに失わないように)。
        if defer {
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

/// Use the same focus policy for both original and remapped shortcuts.
fn shortcut_allowed(key: &KeyboardShortcut, id: &str, in_other_field: bool, in_terminal: bool) -> bool {
    // Shell interrupt, literal input, and terminal copy/paste must take priority
    // over remapped application commands while the macOS terminal has focus.
    #[cfg(target_os = "macos")]
    if in_terminal && key.modifiers.ctrl && !key.modifiers.command
        && matches!(key.logical_key, Key::C | Key::X | Key::V)
    {
        return false;
    }

    // Keep physical Control+Tab and the shifted suggestion chord away from terminal input.
    #[cfg(target_os = "macos")]
    if in_terminal && (id == "editor.triggerSuggest" || (key.logical_key == Key::Tab && key.modifiers.ctrl)) {
        return false;
    }

    const TO_EDITOR: &[&str] =
        &["markdown.preview", "editor.showHover", "editor.previousProblem", "git.previousChange"];
    (!in_other_field || !EDITOR_KEY_COMMANDS.contains(&id))
        && (!in_terminal || id == "view.toggleTerminal" || (key.modifiers.shift && !TO_EDITOR.contains(&id)))
}

/// egui intentionally lets Command patterns match Control+Command. On macOS they are
/// independently assignable, so require both parts to match before applying egui's Shift/Alt policy.
fn mac_command_control_match(pressed: Modifiers, binding: Modifiers) -> bool {
    !cfg!(target_os = "macos") || (pressed.command == binding.command && pressed.ctrl == binding.ctrl)
}

/// Resolve each press in event order. Exact user bindings win; among defaults prefer the
/// most specific modifier pattern, preserving registration order on ties.
fn take_shortcut<'a>(
    input: &mut egui::InputState,
    custom: impl Iterator<Item = (KeyboardShortcut, &'a str)> + Clone,
    defaults: impl Iterator<Item = (KeyboardShortcut, &'a str)> + Clone,
    retired: impl Fn(KeyboardShortcut) -> bool,
) -> Option<(String, bool)> {
    let mut chosen = None;
    let mut consumed = Vec::new();
    for (at, event) in input.events.iter().enumerate() {
        let egui::Event::Key { key, modifiers, pressed: true, .. } = event else { continue };
        let incoming = KeyboardShortcut::new(*modifiers, *key);
        if crate::shortcuts::native_hide(incoming) || crate::shortcuts::native_app_switch(incoming)
            || crate::shortcuts::native_window_key(incoming) { continue; }
        let following = &input.events[at + 1..];
        if crate::shortcuts::text_producing_chord(*modifiers, following) {
            continue;
        }
        let same_key = |k: &KeyboardShortcut| k.logical_key == *key && mac_command_control_match(*modifiers, k.modifiers);
        let binding = custom.clone().find(|(k, _)| same_key(k) && modifiers.matches_exact(k.modifiers))
            .or_else(|| {
                // Do not reinterpret a removed Ctrl+Shift+S as Ctrl+S. Leave the event
                // untouched so native controls can still perform their own editing actions.
                if retired(incoming) {
                    return None;
                }
                defaults.clone()
                    .filter(|(k, _)| same_key(k) && if cfg!(target_os = "macos") && matches!(*key, Key::Tab | Key::Space) {
                        modifiers.matches_exact(k.modifiers)
                    } else {
                        modifiers.matches_logically(k.modifiers)
                    })
                    .min_by_key(|(k, _)| std::cmp::Reverse(u8::from(k.modifiers.shift) + u8::from(k.modifiers.alt)))
            });
        let Some((binding, id)) = binding else { continue };
        let (first_id, _) = chosen.get_or_insert_with(|| (id, input.events[..at].iter().any(is_typing)));
        if *first_id == id {
            consumed.push(at);
            if binding.modifiers.alt && matches!(following.first(), Some(egui::Event::Text(_))) {
                consumed.push(at + 1);
            }
        }
    }
    let (id, defer) = chosen?;
    let mut consumed = consumed.into_iter().peekable();
    let mut index = 0;
    input.events.retain(|_| {
        let remove = consumed.next_if_eq(&index).is_some();
        index += 1;
        !remove
    });
    Some((id.to_owned(), defer))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::parse_shortcut;
    use crate::app::tests::{CTRL, key_event};

    #[test]
    fn retired_chords_cannot_fall_through_or_consume_native_input() {
        for (retired, base, logical) in [("Ctrl+Shift+S", "Ctrl+S", Key::S), ("Shift+F8", "F8", Key::F8)] {
            let retired = parse_shortcut(retired).unwrap();
            let defaults = [(parse_shortcut(base).unwrap(), "base")];
            let blocked = |key: KeyboardShortcut| {
                key.logical_key == retired.logical_key && key.modifiers.matches_exact(retired.modifiers)
            };
            let mut input = egui::InputState::default();
            input.events.push(key_event(logical, retired.modifiers));
            assert_eq!(take_shortcut(&mut input, std::iter::empty(), defaults.into_iter(), blocked), None);
            assert_eq!(input.events.len(), 1);
            let custom = [(retired, "explicit")];
            assert_eq!(take_shortcut(&mut input, custom.into_iter(), defaults.into_iter(), blocked),
                Some(("explicit".into(), false)));
        }
    }

    #[test]
    fn altgr_text_and_ime_cannot_trigger_loose_default_or_plugin_keybindings() {
        let modifiers = CTRL | Modifiers::ALT;
        let defaults = [(parse_shortcut("Ctrl+O").unwrap(), "open")];
        let custom = [(parse_shortcut("Ctrl+Alt+O").unwrap(), "custom")];
        for text in [egui::Event::Text("x".into()), egui::Event::Ime(egui::ImeEvent::Commit("x".into()))] {
            let mut input = egui::InputState::default();
            input.events = vec![key_event(Key::O, modifiers), text];
            assert_eq!(take_shortcut(&mut input, custom.into_iter(), defaults.into_iter(), |_| false), None);
            assert_eq!(input.events.len(), 2);
            // A real second press still works, but must not remove the earlier key or its text.
            input.events.push(key_event(Key::O, modifiers));
            assert_eq!(take_shortcut(&mut input, custom.into_iter(), defaults.into_iter(), |_| false),
                Some(("custom".into(), true)));
            assert_eq!(input.events.len(), 2);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_terminal_control_input_wins_over_custom_application_bindings() {
        for text in ["Control+C", "Control+X", "Control+V", "Control+Shift+C", "Control+Shift+V"] {
            let key = parse_shortcut(text).unwrap();
            assert!(shortcut_allowed(&key, "view.toggleTerminal", false, false));
            assert!(!shortcut_allowed(&key, "view.toggleTerminal", false, true));
            assert!(!shortcut_allowed(&key, "workbench.commandPalette", false, true));
        }
        let toggle = parse_shortcut("Control+J").unwrap();
        assert!(shortcut_allowed(&toggle, "view.toggleTerminal", false, true));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_command_control_and_printable_option_do_not_steal_each_others_input() {
        let cmd = Modifiers::COMMAND | Modifiers::MAC_CMD;
        let bindings = [("Ctrl+K", "cmd"), ("Control+K", "control")]
            .map(|(text, id)| (parse_shortcut(text).unwrap(), id));
        for (mods, expect) in [(cmd, Some("cmd")), (Modifiers::CTRL, Some("control")), (cmd | Modifiers::CTRL, None)] {
            let mut input = egui::InputState::default();
            input.events.push(key_event(Key::K, mods));
            let result = take_shortcut(&mut input, bindings.into_iter(), bindings.into_iter(), |_| false);
            assert_eq!(result.as_ref().map(|(id, _)| id.as_str()), expect);
        }
        let wrap = [(parse_shortcut("Alt+Z").unwrap(), "wrap")];
        for text in [egui::Event::Text("Ω".into()),
            egui::Event::Ime(egui::ImeEvent::Preedit { text: "´".into(), active_range_chars: None })] {
            let mut input = egui::InputState::default();
            input.events = vec![key_event(Key::Z, Modifiers::ALT), text];
            assert_eq!(take_shortcut(&mut input, wrap.into_iter(), wrap.into_iter(), |_| false), None);
            assert_eq!(input.events.len(), 2);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_suggest_default_leaves_system_space_chords_and_terminal_alone() {
        let id = "editor.triggerSuggest";
        let key = crate::commands::BUILTIN_SHORTCUTS.iter().find(|(_, command)| *command == id).unwrap().0;
        assert!(shortcut_allowed(&key, id, false, false));
        assert!(!shortcut_allowed(&key, id, false, true));
        assert!(!shortcut_allowed(&key, id, true, false));
        let defaults = [(key, id)];
        let cmd = Modifiers::COMMAND | Modifiers::MAC_CMD;
        for modifiers in [cmd, Modifiers::CTRL, Modifiers::CTRL | Modifiers::SHIFT,
            cmd | Modifiers::SHIFT | Modifiers::ALT, cmd | Modifiers::CTRL | Modifiers::SHIFT] {
            let mut input = egui::InputState::default();
            input.events.push(key_event(Key::Space, modifiers));
            assert_eq!(take_shortcut(&mut input, std::iter::empty(), defaults.into_iter(), |_| false), None);
            assert_eq!(input.events.len(), 1);
        }
        let mut input = egui::InputState::default();
        input.events.push(key_event(Key::Space, cmd | Modifiers::SHIFT));
        assert_eq!(take_shortcut(&mut input, std::iter::empty(), defaults.into_iter(), |_| false), Some((id.into(), false)));
        assert!(input.events.is_empty());
        // If the user deliberately saved the old chord, it still works when macOS delivers it.
        input.events.push(key_event(Key::Space, cmd));
        let custom = [(parse_shortcut("Ctrl+Space").unwrap(), id)];
        assert_eq!(take_shortcut(&mut input, custom.into_iter(), std::iter::empty(), |_| false), Some((id.into(), false)));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_tab_cycle_does_not_intercept_terminal_or_system_application_switch() {
        for (id, chord) in [("view.nextTab", "Control+Tab"), ("view.previousTab", "Control+Shift+Tab")] {
            let key = parse_shortcut(chord).unwrap();
            assert!(shortcut_allowed(&key, id, false, false));
            assert!(!shortcut_allowed(&key, id, true, true));
            assert!(!shortcut_allowed(&key, "plugin.sample.command", true, true));
            assert!(shortcut_allowed(&parse_shortcut("Control+Shift+F10").unwrap(), id, true, true));
        }
        let keys = [("view.nextTab", "Ctrl+Tab"), ("view.previousTab", "Ctrl+Shift+Tab")]
            .map(|(id, chord)| (parse_shortcut(chord).unwrap(), id));
        for modifiers in [CTRL, CTRL | Modifiers::SHIFT] {
            let mut input = egui::InputState::default();
            input.events.push(key_event(Key::Tab, modifiers));
            assert_eq!(take_shortcut(&mut input, keys.into_iter(), keys.into_iter(), |_| false), None);
            assert_eq!(input.events.len(), 1);
        }
    }

    #[test]
    fn unrelated_shortcut_after_altgr_is_still_dispatched_without_consuming_text() {
        let mut input = egui::InputState::default();
        input.events = vec![
            key_event(Key::O, CTRL | Modifiers::ALT),
            egui::Event::Text("x".into()),
            key_event(Key::S, CTRL),
        ];
        let defaults = [("Ctrl+O", "open"), ("Ctrl+S", "save")].map(|(k, id)| (parse_shortcut(k).unwrap(), id));
        let custom = [(parse_shortcut("Ctrl+Alt+O").unwrap(), "custom")];
        assert_eq!(take_shortcut(&mut input, custom.into_iter(), defaults.into_iter(), |_| false),
            Some(("save".into(), true)));
        assert!(matches!(&input.events[..], [egui::Event::Key { key: Key::O, .. }, egui::Event::Text(s)] if s == "x"));
    }

    #[test]
    fn terminal_keeps_ordinary_input_but_allows_shifted_palette_binding_after_remap() {
        for key in ["Ctrl+Shift+P", "Ctrl+Shift+F10"] {
            assert!(shortcut_allowed(&parse_shortcut(key).unwrap(), "workbench.commandPalette", true, true));
        }
        assert!(!shortcut_allowed(&parse_shortcut("Ctrl+P").unwrap(), "workbench.commandPalette", true, true));
        assert!(!shortcut_allowed(&parse_shortcut("Shift+F8").unwrap(), "editor.previousProblem", true, true));
    }

    #[test]
    fn more_specific_shortcuts_win_and_ties_keep_registration_order() {
        let bindings = ["Ctrl+S", "Ctrl+Shift+S", "Ctrl+Alt+S"].map(|s| (parse_shortcut(s).unwrap(), s));
        let mut input = egui::InputState::default();
        for extra in [Modifiers::SHIFT, Modifiers::ALT, Modifiers::SHIFT | Modifiers::ALT] {
            input.events = vec![key_event(Key::S, CTRL | extra)];
            let (id, defer) = take_shortcut(&mut input, std::iter::empty(), bindings.into_iter(), |_| false).unwrap();
            assert_eq!(id, if extra.shift { "Ctrl+Shift+S" } else { "Ctrl+Alt+S" });
            assert!(!defer && input.events.is_empty());
        }
    }
}
