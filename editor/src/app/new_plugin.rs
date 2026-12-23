//! 「新しいプラグインを作成」の画面(担当: プロセス型と、ひな形)。
use crate::i18n::{t, tf};
use eframe::egui::{self, Key, RichText, vec2};

use super::App;
use crate::paths;
use crate::plugin::{self, TemplateKind};
use crate::theme::Theme;
use crate::ui::filetype::{self, Kind};
use crate::ui::widgets;

#[derive(Default)]
pub(crate) struct NewPluginForm {
    pub(crate) name: String,
    pub(crate) kind: TemplateKind,
    /// 名前の欄へフォーカスを移した。
    focused: bool,
    /// 選んだ種類に必要で、見つからないプログラム(選び直したときに調べる)。
    missing: Option<(TemplateKind, Option<&'static str>)>,
}

impl NewPluginForm {
    fn missing_program(&mut self) -> Option<&'static str> {
        let kind = self.kind;
        match self.missing {
            Some((checked, missing)) if checked == kind => missing,
            _ => {
                let missing = kind.missing_program();
                self.missing = Some((kind, missing));
                missing
            }
        }
    }
}

impl App {
    /// 開いたままにするなら true。
    pub(super) fn new_plugin_dialog(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        ctx: &egui::Context,
        form: &mut NewPluginForm,
    ) -> bool {
        let font = crate::theme::semibold(ui.ctx(), crate::theme::tokens::text_size::TITLE);
        ui.add(egui::Label::new(RichText::new(t("Create New Plugin")).font(font)).wrap());
        ui.add_space(10.0);
        ui.label(RichText::new(t("Name")).small().color(theme.text_dim))
            .on_hover_text(t("Use letters, digits, - and _ for the name. A template will be created and opened."));
        ui.add_space(2.0);

        let edit = ui.add(
            egui::TextEdit::singleline(&mut form.name)
                .hint_text("my-plugin")
                .margin(vec2(8.0, 5.0))
                .desired_width(f32::INFINITY),
        );
        // 開いたときと種類を選んだあとだけ移す(毎回移すと、Tab でほかの部品へ行けない)。
        if !form.focused {
            edit.request_focus();
            form.focused = true;
        }
        ui.add_space(10.0);
        ui.label(RichText::new(t("Template type")).small().color(theme.text_dim));
        ui.add_space(2.0);
        let max_width = ui.available_width().max(1.0);
        // 幅を揃えたカード。狭い画面でもアイコンと選択肢を分離しない。
        let cols = if max_width >= 360.0 { 2 } else { 1 };
        let width = ((max_width - 8.0 * (cols - 1) as f32) / cols as f32).max(1.0);
        for row in TemplateKind::ALL.chunks(cols) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                for &kind in row {
                    let selected = form.kind == kind;
                    let fill = if selected {
                        theme.accent_soft(theme.popup_bg, 0.10)
                    } else {
                        theme.popup_bg
                    };
                    let border = if selected { theme.accent } else { theme.border_soft() };
                    let card = egui::Frame::new()
                        .fill(fill)
                        .stroke(egui::Stroke::new(1.0, border))
                        .corner_radius(5.0)
                        .inner_margin(6.0)
                        .show(ui, |ui| {
                            let inner = (width - 14.0).max(1.0);
                            ui.allocate_ui_with_layout(
                                vec2(inner, 18.0),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.set_width(inner);
                                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                                    let (rect, _) = ui.allocate_exact_size(vec2(16.0, 16.0), egui::Sense::hover());
                                    let emblem = match kind {
                                        TemplateKind::Command | TemplateKind::View => Kind::Rhai,
                                        TemplateKind::Python => Kind::Python,
                                        TemplateKind::JavaScript => Kind::JavaScript,
                                        TemplateKind::Theme => Kind::Scss,
                                        TemplateKind::Language => Kind::Text,
                                    };
                                    filetype::paint_kind(ui.painter(), rect, emblem, filetype::background(theme.dark));
                                    if ui.radio_value(&mut form.kind, kind, t(kind.title())).clicked() {
                                        form.focused = false;
                                        ui.ctx().request_repaint();
                                    }
                                },
                            );
                        });
                    // The existing radio remains the only keyboard/accessibility control.
                    if card.response.interact(egui::Sense::CLICK).clicked() {
                        form.kind = kind;
                        form.focused = false;
                        ui.ctx().request_repaint();
                    }
                }
            });
            ui.add_space(2.0);
        }
        ui.add_space(4.0);
        if form.kind != TemplateKind::Command {
            ui.add(egui::Label::new(RichText::new(t(form.kind.description())).color(theme.text_dim)).wrap());
        }
        if let Some(program) = form.missing_program() {
            let text = tf("{program} was not found on this computer. Install it before using this template.", &[("program", &program)]);
            ui.add(egui::Label::new(RichText::new(text).color(theme.warning)).wrap());
        }
        // IME の変換の確定や、ボタンの上で押した Enter は、作成にしない。
        let ime = ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Ime(_))));
        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        if enter {
            form.focused = false;
        }
        let enter = enter && !ime;
        ui.add_space(10.0);
        let mut pressed = None;
        ui.allocate_ui_with_layout(vec2(ui.available_width(), 24.0), egui::Layout::right_to_left(egui::Align::Center).with_main_wrap(true), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if widgets::compact_button_variant(ui, theme, &t("Create"), widgets::Variant::Primary).clicked() {
                pressed = Some(0);
            }
            if widgets::compact_button_variant(ui, theme, &t("Cancel"), widgets::Variant::Secondary).clicked() {
                pressed = Some(1);
            }
        });
        if pressed == Some(0) || enter {
            match plugin::create_template_of(&paths::plugins_dir(), &form.name, form.kind) {
                Ok(file) => {
                    // 同じ ID に残っている承認は引き継がない。権限が必要なら、ここで確認する。
                    let id = form.name.trim().to_owned();
                    self.plugins.forget_approval(&id);
                    self.reload_plugins(ctx);
                    self.plugins.request_review(&id);
                    self.open_file(&file);
                    return false;
                }
                Err(e) => self.notify(tf("Cannot create: {error}", &[("error", &e)])),
            }
        }
        pressed != Some(1)
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Event, Modifiers, PointerButton};

    use super::super::Dialog;
    use super::super::tests::Harness;
    use super::*;

    // 「作成」は押さない(実際のプラグインフォルダーに書いてしまうため)。
    #[test]
    fn every_template_kind_can_be_chosen_in_the_dialog() {
        let mut h = Harness::new();
        h.app.dialog = Some(Dialog::NewPlugin(NewPluginForm::default()));
        h.idle();
        for kind in TemplateKind::ALL {
            let pos = h.text_position(kind.title()).unwrap_or_else(|| panic!("{} がない", kind.title()));
            for pressed in [true, false] {
                h.frame(vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ]);
            }
            h.idle();
            assert!(
                matches!(&h.app.dialog, Some(Dialog::NewPlugin(form)) if form.kind == kind),
                "{}",
                kind.title()
            );
        }
    }

    #[test]
    fn clicking_template_card_padding_selects_it() {
        let mut h = Harness::new();
        h.app.dialog = Some(Dialog::NewPlugin(NewPluginForm::default()));
        h.idle();
        let target = h.text_position(TemplateKind::Python.title()).unwrap() + vec2(63.0, 0.0);
        for pressed in [true, false] {
            h.frame(vec![
                Event::PointerMoved(target),
                Event::PointerButton { pos: target, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE },
            ]);
        }
        assert!(matches!(&h.app.dialog, Some(Dialog::NewPlugin(f)) if f.kind == TemplateKind::Python));
    }

    #[test]
    fn cancel_new_plugin_preserves_documents_and_does_not_create() {
        let mut h = Harness::new();
        h.text("original");
        h.app.dialog = Some(Dialog::NewPlugin(NewPluginForm::default()));
        h.idle();
        // 不正な名前なら作成側が誤って押されても検証で止まる。
        h.text("preview/only");
        h.idle();
        assert!(matches!(&h.app.dialog, Some(Dialog::NewPlugin(form)) if form.name == "preview/only"));
        let pos = h.text_position("Cancel").expect("Cancel button");
        for pressed in [true, false] {
            h.frame(vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ]);
        }
        h.idle();
        assert!(h.app.dialog.is_none());
        assert_eq!(h.doc(0), "original");
    }
}
