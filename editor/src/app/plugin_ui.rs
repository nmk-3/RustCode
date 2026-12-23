//! プラグインの画面の操作を、ホストに渡す(担当: UI)。
use std::time::{Duration, Instant};

use eframe::egui;
use serde_json::Value;

use super::{App, TabContent};
use crate::plugin::SettingsSection;
use crate::plugin::contrib::{SettingKind, UiEvent};
use crate::ui::{BottomTab, SettingsPage, View};

/// 文字や数値の入力が止まってから、プラグインに渡すまでの時間。
const SETTING_DELAY: Duration = Duration::from_millis(600);

pub(crate) struct SettingDraft {
    plugin: String,
    key: String,
    value: Value,
    since: Instant,
}

impl App {
    pub(crate) fn plugin_ui_event(&mut self, event: UiEvent) {
        let context = self.editor_context();
        let effects = self.plugins.ui_event(event, &context);
        self.apply_effects(effects, false);
    }

    pub(crate) fn plugin_dialog_answered(&mut self, answer: Value) {
        self.plugins.answer_dialog(answer);
    }

    /// 設定画面で値が変わった。打っている途中の文字や数値は、止まってから渡す。
    pub(crate) fn plugin_setting_changed(&mut self, plugin: &str, key: &str, value: Value) {
        self.plugin_setting_drafts.retain(|d| d.plugin != plugin || d.key != key);
        let typed = self.plugins.settings_sections().iter().filter(|s| s.plugin == plugin).any(|s| {
            s.settings.iter().any(|(spec, _)| {
                spec.key == key && !matches!(spec.kind, SettingKind::Boolean | SettingKind::Select)
            })
        });
        if typed {
            let (plugin, key) = (plugin.to_owned(), key.to_owned());
            self.plugin_setting_drafts.push(SettingDraft { plugin, key, value, since: Instant::now() });
        } else {
            self.apply_plugin_setting(plugin, key, value);
        }
    }

    /// 入力が止まった値を保存して、プラグインに知らせる。
    pub(super) fn flush_plugin_settings(&mut self, ctx: &egui::Context) {
        if self.plugin_setting_drafts.is_empty() {
            return;
        }
        // 終了するときは待たない。
        let closing = ctx.input(|i| i.viewport().close_requested());
        let (ready, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut self.plugin_setting_drafts)
            .into_iter()
            .partition(|d| closing || d.since.elapsed() >= SETTING_DELAY);
        self.plugin_setting_drafts = waiting;
        for draft in ready {
            self.apply_plugin_setting(&draft.plugin, &draft.key, draft.value);
        }
        if !self.plugin_setting_drafts.is_empty() {
            ctx.request_repaint_after(SETTING_DELAY);
        }
    }

    /// 設定画面に出す内容(入力中の値を重ねる)。
    pub(crate) fn plugin_settings_sections(&self) -> Vec<SettingsSection> {
        let mut sections = self.plugins.settings_sections();
        for section in &mut sections {
            for (spec, value) in &mut section.settings {
                let draft =
                    self.plugin_setting_drafts.iter().find(|d| d.plugin == section.plugin && d.key == spec.key);
                if let Some(draft) = draft {
                    value.clone_from(&draft.value);
                }
            }
        }
        sections
    }

    /// 設定のタブを、そのプラグインの項目で開く。
    pub(crate) fn open_plugin_settings(&mut self, plugin: &str) {
        let name = self.plugins.settings_sections().into_iter().find(|s| s.plugin == plugin).map(|s| s.name);
        let Some(name) = name else { return };
        self.show_tab(TabContent::Settings(SettingsPage::default()));
        let group = &mut self.groups[self.focused];
        if let Some(TabContent::Settings(page)) = group.tabs.get_mut(group.active).map(|t| &mut t.content) {
            page.show_plugin(plugin, &name);
        }
    }

    fn apply_plugin_setting(&mut self, plugin: &str, key: &str, value: Value) {
        let context = self.editor_context();
        match self.plugins.set_setting(plugin, key, value, &context) {
            Ok(effects) => self.apply_effects(effects, false),
            Err(e) => self.notify(e),
        }
    }

    /// プラグインの画面を出す。
    pub(crate) fn show_plugin_view(&mut self, key: u64) {
        use crate::plugin::contrib::ViewLocation;
        let Some(view) = self.plugins.view(key) else { return };
        match view.spec.location {
            ViewLocation::Sidebar => self.sidebar = Some(View::Plugin(key)),
            ViewLocation::Panel => {
                self.bottom_open = true;
                self.bottom_tab = BottomTab::Plugin(key);
            }
        }
    }

    /// 表示された画面に、初回の `Open` を知らせる。
    pub(super) fn open_plugin_views(&mut self) {
        let sidebar = match self.sidebar {
            Some(View::Plugin(key)) => Some(key),
            _ => None,
        };
        let panel = match self.bottom_tab {
            BottomTab::Plugin(key) if self.bottom_open => Some(key),
            _ => None,
        };
        for key in sidebar.into_iter().chain(panel) {
            if let Some(event) = self.plugins.open_view(key) {
                self.plugin_ui_event(event);
            }
        }
    }
}
