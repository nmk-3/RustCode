//! アプリの状態と、1 フレームの処理の流れ(担当: design エージェント)。
//!
//! 分担: 画面の部品は `crate::ui`、コマンドの振り分けは `dispatch`、タブと左右の分割は `groups`、
//! ファイルは `files`、編集コマンドは `editing`、git と言語サーバーへの橋渡しは `git_glue` / `lsp_glue`。
mod changelog;
mod dialogs;
mod dispatch;
mod editing;
mod file_picker;
#[cfg(windows)]
mod windows_shutdown;
mod files;
mod git_glue;
mod groups;
mod lsp_glue;
mod lsp_features;
mod plugins;
#[cfg(test)]
mod review_tests;
mod run;
mod trust;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod chrome_tests;
mod consent;
mod new_plugin;
mod shortcut_dialog;
#[cfg(test)]
mod plugin_tests;
#[cfg(test)]
mod security_tests;
mod plugin_ui;
#[cfg(test)]
mod plugin_ui_tests;
#[cfg(test)]
mod visual_audit;
#[cfg(test)]
mod visual_tests;
#[cfg(test)]
mod i18n_app_tests;

use crate::i18n::{t, tf};
use std::path::PathBuf;
use std::time::Instant;

#[cfg(any(target_os = "macos", test))]
mod mac_window;

use eframe::egui;

pub(crate) use dialogs::Dialog;
pub(crate) use files::FileState;
pub(crate) use git_glue::GitGlue;
pub(crate) use groups::{Group, TabContent};
pub(crate) use lsp_glue::{IntelRequests, LspGlue};
pub(crate) use new_plugin::NewPluginForm;
pub(crate) use run::{RunKind, runnable};

use crate::commands::AppAction;
use crate::document::Document;
use crate::explorer::Explorer;
use crate::git::GitState;
use crate::lsp::LanguageService;
use crate::palette::Palette;
use crate::plugin::{PluginEvent, PluginHost};
use crate::search::SearchPanel;
use crate::settings::{Settings, SettingsLoadStatus};
use crate::terminal::TerminalPanel;
use crate::theme::{self, Theme};
use crate::trust::Trust;
use crate::ui::{BottomTab, ChromeState, PendingInput, PluginDialogs, View};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MenuInputTarget {
    group: u64,
    tab: Option<u64>,
    document: Option<u64>,
    field: Option<egui::Id>,
}
pub(crate) struct SearchMenuTarget {
    destination: MenuInputTarget,
    workspace: Option<PathBuf>,
    text: String,
    selection: Option<egui::text::CCursorRange>,
}

pub(crate) enum InlineMenuOwner {
    Ordinary { destination: MenuInputTarget, origin: Option<egui::Id> },
    Search(SearchMenuTarget),
    Blocked,
}

#[derive(Default)]
pub(crate) struct InlineMenuFocus {
    pub(crate) buttons: Vec<egui::Id>,
    pub(crate) layers: Vec<egui::LayerId>,
}

impl InlineMenuFocus {
    fn allows(&self, ctx: &egui::Context, origin: Option<egui::Id>) -> bool {
        ctx.memory(|m| m.focused()).is_none_or(|id| Some(id) == origin
            || self.buttons.contains(&id)
            || ctx.read_response(id).is_some_and(|r| self.layers.contains(&r.layer_id)))
    }
}

pub(crate) struct InlineMenuSession {
    pub(crate) owner: InlineMenuOwner,
    pub(crate) focus: InlineMenuFocus,
}

struct InlineSearchEdit {
    target: SearchMenuTarget,
    command: crate::ui::search_menu_edit::Command,
    focus: InlineMenuFocus,
    ready: bool,
}

pub struct App {
    #[cfg(target_os = "linux")]
    picker_window: std::sync::Weak<winit::window::Window>,
    #[cfg(target_os = "macos")]
    native_quit: Option<objc2::rc::Retained<crate::macos_quit::QuitTarget>>,
    #[cfg(target_os = "macos")]
    finder_documents: Option<crate::macos_documents::Documents>,
    #[cfg(target_os = "macos")]
    control_click: crate::shortcuts::ControlClick,
    #[cfg(target_os = "macos")]
    mac_close: mac_window::Lifecycle,
    #[cfg(target_os = "macos")]
    pub(crate) native_menus: Option<crate::macos_menu::NativeMenus>,
    #[cfg(target_os = "macos")]
    menu_input_target: Option<MenuInputTarget>,
    #[cfg(target_os = "macos")]
    native_search_edit: Option<(MenuInputTarget, crate::ui::search_menu_edit::Command)>,
    inline_menu: Option<InlineMenuSession>,
    inline_search_edit: Option<InlineSearchEdit>,
    pub(crate) settings: Settings,
    settings_base: Settings,
    updates: crate::update::Updater,
    pub(crate) theme: Theme,
    pub(crate) docs: Vec<Document>,
    // New documents normally have increasing IDs; preserve first-match lookup if IDs ever wrap.
    doc_ids_sorted: bool,
    /// 左右のエディターグループ(1 つか 2 つ)。
    pub(crate) groups: Vec<Group>,
    /// 操作中のグループ。
    pub(crate) focused: usize,
    pub(crate) next_id: u64,
    pub(crate) untitled: usize,
    pub(crate) next_tab: u64,
    pub(crate) next_salt: u64,
    /// フックや言語サーバーを実行してよいフォルダー。
    pub(crate) trust: Trust,
    pub(crate) explorer: Explorer,
    pub(crate) search: SearchPanel,
    pub(crate) terminal: TerminalPanel,
    pub(crate) plugins: PluginHost,
    pub(crate) palette: Palette,
    pub(crate) git: GitState,
    pub(crate) lsp: LanguageService,
    pub(crate) sidebar: Option<View>,
    pub(crate) bottom_open: bool,
    pub(crate) bottom_tab: BottomTab,
    pub(crate) chrome: ChromeState,
    pub(crate) dialog: Option<Dialog>,
    /// 今のダイアログをもう描いたか。
    pub(crate) dialog_shown: bool,
    pub(crate) toasts: Vec<(std::sync::Arc<crate::ui::Notification>, Instant)>,
    file_manager_errors_tx: std::sync::mpsc::SyncSender<std::io::Error>,
    file_manager_errors_rx: std::sync::mpsc::Receiver<std::io::Error>,
    /// プラグインの操作を適用している入れ子の段数と、連鎖を打ち切る時刻。
    pub(crate) plugin_depth: u8,
    /// プラグインの `open_file` で新しく開いたタブ。権限(`workspace.write`)なしでは、プラグインは本文を書き換えられない
    /// (自動保存や、利用者の保存で、ディスクのファイルが変わってしまうため)。
    pub(crate) plugin_opened: std::collections::BTreeSet<u64>,
    /// プラグインの依頼でファイルを開いている最中。
    pub(crate) plugin_opening: bool,
    pub(crate) chain_deadline: Instant,
    /// パレットかダイアログの表示中は Some。中身は出す前にフォーカスがあった欄。
    pub(crate) overlay: Option<Option<egui::Id>>,
    pub(crate) quit_confirmed: bool,
    // A logic-only pass leaves raw input queued for the next visible pass.
    #[cfg(not(target_os = "macos"))]
    close_input_pending: bool,
    #[cfg(not(target_os = "macos"))]
    close_after_input: bool,
    pub(crate) was_focused: bool,
    /// Change イベントを最後に送った状態と時刻。
    pub(crate) change_seen: (u64, u64, usize, usize),
    change_expected: Option<(u64, u64, usize, usize)>,
    pub(crate) change_sent: Instant,
    pub(crate) files: FileState,
    pub(crate) image_previews: crate::image_preview::ImagePreviews,
    pub(crate) git_glue: GitGlue,
    pub(crate) lsp_glue: LspGlue,
    /// テーマの一覧で試している間は true。
    pub(crate) previewing_theme: bool,
    /// 表示したファイル(新しい順)。ファイルへ移動の一覧の先頭に出す。
    pub(crate) recent_files: Vec<String>,
    /// 設定画面で変えた内容を、ドラッグが終わってから保存する。
    pub(crate) settings_unsaved: bool,
    /// 設定ファイルの場所(テストでは差し替える)。
    pub(crate) settings_file: PathBuf,
    /// 設定ファイルをエディターで保存した(次の描画で読み直す)。
    pub(crate) settings_edited: bool,
    /// 設定ファイルに誤りがある。直るまで、上書きしない。
    pub(crate) settings_broken: bool,
    /// A startup scan skipped for unavailable settings must run after repair.
    /// An already-loaded, known configuration need not restart for identical settings.
    plugins_load_deferred: bool,
    /// An explicit Reload waits through the bounded scan lease retry.
    plugins_reload_requested: bool,
    /// 先に打った文字を本文へ入れてから実行するコマンド。
    pub(crate) deferred_command: Option<String>,
    /// ウィンドウに最後に設定したタイトル。
    window_title: String,
    /// 直前のフレームで、ターミナルがキー入力を受けていた。
    terminal_had_focus: bool,
    /// プラグインがクリップボードに入れる文字列。
    pub(crate) plugin_clipboard: Option<String>,
    /// プラグインがディスクを変えた。
    pub(crate) plugin_files_changed: bool,
    /// 保存のイベントを出さずに保存している。
    pub(crate) quiet_save: bool,
    /// ActiveEditor イベントを最後に送ったドキュメント。
    pub(crate) plugin_active_doc: Option<u64>,
    /// 閉じたドキュメントのパス(Close イベントをまだ送っていない)。
    pub(crate) plugin_closed: Vec<Option<PathBuf>>,
    /// 画面に出しているプラグインのダイアログ。
    pub(crate) plugin_dialogs: PluginDialogs,
    /// 設定画面で入力中の、まだプラグインに渡していない値。
    pub(crate) plugin_setting_drafts: Vec<plugin_ui::SettingDraft>,
}

