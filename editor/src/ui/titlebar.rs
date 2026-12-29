//! 上端のタイトルバー(メニュー、コマンドセンター、ウィンドウの操作)と、ウィンドウ端の大きさ変更。
use eframe::egui::{
    self, Align, CursorIcon, FontId, Id, Layout, MenuBar, Order, Panel, PointerButton, Rect, Sense, Stroke,
    StrokeKind, UiBuilder, ViewportCommand, containers::menu::SubMenuButton, pos2, vec2, viewport::ResizeDirection,
};

use super::icons::{self, Icon};
use super::{BottomTab, menus, widgets};
use crate::app::{App, TabContent};
use crate::commands::AppAction;
use crate::i18n::{t, t_dyn};
use crate::theme;

const HEIGHT: f32 = 34.0;
const CAPTION_WIDTH: f32 = 46.0;
/// これより狭いと、メニューを 1 つのボタンにまとめる。
const COMPACT_WIDTH: f32 = 940.0;

impl App {
    pub(crate) fn title_bar(&mut self, ui: &mut egui::Ui, actions: &mut Vec<AppAction>) {
        let zen = self.chrome.zen;
        Panel::top("titlebar")
            .exact_size(HEIGHT)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(self.theme.title_bar))
            .show(ui, |ui| {
                let bar = ui.max_rect();
                let menu_session = self.begin_inline_menu(ui.ctx(), bar);
                ui.painter().hline(bar.x_range(), bar.bottom() - 0.5, Stroke::new(1.0, self.theme.border_soft()));
                // 何もない所はウィンドウの移動と最大化。ボタンはこの上に重ねる。
                // タイトルバーを押しても、入力先は変えない(あとで戻す)。
                if toolbar_background_clicked(ui, bar, crate::NATIVE_WINDOW_FRAME) {
                    self.chrome.title_clicked = true;
                }

                let (mut left, right) = if crate::NATIVE_WINDOW_FRAME {
                    // This row is ordinary content below the AppKit title bar, not a second caption.
                    (bar.left() + 8.0, bar.right())
                } else {
                    let right = self.window_buttons(ui, bar);
                    let logo = Rect::from_center_size(pos2(bar.left() + 19.0, bar.center().y), vec2(17.0, 17.0));
                    icons::app_logo(ui.painter(), logo);
                    (bar.left() + 36.0, right)
                };

                if zen {
                    let rect = Rect::from_min_max(pos2(left, bar.top()), pos2(left + 200.0, bar.bottom()));
                    ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            if ui.small_button(t("Exit Zen Mode")).clicked() {
                                actions.push(AppAction::RunCommand("view.toggleZenMode".into()));
                            }
                        });
                    });
                    return;
                }

                #[cfg(target_os = "macos")]
                let inline_menus = self.native_menus.is_none();
                #[cfg(not(target_os = "macos"))]
                let inline_menus = true;
                if inline_menus {
                    let compact = bar.width() < COMPACT_WIDTH;
                    let area = Rect::from_min_max(pos2(left, bar.top() + 5.0), pos2(right.max(left), bar.bottom() - 5.0));
                    ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
                        left = self.menu_bar(ui, compact, actions, menu_session);
                    });
                }

                let right = self.layout_buttons(ui, bar, right);
                self.command_center(ui, bar, left + 12.0, right - 12.0, actions);
            });
    }

    /// 最小化・最大化・閉じる。使った領域の左端を返す。
    fn window_buttons(&mut self, ui: &mut egui::Ui, bar: Rect) -> f32 {
        let ctx = ui.ctx().clone();
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        let buttons = [
            (Icon::Close, t("Close")),
            (if maximized { Icon::Restore } else { Icon::Maximize }, if maximized { t("Restore") } else { t("Maximize") }),
            (Icon::Minimize, t("Minimize")),
        ];
        let mut x = bar.right();
        for (index, (icon, tip)) in buttons.into_iter().enumerate() {
            let rect = Rect::from_min_max(pos2(x - CAPTION_WIDTH, bar.top()), pos2(x, bar.bottom() - 1.0));
            x -= CAPTION_WIDTH;
            let response = ui.interact(rect, Id::unique(("caption", index)), Sense::click());
            let mut color = self.theme.title_text;
            if response.hovered() {
                if icon == Icon::Close {
                    ui.painter().rect_filled(rect, 0.0, egui::Color32::from_rgb(0xe8, 0x11, 0x23));
                    color = egui::Color32::WHITE;
                } else {
                    ui.painter().rect_filled(rect, 0.0, self.theme.raised(self.theme.title_bar, 0.1));
                }
            }
            icons::paint_cached(ui.painter(), icon, rect.center(), color, 1.0);
            if response.on_hover_text(&*tip).clicked() {
                self.chrome.title_clicked = true;
                ctx.send_viewport_cmd(match icon {
                    Icon::Close => ViewportCommand::Close,
                    Icon::Minimize => ViewportCommand::Minimized(true),
                    _ => ViewportCommand::Maximized(!maximized),
                });
            }
        }
        x
    }

    /// サイドバー・パネル・分割の切り替え。使った領域の左端を返す。
    fn layout_buttons(&mut self, ui: &mut egui::Ui, bar: Rect, right: f32) -> f32 {
        let panel_key = crate::shortcuts::shown(&self.settings.shortcut_overrides, "view.togglePanel");
        let mut panel_tip = t("Panel");
        if !panel_key.is_empty() {
            panel_tip = format!("{panel_tip} ({panel_key})").into();
        }
        let buttons = [
            (Icon::Split, crate::shortcuts::tip(&self.settings.shortcut_overrides, "view.splitEditor", t("Split Editor (Ctrl+\\)")), "view.splitEditor", self.groups.len() > 1),
            (Icon::PanelToggle, panel_tip, "view.togglePanel", self.bottom_open),
            (Icon::SidebarToggle, crate::shortcuts::tip(&self.settings.shortcut_overrides, "view.toggleSidebar", t("Toggle Sidebar (Ctrl+B)")), "view.toggleSidebar", self.sidebar.is_some()),
        ];
        let mut x = right - 6.0;
        let mut clicked = None;
        for (icon, tip, command, active) in buttons {
            let rect = Rect::from_center_size(pos2(x - 14.0, bar.center().y), vec2(28.0, 24.0));
            x -= 29.0;
            ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
                if widgets::sized_icon_button(ui, &self.theme, icon, &tip, rect.size(), active).clicked() {
                    clicked = Some(command);
                }
            });
        }
        self.chrome.title_clicked |= clicked.is_some();
        match clicked {
            // パネルを開くときは、最後に見ていたタブを出す。
            Some("view.togglePanel") if !self.bottom_open && self.bottom_tab == BottomTab::Terminal => {
                self.toggle_terminal();
            }
            Some(command) => self.run_command(command, Some(ui.ctx())),
            None => {}
        }
        x
    }

    /// メニューの列。右端の位置を返す。
    fn menu_bar(&mut self, ui: &mut egui::Ui, compact: bool, actions: &mut Vec<AppAction>,
        session: crate::app::InlineMenuSession) -> f32 {
        let app: &App = self;
        let checked = |id: &str| app.menu_checked(id);
        let ordinary_enabled = app.menu_enabled();
        let enabled = |id: &str| Self::inline_menu_command_enabled(&session.owner, id, ordinary_enabled(id));
        let start = actions.len();
        let mut focus = crate::app::InlineMenuFocus::default();
        let record_focus = !matches!(&session.owner, crate::app::InlineMenuOwner::Blocked)
            && (egui::Popup::is_any_open(ui.ctx()) || ui.input(|i| i.pointer.any_down()
                || i.raw.events.iter().any(|event| matches!(event, egui::Event::PointerButton { .. }))));
        let mut still_open = false;
        let mut right = ui.max_rect().left();
        ui.visuals_mut().override_text_color = Some(app.theme.title_text);
        MenuBar::new().ui(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.spacing_mut().button_padding = vec2(8.0, 2.0);
            if compact {
                let response = ui.menu_button("≡", |ui| {
                    if record_focus { focus.layers.push(ui.layer_id()); }
                    for (title, entries) in menus::MENUS {
                        SubMenuButton::new(t_dyn(title)).ui(ui, |ui| {
                            if record_focus { focus.layers.push(ui.layer_id()); }
                            menus::set_file_menu_height(ui, title);
                            menus::items_with(ui, &app.theme, entries, &checked, &enabled, &app.settings.shortcut_overrides, actions);
                        });
                    }
                });
                right = response.response.rect.right();
                if record_focus { focus.buttons.push(response.response.id); }
                still_open |= response.response.is_pointer_button_down_on()
                    || egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&response.response));
                return;
            }
            for (title, entries) in menus::MENUS {
                let response = ui.menu_button(t_dyn(title), |ui| {
                    if record_focus { focus.layers.push(ui.layer_id()); }
                    ui.visuals_mut().override_text_color = Some(app.theme.text);
                    menus::set_file_menu_height(ui, title);
                    menus::items_with(ui, &app.theme, entries, &checked, &enabled, &app.settings.shortcut_overrides, actions);
                });
                right = response.response.rect.right();
                if record_focus { focus.buttons.push(response.response.id); }
                still_open |= response.response.is_pointer_button_down_on()
                    || egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&response.response));
            }
        });
        self.finish_inline_menu(ui.ctx(), session, focus, still_open, actions, start);
        right
    }

    /// Keep both the native and in-window menus in sync with the active view.
    pub(crate) fn menu_enabled(&self) -> impl Fn(&str) -> bool + use<> {
        let has_text = self.active_text_doc().is_some();
        let has_file = has_text || self.active_file_doc().is_some();
        let has_tabs = !self.group().tabs.is_empty();
        let has_folder = self.explorer.root().is_some();
        move |id| match id {
            "file.save" | "file.saveAs" => has_file,
            "file.close" | "file.closeAll" => has_tabs,
            "file.closeFolder" | "run.build" | "run.test" => has_folder,
            "markdown.preview" | "editor.goToDefinition" | "editor.formatDocument"
            | "editor.findReferences" | "editor.documentSymbols" | "editor.workspaceSymbols"
            | "editor.renameSymbol" | "editor.quickFix" => has_text,
            id if id.starts_with("edit.") => has_text || id == "edit.copy" || id == "edit.paste",
            _ => true,
        }
    }

    /// 切り替え式のメニュー項目の状態。
    pub(crate) fn menu_checked(&self, id: &str) -> Option<bool> {
        let s = &self.settings;
        Some(match id {
            "preferences.toggleAutoSave" => s.auto_save,
            "preferences.toggleLsp" => s.lsp_enabled,
            "view.toggleSidebar" => self.sidebar.is_some(),
            "view.togglePanel" => self.bottom_open,
            "view.toggleActivityBar" => s.show_activity_bar,
            "view.toggleStatusBar" => s.show_status_bar,
            "view.toggleBreadcrumbs" => s.breadcrumbs,
            "view.toggleZenMode" => self.chrome.zen,
            "view.toggleWordWrap" => s.word_wrap,
            "view.toggleMinimap" => s.minimap,
            "view.toggleRenderWhitespace" => s.render_whitespace,
            "view.toggleIndentGuides" => s.indent_guides,
            _ => return None,
        })
    }

    /// 中央の箱。押すとファイルへ移動する。
    fn command_center(&mut self, ui: &mut egui::Ui, bar: Rect, min: f32, max: f32, actions: &mut Vec<AppAction>) {
        let space = max - min;
        if space < 90.0 {
            return;
        }
        let width = (bar.width() * 0.34).clamp(160.0, 560.0).min(space);
        // ウィンドウの中央に置き、左右の部品に重なるときだけずらす。
        let center = bar.center().x.max(min + width / 2.0).min(max - width / 2.0);
        let rect = Rect::from_center_size(pos2(center, bar.center().y), vec2(width, 24.0));
        let response = ui.interact(rect, Id::unique("command_center"), Sense::click());
        let hover = widgets::ease(ui.ctx(), response.id.with("hover"), response.hovered());
        let fill = widgets::blend(self.theme.raised(self.theme.title_bar, 0.05), self.theme.raised(self.theme.title_bar, 0.11), hover);
        let stroke = Stroke::new(1.0, widgets::blend(self.theme.raised(self.theme.title_bar, 0.12), self.theme.raised(self.theme.title_bar, 0.22), hover));
        ui.painter().rect(rect, 8.0, fill, stroke, StrokeKind::Inside);
        let command = if self.explorer.root().is_some() { "workbench.quickOpen" } else { "workbench.commandPalette" };
        let hint = if width > 300.0 {
            let key = crate::shortcuts::shown(&self.settings.shortcut_overrides, command);
            let key_width = widgets::keycaps_width(ui.painter(), &key);
            if !key.is_empty() && key_width < width * 0.38 {
                widgets::keycaps(ui.painter(), &self.theme, pos2(rect.right() - 6.0, rect.center().y), &key);
                key_width + 12.0
            } else { 0.0 }
        } else { 0.0 };

        let folder = self.explorer.root()
            .map(|r| r.file_name().unwrap_or(r.as_os_str()).to_string_lossy())
            .unwrap_or_else(|| "RustCode".into());
        // At compact widths the document name and dirty mark are not displayed.
        let label = if width > 320.0
            && let Some(TabContent::Text(id)) = self.group().active_tab().map(|tab| &tab.content)
            && let Some(index) = self.index_of(*id)
        {
            let doc = &self.docs[index];
            let (name, dirty) = (doc.display_name(), doc.is_dirty());
            format!("{}{name} — {folder}", if dirty { "● " } else { "" }).into()
        } else { folder };
        // ホバーで箱の地が変わっても読める色にする。
        let color = theme::ensure_contrast(
            theme::mix(self.theme.title_text, self.theme.title_bar, 0.15),
            self.theme.raised(self.theme.title_bar, 0.12),
            4.5,
        );
        // ショートカットを置く右側だけを空ける。長いファイル名でも先頭の変更印を残す。
        let galley = widgets::fit(ui.painter(), &label, FontId::proportional(12.5), color, width - 44.0 - hint);
        let text_width = galley.size().x;
        let tip = if galley.elided { format!("{label}\n{}", t("Go to File")) } else { t("Go to File").into_owned() };
        let start = (rect.center().x - hint / 2.0 - (text_width + 20.0) / 2.0).max(rect.left() + 8.0);
        icons::paint_cached(ui.painter(), Icon::Search, pos2(start + 6.0, rect.center().y), color, 0.8);
        let text = pos2(start + 20.0, rect.center().y - galley.size().y / 2.0);
        ui.painter().galley(text, galley, color);

        if response.on_hover_text(tip).on_hover_cursor(CursorIcon::PointingHand).clicked() {
            actions.push(AppAction::RunCommand(command.into()));
        }
    }

    /// 右上・右下などをドラッグして大きさを変えられるようにする(枠を自前で描くため)。
    pub(crate) fn window_resize_handles(&self, ctx: &egui::Context) {
        if crate::NATIVE_WINDOW_FRAME {
            return; // AppKit owns the frame edges; content must not intercept them.
        }
        let fixed = ctx.input(|i| {
            let viewport = i.viewport();
            viewport.maximized.unwrap_or(false) || viewport.fullscreen.unwrap_or(false)
        });
        if fixed {
            return;
        }
        let screen = ctx.content_rect();
        const EDGE: f32 = 4.0;
        const CORNER: f32 = 10.0;
        let (l, r, t, b) = (screen.left(), screen.right(), screen.top(), screen.bottom());
        let rect = |x0: f32, y0: f32, x1: f32, y1: f32| Rect::from_min_max(pos2(x0, y0), pos2(x1, y1));
        use CursorIcon as C;
        use ResizeDirection as D;
        // 角は後に足して、辺より優先する。
        let handles = [
            (rect(l, t + CORNER, l + EDGE, b - CORNER), D::West, C::ResizeWest),
            (rect(r - EDGE, t + CORNER, r, b - CORNER), D::East, C::ResizeEast),
            (rect(l + CORNER, t, r - CORNER, t + EDGE), D::North, C::ResizeNorth),
            (rect(l + CORNER, b - EDGE, r - CORNER, b), D::South, C::ResizeSouth),
            (rect(l, t, l + CORNER, t + EDGE), D::NorthWest, C::ResizeNorthWest),
            (rect(r - CORNER, t, r, t + EDGE), D::NorthEast, C::ResizeNorthEast),
            (rect(l, b - CORNER, l + CORNER, b), D::SouthWest, C::ResizeSouthWest),
            (rect(r - CORNER, b - CORNER, r, b), D::SouthEast, C::ResizeSouthEast),
        ];
        for (index, (area, direction, cursor)) in handles.into_iter().enumerate() {
            egui::Area::new(Id::unique(("window_resize", index)))
                .order(Order::Tooltip)
                .fixed_pos(area.min)
                .constrain(false)
                .fade_in(false)
                .show(ctx, |ui| {
                    let (_, response) = ui.allocate_exact_size(area.size(), Sense::drag());
                    if response.hovered() || response.dragged() {
                        ui.ctx().set_cursor_icon(cursor);
                    }
                    if response.hovered() && ui.input(|i| i.pointer.button_pressed(PointerButton::Primary)) {
                        ui.ctx().send_viewport_cmd(ViewportCommand::BeginResize(direction));
                    }
                });
        }
    }
}

