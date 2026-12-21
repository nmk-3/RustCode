//! 確認ダイアログと、閉じたあとのフォーカス(担当: design エージェント)。
use crate::i18n::{t, tf};
use std::path::PathBuf;

use eframe::egui::{self, Align, Layout, RichText, Sense, vec2};

use super::{App, NewPluginForm};
use crate::plugin::ReviewRequest;
use crate::theme::{self, Theme};
use crate::ui::icons::{self, Icon};
use crate::ui::widgets;

pub(crate) enum Dialog {
    CloseDirty(u64),
    Quit,
    /// `close` は、保存できたらタブも閉じる(閉じる途中で出た確認)。
    Overwrite { id: u64, close: bool },
    NewPlugin(NewPluginForm),
    /// プラグインの権限の確認。`since` は出した時刻。
    Permission { request: ReviewRequest, since: f64 },
    About,
    /// フォルダーを信頼するかの確認。
    Trust(PathBuf),
}

/// アイコンと見出し、その下の説明。
pub(super) fn heading(ui: &mut egui::Ui, theme: &Theme, icon: Icon, title: &str, detail: &str) {
    ui.horizontal_top(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::hover());
        let color = if icon == Icon::Warning { theme.warning } else { theme.info };
        // 種類の色をうっすら敷いた丸の中に絵を置く。
        ui.painter().circle_filled(rect.center(), 16.0, theme::mix(theme.popup_bg, color, 0.16));
        icons::paint(ui.painter(), icon, rect.center(), color, 1.3);
        ui.add_space(10.0);
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            let font = theme::semibold(ui.ctx(), theme::tokens::text_size::TITLE);
            ui.add(egui::Label::new(RichText::new(title).font(font)).wrap());
            if !detail.is_empty() {
                ui.add_space(4.0);
                ui.add(egui::Label::new(RichText::new(detail).color(theme.text_dim)).wrap());
            }
        });
    });
}

/// 右寄せのボタンの列。`labels` は左から並ぶ順で、先頭が主な操作。押された番号を返す。
/// 押すと未保存の変更が失われるボタンの名前。
fn discarding(label: &str) -> bool {
    label == t("Don't Save") || label == t("Quit Without Saving")
}

pub(super) fn buttons(ui: &mut egui::Ui, theme: &Theme, labels: &[&str]) -> Option<usize> {
    let mut pressed = None;
    ui.add_space(18.0);
    ui.allocate_ui_with_layout(vec2(ui.available_width(), 28.0), Layout::right_to_left(Align::Center), |ui| {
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

    pub(crate) fn dialogs(&mut self, ctx: &egui::Context) {
        // パネルの描画中に開いたダイアログのぶん。
        self.yield_to_dialog(ctx);
        let Some(mut dialog) = self.dialog.take() else { return };
        let mut keep = true;
        let mut cancelled = false;
        let theme = self.theme.clone();
        let frame = theme.popup_frame().inner_margin(20.0);
        let modal = egui::Modal::new(egui::Id::unique("dialog"))
            .frame(frame)
            .backdrop_color(egui::Color32::from_black_alpha(if theme.dark { 130 } else { 70 }))
            .show(ctx, |ui| {
                ui.set_width(420.0);
                match &mut dialog {
                    Dialog::CloseDirty(id) => {
                        let id = *id;
                        let Some(i) = self.index_of(id) else {
                            keep = false;
                            return;
                        };
                        heading(
                            ui,
                            &theme,
                            Icon::Warning,
                            &tf("Do you want to save the changes to {name}?", &[("name", &self.docs[i].name())]),
                            &t("Your changes will be lost if you don't save."),
                        );
                        match buttons(ui, &theme, &[&t("Save"), &t("Don't Save"), &t("Cancel")]) {
                            Some(0) => {
                                keep = false;
                                if self.save(i, false, false) {
                                    if self.index_of(id).is_some_and(|i| self.changed_after_save(i)) {
                                        self.notify(
                                            t("The file was not closed because a plugin changed its content while saving."),
                                        );
                                    } else {
                                        self.close_doc(id);
                                    }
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
                        let names: Vec<String> =
                            (0..self.docs.len())
                            .filter(|&i| self.changed_after_save(i))
                            .take(8)
                            .map(|i| self.docs[i].name())
                            .collect();
                        heading(
                            ui,
                            &theme,
                            Icon::Warning,
                            &t("You have unsaved changes. Save them before quitting?"),
                            &names.join(", "),
                        );
                        match buttons(ui, &theme, &[&t("Save All and Quit"), &t("Quit Without Saving"), &t("Cancel")]) {
                            Some(0) => {
                                keep = false;
                                if self.save_all() {
                                    if (0..self.docs.len()).any(|i| self.changed_after_save(i)) {
                                        self.notify(
                                            t("The editor did not quit because a plugin changed content while saving."),
                                        );
                                    } else {
                                        self.quit_confirmed = true;
                                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                                    }
                                }
                            }
                            Some(1) => {
                                keep = false;
                                self.quit_confirmed = true;
                                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            }
                            Some(_) => keep = false,
                            None => {}
                        }
                    }
                    Dialog::Trust(root) => {
                        let detail = format!(
                            "{}\n\n{}",
                            root.display(),
                            t("Trusting a folder lets language servers (including build scripts and macros) and git hooks and filters run without asking. Only trust folders whose authors you trust.")
                        );
                        heading(ui, &theme, Icon::Warning, &t("Do you trust this folder?"), &detail);
                        match buttons(ui, &theme, &[&t("Trust"), &t("Cancel")]) {
                            Some(0) => {
                                keep = false;
                                let root = root.clone();
                                self.grant_trust(&root);
                            }
                            Some(_) => keep = false,
                            None => {}
                        }
                    }
                    Dialog::Overwrite { id, close } => {
                        let Some(i) = self.index_of(*id) else {
                            keep = false;
                            return;
                        };
                        heading(
                            ui,
                            &theme,
                            Icon::Warning,
                            &tf("{name} was changed outside the editor. Overwrite it?", &[("name", &self.docs[i].name())]),
                            &t("Overwriting discards the outside changes. If you reload instead, you can get your edits back with Undo (Ctrl+Z)."),
                        );
                        match buttons(ui, &theme, &[&t("Overwrite"), &t("Reload from Disk"), &t("Cancel")]) {
                            Some(0) => {
                                keep = false;
                                let (id, close) = (*id, *close);
                                if !self.save(i, false, true) {
                                    // 保存できなければ、残りも閉じない。
                                    cancelled = true;
                                } else if close {
                                    if self.index_of(id).is_some_and(|i| self.changed_after_save(i)) {
                                        self.notify(
                                            t("The file was not closed because a plugin changed its content while saving."),
                                        );
                                    } else {
                                        self.close_doc(id);
                                    }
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
                    Dialog::NewPlugin(form) => keep = self.new_plugin_dialog(ui, &theme, ctx, form),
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
        self.dialog_shown = self.dialog.is_some();
    }
}