impl App {
    #[cfg(any(target_os = "macos", test))]
    fn request_native_menu_close(&mut self, ctx: &egui::Context) {
        if !self.modal_open(ctx) && !self.explorer.delete_dialog_open() && !self.is_composing() {
            #[cfg(target_os = "macos")]
            if self.can_park() {
                self.mac_close.request(mac_window::Intent::Quit);
                self.surface_for_close(ctx);
                return;
            }
            // No native window target (including headless tests): use the ordinary close path.
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn with_native_targets(
        mut self,
        quit: objc2::rc::Retained<crate::macos_quit::QuitTarget>,
        documents: crate::macos_documents::Documents,
    ) -> Self {
        self.native_quit = Some(quit);
        self.finder_documents = Some(documents);
        self
    }

    fn closing_window_only(&self) -> bool {
        #[cfg(target_os = "macos")]
        { self.mac_close.prompt == Some(mac_window::Intent::Window) }
        #[cfg(not(target_os = "macos"))]
        { false }
    }

    fn confirm_close(&mut self, ctx: &egui::Context) {
        #[cfg(target_os = "macos")]
        if self.closing_window_only() {
            self.mac_close.park_approved = true;
            return;
        }
        self.quit_confirmed = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn cancel_and_surface_close(ctx: &egui::Context) {
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        let (minimized, focused) = ctx.input(|i| (i.viewport().minimized == Some(true), i.raw.focused));
        if minimized { ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false)); }
        // A dirty window may be occluded rather than minimized, or be on another workspace.
        // Focus is a best-effort request (some Wayland compositors may refuse it).
        if minimized || !focused || cfg!(target_os = "macos") { ctx.send_viewport_cmd(egui::ViewportCommand::Focus); }
        ctx.request_repaint();
    }

    /// Do not replace an outstanding decision or an unfinished IME composition.
    fn close_blocked(&self, ctx: &egui::Context) -> bool {
        // The command palette is not a decision dialog; opening Quit can close it as before.
        self.dialog.is_some() || self.git.dialog_open() || self.plugins.has_dialog()
            || self.explorer.delete_dialog_open() || ctx.memory(|m| m.top_modal_layer().is_some())
            || self.is_composing()
    }

    /// Retain dirty buffers and any existing decision instead of replacing it with Quit.
    /// The non-native path also runs during eframe logic-only passes.
    fn protect_window_close(&mut self, ctx: &egui::Context) -> bool {
        if self.quit_confirmed { return false; }
        let blocked = self.close_blocked(ctx);
        if !blocked { self.preserve_unavailable_docs(); }
        let dirty = (0..self.docs.len()).any(|i| self.changed_after_save(i));
        if !blocked && !dirty { return false; }
        Self::cancel_and_surface_close(ctx);
        if !blocked && dirty { self.dialog = Some(Dialog::Quit); }
        true
    }

    fn guard_dirty_window_close(&mut self, ctx: &egui::Context) -> bool {
        ctx.input(|i| i.viewport().close_requested()) && self.protect_window_close(ctx)
    }

    #[cfg(not(target_os = "macos"))]
    fn window_close_logic(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.viewport().close_requested()) || self.quit_confirmed { return; }
        if !self.close_blocked(ctx) && (self.close_input_pending || self.close_after_input) {
            // Even an already-dirty document can have one last edit or undo queued.
            // Opening Quit before the visible UI consumes it would steal editor focus.
            // Keep a canceled native Close pending through repeated logic-only passes.
            self.close_after_input = true;
            Self::cancel_and_surface_close(ctx);
        } else if self.protect_window_close(ctx) {
            self.close_after_input = false;
        }
    }

