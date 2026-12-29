//! 確認ダイアログと、閉じたあとのフォーカス(担当: design エージェント)。
use crate::i18n::{t, tf};

use eframe::egui::{self, Align, Layout, RichText, Sense, vec2};

use super::{App, NewPluginForm};
use crate::plugin::ReviewRequest;
use crate::theme::{self, Theme};
use crate::ui::icons;
use crate::ui::widgets;

pub(crate) enum Dialog {
    CloseDirty(u64),
    Quit,
    /// `close` は、保存できたらタブも閉じる(閉じる途中で出た確認)。
    Overwrite { id: u64, close: bool, review: super::files::OverwriteReview },
    NewPlugin(NewPluginForm),
    Shortcut(super::shortcut_dialog::ShortcutForm),
    ResetShortcuts,
    UpdateConfirm { version: String, destination: String },
    UpdateChangelog(Box<super::changelog::Content>),
    RuntimePluginUpdate { id: String, version: String, generation: u64, details: crate::plugin::RuntimeUpdateDetails },
    /// プラグインの権限の確認。`since` は出した時刻。
    Permission { request: ReviewRequest, since: f64 },
    About,
    LanguageServers(Box<super::lsp_install::Panel>),
    /// フォルダーを信頼するかの確認。
    Trust(crate::trust::FolderReview),
}

/// Shared geometry for every compact warning dialog.
fn warning_triangle(ui: &mut egui::Ui, theme: &Theme) {
    let (rect, _) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::hover());
    let c = rect.center();
    let fill = theme::ensure_contrast(theme.warning, theme.popup_bg, 3.0);
    ui.painter().add(egui::Shape::convex_polygon(vec![
        c + vec2(0.0, -8.0), c + vec2(-9.0, 7.0), c + vec2(9.0, 7.0),
    ], fill, egui::Stroke::NONE));
    let ink = theme::ensure_contrast(egui::Color32::BLACK, fill, 4.5);
    ui.painter().line_segment([c + vec2(0.0, -2.5), c + vec2(0.0, 1.5)], egui::Stroke::new(1.8, ink));
    ui.painter().circle_filled(c + vec2(0.0, 4.5), 1.0, ink);
}

/// LSP の確認と同じコンパクトな警告表示。文章の右端を返す。
pub(super) fn compact_warning_heading(ui: &mut egui::Ui, theme: &Theme, title: &str, detail: &str) -> f32 {
    let title_right = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        warning_triangle(ui, theme);
        ui.add(egui::Label::new(RichText::new(title)
            .size(theme::tokens::text_size::TITLE).strong().color(theme.text)).wrap()).rect.right()
    }).inner;
    ui.add_space(4.0);
    let detail_right = egui::Frame::new().inner_margin(egui::Margin { left: 28, right: 0, top: 0, bottom: 0 }).show(ui, |ui| {
        ui.add(egui::Label::new(RichText::new(detail).color(theme.text_dim)).wrap()).rect.right()
    }).inner;
    title_right.max(detail_right)
}

/// 右寄せのボタンの列。`labels` は左から並ぶ順で、先頭が主な操作。押された番号を返す。
/// 押すと未保存の変更が失われるボタンの名前。
fn discarding(label: &str) -> bool {
    label == t("Don't Save") || label == t("Quit Without Saving") || label == t("Close Without Saving")
}

pub(super) fn buttons(ui: &mut egui::Ui, theme: &Theme, labels: &[&str]) -> Option<usize> {
    let mut pressed = None;
    ui.add_space(18.0);
    let layout = if labels.len() == 1 {
        Layout::top_down(Align::Center)
    } else {
        Layout::right_to_left(Align::Center).with_main_wrap(true)
    };
    ui.allocate_ui_with_layout(vec2(ui.available_width(), 28.0), layout, |ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        for (i, label) in labels.iter().enumerate().rev() {
            // 変更を捨てる選択肢は、取り消せないので赤みのあるボタンにする。
            let variant = if discarding(label) {
                widgets::Variant::Danger
            } else if i == 0 {
                widgets::Variant::Primary
            } else {
                widgets::Variant::Secondary
            };
            if widgets::button_variant(ui, theme, label, variant).clicked() {
                pressed = Some(i);
            }
        }
    });
    pressed
}

fn compact_confirmation_buttons(ui: &mut egui::Ui, theme: &Theme, labels: &[&str]) -> Option<usize> {
    let mut pressed = None;
    ui.add_space(10.0);
    ui.allocate_ui_with_layout(vec2(ui.available_width(), 24.0), Layout::right_to_left(Align::Center).with_main_wrap(true), |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        for (i, label) in labels.iter().enumerate().rev() {
            // 変更を捨てる選択肢は、取り消せないので赤みのあるボタンにする。
            let variant = if discarding(label) {
                widgets::Variant::Danger
            } else if i == 0 {
                widgets::Variant::Primary
            } else {
                widgets::Variant::Secondary
            };
            if widgets::compact_button_variant(ui, theme, label, variant).clicked() {
                pressed = Some(i);
            }
        }
    });
    pressed
}