/// Register the background before the controls so only a click on empty space restores input focus.
fn toolbar_background_clicked(ui: &mut egui::Ui, bar: Rect, native_frame: bool) -> bool {
    if native_frame {
        // This is content, not a caption: never drag/zoom the window or add a keyboard tab stop.
        return ui.interact(bar, Id::unique("toolbar_background"), Sense::CLICK).clicked_by(PointerButton::Primary);
    }
    let response = ui.interact(bar, Id::unique("title_drag"), Sense::click_and_drag());
    let ctx = ui.ctx();
    if response.double_clicked() {
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
    } else if response.drag_started_by(PointerButton::Primary) {
        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
    }
    response.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, RawInput, ViewportId};

    #[test]
    fn toolbar_background_respects_the_frame_owner_and_foreground_controls() {
        let bar = Rect::from_min_size(pos2(0.0, 0.0), vec2(200.0, 34.0));
        let empty = pos2(50.0, 17.0);
        let control = Rect::from_center_size(pos2(150.0, 17.0), vec2(48.0, 24.0));
        let button = |pos, pressed| Event::PointerButton {
            pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE,
        };

        for native in [true, false] {
            let ctx = egui::Context::default();
            let mut time = 0.0;
            let mut commands = Vec::new();
            let mut frame = |events| {
                time += 0.03;
                let input = RawInput { time: Some(time), events, ..Default::default() };
                let mut hit = (false, false);
                let mut output = ctx.run_ui(input, |ui| {
                    hit.0 = toolbar_background_clicked(ui, bar, native);
                    hit.1 = ui.interact(control, Id::unique("test_control"), Sense::click()).clicked();
                });
                commands.extend(output.viewport_output[&ViewportId::ROOT].commands.iter().cloned());
                output.textures_delta.clear();
                hit
            };
            frame(Vec::new());
            if native {
                let background = ctx.read_response(Id::unique("toolbar_background")).unwrap();
                assert!(!background.sense.is_focusable() && !background.sense.senses_drag());
            }
            for (pos, expected) in [(empty, (true, false)), (empty, (true, false)), (control.center(), (false, true))] {
                frame(vec![Event::PointerMoved(pos)]);
                frame(vec![button(pos, true)]);
                assert_eq!(frame(vec![button(pos, false)]), expected);
            }
            let moved = empty + vec2(30.0, 0.0);
            frame(vec![Event::PointerMoved(empty)]);
            frame(vec![button(empty, true)]);
            frame(vec![Event::PointerMoved(moved)]);
            frame(vec![button(moved, false)]);
            assert_eq!(commands.contains(&ViewportCommand::StartDrag), !native);
            assert_eq!(commands.contains(&ViewportCommand::Maximized(true)), !native);
        }
    }
}