    pub fn new(cc: &eframe::CreationContext<'_>, initial: Option<PathBuf>, restore_workspace: bool) -> Self {
        let ctx = &cc.egui_ctx;
        theme::install_fonts(ctx);
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let (settings, broken) = Settings::load(cc.winit_window().and_then(|window| window.theme()));
        let mut app = Self::with_settings(settings);
        #[cfg(target_os = "linux")]
        { app.remember_picker_window(cc.winit_window()); }
        app.updates = crate::update::Updater::new();
        app.note_broken_settings(broken);
        app.start_plugins(ctx);
        app.apply_theme(ctx);
        #[cfg(target_os = "macos")]
        { app.native_menus = crate::macos_menu::NativeMenus::install(cc); }
        app.emit(PluginEvent::Startup);
        match initial.map(|p| std::path::absolute(&p).unwrap_or(p)) {
            Some(p) if p.is_dir() => app.open_folder(p),
            Some(p) => {
                app.open_file(&p);
            }
            None if restore_workspace => {
                if let Some(folder) = app.settings.last_folder.clone().filter(|p| p.is_dir()) {
                    app.open_folder(folder);
                }
            }
            None => {}
        }
        app
    }

    /// 読めない設定ファイルは、直して保存するまで上書きしない(起動直後にフォルダーを開くだけでも保存が走る)。
    fn note_broken_settings(&mut self, status: SettingsLoadStatus) {
        self.settings_broken = status.is_broken();
        match status {
            SettingsLoadStatus::Malformed(Some(backup)) => {
                self.notify(tf("Cannot read settings. The original was kept at {path}", &[("path", &backup.display())]));
            }
            SettingsLoadStatus::Malformed(None) => {
                self.notify(t("settings.json has a syntax error. Settings will not be rewritten until you fix and save it."));
            }
            SettingsLoadStatus::Unavailable(error) => {
                self.notify(tf("Cannot open {path}: {error}", &[("path", &self.settings_file.display()), ("error", &error)]));
            }
            _ => {}
        }
    }

    /// ディスクに触れずに組み立てる。
    fn with_settings(settings: Settings) -> Self {
        crate::i18n::set_language(&settings.language);
        let trust = Trust::default();
        let mut git = GitState::default();
        git.set_trust(trust.clone());
        let mut lsp = LanguageService::default();
        lsp.set_trust(trust.clone());
        let (file_manager_errors_tx, file_manager_errors_rx) = std::sync::mpsc::sync_channel(8);
        Self {
            #[cfg(target_os = "linux")]
            picker_window: Default::default(),
            #[cfg(target_os = "macos")]
            native_quit: None,
            #[cfg(target_os = "macos")]
            finder_documents: None,
            #[cfg(target_os = "macos")]
            control_click: Default::default(),
            #[cfg(target_os = "macos")]
            mac_close: Default::default(),
            #[cfg(target_os = "macos")]
            native_menus: None,
            #[cfg(target_os = "macos")]
            menu_input_target: None,
            #[cfg(target_os = "macos")]
            native_search_edit: None,
            inline_menu: None,
            inline_search_edit: None,
            settings_base: settings.clone(),
            settings,
            updates: crate::update::Updater::default(),
            theme: Theme::dark_modern(),
            docs: Vec::new(),
            doc_ids_sorted: true,
            groups: vec![Group::new(0)],
            focused: 0,
            next_id: 1,
            untitled: 0,
            next_tab: 1,
            next_salt: 1,
            trust,
            explorer: Explorer::default(),
            search: SearchPanel::default(),
            terminal: TerminalPanel::default(),
            plugins: PluginHost::default(),
            palette: Palette::default(),
            git,
            lsp,
            sidebar: Some(View::Explorer),
            bottom_open: false,
            bottom_tab: BottomTab::Terminal,
            chrome: ChromeState::default(),
            dialog: None,
            dialog_shown: false,
            toasts: Vec::new(),
            file_manager_errors_tx,
            file_manager_errors_rx,
            plugin_depth: 0,
            plugin_opened: Default::default(),
            plugin_opening: false,
            chain_deadline: Instant::now(),
            overlay: None,
            quit_confirmed: false,
            #[cfg(not(target_os = "macos"))]
            close_input_pending: false,
            #[cfg(not(target_os = "macos"))]
            close_after_input: false,
            was_focused: true,
            change_seen: (0, 0, 0, 0),
            change_expected: None,
            change_sent: Instant::now(),
            files: FileState::default(),
            image_previews: Default::default(),
            git_glue: GitGlue::default(),
            lsp_glue: LspGlue::default(),
            previewing_theme: false,
            recent_files: Vec::new(),
            settings_unsaved: false,
            settings_file: Settings::path(),
            settings_edited: false,
            settings_broken: false,
            plugins_load_deferred: false,
            plugins_reload_requested: false,
            deferred_command: None,
            window_title: String::new(),
            terminal_had_focus: false,
            plugin_clipboard: None,
            plugin_files_changed: false,
            quiet_save: false,
            plugin_active_doc: None,
            plugin_closed: Vec::new(),
            plugin_dialogs: PluginDialogs::default(),
            plugin_setting_drafts: Vec::new(),
        }
    }

    fn toggle_setting(&mut self, setting: fn(&mut Settings) -> &mut bool) {
        let value = setting(&mut self.settings);
        *value = !*value;
        self.save_settings();
    }

    pub(crate) fn save_settings(&mut self) {
        self.try_save_settings();
    }

    fn try_save_settings(&mut self) -> bool {
        // テストは利用者の設定ファイルを書き換えない。誤りのあるファイルは、直している途中なので残す。
        if self.settings_broken {
            return false;
        }
        if cfg!(test) {
            return true;
        }
        let result = self.settings.save_delta(&self.settings_base, &self.settings_file);
        if result.is_ok() {
            self.settings_base = self.settings.clone();
        }
        if let Err(e) = &result {
            self.notify(tf("Cannot save settings: {error}", &[("error", e)]));
        }
        // 開いている settings.json にも反映する(古い内容を保存し直さないように)。
        self.docs
            .iter_mut()
            .filter(|d| d.path.as_deref().is_some_and(|p| files::same_file(p, &self.settings_file)))
            .for_each(|d| {
                d.reload_if_clean();
            });
        result.is_ok()
    }

    fn notify_plugin_settings_repair(&mut self) {
        let reason = tf("Cannot save settings: {error}", &[("error", &self.settings_file.display())]);
        self.notify(format!("{} · {} · {}", reason, t("Preferences: Open settings.json"), t("Plugins: Reload")));
    }

    /// Do not change the live plugin configuration unless the settings update
    /// was successfully persisted. This also covers write failures after a
    /// normal startup, without changing the permission or owner checks.
    fn change_plugin_enabled_with(&mut self, id: &str, enabled: bool, persist: impl FnOnce(&mut Self) -> bool) -> bool {
        if self.settings_broken {
            self.notify_plugin_settings_repair();
            return false;
        }
        let previous = self.settings.disabled_plugins.clone();
        if enabled {
            self.settings.disabled_plugins.remove(id);
        } else {
            self.settings.disabled_plugins.insert(id.to_owned());
        }
        if persist(self) { return true; }
        self.settings.disabled_plugins = previous;
        // The last known runtime configuration stays intact. Require a
        // verified settings reload before another enable/disable attempt.
        self.settings_broken = true;
        self.notify_plugin_settings_repair();
        false
    }