/// 文章の実際の表示幅にボタン列を揃える。長い訳では折り返す。
fn aligned_confirmation_buttons(ui: &mut egui::Ui, theme: &Theme, text_right: f32, labels: &[&str]) -> Option<usize> {
    let footer_width = (text_right - ui.max_rect().left()).clamp(1.0, ui.available_width().max(1.0));
    ui.allocate_ui_with_layout(vec2(footer_width, 0.0), Layout::top_down(Align::Min), |ui| {
        ui.set_width(footer_width);
        compact_confirmation_buttons(ui, theme, labels)
    }).inner
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RuntimeUpdateAction {
    Update,
    Later,
    ViewChanges,
}

/// Keep untrusted display text inside a bounded, wrapped galley. Elision is
/// purely visual; the tooltip exposes the same sanitized text, never a URL.
fn runtime_bounded_label(ui: &mut egui::Ui, text: &str, font: egui::FontId, color: egui::Color32, rows: usize) {
    let mut job = egui::text::LayoutJob::simple(text.to_owned(), font, color, ui.available_width().max(1.0));
    job.wrap.max_rows = rows;
    let galley = ui.painter().layout_job(job);
    let truncated = galley.elided;
    let response = ui.add(egui::Label::new(galley));
    if truncated { let _ = response.on_hover_text(text); }
}

fn runtime_update_identity(ui: &mut egui::Ui, theme: &Theme, id: &str, details: &crate::plugin::RuntimeUpdateDetails, compact: bool) {
    let id_font = theme::semibold(ui.ctx(), 16.0);
    runtime_bounded_label(ui, id, id_font, theme.text, if compact { 1 } else { 2 });
    if !details.description.is_empty() {
        runtime_bounded_label(ui, &details.description, egui::FontId::proportional(13.5),
            theme::ensure_contrast(theme.text_dim, theme.popup_bg, 5.0), if compact { 1 } else { 2 });
    }
}

fn runtime_version_value(ui: &mut egui::Ui, theme: &Theme, version: &str, emphasized: bool, width: f32) {
    let size = if emphasized { 15.5 } else { 15.0 };
    let font = |size| if emphasized { theme::semibold(ui.ctx(), size) } else { egui::FontId::proportional(size) };
    let measured = ui.painter().layout_no_wrap(version.to_owned(), font(size), theme.text).size().x;
    let fit = (size * (width / measured.max(1.0)).min(1.0)).max(11.0);
    let fitted = font(fit);
    ui.add(egui::Label::new(RichText::new(version).font(fitted).color(theme.text)).wrap());
}

fn runtime_update_versions(ui: &mut egui::Ui, theme: &Theme, previous: &str, next: &str, compact: bool) {
    egui::Frame::new().fill(theme.raised(theme.popup_bg, 0.025))
        .stroke(egui::Stroke::new(1.0, theme.border_strong()))
        .corner_radius(6.0).inner_margin(egui::Margin::symmetric(9, if compact { 5 } else { 7 }))
        .show(ui, |ui| {
            let available = ui.available_width();
            let secondary = theme::ensure_contrast(theme.text_dim, theme.popup_bg, 4.5);
            // These two security-sensitive metadata labels deliberately remain
            // literal English; a translation cannot invert before/after.
            if available >= 140.0 {
                let col = ((available - 24.0 - 16.0) / 2.0).max(1.0);
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.allocate_ui_with_layout(vec2(col, 0.0), Layout::top_down(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(RichText::new("Current").size(11.5).color(secondary));
                        runtime_version_value(ui, theme, previous, false, col);
                    });
                    ui.allocate_ui_with_layout(vec2(24.0, 0.0), Layout::top_down(Align::Center), |ui| {
                        ui.add_space(14.0);
                        ui.label(RichText::new("→").size(16.0).color(secondary));
                    });
                    ui.allocate_ui_with_layout(vec2(col, 0.0), Layout::top_down(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(RichText::new("New").size(11.5).color(secondary));
                        runtime_version_value(ui, theme, next, true, col);
                    });
                });
            } else {
                // At exceptionally narrow widths show both exact versions
                // vertically rather than letting them overlap or be truncated.
                for (label, value, emphasis) in [("Current", previous, false), ("New", next, true)] {
                    ui.label(RichText::new(label).size(11.5).color(secondary));
                    let width = ui.available_width();
                    runtime_version_value(ui, theme, value, emphasis, width);
                }
            }
        });
}

fn runtime_changes_link(ui: &mut egui::Ui, theme: &Theme, label: &str, rect: egui::Rect) -> bool {
    let link_color = ui.visuals().hyperlink_color;
    let resting = theme::ensure_contrast(theme::mix(link_color, theme.text_dim, 0.30), theme.popup_bg, 4.5);
    let hovering = ui.input(|i| i.pointer.hover_pos().is_some_and(|p| rect.contains(p)));
    let chosen = if hovering { link_color } else { resting };
    // Link styling is scoped to its own child UI, never the global theme.
    ui.style_mut().visuals.hyperlink_color = chosen;
    ui.link(RichText::new(label).size(13.0).color(chosen)).clicked()
}

fn runtime_update_footer(ui: &mut egui::Ui, theme: &Theme, compact: bool) -> Option<RuntimeUpdateAction> {
    let link_label = t("View changes");
    let update = t("Update Plugin");
    let later = t("Not Now");
    let link_size = ui.painter().layout_no_wrap(link_label.to_string(), egui::FontId::proportional(13.0),
        ui.visuals().hyperlink_color).size();
    let button_width = |label: &str| {
        (ui.painter().layout_no_wrap(label.to_owned(), theme::Scale::Body.font(ui.ctx()), theme.text).size().x + 16.0).max(60.0)
    };
    let inline = ui.available_width() >= link_size.x + 8.0 + button_width(&update) + 6.0 + button_width(&later);
    let mut action = None;
    let mut link_clicked = false;
    let mut link_rendered = false;
    ui.add_space(if compact { 7.0 } else { 10.0 });
    if !inline {
        // Keep the link and both actions reachable on unusually narrow windows.
        ui.scope(|ui| {
            let rect = egui::Rect::from_min_size(ui.next_widget_position(), link_size);
            link_clicked = runtime_changes_link(ui, theme, &link_label, rect);
            link_rendered = true;
        });
        ui.add_space(2.0);
    }
    ui.allocate_ui_with_layout(vec2(ui.available_width(), 24.0), Layout::right_to_left(Align::Center).with_main_wrap(true), |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let footer_left = ui.max_rect().left();
        let later_response = widgets::compact_button_variant(ui, theme, &later, widgets::Variant::Secondary);
        let update_response = widgets::compact_button_variant(ui, theme, &update, widgets::Variant::Primary);
        if later_response.clicked() { action = Some(RuntimeUpdateAction::Later); }
        else if update_response.clicked() { action = Some(RuntimeUpdateAction::Update); }
        if inline {
            let buttons = later_response.rect.union(update_response.rect);
            if footer_left + link_size.x + 8.0 <= buttons.left() {
                let rect = egui::Rect::from_min_size(
                    egui::pos2(footer_left, buttons.center().y - link_size.y / 2.0), link_size);
                let mut link_ui = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(Layout::left_to_right(Align::Center)));
                link_clicked = runtime_changes_link(&mut link_ui, theme, &link_label, rect);
                link_rendered = true;
            }
        }
    });
    if !link_rendered {
        // Font metrics/rounding may differ from the preflight estimate. Never
        // lose the release link just because the measured row did not fit.
        ui.add_space(2.0);
        ui.scope(|ui| {
            let rect = egui::Rect::from_min_size(ui.next_widget_position(), link_size);
            link_clicked = runtime_changes_link(ui, theme, &link_label, rect);
        });
    }
    // Even if input contains two clicks in a pass, a link activation cannot
    // simultaneously authorize executable code.
    if link_clicked { Some(RuntimeUpdateAction::ViewChanges) } else { action }
}

