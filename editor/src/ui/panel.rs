//! 下部パネル(問題・出力・ターミナル)。
use eframe::egui::{self, Align, Frame, Id, Layout, Margin, Panel, Sense, Stroke, pos2, vec2};

use super::BottomTab;
use super::icons::Icon;
use super::widgets;
use crate::app::App;
use crate::commands::AppAction;
use crate::i18n::t;
use crate::lsp::problems_ui;
use crate::plugin::contrib::ViewLocation;
use crate::theme;

const HEADER: f32 = 34.0;
/// タブ、パンくず、3 行の検索・置換欄と本文の 1 行が残る高さ。
const MIN_EDITOR_HEIGHT: f32 = 188.0;

impl App {
    /// (エラー数, 警告数)。言語サーバーとプラグインの指摘の合計。
    pub(crate) fn problem_counts(&self) -> (usize, usize) {
        let (errors, warnings) = self.lsp.counts();
        let (plugin_errors, plugin_warnings) = self.plugins.diagnostic_counts();
        (errors + plugin_errors, warnings + plugin_warnings)
    }

    /// パネルが画面いっぱいに広がっていて、エディターを描かない。
    pub(crate) fn panel_covers_editor(&self) -> bool {
        self.bottom_open && self.chrome.panel_maximized
    }

    pub(crate) fn bottom_panel(&mut self, ui: &mut egui::Ui, actions: &mut Vec<AppAction>) {
        if !self.bottom_open {
            return;
        }
        let frame = Frame::new().fill(self.theme.panel_bg);
        if self.chrome.panel_maximized {
            egui::CentralPanel::default().frame(frame).show(ui, |ui| self.panel_contents(ui, actions));
        } else {
            let limit = (ui.available_height() - MIN_EDITOR_HEIGHT).max(90.0);
            Panel::bottom("bottom")
                .default_size(250.0)
                .size_range(90.0..=limit)
                .resizable(true)
                .frame(frame)
                .show(ui, |ui| {
                    // 中のスクロール領域の最小高でパネルの上端が動くと、本文が見出しにかぶる。
                    ui.take_available_space();
                    let mut content = ui.new_child(egui::UiBuilder::new().max_rect(ui.max_rect()));
                    self.panel_contents(&mut content, actions);
                });
        }
    }

    fn panel_contents(&mut self, ui: &mut egui::Ui, actions: &mut Vec<AppAction>) {
        self.panel_header(ui);
        Frame::new().inner_margin(Margin { left: 10, right: 4, top: 2, bottom: 2 }).show(ui, |ui| {
            match self.bottom_tab {
                BottomTab::Terminal => self.terminal.ui(ui, &self.theme, self.explorer.root()),
                BottomTab::Problems => {
                    let plugin = self.plugins.all_file_diagnostics();
                    actions.extend(problems_ui(ui, &self.theme, &self.lsp, &plugin, self.explorer.root()));
                }
                BottomTab::Plugin(key) => actions.extend(self.plugin_view_ui(ui, key)),
                BottomTab::Output => {
                    egui::ScrollArea::vertical().min_scrolled_height(0.0).stick_to_bottom(true).auto_shrink(false).show(ui, |ui| {
                        if self.plugins.log_lines().is_empty() {
                            ui.label(
                                egui::RichText::new(t("Output from a plugin's log() and print() appears here."))
                                    .color(self.theme.text_dim),
                            );
                        }
                        for line in self.plugins.log_lines() {
                            ui.add(egui::Label::new(egui::RichText::new(line).monospace()).selectable(true));
                        }
                    });
                }
            }
            ui.take_available_space();
        });
    }