    /// Apply a verified settings snapshot. A skipped startup scan must run
    /// after repair; an already loaded matching configuration can stay intact.
    fn accept_loaded_settings(&mut self, settings: Settings) -> bool {
        let plugins_changed = std::mem::take(&mut self.plugins_load_deferred)
            || settings.disabled_plugins != self.settings.disabled_plugins;
        self.settings_base = settings.clone();
        self.settings = settings;
        self.settings_broken = false;
        plugins_changed
    }

    /// エディターで保存した settings.json を反映する。
    fn settings_frame(&mut self, ctx: &egui::Context) -> bool {
        if !std::mem::take(&mut self.settings_edited) {
            return false;
        }
        let mut reloaded = false;
        match Settings::read_result_with_default(&self.settings_file, self.settings.default_theme) {
            Ok(settings) => {
                let recovered = self.settings_broken;
                let plugins_changed = self.accept_loaded_settings(settings);
                self.sync_shortcut_reservations();
                self.apply_theme(ctx);
                if plugins_changed {
                    self.reload_plugins(ctx);
                    reloaded = true;
                }
                if recovered && !cfg!(test) {
                    self.plugins.start_official_updates();
                }
                self.notify(t("Settings applied"));
            }
            Err(error) => {
                let status = if error.kind() == std::io::ErrorKind::InvalidData {
                    SettingsLoadStatus::Malformed(None)
                } else {
                    SettingsLoadStatus::Unavailable(error)
                };
                self.note_broken_settings(status);
            }
        }
        ctx.request_repaint();
        reloaded
    }

    /// 設定のファイルを開く。まだなければ、今の内容で作る。
    pub(crate) fn open_settings_file(&mut self) {
        if !self.settings_file.is_file() {
            self.save_settings();
        }
        let path = self.settings_file.clone();
        self.open_file(&path);
    }

    /// 設定画面で値が変わった。すぐに反映し、保存は操作が終わってから。
    pub(crate) fn chrome_settings_changed(&mut self, ctx: &egui::Context) {
        self.apply_theme(ctx);
        self.settings_unsaved = true;
        ctx.request_repaint();
    }