fn runtime_update_content(ui: &mut egui::Ui, theme: &Theme, id: &str, version: &str,
    details: &crate::plugin::RuntimeUpdateDetails) -> Option<RuntimeUpdateAction>
{
    let screen_height = ui.ctx().content_rect().height();
    let compact = screen_height < 330.0;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        warning_triangle(ui, theme);
        ui.add(egui::Label::new(RichText::new(t("Update official plugin?"))
            .font(theme::semibold(ui.ctx(), 16.5)).color(theme.text)).wrap());
    });
    ui.add_space(if compact { 4.0 } else { 10.0 });
    if compact {
        // The ID/description can scroll at very short heights. Keep the
        // version comparison, executable-code warning and footer outside
        // the scroll area so the user's decision remains visible.
        egui::ScrollArea::vertical().id_salt("official_update_identity")
            .max_height((screen_height - 232.0).clamp(18.0, 74.0))
            .auto_shrink([false, true]).show(ui, |ui| runtime_update_identity(ui, theme, id, details, true));
    } else {
        runtime_update_identity(ui, theme, id, details, false);
    }
    ui.add_space(if compact { 3.0 } else { 7.0 });
    runtime_update_versions(ui, theme, &details.installed_version, version, compact);
    ui.add_space(if compact { 3.0 } else { 6.0 });
    let (divider, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(divider.x_range(), divider.center().y, egui::Stroke::new(1.0, theme.border_strong()));
    ui.add_space(if compact { 3.0 } else { 6.0 });
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        let body = theme::ensure_contrast(theme.text, theme.popup_bg, 7.0);
        for line in [t("This plugin can run code on your computer."), t("Permissions will be reviewed again before it runs.")] {
            ui.add(egui::Label::new(RichText::new(line).size(if compact { 13.0 } else { 14.0 }).color(body)).wrap());
        }
    });
    runtime_update_footer(ui, theme, compact)
}

/// Show the destination literally, making control characters and invisible text visible.
fn display_update_destination(path: &str) -> String {
    if !path.chars().any(|c| c.is_control() || crate::i18n::is_hidden(c)) {
        return path.to_owned();
    }
    let mut visible = String::with_capacity(path.len());
    for c in path.chars() {
        if c.is_control() || crate::i18n::is_hidden(c) {
            visible.extend(c.escape_unicode());
        } else {
            visible.push(c);
        }
    }
    visible
}

/// Keep the exact count, but remember only documents whose names can be displayed.
#[derive(Default)]
struct QuitFileList {
    count: usize,
    first: [usize; 32],
}

impl QuitFileList {
    fn collect(indices: impl Iterator<Item = usize>) -> Self {
        let mut list = Self::default();
        for index in indices {
            if let Some(slot) = list.first.get_mut(list.count) {
                *slot = index;
            }
            list.count += 1;
        }
        list
    }

    fn label(&self, limit: usize, separator: &str, more_separator: &str, mut name: impl FnMut(usize) -> String) -> String {
        let shown = self.count.min(self.first.len()).min(limit);
        let mut text = String::new();
        for &index in &self.first[..shown] {
            if !text.is_empty() {
                text.push_str(separator);
            }
            text.push_str(&name(index));
        }
        if self.count > shown {
            text.push_str(more_separator);
            text.push_str(&tf("+{count} more", &[("count", &(self.count - shown))]));
        }
        text
    }
}

impl App {
    /// ダイアログの表示中は、パレットも下の入力欄もキーを受け取らないようにする。
    pub(crate) fn yield_to_dialog(&mut self, ctx: &egui::Context) {
        if self.dialog.is_none() {
            self.dialog_shown = false;
            return;
        }
        self.palette.close();
        // モーダルが効くのは次のフレームからなので、出した時点でフォーカスを外しておく。
        if !self.dialog_shown
            && let Some(id) = ctx.memory(|m| m.focused())
        {
            ctx.memory_mut(|m| m.surrender_focus(id));
        }
    }

    /// パレットやダイアログを閉じたら、出す前に使っていた欄へフォーカスを戻す。
    pub(crate) fn restore_focus(&mut self, ctx: &egui::Context, focus_before: Option<egui::Id>) {
        if self.palette.is_open() || self.dialog.is_some() || self.git.dialog_open() || self.plugins.has_dialog() || self.lsp_feature_blocks_editor() {
            self.overlay.get_or_insert(focus_before);
            return;
        }
        let Some(before) = self.overlay.take() else { return };
        // 実行した操作(検索欄を出すなど)が移した先は、そのままにする。
        if ctx.memory(|m| m.focused()).is_some() {
            return;
        }
        // 元の欄(本文の検索欄、コミットメッセージ、ターミナルなど)へ戻す。本文へ移すと、
        // 欄に打つつもりの文字がファイルに入る。欄がもうなければ egui が手放すので、本文が受け取る。
        if let Some(id) = before {
            ctx.memory_mut(|m| m.request_focus(id));
        }
        self.groups[self.focused].editor.focus_if_free();
        ctx.request_repaint();
    }