    fn panel_header(&mut self, ui: &mut egui::Ui) {
        let width = ui.available_width();
        let (bar, _) = ui.allocate_exact_size(vec2(width, HEADER), Sense::hover());
        let stroke = Stroke::new(1.0, self.theme.border_soft());
        ui.painter().hline(bar.x_range(), bar.top() + 0.5, stroke);

        let (errors, warnings) = self.problem_counts();
        let mut x = bar.left() + 8.0;
        let mut tabs = vec![
            (BottomTab::Problems, t("Problems").into_owned(), errors + warnings),
            (BottomTab::Output, t("Output").into_owned(), 0),
            (BottomTab::Terminal, t("Terminal").into_owned(), 0),
        ];
        tabs.extend(
            self.plugins
                .views()
                .iter()
                .filter(|v| v.spec.location == ViewLocation::Panel)
                .map(|v| (BottomTab::Plugin(v.key), v.spec.title.clone(), 0)),
        );
        // 右側のボタンと端末の選択欄を先に確保し、足りないときだけタブを一覧にまとめる。
        let terminal = self.bottom_tab == BottomTab::Terminal;
        let controls = if terminal { 120.0 } else { 56.0 };
        let available = bar.right() - 6.0 - controls - x;
        let room = if terminal { (available - 64.0).max(26.0) } else { available };
        let font = theme::semibold(ui.ctx(), 12.0);
        let full_width: f32 = tabs.iter().map(|(_, label, count)| {
            let text = ui.painter().layout_no_wrap(label.clone(), font.clone(), self.theme.text);
            text.size().x + 20.0 + if *count > 0 { 28.0 } else { 0.0 }
        }).sum();
        let mut chosen = None;
        if full_width > room {
            let width = if room < 64.0 { 26.0 } else { room.min(180.0) };
            let selection = egui::Rect::from_min_size(pos2(x, bar.top()), vec2(width, HEADER));
            let labels: Vec<_> = tabs.iter().map(|(_, label, count)| {
                if *count == 0 { label.clone() } else { format!("{label} ({count})") }
            }).collect();
            let selected = tabs.iter().position(|(tab, _, _)| *tab == self.bottom_tab).unwrap_or(0);
            let layout = Layout::left_to_right(Align::Center);
            ui.scope_builder(egui::UiBuilder::new().max_rect(selection).layout(layout), |ui| {
                let list = |ui: &mut egui::Ui| {
                    for (i, label) in labels.iter().enumerate() {
                        if ui.selectable_label(selected == i, label).clicked() {
                            chosen = Some(tabs[i].0);
                            ui.close();
                        }
                    }
                };
                if width < 64.0 {
                    let button = widgets::icon_button(ui, &self.theme, Icon::Menu, &labels[selected]);
                    egui::Popup::menu(&button).show(list);
                } else {
                    egui::ComboBox::from_id_salt("panel-tabs")
                        .selected_text(&labels[selected])
                        .width(width)
                        .truncate()
                        .show_ui(ui, list)
                        .response.on_hover_text(&labels[selected]);
                }
            });
            x += width;
            tabs.clear();
        }
        for (index, (tab, label, count)) in tabs.into_iter().enumerate() {
            let selected = self.bottom_tab == tab;
            let color = if selected { self.theme.text } else { self.theme.text_dim };
            let galley = ui.painter().layout_no_wrap(label, font.clone(), color);
            let badge = if count > 0 { 28.0 } else { 0.0 };
            let text_width = galley.size().x;
            let rect = egui::Rect::from_min_size(pos2(x, bar.top()), vec2(text_width + badge + 16.0, HEADER));
            let response = ui.interact(rect, Id::unique(("panel-tab", index)), Sense::click());
            let hover_t = widgets::ease(ui.ctx(), response.id.with("hover"), response.hovered() && !selected);
            let select_t = widgets::ease(ui.ctx(), response.id.with("select"), selected);
            if hover_t > 0.0 {
                let pill = rect.shrink2(vec2(2.0, 5.0));
                ui.painter().rect_filled(pill, crate::theme::tokens::radius::SM, self.theme.hover.gamma_multiply(hover_t));
            }
            let color = widgets::blend(color, self.theme.text, hover_t);
            let text = pos2(rect.left() + 8.0, rect.center().y - galley.size().y / 2.0);
            ui.painter().galley_with_override_text_color(text, galley, color);
            if count > 0 {
                let center = pos2(rect.left() + 8.0 + text_width + 17.0, rect.center().y);
                widgets::badge(ui.painter(), center, count, self.theme.badge_bg, self.theme.badge_fg);
            }
            if select_t > 0.0 {
                let inset = 8.0 + (1.0 - select_t) * 12.0;
                let line = egui::Rect::from_min_max(
                    pos2(rect.left() + inset, rect.bottom() - 4.0),
                    pos2(rect.right() - inset, rect.bottom() - 2.0),
                );
                ui.painter().rect_filled(line, 1.0, self.theme.accent);
            }
            if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                chosen = Some(tab);
            }
            x = rect.right() + 4.0;
        }

        let actions = egui::Rect::from_min_max(pos2(x, bar.top()), pos2(bar.right() - 6.0, bar.bottom()));
        ui.scope_builder(egui::UiBuilder::new().max_rect(actions), |ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                ui.spacing_mut().button_padding = vec2(6.0, 1.0);
                if widgets::icon_button(ui, &self.theme, Icon::Close, &t("Close Panel")).clicked() {
                    self.bottom_open = false;
                    self.chrome.panel_maximized = false;
                }
                let maximized = self.chrome.panel_maximized;
                let (icon, tip) = if maximized {
                    (Icon::ChevronDown, t("Restore Panel Size"))
                } else {
                    (Icon::ChevronUp, t("Maximize Panel"))
                };
                if widgets::icon_button(ui, &self.theme, icon, &tip).clicked() {
                    self.chrome.panel_maximized = !maximized;
                }
                if terminal {
                    ui.add_space(8.0);
                    self.terminal.header_ui(ui, &self.theme);
                }
            });
        });
        if let Some(tab) = chosen {
            self.bottom_tab = tab;
            if tab == BottomTab::Terminal {
                self.terminal.focus();
            }
        }
    }
}