    pub(crate) fn native_search_field(&self, ctx: &egui::Context) -> Option<egui::Id> {
        let sidebar_id = crate::search::query_id();
        if !self.chrome.zen && self.sidebar == Some(View::Search) {
            if ctx.memory(|m| m.has_focus(sidebar_id)) { return Some(sidebar_id); }
            let replace_id = crate::search::replacement_id();
            if self.search.replacement_text().is_some() && ctx.memory(|m| m.has_focus(replace_id)) {
                return Some(replace_id);
            }
        }
        if self.panel_covers_editor() { return None; }
        let document = self.docs[self.active_text_doc()?].id;
        self.group().editor.focused_find_field(ctx, document)
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn queue_native_search_edit(&mut self, ctx: &egui::Context, command: crate::ui::search_menu_edit::Command) {
        if Self::quiet_native_search_input(ctx) && self.native_search_field(ctx).is_some() {
            self.native_search_edit = Some((self.menu_input_destination(ctx), command));
            ctx.request_repaint();
        }
    }

    fn quiet_native_search_input(ctx: &egui::Context) -> bool {
        // Reject competing input in both the menu-click and the delivery pass, even
        // if another handler already consumed it. Passive movement/release is safe.
        ctx.input(|i| i.focused && !i.viewport().close_requested() && !i.pointer.any_down()
            && i.raw.dropped_files.is_empty()
            && i.raw.events.iter().all(|e| matches!(e,
                egui::Event::PointerMoved(_) | egui::Event::PointerGone | egui::Event::MouseMoved(_)
                | egui::Event::WindowFocused(true) | egui::Event::Key { pressed: false, .. }
                // ペンや指が浮いて動くだけでも届く(押した操作は PointerButton で別に断る)。
                | egui::Event::Touch { .. }
                | egui::Event::PointerButton { pressed: false, .. })))
    }

    #[cfg(target_os = "macos")]
    fn prepare_native_search_edit(&mut self, ctx: &egui::Context) -> Option<egui::Id> {
        let (target, command) = self.native_search_edit.take()?;
        let id = self.native_search_field(ctx)?;
        if !Self::quiet_native_search_input(ctx) || target.field != Some(id) || target != self.menu_input_destination(ctx)
            || self.modal_open(ctx) || self.explorer.delete_dialog_open() || self.is_composing()
            || self.terminal.has_focus() || self.quit_confirmed || self.mac_close.parked
            || self.mac_close.requested.is_some() || self.mac_close.prompt.is_some()
            || self.chrome.pending_input.is_some()
            || self.native_menus.as_ref().is_some_and(|m| !m.root_is_interactive())
        { return None; }
        crate::ui::search_menu_edit::stage(ctx, id, command);
        Some(id)
    }

    pub(crate) fn menu_input_destination(&self, ctx: &egui::Context) -> MenuInputTarget {
        let document = self.active_text_doc().map(|i| self.docs[i].id);
        let field = if document.is_none() { ctx.memory(|m| m.focused()) } else { None };
        let field = self.native_search_field(ctx).or(field);
        MenuInputTarget {
            group: self.group().salt,
            tab: self.group().active_tab().map(|tab| tab.key),
            document,
            field,
        }
    }
    fn search_menu_field_text(&self, field: egui::Id) -> Option<&str> {
        if field == crate::search::query_id() {
            return (!self.chrome.zen && self.sidebar == Some(View::Search)).then(|| self.search.query_text());
        }
        if field == crate::search::replacement_id() {
            return (!self.chrome.zen && self.sidebar == Some(View::Search)).then(|| self.search.replacement_text()).flatten();
        }
        if self.panel_covers_editor() { return None; }
        self.group().editor.find_field_text(self.docs[self.active_text_doc()?].id, field)
    }

    fn can_edit_search_menu(&self, ctx: &egui::Context, field: egui::Id) -> bool {
        !self.modal_open(ctx) && !self.explorer.delete_dialog_open() && !self.quit_confirmed
            && !self.is_composing() && !self.terminal.has_focus()
            && !crate::ui::search_menu_edit::composing(ctx, field)
            && self.chrome.pending_input.is_none()
            && ctx.input(|i| i.focused && !i.viewport().close_requested())
    }

    fn search_menu_target_valid(&self, ctx: &egui::Context, target: &SearchMenuTarget) -> bool {
        let Some(field) = target.destination.field else { return false };
        let mut destination = self.menu_input_destination(ctx);
        // A menu can take focus without changing the document/field it was opened for.
        destination.field = Some(field);
        destination == target.destination && target.workspace.as_deref() == self.explorer.root()
            && self.search_menu_field_text(field) == Some(target.text.as_str())
            && self.can_edit_search_menu(ctx, field)
    }

    fn inline_menu_input_safe(ctx: &egui::Context) -> bool {
        ctx.input(|i| {
            let mut pressed = 0;
            let mut released = 0;
            let mut click_pos: Option<egui::Pos2> = None;
            i.focused && !i.viewport().close_requested() && i.raw.dropped_files.is_empty()
                && i.raw.events.iter().all(|event| match event {
                    egui::Event::PointerMoved(_) | egui::Event::PointerGone | egui::Event::MouseMoved(_)
                    | egui::Event::MouseWheel { .. } | egui::Event::WindowFocused(true)
                    // タッチ画面では、下のマウス代わりのイベントと一緒に届く。
                    | egui::Event::Touch { .. }
                    | egui::Event::Key { pressed: false, .. } => true,
                    egui::Event::PointerButton { button: egui::PointerButton::Primary, pos, pressed: down, .. } => {
                        // Only one mouse click per pass; another click could change the target.
                        if *down { pressed += 1; } else { released += 1; }
                        let same = click_pos.is_none_or(|p| p.distance(*pos) <= 6.0);
                        click_pos = Some(*pos);
                        pressed <= 1 && released <= 1 && same
                    }
                    _ => false,
                })
        })
    }

    fn inline_body_menu_valid(&self, ctx: &egui::Context, destination: MenuInputTarget,
        origin: Option<egui::Id>, focus: &InlineMenuFocus) -> bool {
        let mut current = self.menu_input_destination(ctx);
        current.field = destination.field;
        current == destination && self.active_text_doc().is_some() && !self.modal_open(ctx)
            && !self.explorer.delete_dialog_open() && !self.terminal.has_focus()
            && self.native_search_field(ctx).is_none() && focus.allows(ctx, origin)
    }

    pub(crate) fn begin_inline_menu(&mut self, ctx: &egui::Context, bar: egui::Rect) -> InlineMenuSession {
        use InlineMenuOwner::*;
        if let Some(mut session) = self.inline_menu.take() {
            let valid = match &session.owner {
                Search(target) => self.search_menu_target_valid(ctx, target)
                    && Self::inline_menu_input_safe(ctx)
                    && session.focus.allows(ctx, target.destination.field),
                Ordinary { destination, origin } => self.inline_body_menu_valid(ctx, *destination, *origin, &session.focus),
                Blocked => false,
            };
            if !valid { session.owner = Blocked; }
            return session;
        }
        // Capture before the title bar consumes the initial press (not the later menu item release).
        // No query/selection copy in ordinary idle frames.
        let opening_press = ctx.input(|i| i.raw.events.iter().any(|event| matches!(event,
            egui::Event::PointerButton { button: egui::PointerButton::Primary, pos, .. } if bar.contains(*pos))));
        let owner = if let Some(field) = self.native_search_field(ctx) {
            if opening_press && Self::inline_menu_input_safe(ctx) && self.can_edit_search_menu(ctx, field)
                && let Some(text) = self.search_menu_field_text(field)
                && text.len() <= 16 * 1024 * 1024
                && let Some(state) = egui::text_edit::TextEditState::load(ctx, field)
            {
                Search(SearchMenuTarget { destination: self.menu_input_destination(ctx),
                    workspace: self.explorer.root().map(PathBuf::from), text: text.to_owned(),
                    selection: state.cursor.char_range() })
            } else { Blocked }
        } else if self.terminal.has_focus() || self.typing_elsewhere(ctx) || self.active_text_doc().is_none() {
            // Unknown/unsupported inputs are not an instruction to edit a background document.
            // Keyboard and explicit editor-context commands retain their own existing dispatch.
            Blocked
        } else {
            Ordinary { destination: self.menu_input_destination(ctx), origin: ctx.memory(|m| m.focused()) }
        };
        InlineMenuSession { owner, focus: InlineMenuFocus::default() }
    }

    pub(crate) fn inline_menu_command_enabled(owner: &InlineMenuOwner, id: &str, otherwise: bool) -> bool {
        let Some(command) = crate::ui::search_menu_edit::Command::from_id(id) else { return otherwise };
        match owner {
            InlineMenuOwner::Search(target) => !command.needs_selection() || target.selection.is_some_and(|r| !r.is_empty()),
            InlineMenuOwner::Blocked => false,
            InlineMenuOwner::Ordinary { .. } => otherwise,
        }
    }

    pub(crate) fn finish_inline_menu(&mut self, ctx: &egui::Context, mut session: InlineMenuSession,
        focus: InlineMenuFocus, still_open: bool, actions: &mut Vec<AppAction>, start: usize) {
        use crate::ui::search_menu_edit::Command;
        // Accept focus in either the previous menu layer or the layer drawn in this pass.
        session.focus.buttons.extend(focus.buttons.iter().copied());
        session.focus.layers.extend(focus.layers.iter().copied());
        let valid = match &session.owner {
            InlineMenuOwner::Search(target) => self.search_menu_target_valid(ctx, target)
                && Self::inline_menu_input_safe(ctx)
                && session.focus.allows(ctx, target.destination.field),
            InlineMenuOwner::Ordinary { destination, origin } => self.inline_body_menu_valid(ctx, *destination, *origin, &session.focus),
            InlineMenuOwner::Blocked => false,
        };
        if !valid { session.owner = InlineMenuOwner::Blocked; }
        let mut search_command = None;
        let tail = actions.split_off(start);
        for action in tail {
            if let AppAction::RunCommand(id) = &action
                && let Some(command) = Command::from_id(id)
                && !matches!(session.owner, InlineMenuOwner::Ordinary { .. })
            {
                // Deliberately consume invalid/stale search edits: never fall through to the document.
                if Self::inline_menu_command_enabled(&session.owner, id, false) {
                    search_command = Some(command);
                }
            } else { actions.push(action); }
        }
        match (search_command, session.owner) {
            (Some(command), InlineMenuOwner::Search(target)) => {
                self.inline_search_edit = Some(InlineSearchEdit { target, command, focus: session.focus, ready: false });
            }
            (_, owner) if still_open => {
                // Save only the current menu IDs, not a growing history of menu widgets.
                self.inline_menu = Some(InlineMenuSession { owner, focus });
            }
            _ => {}
        }
    }

    fn finish_inline_search_selection(&mut self, ctx: &egui::Context, no_other_actions: bool) {
        let Some(mut edit) = self.inline_search_edit.take() else { return };
        let Some(field) = edit.target.destination.field else { return };
        if edit.ready || !no_other_actions || !Self::inline_menu_input_safe(ctx)
            || !self.search_menu_target_valid(ctx, &edit.target) || !edit.focus.allows(ctx, Some(field)) { return; }
        // A menu click may have dismissed TextEdit's selection. Restore exactly the captured
        // cursor only after validating the text and document; never read from a different field.
        let Some(mut state) = egui::text_edit::TextEditState::load(ctx, field) else { return };
        state.cursor.set_char_range(edit.target.selection);
        state.store(ctx, field);
        ctx.memory_mut(|m| m.request_focus(field));
        edit.ready = true;
        self.inline_search_edit = Some(edit);
        ctx.request_repaint();
    }

    fn prepare_inline_search_edit(&mut self, ctx: &egui::Context) -> Option<egui::Id> {
        self.prepare_inline_search_edit_with(ctx, crate::ui::search_menu_edit::Command::event)
    }

    fn prepare_inline_search_edit_with(&mut self, ctx: &egui::Context,
        event: impl FnOnce(crate::ui::search_menu_edit::Command) -> Result<Option<egui::Event>, String>) -> Option<egui::Id> {
        let edit = self.inline_search_edit.take()?;
        let field = edit.target.destination.field?;
        if !edit.ready || !Self::quiet_native_search_input(ctx) || !self.search_menu_target_valid(ctx, &edit.target)
            || self.native_search_field(ctx) != Some(field) || !edit.command.available(ctx, field) { return None; }
        let state = egui::text_edit::TextEditState::load(ctx, field)?;
        if state.cursor.char_range() != edit.target.selection { return None; }
        match event(edit.command) {
            Ok(Some(event)) if Self::quiet_native_search_input(ctx)
                && self.search_menu_target_valid(ctx, &edit.target)
                && self.native_search_field(ctx) == Some(field)
                && egui::text_edit::TextEditState::load(ctx, field).is_some_and(|s| s.cursor.char_range() == edit.target.selection) => {
                    crate::ui::search_menu_edit::stage_event(ctx, field, event); Some(field)
                }
            Ok(Some(_)) => None,
            Ok(None) => None,
            Err(error) => { self.notify(error); None }
        }
    }

    /// メニューの編集操作を、本文にフォーカスが移ってから送る。
    fn send_pending_input(&mut self, ctx: &egui::Context) {
        let Some((input, wait)) = self.chrome.pending_input.take() else { return };
        #[cfg(target_os = "macos")]
        {
            // Never redirect delayed menu edits to a different tab or input field.
            let destination = self.menu_input_destination(ctx);
            let invalid = self.menu_input_target != Some(destination)
                || self.modal_open(ctx)
                || self.explorer.delete_dialog_open()
                || self.is_composing()
                || self.terminal.has_focus()
                || self.mac_close.parked
                || self.mac_close.requested.is_some()
                || ctx.input(|i| !i.focused || i.viewport().close_requested()
                    || i.events.iter().any(|event| matches!(event, egui::Event::WindowFocused(false))))
                // A native sheet, app switch or marked text can intervene after the
                // menu click. Never inject clipboard or edit events across that boundary.
                || self.native_menus.as_ref().is_some_and(|menus| !menus.root_is_interactive())
                || (wait == 0 && destination.document.is_some() && !self.group().editor.has_focus(ctx));
            if invalid {
                self.menu_input_target = None;
                return;
            }
            if wait == 0 { self.menu_input_target = None; }
        }
        ctx.request_repaint();
        if wait > 0 {
            self.chrome.pending_input = Some((input, wait - 1));
            return;
        }
        // 待つ間にダイアログやパレットが開いたら、そちらには渡さない。
        if self.modal_open(ctx) {
            return;
        }
        match input {
            PendingInput::Event(event) => ctx.input_mut(|i| i.events.push(event)),
            // On Mac, deliver clipboard operations in the same checked input pass.
            // Sending an eframe ViewportCommand would enqueue an untargeted event for
            // the next frame, after another tab or Finder document could take focus.
            #[cfg(target_os = "macos")]
            PendingInput::Viewport(egui::ViewportCommand::RequestCut) => {
                ctx.input_mut(|i| i.events.push(egui::Event::Cut));
            }
            #[cfg(target_os = "macos")]
            PendingInput::Viewport(egui::ViewportCommand::RequestCopy) => {
                ctx.input_mut(|i| i.events.push(egui::Event::Copy));
            }
            #[cfg(target_os = "macos")]
            PendingInput::Viewport(egui::ViewportCommand::RequestPaste) => {
                if let Ok(text) = crate::platform::plugin_system::read_clipboard(usize::MAX)
                    && !text.is_empty()
                {
                    let text = if text.contains("\r\n") { text.replace("\r\n", "\n") } else { text };
                    ctx.input_mut(|i| i.events.push(egui::Event::Paste(text)));
                }
            }
            PendingInput::Viewport(command) => ctx.send_viewport_cmd(command),
        }
    }

    /// 表示中のファイルを、最近使ったものの先頭にする。
    fn track_recent_file(&mut self) {
        let Some(path) = self.active_path().map(|p| p.to_string_lossy()) else { return };
        if self.recent_files.first().is_some_and(|first| first == path.as_ref()) { return; }
        let path = path.into_owned();
        self.recent_files.retain(|p| *p != path);
        self.recent_files.insert(0, path);
        self.recent_files.truncate(50);
    }

    /// いずれかのエディターで IME の変換中。
    pub(crate) fn is_composing(&self) -> bool {
        // Documents own the preedit fence, including a view hidden by a tab switch.
        self.docs.iter().any(|doc| doc.undo.has_preedit())
    }

    fn cancel_hidden_compositions(&mut self, ctx: &egui::Context) {
        let editor_hidden = self.panel_covers_editor();
        for doc in self.docs.iter_mut().filter(|doc| doc.undo.has_preedit()) {
            if let Some(group) = self.groups.iter_mut().find(|group| group.editor.owns_preedit(doc)) {
                let visible = !editor_hidden && matches!(group.active_tab().map(|tab| &tab.content),
                    Some(TabContent::Text(id)) if *id == doc.id);
                if !visible { group.editor.cancel_hidden_preedit(ctx, doc); }
            } else {
                // The owning group may have been collapsed or closed.
                doc.undo.cancel_preedit(&mut doc.text);
            }
        }
    }

    /// 1 フレーム分の処理。
    fn draw(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        // 表示言語は毎フレーム合わせる(同じなら何もしない)。文字列は描くたびに引き直すので、すぐ切り替わる。
        if crate::i18n::set_language(&self.settings.language) {
            ctx.request_repaint();
        }
        // プラグインの言語のアイコン(内容が変わったときだけ入れ替わる)。
        crate::ui::filetype::sync_plugin_languages(&self.plugins.editor_contributions());
        let focus_before = ctx.memory(|m| m.focused());

        #[cfg(not(target_os = "macos"))]
        let late_close = {
            let guarded = if self.close_after_input && !self.close_blocked(&ctx) {
                false // native Close was canceled; finish the pending input before deciding
            } else {
                self.guard_dirty_window_close(&ctx)
            };
            if guarded { self.close_after_input = false; }
            ctx.input(|i| i.viewport().close_requested()) && !guarded
        };
        // App::logic already guarded existing edits. Check again after drawing only when
        // fresh input may create the first dirty document in this very same close frame.
        #[cfg(target_os = "macos")]
        let late_close = ctx.input(|i| i.viewport().close_requested())
            && !matches!(self.dialog, Some(Dialog::Quit)) && !self.can_park();

        let focused = ctx.input(|i| i.focused);
        if focused && !self.was_focused {
            self.reload_from_disk(&ctx);
        }
        self.was_focused = focused;
        // ターミナルから戻ったら、そこで実行した整形や git が変えたファイルを読み直す。
        let in_terminal = ctx.memory(|m| m.has_focus(crate::terminal::view_id()));
        if std::mem::replace(&mut self.terminal_had_focus, in_terminal) && !in_terminal {
            self.reload_from_disk(&ctx);
        }

        // Discard native drops while a modal owns input; never replay them after Cancel.
        if ctx.input(|i| !i.raw.dropped_files.is_empty()) && !self.modal_open(&ctx) && !self.explorer.delete_dialog_open() {
            let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_owned()).collect());
            for path in dropped {
                if path.is_dir() {
                    self.open_folder(path);
                } else {
                    self.open_file(&path);
                }
            }
        }