    fn close_after_save(&mut self, id: u64) {
        if self.index_of(id).is_some_and(|i| self.changed_after_save(i)) {
            self.notify(t("The file was not closed because a plugin changed its content while saving."));
        } else {
            self.close_doc(id);
        }
    }

    fn can_present_update(&self, ctx: &egui::Context) -> bool {
        #[cfg(target_os = "macos")]
        if self.mac_close.parked || self.mac_close.park_approved || self.mac_close.requested.is_some()
            || self.mac_close.prompt.is_some()
            || self.native_menus.as_ref().is_some_and(|m| !m.root_is_interactive())
        { return false; }

        !self.quit_confirmed && !self.modal_open(ctx) && !self.explorer.delete_dialog_open()
            && !self.is_composing()
            // Other text fields can own OS preedit independently of the code editor.
            && (ctx.output(|o| o.ime.is_none()) || self.groups.iter().any(|g| g.editor.has_focus(ctx)))
            && !ctx.memory(|m| m.focused()).is_some_and(|id| crate::ui::search_menu_edit::composing(ctx, id))
            && !egui::Popup::is_any_open(ctx)
            && ctx.input(|i| i.focused && !i.viewport().close_requested() && !i.pointer.any_down()
                && i.raw.dropped_files.is_empty() && i.raw.events.iter().all(|event| matches!(event,
                    egui::Event::PointerMoved(_) | egui::Event::PointerGone | egui::Event::MouseMoved(_)
                    | egui::Event::WindowFocused(true))))
    }

    /// Never steal an existing confirmation or inherit the click that opened another control.
    pub(super) fn queue_update_dialog(&mut self, ctx: &egui::Context) {
        let notes = self.updates.changelog();
        let offer = self.updates.offer();
        let runtime = self.plugins.runtime_update_offer();
        if (notes.is_some() || (offer.is_some() || runtime.is_some()) && self.settings.auto_update && !self.settings_broken)
            && self.can_present_update(ctx)
        {
            self.dialog = if let Some(notes) = notes {
                Some(Dialog::UpdateChangelog(Box::new(super::changelog::Content::parse(notes, &crate::i18n::effective_language()))))
            } else {
                offer.zip(self.updates.offer_destination()).map(|(v, destination)| Dialog::UpdateConfirm {
                    version: v.to_owned(), destination,
                }).or_else(|| runtime.and_then(|(id, version, generation)| {
                    let details = self.plugins.runtime_update_details()?;
                    Some(Dialog::RuntimePluginUpdate { id: id.to_owned(), version: version.to_owned(), generation, details })
                }))
            };
        }
    }

