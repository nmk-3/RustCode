//! プラグインの権限を確認する画面。承認できるのは、ここの「許可する」だけ。
use crate::i18n::{t, tf};
use eframe::egui::{self, Align, Layout, vec2};

use super::App;
use super::dialogs::heading;
use crate::plugin::{self, ReviewRequest};
use crate::theme::Theme;
use crate::ui::icons::Icon;
use crate::ui::widgets;

/// 画面が出た瞬間のクリックで許可しないように、待つ時間(秒)。
pub(super) const ALLOW_DELAY: f64 = 0.6;

impl App {
    /// 開いたままにするなら true。
    pub(super) fn permission_dialog(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        ctx: &egui::Context,
        request: &ReviewRequest,
        since: f64,
    ) -> bool {
        let unknown = t("Unknown");
        let author: &str = if request.author.is_empty() { &unknown } else { &request.author };
        heading(
            ui,
            theme,
            Icon::Warning,
            &tf("Allow permissions for plugin \"{name}\"?", &[("name", &request.name)]),
            &tf("ID: {id} · Author: {author}\nThis plugin will not run until you allow it.", &[("id", &request.id), ("author", &author)]),
        );
        ui.add_space(10.0);
        plugin::review_body(ui, theme, request);
        ui.add_space(14.0);
        let waited = ctx.input(|i| i.time) - since;
        let ready = waited >= ALLOW_DELAY;
        if !ready {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(ALLOW_DELAY - waited));
        }
        let mut allow = false;
        let mut deny = false;
        ui.allocate_ui_with_layout(vec2(ui.available_width(), 28.0), Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.add_enabled_ui(ready, |ui| allow = widgets::button(ui, theme, &t("Allow"), false).clicked());
            deny = widgets::button(ui, theme, &t("Don't Allow"), true).clicked();
        });
        if deny {
            self.plugins.decline(&request.id);
            return false;
        }
        if allow && ready {
            let context = self.editor_context();
            let effects = self.plugins.approve(request, &context);
            self.apply_effects(effects, false);
            return false;
        }
        true
    }
}