        self.yield_to_dialog(&ctx);
        self.yield_to_plugin_dialog(&ctx);
        self.capture_shortcut(&ctx);
        if let Some(id) = self.deferred_command.take()
            && !self.modal_open(&ctx)
        {
            self.run_command(&id, Some(&ctx));
        }
        // パレット表示中はキー操作をパレットに渡す。
        if !self.palette.is_open() {
            self.handle_shortcuts(&ctx);
        }
        self.palette_frame(&ctx);
        self.send_pending_input(&ctx);

        self.yield_to_dialog(&ctx);
        #[cfg(target_os = "macos")]
        let native_search_id = self.prepare_native_search_edit(&ctx);
        let inline_search_id = self.prepare_inline_search_edit(&ctx);
        let mut actions = self.explorer.delete_actions(&ctx);
        let mut intel = Vec::new();
        // 画面の部品。パネルは先に足したものほど外側になる。
        let zen = self.chrome.zen;
        // 枠なしのウィンドウなので、集中モードでも移動と閉じるボタンは残す。
        self.title_bar(ui, &mut actions);
        if !zen {
            if self.settings.show_status_bar {
                self.status_bar(ui, &mut actions);
            }
            if self.settings.show_activity_bar {
                self.activity_bar(ui, &mut actions);
            }
            self.side_bar(ui, &mut actions);
        }
        self.bottom_panel(ui, &mut actions);
        if !self.panel_covers_editor() {
            self.editor_area(ui, &mut actions, &mut intel);
        }
        // If the target field was not rendered, discard its command in this pass.
        #[cfg(target_os = "macos")]
        if let Some(id) = native_search_id { crate::ui::search_menu_edit::clear(&ctx, id); }
        if let Some(id) = inline_search_id { crate::ui::search_menu_edit::clear(&ctx, id); }
        self.window_resize_handles(&ctx);
        self.plugin_dialogs(&ctx, &mut actions);
        #[cfg(target_os = "macos")]
        if self.mac_close.parked || self.mac_close.requested.is_some() || self.mac_close.prompt.is_some() {
            if let Some(menus) = &self.native_menus { menus.suspend(); }
        } else {
            self.update_native_menus(&ctx, &mut actions);
        }
        self.finish_inline_search_selection(&ctx, actions.is_empty());
        let ui_action = !actions.is_empty();
        let ran_command =
            actions.iter().any(|a| matches!(a, AppAction::RunCommand(_) | AppAction::PluginCommand { .. }));
        for action in actions {
            self.handle_action(action, &ctx);
        }
        // メニューやボタンを押すと本文からフォーカスが外れるので、ほかに入力先がなければ戻す。
        if ran_command {
            self.groups[self.focused].editor.focus_if_free();
            ctx.request_repaint();
        }
        self.track_recent_file();
        if self.settings_unsaved && !ctx.input(|i| i.pointer.any_down()) {
            self.settings_unsaved = false;
            self.save_settings();
        }