    pub(crate) fn dialogs(&mut self, ctx: &egui::Context) {
        // パネルの描画中に開いたダイアログのぶん。
        self.yield_to_dialog(ctx);
        let Some(mut dialog) = self.dialog.take() else { return };
        let mut keep = true;
        let mut cancelled = false;
        let mut accept_update = false;
        let theme = self.theme.clone();
        let frame = theme.popup_frame().inner_margin(match &dialog { Dialog::CloseDirty(_) | Dialog::Overwrite { .. } | Dialog::Trust(_) | Dialog::Permission { .. } => 14.0, Dialog::UpdateChangelog(_) => super::changelog::margin(ctx), Dialog::UpdateConfirm { .. } | Dialog::RuntimePluginUpdate { .. } | Dialog::Quit => 16.0, Dialog::Shortcut(_) | Dialog::ResetShortcuts => 16.0, _ => 20.0 });
        let modal = egui::Modal::new(egui::Id::unique("dialog"))
            .frame(frame)
            .backdrop_color(theme.modal_backdrop())
            .show(ctx, |ui| {
                ui.set_width(match &dialog { Dialog::CloseDirty(_) | Dialog::Overwrite { .. } | Dialog::Trust(_) => 330.0, Dialog::Permission { .. } => (ctx.content_rect().width() - 40.0).clamp(1.0, 430.0), Dialog::RuntimePluginUpdate { .. } => (ctx.content_rect().width() - 48.0).clamp(1.0, 380.0), Dialog::UpdateConfirm { .. } => (ctx.content_rect().width() - 48.0).clamp(1.0, 360.0), Dialog::UpdateChangelog(_) => super::changelog::width(ctx), Dialog::LanguageServers(_) => (ctx.content_rect().width() - 48.0).clamp(1.0, 590.0), Dialog::Quit => 356.0, Dialog::Shortcut(_) => 368.0, Dialog::ResetShortcuts => 330.0, _ => 420.0 });
                match &mut dialog {
                    Dialog::CloseDirty(id) => {
                        let id = *id;
                        let Some(i) = self.index_of(id) else {
                            keep = false;
                            return;
                        };
                        let text_right = compact_warning_heading(
                            ui,
                            &theme,
                            &tf("Do you want to save the changes to {name}?", &[("name", &self.docs[i].name())]),
                            &t("Your changes will be lost if you don't save."),
                        );
                        let result = aligned_confirmation_buttons(ui, &theme, text_right, &[&t("Save"), &t("Don't Save"), &t("Cancel")]);
                        match result {
                            Some(0) => {
                                keep = false;
                                if self.save(i, false, false) {
                                    self.close_after_save(id);
                                } else if let Some(Dialog::Overwrite { close, .. }) = &mut self.dialog {
                                    // 上書きを確かめてから閉じる。
                                    *close = true;
                                } else if self.dialog.is_none() {
                                    // 保存先の選択をやめた、または失敗した。残りも閉じない。
                                    cancelled = true;
                                }
                            }
                            Some(1) => {
                                keep = false;
                                self.close_doc(id);
                            }
                            Some(_) => {
                                keep = false;
                                cancelled = true;
                            }
                            None => {}
                        }
                    }
                    Dialog::Quit => {
                        let window_close = self.closing_window_only();
                        let files = QuitFileList::collect((0..self.docs.len()).filter(|&i| self.changed_after_save(i)));
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            let (rect, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
                            let c = rect.center();
                            let triangle = theme::ensure_contrast(theme.warning, theme.popup_bg, 3.0);
                            ui.painter().add(egui::Shape::convex_polygon(vec![
                                c + vec2(0.0, -9.0), c + vec2(-10.0, 8.0), c + vec2(10.0, 8.0),
                            ], triangle, egui::Stroke::NONE));
                            let ink = theme::ensure_contrast(egui::Color32::BLACK, triangle, 4.5);
                            ui.painter().line_segment([c + vec2(0.0, -3.0), c + vec2(0.0, 2.0)], egui::Stroke::new(1.8, ink));
                            ui.painter().circle_filled(c + vec2(0.0, 5.0), 1.0, ink);
                            ui.add(egui::Label::new(RichText::new(if window_close { t("Close window with unsaved changes?") } else { t("Quit with unsaved changes?") })
                                .size(theme::tokens::text_size::TITLE).strong().color(theme.text)).wrap());
                        });
                        ui.add_space(4.0);
                        egui::Frame::new().inner_margin(egui::Margin { left: 32, right: 0, top: 0, bottom: 0 }).show(ui, |ui| {
                            egui::Frame::new().inner_margin(egui::Margin { left: 6, right: 0, top: 0, bottom: 0 }).show(ui, |ui| {
                                let count = if files.count == 1 {
                                    t("1 unsaved file").into_owned()
                                } else {
                                    tf("{count} unsaved files", &[("count", &files.count)])
                                };
                                ui.label(RichText::new(count).color(theme.text));
                            });
                            ui.add_space(4.0);
                            egui::Frame::new().fill(theme.widget_bg)
                                .stroke(egui::Stroke::new(1.0, theme.border_soft()))
                                .corner_radius(theme::tokens::radius::SM)
                                .inner_margin(theme::tokens::space::MD).show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    let detail = files.label(3, ", ", " ", |i| self.docs[i].name());
                                    ui.add(egui::Label::new(RichText::new(detail).color(theme.text_dim)).truncate())
                                        .on_hover_ui(|ui| {
                                            let tooltip = files.label(32, "\n", "\n", |i| self.docs[i].name());
                                            ui.add(egui::Label::new(tooltip).wrap());
                                        });
                                });
                        });
                        let save = if window_close { t("Save All and Close") } else { t("Save All and Quit") };
                        let discard = if window_close { t("Close Without Saving") } else { t("Quit Without Saving") };
                        match compact_confirmation_buttons(ui, &theme, &[&save, &discard, &t("Cancel")]) {
                            Some(0) => {
                                keep = false;
                                if self.save_all() {
                                    if (0..self.docs.len()).any(|i| self.changed_after_save(i)) {
                                        self.notify(
                                            if window_close { t("The window did not close because a plugin changed content while saving.") }
                                            else { t("The editor did not quit because a plugin changed content while saving.") },
                                        );
                                    } else {
                                        self.confirm_close(ctx);
                                    }
                                }
                            }
                            Some(1) => {
                                keep = false;
                                self.confirm_close(ctx);
                            }
                            Some(_) => keep = false,
                            None => {}
                        }
                    }
                    Dialog::Trust(review) => {
                        let detail = format!(
                            "{}\n\n{}",
                            review.canonical,
                            t("Trusting a folder lets language servers (including build scripts and macros) and git hooks and filters run without asking. Only trust folders whose authors you trust.")
                        );
                        let text_right = compact_warning_heading(ui, &theme, &t("Do you trust this folder?"), &detail);
                        match aligned_confirmation_buttons(ui, &theme, text_right, &[&t("Trust"), &t("Cancel")]) {
                            Some(0) => {
                                keep = false;
                                self.grant_folder_review(review);
                            }
                            Some(_) => keep = false,
                            None => {}
                        }
                    }
                    Dialog::Overwrite { id, close, review } => {
                        let Some(i) = self.index_of(*id) else {
                            keep = false;
                            return;
                        };
                        let text_right = compact_warning_heading(
                            ui,
                            &theme,
                            &tf("{name} was changed outside the editor. Overwrite it?", &[("name", &self.docs[i].name())]),
                            &crate::shortcuts::native_hint(t("Overwriting discards the outside changes. If you reload instead, you can get your edits back with Undo (Ctrl+Z).")),
                        );
                        let choice = aligned_confirmation_buttons(ui, &theme, text_right, &[&t("Overwrite"), &t("Reload from Disk"), &t("Cancel")]);
                        if matches!(choice, Some(0 | 1)) && !review.matches(&self.docs[i]) {
                            // The earlier click cannot authorize an overwrite/reload of a different version.
                            // Leave both copies alone and cancel any queued close.
                            keep = false;
                            cancelled = true;
                            let reason = std::io::Error::from(std::io::ErrorKind::Interrupted);
                            self.notify(if choice == Some(0) { tf("Cannot save: {error}", &[("error", &reason)]) }
                                else { tf("Cannot reload: {error}", &[("error", &reason)]) });
                            return;
                        }
                        match choice {
                            Some(0) => {
                                keep = false;
                                let (id, close) = (*id, *close);
                                if !self.save_at(i, review.target().to_owned(), true, false) {
                                    // 保存できなければ、残りも閉じない。
                                    cancelled = true;
                                } else if close {
                                    self.close_after_save(id);
                                }
                            }
                            Some(1) => {
                                keep = false;
                                // 閉じる途中だった場合も、読み込んだ内容は見えるように残す。
                                cancelled = true;
                                if let Err(e) = self.docs[i].reload() {
                                    self.notify(tf("Cannot reload: {error}", &[("error", &e)]));
                                }
                            }
                            Some(_) => {
                                keep = false;
                                cancelled = true;
                            }
                            None => {}
                        }
                    }
                    Dialog::UpdateConfirm { version, destination } => {
                        if !self.settings.auto_update || self.settings_broken || self.updates.offer() != Some(version.as_str())
                            || self.updates.offer_destination().as_deref() != Some(destination.as_str())
                        {
                            keep = false;
                            return;
                        }
                        compact_warning_heading(ui, &theme,
                            &tf("Update RustCode to {version}?", &[("version", &version.as_str())]),
                            &t("Install the verified update when you quit RustCode. The previous version is retained for recovery."));
                        ui.add_space(8.0);
                        egui::Frame::new().fill(theme.widget_bg)
                            .stroke(egui::Stroke::new(1.0, theme.widget_border))
                            .corner_radius(4.0).inner_margin(8.0).show(ui, |ui| {
                                egui::ScrollArea::vertical().id_salt("update_destination")
                                    .max_height((ctx.content_rect().height() - 210.0).clamp(24.0, 95.0)).show(ui, |ui| {
                                        ui.add(egui::Label::new(display_update_destination(destination)).wrap());
                                    });
                            });
                        if let Some(index) = compact_confirmation_buttons(ui, &theme, &[&t("Download update"), &t("Cancel")]) {
                            accept_update = index == 0;
                            keep = false;
                        }
                    }
                    Dialog::RuntimePluginUpdate { id, version, generation, details } => {
                        if !self.settings.auto_update || self.settings_broken
                            || self.plugins.runtime_update_offer() != Some((id.as_str(), version.as_str(), *generation))
                        {
                            keep = false;
                            return;
                        }
                        match runtime_update_content(ui, &theme, id, version, details) {
                            Some(RuntimeUpdateAction::Update) => { accept_update = true; keep = false; }
                            Some(RuntimeUpdateAction::Later) => { keep = false; }
                            Some(RuntimeUpdateAction::ViewChanges) => {
                                // This action does not consume or approve the offer.
                                ctx.open_url(egui::OpenUrl::new_tab(details.release_url.clone()));
                            }
                            None => {}
                        }
                    }
                    Dialog::UpdateChangelog(content) => {
                        if self.updates.changelog().is_none() { keep = false; return; }
                        match super::changelog::show(ui, &theme, content) {
                            Some(super::changelog::Action::Close) => keep = false,
                            Some(super::changelog::Action::ViewFull) => {
                                if let Some(url) = super::changelog::release_url() {
                                    ctx.open_url(egui::OpenUrl::new_tab(url));
                                }
                            }
                            None => {}
                        }
                    }
                    Dialog::LanguageServers(panel) => {
                        let (open, installed, resolved) = panel.show(&mut self.lsp_provision, ui, &theme, ctx);
                        keep = open;
                        if resolved && !self.settings.lsp_setup_seen {
                            self.settings.lsp_setup_seen = true;
                            self.save_settings();
                        }
                        if installed {
                            self.restart_lsp();
                            self.lsp.invalidate_discovery();
                        }
                    }
                    Dialog::NewPlugin(form) => keep = self.new_plugin_dialog(ui, &theme, ctx, form),
                    Dialog::Shortcut(form) => keep = self.shortcut_dialog(ui, &theme, ctx, form),
                    Dialog::ResetShortcuts => {
                        compact_warning_heading(ui, &theme, &t("Reset all shortcuts?"),
                            &if self.settings_broken {
                                t("settings.json has a syntax error. Settings will not be rewritten until you fix and save it.")
                            } else {
                                t("All custom shortcuts will return to their defaults.")
                            });
                        match compact_confirmation_buttons(ui, &theme, &[&t("Reset all"), &t("Cancel")]) {
                            Some(0) => keep = !self.reset_all_shortcuts(ctx),
                            Some(_) => keep = false,
                            None => {}
                        }
                    }
                    Dialog::Permission { request, since } => {
                        keep = self.permission_dialog(ui, &theme, ctx, request, *since);
                    }
                    Dialog::About => {
                        ui.vertical_centered(|ui| {
                            let (rect, _) = ui.allocate_exact_size(vec2(72.0, 72.0), Sense::hover());
                            icons::app_logo(ui.painter(), rect);
                            ui.add_space(10.0);
                            let font = theme::semibold(ui.ctx(), 20.0);
                            ui.label(RichText::new("RustCode").font(font));
                            ui.label(
                                RichText::new(tf("Version {version}", &[("version", &env!("CARGO_PKG_VERSION"))]))
                                    .color(theme.text_dim),
                            );
                            ui.add_space(8.0);
                            ui.label(t("A code editor built with Rust and egui."));
                            ui.label(t("Plugins can be written as Rhai scripts or in other languages."));
                        });
                        if buttons(ui, &theme, &[&t("Close")]).is_some() {
                            keep = false;
                        }
                    }
                }
            });
        // Esc を取り除く呼び出しなので、一度だけ調べる。
        let dismissed = modal.should_close();
        if !keep || dismissed {
            match &dialog {
                Dialog::UpdateConfirm { version, destination } if self.updates.offer() == Some(version.as_str())
                    && self.updates.offer_destination().as_deref() == Some(destination.as_str()) => {
                    let enabled = self.settings.auto_update && !self.settings_broken;
                    if let Some(message) = self.updates.confirm(ctx, enabled, accept_update && !dismissed) {
                        self.notify(message);
                    }
                }
                Dialog::RuntimePluginUpdate { id, version, generation, .. }
                    if self.plugins.runtime_update_offer() == Some((id.as_str(), version.as_str(), *generation)) => {
                    // The offer may be withdrawn, the setting disabled or the window
                    // closed in the same frame as input. None authorizes executable code.
                    let accepted = accept_update && !dismissed && self.settings.auto_update && !self.settings_broken
                        && !self.quit_confirmed && !self.is_composing()
                        && !self.plugins.has_dialog() && !self.git.dialog_open()
                        && !self.explorer.delete_dialog_open()
                        && ctx.input(|i| i.focused && !i.viewport().close_requested());
                    #[cfg(target_os = "macos")]
                    let accepted = accepted && !self.mac_close.parked && !self.mac_close.park_approved
                        && self.mac_close.requested.is_none() && self.mac_close.prompt.is_none();
                    if accepted {
                        match self.plugins.confirm_runtime_update() {
                            Ok(message) => {
                                self.apply_theme(ctx);
                                let context = self.editor_context();
                                let effects = self.plugins.updated_plugin_startup(id, &context);
                                self.apply_effects(effects, false);
                                self.notify(message);
                            }
                            Err(error) => {
                                if error.restarted {
                                    self.apply_theme(ctx);
                                    let context = self.editor_context();
                                    let effects = self.plugins.updated_plugin_startup(id, &context);
                                    self.apply_effects(effects, false);
                                }
                                self.notify(tf("Could not update official plugin: {error}", &[("error", &error.message)]));
                            }
                        }
                    } else {
                        self.plugins.dismiss_runtime_update();
                    }
                }
                Dialog::UpdateChangelog(_) => { self.updates.acknowledge_changelog(); }
                Dialog::LanguageServers(panel) if panel.onboarding && !self.settings.lsp_setup_seen => {
                    self.settings.lsp_setup_seen = true;
                    self.save_settings();
                }
                _ => {}
            }
        }
        if cancelled || dismissed {
            self.cancel_close_queue();
        }
        // Esc や外のクリックは「許可しない」と同じ。
        if dismissed && let Dialog::Permission { request, .. } = &dialog {
            self.plugins.decline(&request.id);
        }
        // 処理中に別のダイアログ(上書き確認など)が開いた場合はそちらを残す。
        if keep && !dismissed && self.dialog.is_none() {
            self.dialog = Some(dialog);
        }
        // 閉じたダイアログの入力欄にフォーカスが残らないようにする。
        if self.dialog.is_none()
            && let Some(id) = ctx.memory(|m| m.focused())
        {
            ctx.memory_mut(|m| m.surrender_focus(id));
        }
        #[cfg(target_os = "macos")]
        if !matches!(self.dialog, Some(Dialog::Quit)) {
            self.mac_close.prompt = None;
        }
        self.dialog_shown = self.dialog.is_some();
    }
}

