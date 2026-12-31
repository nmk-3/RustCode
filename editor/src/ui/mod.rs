//! 画面の部品(担当: design エージェント)。各ファイルは `impl App` で描画を足す。
mod activitybar;
mod breadcrumbs;
mod editor_area;
pub(crate) mod filetype;
pub(crate) mod grouped_rows;
pub(crate) mod icons;
pub(crate) mod menus;
mod panel;
mod plugin_dialogs;
mod plugin_markdown;
pub(crate) mod plugin_widgets;
pub(crate) mod search_menu_edit;
mod settings_page;
mod external_lsp_settings;
mod shortcut_settings;
mod sidebar;
mod statusbar;
mod tabs;
mod titlebar;
mod toasts;
mod welcome;
pub(crate) mod widgets;

use std::collections::HashMap;

pub(crate) use plugin_dialogs::PluginDialogs;
pub(crate) use toasts::Notification;
pub(crate) use settings_page::SettingsPage;

/// サイドバーに出す画面。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum View {
    Explorer,
    Search,
    Scm,
    Extensions,
    /// プラグインの画面(`contrib::view_key`)。
    Plugin(u64),
}

/// 下部パネルのタブ。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum BottomTab {
    Problems,
    Output,
    Terminal,
    /// プラグインの画面(`contrib::view_key`)。
    Plugin(u64),
}

/// 本文の入力欄に送る操作。
pub(crate) enum PendingInput {
    Event(eframe::egui::Event),
    Viewport(eframe::egui::ViewportCommand),
}

/// 画面だけの(保存しない)状態。
#[derive(Default)]
pub(crate) struct ChromeState {
    editor_split: editor_area::EditorSplit,
    /// 本文と下部パネルだけを表示する。
    pub(crate) zen: bool,
    /// 下部パネルを画面いっぱいに広げる。
    pub(crate) panel_maximized: bool,
    /// ドラッグ中のタブ。
    pub(crate) dragged_tab: Option<u64>,
    /// グループ(salt)ごとの、前に描いたときの選択中のタブと列の幅。
    pub(crate) shown_tab: HashMap<u64, (Option<u64>, i32)>,
    /// 本文にフォーカスを移してから送る操作(メニューの「元に戻す」など)と、残りの待ちフレーム。
    pub(crate) pending_input: Option<(PendingInput, u8)>,
    /// 通知の発生順の記録(新しいものが後ろ)。
    pub(crate) notification_history: std::collections::VecDeque<std::sync::Arc<Notification>>,
    /// このフレームでタイトルバーを押した。
    pub(crate) title_clicked: bool,
}
