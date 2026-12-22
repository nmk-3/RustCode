//! 「新しいプラグインを作成」の画面(担当: プロセス型と、ひな形)。
use crate::i18n::{t, tf};
use eframe::egui::{self, Key, RichText, vec2};

use super::App;
use super::dialogs::{buttons, heading};
use crate::paths;
use crate::plugin::{self, TemplateKind};
use crate::theme::Theme;
use crate::ui::filetype::{self, Kind};
use crate::ui::icons::Icon;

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
        heading(
            ui,
            theme,
            Icon::Info,
            &t("Create New Plugin"),
            &t("Use letters, digits, - and _ for the name. A template will be created and opened."),
        );
        ui.add_space(10.0);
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
        ui.horizontal_wrapped(|ui| {
            for kind in TemplateKind::ALL {
                let label = t(kind.title());
                let font = egui::TextStyle::Button.resolve(ui.style());
                let text_width = ui.painter().layout_no_wrap(label.to_string(), font, theme.text).size().x;
                let spacing = ui.spacing();
                // アイコンとラジオボタンを一つの要素として先に必要な幅を決める。
                // 余白を含むまとまりで次の行へ送るため、訳文が長くてもアイコンだけが残らない。
                let width = (16.0 + spacing.item_spacing.x + spacing.icon_width
                    + spacing.icon_spacing + 2.0 * spacing.button_padding.x + text_width + 4.0).min(max_width);
                let height = spacing.interact_size.y.max(16.0);
                ui.allocate_ui_with_layout(vec2(width, height), egui::Layout::left_to_right(egui::Align::Center), |ui| {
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
                    if ui.radio_value(&mut form.kind, kind, label).clicked() {
                        form.focused = false;
                        ui.ctx().request_repaint();
                    }
                });
            }
        });
        ui.add_space(4.0);
        ui.add(egui::Label::new(RichText::new(t(form.kind.description())).color(theme.text_dim)).wrap());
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
        let pressed = buttons(ui, theme, &[&t("Create"), &t("Cancel")]);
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
}