        // A tab or group may have changed while handling actions. Do not leave a
        // hidden document permanently blocked by a composition whose owner vanished.
        self.cancel_hidden_compositions(&ctx);
        // 変換中の文字は本文の版に数えない。
        if !self.is_composing() {
            let mut changed = false;
            for doc in &mut self.docs {
                changed |= doc.sync_revision();
            }
            // 版に合わせて更新する表示(変更の印など)のために、もう一度描く。
            if changed {
                ctx.request_repaint();
            }
        }
        self.files_frame(&ctx);
        self.settings_frame(&ctx);
        if let Some(message) = self.updates.poll(&ctx, self.settings.auto_update && !self.settings_broken) {
            self.notify(message);
        }
        if let Some(message) = self.plugins.poll_official_updates(&ctx, self.settings.auto_update && !self.settings_broken) {
            self.notify(message);
        }
        self.plugins.poll_runtime_updates(&ctx, self.settings.auto_update && !self.settings_broken);
        self.flush_plugin_settings(&ctx);
        self.git_frame(&ctx);
        self.lsp_frame(&ctx, intel, ui_action);
        self.plugin_frame(&ctx);

        self.queue_update_dialog(&ctx);
        self.lsp_features_ui(&ctx);
        self.dialogs(&ctx);
        #[cfg(not(target_os = "macos"))]
        if self.quit_confirmed { return; }
        #[cfg(target_os = "macos")]
        if self.mac_close.park_approved {
            // Discard only the window the user just approved; no later plugin callback can add edits.
            self.park_window(&ctx);
            return;
        }
        self.restore_focus(&ctx, focus_before);
        // タイトルバーやその上のボタンを押しただけなら、使っていた欄に戻す。
        if std::mem::take(&mut self.chrome.title_clicked)
            && ctx.memory(|m| m.focused()).is_none()
            && let Some(id) = focus_before
        {
            ctx.memory_mut(|m| m.request_focus(id));
            ctx.request_repaint();
        }
        self.change_events(&ctx);
        // Linux file managers can report a failure after the launch has returned.
        // The bounded channel never blocks the GUI or keeps a closed app alive.
        while let Ok(error) = self.file_manager_errors_rx.try_recv() {
            self.notify(crate::explorer::file_manager_error(&error));
        }
        self.toasts(&ctx);

        // Process Finder requests after text input. Never change the active tab under
        // an approval/save dialog or mid-IME composition. At most one file per frame.
        #[cfg(target_os = "macos")]
        if self.finder_documents.as_ref().is_some_and(|d| d.has_pending())
            && !self.modal_open(&ctx)
            && !self.explorer.delete_dialog_open()
            && !self.is_composing()
            && !self.quit_confirmed
            && self.mac_close.requested.is_none()
            && !ctx.input(|i| i.viewport().close_requested())
            && let Some(path) = self.finder_documents.as_ref().and_then(|d| d.next())
        {
            self.open_file(&path);
            ctx.request_repaint();
        }

        // Compare the parts before formatting: the active title usually survives many frames.
        let document = self.active_file_doc().map(|i| &self.docs[i]);
        if let Some(title) = changed_window_title(&self.window_title, document) {
            self.window_title.clone_from(&title);
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
        }
        #[cfg(not(target_os = "macos"))]
        {
            let delayed = std::mem::take(&mut self.close_after_input);
            // Recheck after edits, plug-ins and all other actions. A canceled dialog
            // must not be reopened from the same raw Close event (late_close is false).
            if (late_close || delayed) && !self.quit_confirmed
                && !self.protect_window_close(&ctx) && delayed
            {
                self.confirm_close(&ctx);
            }
        }
        #[cfg(target_os = "macos")]
        {
            if late_close {
                self.guard_dirty_window_close(&ctx);
            }
            self.finish_native_close_frame(&ctx);
            self.reply_to_native_quit_if_decided();
        }
    }
}

