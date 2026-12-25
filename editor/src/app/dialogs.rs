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
    UpdateChangelog,
    /// プラグインの権限の確認。`since` は出した時刻。
    Permission { request: ReviewRequest, since: f64 },
    About,
    /// フォルダーを信頼するかの確認。
    Trust(crate::trust::FolderReview),
}

/// LSP の確認と同じコンパクトな警告表示。文章の右端を返す。
pub(super) fn compact_warning_heading(ui: &mut egui::Ui, theme: &Theme, title: &str, detail: &str) -> f32 {
    let title_right = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let (rect, _) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::hover());
        let c = rect.center();
        let fill = theme::ensure_contrast(theme.warning, theme.popup_bg, 3.0);
        ui.painter().add(egui::Shape::convex_polygon(vec![
            c + vec2(0.0, -8.0), c + vec2(-9.0, 7.0), c + vec2(9.0, 7.0),
        ], fill, egui::Stroke::NONE));
        let ink = theme::ensure_contrast(egui::Color32::BLACK, fill, 4.5);
        ui.painter().line_segment([c + vec2(0.0, -2.5), c + vec2(0.0, 1.5)], egui::Stroke::new(1.8, ink));
        ui.painter().circle_filled(c + vec2(0.0, 4.5), 1.0, ink);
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
    ui.allocate_ui_with_layout(vec2(ui.available_width(), 28.0), Layout::right_to_left(Align::Center).with_main_wrap(true), |ui| {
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
        if self.palette.is_open() || self.dialog.is_some() || self.git.dialog_open() || self.plugins.has_dialog() {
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
        let notes = self.updates.changelog().is_some();
        let offer = self.updates.offer();
        if (notes || offer.is_some() && self.settings.auto_update && !self.settings_broken)
            && self.can_present_update(ctx)
        {
            self.dialog = if notes {
                Some(Dialog::UpdateChangelog)
            } else {
                offer.zip(self.updates.offer_destination()).map(|(v, destination)| Dialog::UpdateConfirm {
                    version: v.to_owned(), destination,
                })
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
        let frame = theme.popup_frame().inner_margin(match &dialog { Dialog::CloseDirty(_) | Dialog::Overwrite { .. } | Dialog::Trust(_) | Dialog::Permission { .. } => 14.0, Dialog::UpdateConfirm { .. } | Dialog::UpdateChangelog | Dialog::Quit => 16.0, Dialog::Shortcut(_) | Dialog::ResetShortcuts => 16.0, _ => 20.0 });
        let modal = egui::Modal::new(egui::Id::unique("dialog"))
            .frame(frame)
            .backdrop_color(theme.modal_backdrop())
            .show(ctx, |ui| {
                ui.set_width(match &dialog { Dialog::CloseDirty(_) | Dialog::Overwrite { .. } | Dialog::Trust(_) => 330.0, Dialog::Permission { .. } => (ctx.content_rect().width() - 40.0).clamp(1.0, 430.0), Dialog::UpdateConfirm { .. } => (ctx.content_rect().width() - 48.0).clamp(1.0, 360.0), Dialog::UpdateChangelog => (ctx.content_rect().width() - 48.0).clamp(1.0, 500.0), Dialog::Quit => 356.0, Dialog::Shortcut(_) => 368.0, Dialog::ResetShortcuts => 330.0, _ => 420.0 });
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
                    Dialog::UpdateChangelog => {
                        let Some(notes) = self.updates.changelog() else { keep = false; return };
                        ui.heading(tf("What's new in RustCode {version}", &[("version", &env!("CARGO_PKG_VERSION"))]));
                        ui.add_space(8.0);
                        egui::ScrollArea::vertical().id_salt("release_notes")
                            .max_height((ctx.content_rect().height() - 130.0).clamp(1.0, 360.0)).show(ui, |ui| {
                                // Bundled release notes are display-only, never commands or active links.
                                ui.add(egui::Label::new(notes).wrap());
                            });
                        keep = compact_confirmation_buttons(ui, &theme, &[&t("Close")]).is_none();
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
                Dialog::UpdateChangelog => { self.updates.acknowledge_changelog(); }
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
        ] {
            assert!(crate::i18n::is_locked(label), "{label}");
        }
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