//! 左端のアクティビティバー。
use eframe::egui::{self, CornerRadius, CursorIcon, Frame, Layout, Panel, Popup, Rect, Response, Sense, pos2, vec2};

use super::icons::{self, Icon};
use super::{View, menus, widgets};
use crate::app::App;
use crate::commands::AppAction;
use crate::i18n::t;
use crate::plugin::contrib::ViewLocation;
use crate::theme::{Layer, tokens};

const WIDTH: f32 = 48.0;

impl App {
    pub(crate) fn activity_bar(&mut self, ui: &mut egui::Ui, actions: &mut Vec<AppAction>) {
        let fill = self.theme.layer(Layer::Sunken);
        Panel::left("activity")
            .exact_size(WIDTH)
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::new().fill(fill))
            .show(ui, |ui| {
                // 右隣との境目。
                let edge = ui.max_rect();
                ui.painter().vline(edge.right() - 0.5, edge.y_range(), (1.0, self.theme.border_soft()));
                ui.spacing_mut().item_spacing.y = 0.0;
                // 歯車の場所(下端)を先に確保する。入りきらないアイコンは、その上の範囲でスクロールする。
                let room = (ui.available_height() - WIDTH - 4.0).max(0.0);
                egui::ScrollArea::vertical()
                    .id_salt("activity-views")
                    .max_height(room)
                    .min_scrolled_height(0.0)
                    .auto_shrink([false, true])
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .show(ui, |ui| self.activity_views(ui));
                ui.with_layout(Layout::bottom_up(egui::Align::Min), |ui| {
                    ui.add_space(4.0);
                    let response = widgets::tip(self.activity_button(ui, Icon::Gear, false, 0), &self.theme, &t("Manage"));
                    Popup::menu(&response).show(|ui| {
                        menus::items(ui, &self.theme, menus::MANAGE, &self.settings.shortcut_overrides, actions);
                    });
                });
            });
    }

    /// 画面を切り替えるアイコンの列(組み込みと、プラグインのもの)。
    fn activity_views(&mut self, ui: &mut egui::Ui) {
        for (view, tip) in [
            (View::Explorer, crate::shortcuts::tip(&self.settings.shortcut_overrides, "view.explorer", t("Explorer (Ctrl+Shift+E)"))),
            (View::Search, crate::shortcuts::tip(&self.settings.shortcut_overrides, "view.search", t("Search (Ctrl+Shift+F)"))),
            (View::Scm, crate::shortcuts::tip(&self.settings.shortcut_overrides, "view.scm", t("Source Control (Ctrl+Shift+G)"))),
            (View::Extensions, crate::shortcuts::tip(&self.settings.shortcut_overrides, "view.extensions", t("Extensions (Ctrl+Shift+X)"))),
        ] {
            let selected = self.sidebar == Some(view);
            let badge = if view == View::Scm { self.git.change_count() } else { 0 };
            let response = self.activity_button(ui, Icon::of_view(view), selected, badge);
            if widgets::tip(response, &self.theme, &tip).clicked() {
                if selected {
                    self.sidebar = None;
                } else {
                    self.sidebar = Some(view);
                    if view == View::Search {
                        self.search.focus();
                    }
                }
            }
        }
        let plugin_views: Vec<(u64, String, String)> = self
            .plugins
            .views()
            .iter()
            .filter(|v| v.spec.location == ViewLocation::Sidebar)
            .map(|v| (v.key, v.spec.title.clone(), v.spec.icon.clone()))
            .collect();
        for (key, title, icon) in plugin_views {
            let view = View::Plugin(key);
            let selected = self.sidebar == Some(view);
            let response = self.activity_button_named(ui, &icon, selected);
            if widgets::tip(response, &self.theme, &title).clicked() {
                self.sidebar = (!selected).then_some(view);
            }
        }
    }

    fn activity_button(&self, ui: &mut egui::Ui, icon: Icon, selected: bool, badge: usize) -> Response {
        self.activity_slot(ui, selected, badge, |painter, center, color| {
            icons::paint_cached(painter, icon, center, color, 1.45);
        })
    }

    /// プラグインの画面のアイコン。`icon` は plugin.toml の名前(知らない名前はパズルの絵)。
    fn activity_button_named(&self, ui: &mut egui::Ui, icon: &str, selected: bool) -> Response {
        self.activity_slot(ui, selected, 0, |painter, center, color| {
            icons::paint_named(painter, icon, center, color, 1.45, Icon::Puzzle);
        })
    }

    fn activity_slot(
        &self,
        ui: &mut egui::Ui,
        selected: bool,
        badge: usize,
        draw: impl FnOnce(&egui::Painter, egui::Pos2, egui::Color32),
    ) -> Response {
        let (rect, response) = ui.allocate_exact_size(vec2(WIDTH, WIDTH), Sense::click());
        let theme = &self.theme;
        let hover = widgets::ease(ui.ctx(), response.id.with("hover"), response.hovered());
        let on = widgets::ease(ui.ctx(), response.id.with("on"), selected);
        // アイコンの下の、角丸の下地。
        let tile = Rect::from_center_size(rect.center(), vec2(38.0, 38.0));
        let tint = theme.raised(theme.activity_bar, 0.07).gamma_multiply(hover * (1.0 - on * 0.5));
        ui.painter().rect_filled(tile, tokens::radius::MD, tint);
        if on > 0.0 {
            ui.painter().rect_filled(tile, tokens::radius::MD, theme.accent_soft(theme.activity_bar, 0.16).gamma_multiply(on));
            // 左端の縦の印。出るときは中央から伸びる。
            let height = 22.0 * on;
            let bar = Rect::from_center_size(pos2(rect.left() + 1.5, rect.center().y), vec2(3.0, height));
            ui.painter().rect_filled(bar, CornerRadius { nw: 0, sw: 0, ne: 2, se: 2 }, theme.accent);
        }
        let idle = theme.activity_inactive;
        let color = widgets::blend(widgets::blend(idle, theme.activity_fg, hover), theme.activity_fg, on);
        draw(ui.painter(), rect.center(), color);
        if badge > 0 {
            let center = pos2(rect.center().x + 10.0, rect.center().y + 10.0);
            // 下地から切り抜いたように見える縁。
            ui.painter().circle_filled(center, 10.0, theme.activity_bar);
            widgets::badge(ui.painter(), center, badge, theme.badge_bg, theme.badge_fg);
        }
        if response.has_focus() {
            widgets::focus_ring(ui.painter(), theme, tile, tokens::radius::MD);
        }
        response.on_hover_cursor(CursorIcon::PointingHand)
    }
}