fn changed_window_title(previous: &str, document: Option<&Document>) -> Option<String> {
    let Some(doc) = document else {
        return (previous != "RustCode").then(|| "RustCode".to_owned());
    };
    let prefix = if doc.is_dirty() { "● " } else { "" };
    const SUFFIX: &str = " - RustCode";
    let name = doc.display_name();
    let previous_name = previous.strip_prefix(prefix).and_then(|rest| rest.strip_suffix(SUFFIX));
    (previous_name != Some(name.as_ref())).then(|| format!("{prefix}{name}{SUFFIX}"))
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, input: &mut egui::RawInput) {
        #[cfg(target_os = "macos")]
        self.control_click.normalize(input);
        #[cfg(not(target_os = "macos"))]
        {
            self.close_input_pending = input.viewport().close_requested() && (!input.dropped_files.is_empty()
                || input.events.iter().any(|e| !matches!(e, egui::Event::PointerMoved(_) | egui::Event::PointerGone
                    | egui::Event::MouseMoved(_) | egui::Event::WindowFocused(_))));
        }
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        #[cfg(target_os = "linux")]
        self.remember_picker_window(_frame.winit_window());
        #[cfg(windows)]
        windows_shutdown::sync(_frame.winit_window(), windows_shutdown::has_unsaved(self));
        // eframe calls only logic (not ui) for an occluded/minimized root window.
        #[cfg(target_os = "macos")]
        {
            self.mac_window_logic(ctx);
            self.reply_to_native_quit_if_decided();
        }
        #[cfg(not(target_os = "macos"))]
        self.window_close_logic(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        #[cfg(target_os = "macos")]
        if self.mac_close.parked { return; }
        if self.quit_confirmed { return; }
        theme::sync_fonts(ui.ctx());
        self.draw(ui);
        #[cfg(windows)]
        windows_shutdown::sync(_frame.winit_window(), windows_shutdown::has_unsaved(self));
    }

    fn on_exit(&mut self) {
        self.updates.on_exit(self.settings.auto_update && !self.settings_broken);
    }
}

#[cfg(test)]
mod broken_settings_tests {
    use super::*;

    #[test]
    fn a_broken_settings_file_is_not_overwritten_from_startup_on() {
        let dir = crate::paths::TempDir::new("broken-settings-startup");
        let path = dir.0.join("settings.json");
        let mut app = App::with_settings(Settings::default());
        app.settings_file = path.clone();
        app.note_broken_settings(SettingsLoadStatus::Missing);
        assert!(!app.settings_broken, "ファイルがないのは誤りではない");
        std::fs::write(&path, "{\"font_size\":20,}").unwrap();
        // 控えを書けたかどうかに関係なく、上書きを止める。
        for backup in [None, Some(path.with_extension("json.bak"))] {
            app.settings_broken = false;
            app.toasts.clear();
            app.note_broken_settings(SettingsLoadStatus::Malformed(backup));
            assert!(app.settings_broken && app.toasts.len() == 1);
            assert!(!app.try_save_settings());
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"font_size\":20,}");
    }

    #[test]
    fn broken_settings_block_reload_and_change_of_disabled_plugins() {
        let mut settings = Settings::default();
        settings.disabled_plugins.insert("sample".into());
        let mut app = App::with_settings(settings);
        app.note_broken_settings(SettingsLoadStatus::Malformed(None));
        let ctx = egui::Context::default();
        // Both paths must stop before a scan or runtime startup. No plugin
        // fixtures or real profile access are required for this check.
        app.handle_action(crate::commands::AppAction::SetPluginEnabled {
            id: "sample".into(), enabled: true,
        }, &ctx);
        app.reload_plugins(&ctx);
        assert!(app.settings.disabled_plugins.contains("sample"));
        assert!(app.settings_broken);
    }

    #[test]
    fn explicit_plugin_reload_notifies_once_after_deferred_success() {
        let mut app = App::with_settings(Settings::default());
        app.toasts.clear();
        app.plugins_reload_requested = true;
        app.finish_requested_plugin_reload(false, true);
        assert!(app.plugins_reload_requested);
        assert!(app.toasts.is_empty());
        app.finish_requested_plugin_reload(true, false);
        assert!(!app.plugins_reload_requested);
        assert_eq!(app.toasts.len(), 1);
        app.finish_requested_plugin_reload(true, false);
        assert_eq!(app.toasts.len(), 1, "background reload must not repeat notification");

        app.plugins_reload_requested = true;
        app.finish_requested_plugin_reload(false, false);
        assert!(!app.plugins_reload_requested);
        app.finish_requested_plugin_reload(true, false);
        assert_eq!(app.toasts.len(), 1, "failed explicit reload must not authorize later unsolicited review");
    }

    #[test]
    fn recovered_settings_reload_only_deferred_or_changed_configurations() {
        let mut app = App::with_settings(Settings::default());
        app.note_broken_settings(SettingsLoadStatus::Unavailable(std::io::ErrorKind::PermissionDenied.into()));
        assert!(app.settings_broken);
        assert!(!app.try_save_settings());
        app.plugins_load_deferred = true;
        let settings = Settings::default();
        assert!(app.accept_loaded_settings(settings.clone()));
        assert!(!app.settings_broken);
        assert!(!app.plugins_load_deferred);

        // Runtime recovery to the last known configuration needs no
        // automatic restart. An explicit Plugins: Reload is separate.
        app.note_broken_settings(SettingsLoadStatus::Malformed(None));
        assert!(!app.accept_loaded_settings(settings.clone()));
        assert!(!app.settings_broken);
        let mut changed = settings;
        changed.disabled_plugins.insert("sample".into());
        assert!(app.accept_loaded_settings(changed));
    }

    #[test]
    fn failed_plugin_enable_or_disable_write_retains_last_known_configuration() {
        for (enabled, was_disabled) in [(true, true), (false, false)] {
            let mut settings = Settings::default();
            settings.disabled_plugins.insert("unrelated".into());
            if was_disabled { settings.disabled_plugins.insert("sample".into()); }
            let mut app = App::with_settings(settings);
            let previous = app.settings.disabled_plugins.clone();
            let base = app.settings_base.disabled_plugins.clone();
            assert!(!app.change_plugin_enabled_with("sample", enabled, |app| {
                assert_eq!(app.settings.disabled_plugins.contains("sample"), !enabled);
                false
            }));
            assert_eq!(app.settings.disabled_plugins, previous);
            assert_eq!(app.settings_base.disabled_plugins, base);
            assert!(app.settings_broken);
            assert!(!app.plugins_load_deferred, "a running configuration was retained");
            assert!(!app.change_plugin_enabled_with("sample", enabled, |_| {
                panic!("unverified settings must not be written again")
            }));
            assert_eq!(app.settings.disabled_plugins, previous);
            assert!(!app.accept_loaded_settings(app.settings.clone()));
            assert!(!app.settings_broken);
        }
    }
}