#[cfg(test)]
mod quit_design_tests {
    use super::*;
    use super::super::tests::Harness;

    #[test]
    fn stale_overwrite_choice_preserves_new_disk_contents_and_local_edits() {
        use eframe::egui::{Event, PointerButton};
        let dir = crate::paths::TempDir::new("stale-overwrite");
        let path = dir.file("note.txt", "original");
        let mut h = Harness::new();
        assert!(h.app.open_file(&path));
        let i = h.app.active_text_doc().unwrap();
        h.app.docs[i].text = "local edits".into();
        std::fs::write(&path, "external v1").unwrap();
        assert!(!h.app.save(i, false, false));
        h.idle();
        h.idle();
        let pos = h.text_position("Overwrite").unwrap();
        std::fs::write(&path, "external v2").unwrap();
        h.frame(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            h.frame(vec![Event::PointerButton {
                pos, button: PointerButton::Primary, pressed, modifiers: Default::default(),
            }]);
        }
        assert!(h.app.dialog.is_none());
        assert_eq!(h.app.docs[i].text, "local edits");
        assert!(h.app.docs[i].is_dirty());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "external v2");
    }

    #[test]
    fn update_path_display_preserves_visible_text_and_escapes_hidden_characters() {
        let path = r"C:\Users\RustCode 0.4.0";
        assert_eq!(display_update_destination(path), path);
        assert_eq!(display_update_destination("folder/日本語\u{202e}\n"), r"folder/日本語\u{202e}\u{a}");
    }

    #[test]
    fn language_packs_cannot_disguise_update_approval() {
        for label in [
            "Update RustCode to {version}?",
            "Install the verified update when you quit RustCode. The previous version is retained for recovery.",
            "Download update",
            "Update official plugin?",
            "This plugin can run code on your computer.",
            "Permissions will be reviewed again before it runs.",
            "View changes",
            "Update Plugin",
        ] {
            assert!(crate::i18n::is_locked(label), "{label}");
        }
    }

    fn fixture_runtime_update_details() -> crate::plugin::RuntimeUpdateDetails {
        crate::plugin::RuntimeUpdateDetails {
            installed_version: "1.0.0".into(),
            description: "Adds formatting and code actions.".into(),
            release_url: "https://github.com/nmk-3/RustCode-Plugins/releases/tag/v1.2.0".into(),
        }
    }

    fn runtime_update_text(shapes: &[egui::epaint::ClippedShape], label: &str, screen: egui::Rect) -> Option<egui::Rect> {
        fn find(shape: &egui::Shape, label: &str, clip: egui::Rect) -> Option<egui::Rect> {
            match shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    let rect = text.visual_bounding_rect();
                    (clip.contains(rect.min) && clip.contains(rect.max)).then_some(rect)
                }
                egui::Shape::Vec(items) => items.iter().find_map(|item| find(item, label, clip)),
                _ => None,
            }
        }
        shapes.iter().find_map(|item| find(&item.shape, label, screen.intersect(item.clip_rect)))
    }

    #[test]
    fn runtime_update_link_is_not_an_approval_or_dismissal() {
        let ctx = egui::Context::default();
        let theme = Theme::dark_modern();
        theme.apply(&ctx);
        let details = fixture_runtime_update_details();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(640.0, 400.0));
        let render = |time, events| {
            let mut action = None;
            let mut dismissed = false;
            let mut out = ctx.run_ui(egui::RawInput {
                screen_rect: Some(screen), time: Some(time), focused: true, events, ..Default::default()
            }, |ui| {
                let modal = egui::Modal::new(egui::Id::unique("official-test-link"))
                    .frame(theme.popup_frame().inner_margin(16.0))
                    .backdrop_color(theme.modal_backdrop())
                    .show(ui.ctx(), |ui| {
                        ui.set_width((ctx.content_rect().width() - 48.0).clamp(1.0, 380.0));
                        runtime_update_content(ui, &theme, "sample-tool", "1.2.0", &details)
                    });
                action = modal.inner;
                dismissed = modal.should_close();
            });
            out.textures_delta.clear();
            (out, action, dismissed)
        };
        let mut link = None;
        for frame in 0..6 {
            let (out, action, dismissed) = render(f64::from(frame) * 0.1, Vec::new());
            assert!(action.is_none() && !dismissed);
            link = runtime_update_text(&out.shapes, "View changes", screen);
        }
        let link = link.expect("the visible official release link").center();
        let (_, action, dismissed) = render(0.7, vec![egui::Event::PointerMoved(link)]);
        assert!(action.is_none() && !dismissed);
        let click = |pressed| egui::Event::PointerButton { pos: link, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let (_, action, dismissed) = render(0.8, vec![click(true)]);
        assert!(action.is_none() && !dismissed);
        let (_, action, dismissed) = render(0.9, vec![click(false)]);
        assert_eq!(action, Some(RuntimeUpdateAction::ViewChanges));
        assert!(!dismissed, "opening release notes must leave the update confirmation open");
    }

    #[test]
    fn runtime_update_long_metadata_leaves_versions_warning_and_footer_visible() {
        for size in [vec2(640.0, 400.0), vec2(320.0, 260.0), vec2(305.0, 320.0), vec2(290.0, 320.0)] {
            let ctx = egui::Context::default();
            let theme = Theme::dark_modern();
            theme.apply(&ctx);
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            let mut details = fixture_runtime_update_details();
            details.installed_version = "65535.65535.65534".into();
            details.description = "A long description that must not cover the warning. ".repeat(5);
            let id = "p".repeat(64);
            let mut last = None;
            for frame in 0..8 {
                let mut out = ctx.run_ui(egui::RawInput {
                    screen_rect: Some(screen), time: Some(f64::from(frame) * 0.1), focused: true, ..Default::default()
                }, |ui| {
                    let _ = egui::Modal::new(egui::Id::unique("official-test-narrow"))
                        .frame(theme.popup_frame().inner_margin(16.0))
                        .backdrop_color(theme.modal_backdrop())
                        .show(ui.ctx(), |ui| {
                            ui.set_width((ctx.content_rect().width() - 48.0).clamp(1.0, 380.0));
                            runtime_update_content(ui, &theme, &id, "65535.65535.65535", &details)
                        });
                });
                out.textures_delta.clear();
                last = Some(out);
            }
            let output = last.unwrap();
            let rect = |text| runtime_update_text(&output.shapes, text, screen)
                .unwrap_or_else(|| panic!("clipped/missing {text:?} at {size:?}"));
            let old = rect("65535.65535.65534");
            let new = rect("65535.65535.65535");
            assert!(old.right() < new.left(), "version values overlap: {old:?} {new:?}");
            let warning = rect("This plugin can run code on your computer.");
            let warning2 = rect("Permissions will be reviewed again before it runs.");
            let update = rect("Update Plugin");
            let later = rect("Not Now");
            let link = rect("View changes");
            assert!(warning.top() >= old.bottom() && warning2.bottom() < update.top(), "warning hidden at {size:?}");
            assert!(!update.intersects(later) && !link.intersects(update) && !link.intersects(later), "footer overlaps at {size:?}");
        }
    }

    #[test]
    fn withdrawn_official_plugin_update_is_not_confirmed_or_reopened() {
        let mut h = Harness::new();
        h.idle();
        assert!(h.app.plugins.runtime_update_offer().is_none());
        h.app.dialog = Some(Dialog::RuntimePluginUpdate { id: "official-test".into(), version: "1.2.3".into(), generation: 42,
            details: fixture_runtime_update_details() });
        h.idle();
        assert!(h.app.dialog.is_none());
        assert!(h.app.plugins.runtime_update_offer().is_none());
        assert!(h.text_position("Update Plugin").is_none());
    }

    #[test]
    fn update_dialog_waits_for_existing_modal_quit_and_editor_composition() {
        let mut h = Harness::new();
        h.idle();
        assert!(h.app.can_present_update(&h.ctx));
        h.app.dialog = Some(Dialog::Quit);
        assert!(!h.app.can_present_update(&h.ctx));
        h.app.dialog = None;
        h.app.quit_confirmed = true;
        assert!(!h.app.can_present_update(&h.ctx));
        h.app.quit_confirmed = false;
        h.text("a");
        h.idle();
        h.frame(vec![egui::Event::Ime(egui::ImeEvent::Preedit { text: "ka".into(), active_range_chars: None })]);
        h.idle();
        assert!(h.app.is_composing());
        assert!(!h.app.can_present_update(&h.ctx));
    }

    #[test]
    fn quit_file_list_counts_every_dirty_document_but_formats_only_visible_names() {
        let files = QuitFileList::collect((0..100).filter(|i| i % 2 == 0));
        assert_eq!(files.count, 50);
        let mut named = Vec::new();
        let detail = files.label(3, ", ", " ", |i| { named.push(i); format!("f{i}") });
        assert_eq!(named, [0, 2, 4]);
        assert_eq!(detail, "f0, f2, f4 +47 more");
        named.clear();
        let tooltip = files.label(32, "\n", "\n", |i| { named.push(i); format!("f{i}") });
        assert_eq!(named, (0..64).step_by(2).collect::<Vec<_>>());
        assert!(tooltip.ends_with("f62\n+18 more"));
    }

    #[test]
    fn quit_confirmation_counts_all_dirty_documents_and_shows_all_actions() {
        let mut h = Harness::new();
        for i in 0..10 {
            if i != 0 {
                h.app.new_file();
                h.idle();
            }
            h.text("unsaved");
        }
        h.run(Vec::new(), true, false);
        h.idle();
        assert!(matches!(h.app.dialog, Some(Dialog::Quit)));
        assert!(h.text_position("10 unsaved files").is_some());
        assert!(h.text_containing("+7 more").is_some());
        let save = h.text_position("Save All and Quit").expect("save button");
        let discard = h.text_position("Quit Without Saving").expect("discard button");
        let cancel = h.text_position("Cancel").expect("cancel button");
        assert!(save.x < discard.x && discard.x < cancel.x);
        assert!((save.y - cancel.y).abs() < 5.0);
        assert!(!h.app.quit_confirmed);
    }
}