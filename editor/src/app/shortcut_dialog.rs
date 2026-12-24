//! User-approved shortcut capture dialog. It does not execute the captured key.
use super::{App, Dialog};
use crate::{
    i18n::{t, tf},
    shortcuts::{self, Conflict},
    theme::Theme,
    ui::widgets,
};
use eframe::egui::{self, Align, Key, Layout, RichText, Stroke, StrokeKind, pos2, vec2};

pub(crate) struct ShortcutForm {
    pub(crate) id: &'static str,
    candidate: Option<Candidate>,
    // At most V, Insert and the dedicated Paste key. A release paired with a
    // visible key-down must never be mistaken for a missing native paste.
    held_paste_keys: Vec<Key>,
}

enum Candidate {
    Chord(String),
    // The native backend can emit a clipboard action instead of the physical key.
    ReservedClipboard(&'static str),
}

/// egui-winit consumes a native paste key-down even if the clipboard is empty.
fn native_paste(key: Key, modifiers: egui::Modifiers) -> bool {
    key == Key::Paste
        || (key == Key::V && modifiers.command_only())
        // On Windows Ctrl+Insert is handled as Copy before Shift+Insert is considered.
        || (cfg!(windows) && key == Key::Insert && modifiers.shift && !modifiers.ctrl)
}

impl App {
    pub(crate) fn sync_shortcut_reservations(&mut self) {
        let keys = shortcuts::custom_bindings(&self.settings.shortcut_overrides)
            .map(|(key, _)| key)
            .collect();
        self.plugins.reserve_user_shortcuts(keys);
    }

    pub(crate) fn open_shortcut_dialog(&mut self, id: &'static str) {
        if shortcuts::editable(id) {
            self.dialog = Some(Dialog::Shortcut(ShortcutForm { id, candidate: None, held_paste_keys: Vec::new() }));
        }
    }

    /// Change the effective bindings and plugin reservations only if the settings can be saved.
    fn store_shortcuts(&mut self, next: shortcuts::Overrides, ctx: &egui::Context) -> bool {
        self.store_shortcuts_with(next, ctx, Self::try_save_settings)
    }

    fn store_shortcuts_with(
        &mut self,
        next: shortcuts::Overrides,
        ctx: &egui::Context,
        save: impl FnOnce(&mut Self) -> bool,
    ) -> bool {
        if self.settings_broken {
            self.notify(t("settings.json has a syntax error. Settings will not be rewritten until you fix and save it."));
            return false;
        }
        if self.settings.shortcut_overrides == next {
            return true;
        }
        let previous = std::mem::replace(&mut self.settings.shortcut_overrides, next);
        if !save(self) {
            self.settings.shortcut_overrides = previous;
            return false;
        }
        self.sync_shortcut_reservations();
        ctx.request_repaint();
        true
    }

    pub(crate) fn reset_shortcut(&mut self, id: &str, ctx: &egui::Context) {
        let mut next = self.settings.shortcut_overrides.clone();
        next.remove(id);
        self.store_shortcuts(next, ctx);
    }

    pub(crate) fn reset_all_shortcuts(&mut self, ctx: &egui::Context) -> bool {
        self.store_shortcuts(shortcuts::Overrides::new(), ctx)
    }

    /// Capture before dispatch and before any other UI can receive these key events.
    pub(crate) fn capture_shortcut(&mut self, ctx: &egui::Context) {
        let Some(Dialog::Shortcut(form)) = &mut self.dialog else {
            return;
        };
        let changed = ctx.input_mut(|input| {
            let mut changed = false;
            input.events.retain(|event| match event {
                egui::Event::Key {
                    key,
                    pressed,
                    repeat,
                    modifiers,
                    ..
                } => {
                    if matches!(key, Key::V | Key::Insert | Key::Paste) {
                        if !*pressed {
                            if let Some(i) = form.held_paste_keys.iter().position(|k| k == key) {
                                form.held_paste_keys.swap_remove(i);
                            } else if native_paste(*key, *modifiers) {
                                // No key-down or Paste is delivered for an empty clipboard.
                                form.candidate = Some(Candidate::ReservedClipboard("Paste"));
                                changed = true;
                            } else if matches!(form.candidate, Some(Candidate::Chord(_))) {
                                // Lost modifiers make the original chord unknowable. Don't
                                // name it or let the previous candidate remain applicable.
                                form.candidate = None;
                                changed = true;
                            }
                            return false;
                        }
                        if !form.held_paste_keys.contains(key) {
                            form.held_paste_keys.push(*key);
                        }
                    }
                    // Esc cancels and unmodified Tab/Enter/Space navigate/activate buttons.
                    if *key == Key::Escape
                        || (!modifiers.command
                            && !modifiers.ctrl
                            && !modifiers.alt
                            && matches!(key, Key::Tab | Key::Enter | Key::Space))
                    {
                        return true;
                    }
                    if *pressed && !*repeat && !shortcuts::is_modifier_key(*key) {
                        form.candidate = Some(Candidate::Chord(shortcuts::display(shortcuts::captured(*modifiers, *key))));
                        changed = true;
                    }
                    false
                }
                egui::Event::Copy | egui::Event::Cut | egui::Event::Paste(_) | egui::Event::PasteImage(_) => {
                    // A reserved action supersedes any previous chord. Never keep pasted data.
                    let label = match event {
                        egui::Event::Copy => "Copy",
                        egui::Event::Cut => "Cut",
                        _ => "Paste",
                    };
                    form.candidate = Some(Candidate::ReservedClipboard(label));
                    changed = true;
                    false
                }
                egui::Event::Text(_) | egui::Event::Ime(_) => false,
                _ => true,
            });
            changed
        });
        if changed {
            ctx.request_repaint();
        }
    }

    fn shortcut_error(&self, error: Conflict) -> String {
        match error {
            Conflict::Invalid => if cfg!(target_os = "macos") {
                t("Use Cmd, Control, Option, or a function key.").into_owned()
            } else {
                t("Use Ctrl, Alt, or a function key.").into_owned()
            },
            Conflict::Protected => t("This shortcut is reserved.").into_owned(),
            Conflict::Command(id) => tf(
                "Already used by {command}",
                &[("command", &shortcuts::command_title(&id))],
            ),
            Conflict::Plugin(id) => {
                let title = self
                    .plugins
                    .commands()
                    .iter()
                    .find(|c| c.id == id)
                    .map_or(id.as_str(), |c| c.title.as_str());
                tf("Already used by {command}", &[("command", &title)])
            }
        }
    }

    /// Returns true to keep the dialog open.
    pub(super) fn shortcut_dialog(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        ctx: &egui::Context,
        form: &ShortcutForm,
    ) -> bool {
        ui.add(
            egui::Label::new(
                RichText::new(t("Change shortcut"))
                    .font(crate::theme::semibold(ctx, crate::theme::tokens::text_size::TITLE)),
            )
            .wrap(),
        );
        ui.add_space(2.0);
        ui.add(egui::Label::new(RichText::new(shortcuts::command_title(form.id)).color(theme.text_dim)).wrap());
        ui.add_space(8.0);
        let current = shortcuts::label(&self.settings.shortcut_overrides, form.id);
        binding_row(ui, theme, &t("Current shortcut"), &shortcuts::native_label(current), false);
        ui.add_space(4.0);
        let (new_label, result) = match &form.candidate {
            Some(Candidate::Chord(key)) => (
                shortcuts::native_label(key),
                Some(shortcuts::validate(form.id, key, &self.settings.shortcut_overrides, self.plugins.keybindings())),
            ),
            Some(Candidate::ReservedClipboard(action)) => (t(action), Some(Err(Conflict::Protected))),
            None => (std::borrow::Cow::Borrowed(""), None),
        };
        binding_row(ui, theme, &t("New shortcut"), &new_label, true);
        let error = result.as_ref().and_then(|r| r.as_ref().err()).cloned();
        let message = if self.settings_broken {
            Some(
                t("settings.json has a syntax error. Settings will not be rewritten until you fix and save it.")
                    .into_owned(),
            )
        } else {
            error.map(|error| self.shortcut_error(error))
        };
        let valid = !self.settings_broken && result.is_some_and(|r| r.is_ok());
        ui.add_space(4.0);
        if let Some(message) = message {
            ui.horizontal_top(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(16.0, 15.0), egui::Sense::hover());
                let center = rect.center();
                let fill = crate::theme::ensure_contrast(theme.warning, theme.popup_bg, 3.0);
                let ink = crate::theme::ensure_contrast(theme.popup_bg, fill, 4.5);
                ui.painter().add(egui::Shape::convex_polygon(
                    vec![
                        center + vec2(0.0, -7.0),
                        center + vec2(-7.0, 6.0),
                        center + vec2(7.0, 6.0),
                    ],
                    fill,
                    Stroke::NONE,
                ));
                ui.painter().line_segment(
                    [center + vec2(0.0, -3.0), center + vec2(0.0, 1.0)],
                    Stroke::new(1.5, ink),
                );
                ui.painter().circle_filled(center + vec2(0.0, 3.5), 0.8, ink);
                ui.add(egui::Label::new(RichText::new(message).small().color(theme.warning)).wrap());
            });
        } else {
            ui.add(
                egui::Label::new(
                    RichText::new(t("Press a new key combination"))
                        .small()
                        .color(theme.text_dim),
                )
                .wrap(),
            );
        }
        ui.add_space(8.0);
        let mut apply = false;
        let mut cancel = false;
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), 24.0),
            Layout::right_to_left(Align::Center).with_main_wrap(true),
            |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.add_enabled_ui(valid, |ui| {
                    apply = widgets::compact_button_variant(
                        ui,
                        theme,
                        &t("Apply"),
                        if valid {
                            widgets::Variant::Primary
                        } else {
                            widgets::Variant::Secondary
                        },
                    )
                    .clicked();
                });
                cancel =
                    widgets::compact_button_variant(ui, theme, &t("Cancel"), widgets::Variant::Secondary).clicked();
            },
        );
        if apply && valid && let Some(Candidate::Chord(value)) = &form.candidate {
            let mut next = self.settings.shortcut_overrides.clone();
            if shortcuts::assign(&mut next, form.id, value, self.plugins.keybindings()).is_ok()
                && self.store_shortcuts(next, ctx)
            {
                return false;
            }
        }
        !cancel
    }
}

fn binding_row(ui: &mut egui::Ui, theme: &Theme, label: &str, value: &str, active: bool) -> egui::Rect {
    let width = ui.available_width();
    // A fixed label column is necessary: an egui child can otherwise shrink to its label.
    if width < 270.0 {
        ui.add(egui::Label::new(RichText::new(label).small().color(theme.text_dim)).wrap());
        field(ui, theme, value, active, width)
    } else {
        let label_width = (width * 0.36).min(145.0);
        ui.horizontal(|ui| {
            ui.allocate_ui_with_layout(vec2(label_width, 30.0), Layout::left_to_right(Align::Center), |ui| {
                ui.set_width(label_width);
                ui.add(egui::Label::new(RichText::new(label).small().color(theme.text_dim)).wrap());
            });
            field(
                ui,
                theme,
                value,
                active,
                (width - label_width - ui.spacing().item_spacing.x).max(1.0),
            )
        })
        .inner
    }
}

fn field(ui: &mut egui::Ui, theme: &Theme, value: &str, active: bool, width: f32) -> egui::Rect {
    let (rect, response) = ui.allocate_exact_size(vec2(width, 30.0), egui::Sense::hover());
    let border = if active { theme.accent } else { theme.border_soft() };
    let fill = theme.raised(theme.popup_bg, if active { 0.06 } else { 0.025 });
    ui.painter()
        .rect(rect, 4.0, fill, Stroke::new(1.0, border), StrokeKind::Inside);
    let text = if value.is_empty() {
        if active {
            t("Press a new key combination")
        } else {
            t("Unassigned")
        }
    } else {
        std::borrow::Cow::Borrowed(value)
    };
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, active, text.as_ref()));
    let cap_width = widgets::keycaps_width(ui.painter(), value);
    if !value.is_empty() && cap_width <= rect.width() - 16.0 {
        widgets::keycaps(
            ui.painter(),
            theme,
            pos2(rect.left() + 8.0 + cap_width, rect.center().y),
            value,
        );
    } else {
        let galley = widgets::fit(
            ui.painter(),
            &text,
            egui::FontId::proportional(12.0),
            theme.text_dim,
            (rect.width() - 16.0).max(1.0),
        );
        ui.painter().galley(
            pos2(rect.left() + 8.0, rect.center().y - galley.size().y / 2.0),
            galley,
            theme.text_dim,
        );
        response.on_hover_text(text);
    }
    rect
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::{CTRL, Harness};
    use eframe::egui::{Event, Modifiers, PointerButton};

    #[test]
    fn shortcut_fields_share_the_same_edges_at_wide_and_narrow_widths() {
        egui::__run_test_ui(|ui| {
            let theme = Theme::dark_modern();
            for width in [368.0, 250.0] {
                ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(width);
                    let current = binding_row(ui, &theme, "Current shortcut", "Ctrl+S", false);
                    let new = binding_row(ui, &theme, "New shortcut", "Ctrl+Shift+S", true);
                    assert!((current.left() - new.left()).abs() < 0.5, "{current:?} {new:?}");
                    assert!((current.right() - new.right()).abs() < 0.5, "{current:?} {new:?}");
                });
            }
        });
    }

    fn click(h: &mut Harness, text: &str) {
        let pos = h.text_position(text).unwrap_or_else(|| panic!("missing {text}"));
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
    }

    #[test]
    fn shortcut_ui_captures_conflicts_rebinds_and_resets_without_running_original_action() {
        let mut h = Harness::new();
        h.text("untouched");
        let ctx = h.ctx.clone();
        h.app.run_command("help.shortcuts", Some(&ctx));
        h.idle();
        assert!(h.text_position("Keyboard Shortcuts").is_some());
        click(&mut h, "File: New File");
        assert!(matches!(h.app.dialog, Some(Dialog::Shortcut(_))));
        let before = h.app.docs.len();
        h.press(Key::O, CTRL);
        h.idle();
        assert!(h.text_containing("Already used by").is_some());
        click(&mut h, "Apply");
        assert!(h.app.settings.shortcut_overrides.is_empty());
        assert_eq!(h.app.docs.len(), before);
        h.press(Key::K, CTRL | Modifiers::ALT);
        h.idle();
        assert!(h.text_containing("Already used by").is_none());
        click(&mut h, "Apply");
        assert!(h.app.dialog.is_none());
        assert_eq!(
            h.app.settings.shortcut_overrides.get("file.new").map(String::as_str),
            Some("Ctrl+Alt+K")
        );
        assert_eq!(h.app.docs.len(), before);
        assert_eq!(h.doc(0), "untouched");
        h.press(Key::N, CTRL);
        h.idle();
        assert_eq!(h.app.docs.len(), before);
        h.press(Key::K, CTRL | Modifiers::ALT);
        h.idle();
        assert_eq!(h.app.docs.len(), before + 1);
        h.app.reset_shortcut("file.new", &ctx);
        assert!(h.app.settings.shortcut_overrides.is_empty());
        h.press(Key::N, CTRL);
        h.idle();
        assert_eq!(h.app.docs.len(), before + 2);
    }

    #[test]
    fn shortcut_altgr_text_does_not_run_a_custom_command() {
        let mut h = Harness::new();
        shortcuts::assign(&mut h.app.settings.shortcut_overrides, "file.new", "Ctrl+Alt+K", &[]).unwrap();
        let before = h.app.docs.len();
        h.frame(vec![
            crate::app::tests::key_event(Key::K, CTRL | Modifiers::ALT),
            Event::Text("ł".into()),
        ]);
        h.idle();
        assert_eq!(h.app.docs.len(), before);
        assert_eq!(h.doc(0), "ł");
    }

    #[test]
    fn native_clipboard_events_replace_the_previous_shortcut_candidate() {
        let image = egui::ColorImage::filled([1, 1], egui::Color32::BLACK);
        for event in [Event::Copy, Event::Cut, Event::Paste("private text".into()), Event::PasteImage(image.into())] {
            let mut h = Harness::new();
            h.text("unchanged");
            h.app.open_shortcut_dialog("file.new");
            h.idle();
            h.press(Key::F9, Modifiers::NONE);
            h.idle();
            h.frame(vec![event]);
            h.idle();
            assert!(h.text_containing("This shortcut is reserved.").is_some());
            assert!(h.text_containing("private text").is_none());
            click(&mut h, "Apply");
            assert!(matches!(h.app.dialog, Some(Dialog::Shortcut(_))));
            assert!(h.app.settings.shortcut_overrides.is_empty());
            assert_eq!(h.doc(0), "unchanged");

            h.press(Key::F7, Modifiers::NONE);
            h.idle();
            click(&mut h, "Apply");
            assert!(h.app.dialog.is_none());
            assert_eq!(shortcuts::label(&h.app.settings.shortcut_overrides, "file.new"), "F7");
        }
    }

    fn release(key: Key, modifiers: Modifiers) -> Event {
        Event::Key { key, physical_key: None, pressed: false, repeat: false, modifiers }
    }

    #[test]
    fn empty_native_paste_invalidates_a_previous_candidate_on_identifiable_release() {
        let mut cases = vec![(Key::V, CTRL), (Key::Paste, Modifiers::NONE)];
        if cfg!(windows) {
            cases.push((Key::Insert, Modifiers::SHIFT));
        }
        for (key, modifiers) in cases {
            let mut h = Harness::new();
            h.app.open_shortcut_dialog("file.new");
            h.idle();
            h.press(Key::F9, Modifiers::NONE);
            h.frame(vec![release(key, modifiers)]);
            h.idle();
            assert!(h.text_containing("This shortcut is reserved.").is_some());
            click(&mut h, "Apply");
            assert!(matches!(h.app.dialog, Some(Dialog::Shortcut(_))));
            assert!(h.app.settings.shortcut_overrides.is_empty());
        }
    }

    #[test]
    fn a_modifier_key_alone_is_not_a_shortcut() {
        let mut h = Harness::new();
        h.app.open_shortcut_dialog("file.new");
        h.idle();
        for (key, modifiers) in [(Key::ControlLeft, CTRL), (Key::AltRight, Modifiers::ALT), (Key::ShiftLeft, Modifiers::SHIFT)] {
            h.press(key, modifiers);
            h.idle();
            assert!(matches!(&h.app.dialog, Some(Dialog::Shortcut(form)) if form.candidate.is_none()), "{key:?}");
        }
        // 保存されていた場合も、読み込みで使わない。プラグインの割り当ても同じ読み方をする。
        h.app.settings.shortcut_overrides.insert("file.new".into(), "Ctrl+ControlLeft".into());
        assert_eq!(shortcuts::custom_bindings(&h.app.settings.shortcut_overrides).count(), 0);
        assert!(crate::commands::parse_shortcut("Ctrl+ShiftLeft").is_none());
    }

    #[test]
    fn releasing_ctrl_before_v_clears_the_stale_candidate_without_guessing() {
        let mut h = Harness::new();
        h.app.open_shortcut_dialog("file.new");
        h.idle();
        h.press(Key::F9, Modifiers::NONE);
        // Empty clipboard: the native press produced no event, and Ctrl is
        // already up by the time we receive the unpaired V release.
        h.frame(vec![release(Key::V, Modifiers::NONE)]);
        h.idle();
        assert!(matches!(&h.app.dialog, Some(Dialog::Shortcut(form)) if form.candidate.is_none()));
        assert!(h.text_containing("This shortcut is reserved.").is_none());
        click(&mut h, "Apply");
        assert!(matches!(h.app.dialog, Some(Dialog::Shortcut(_))));
        assert!(h.app.settings.shortcut_overrides.is_empty());
    }

    #[test]
    fn ordinary_v_release_cannot_invalidate_a_captured_chord() {
        for released_with in [Modifiers::ALT, CTRL, Modifiers::NONE] {
            let mut h = Harness::new();
            h.app.open_shortcut_dialog("file.new");
            h.idle();
            h.press(Key::V, Modifiers::ALT);
            h.frame(vec![release(Key::V, released_with)]);
            h.idle();
            click(&mut h, "Apply");
            assert_eq!(shortcuts::label(&h.app.settings.shortcut_overrides, "file.new"), "Alt+V");
        }
    }

    #[test]
    fn broken_settings_reject_individual_and_confirmed_resets() {
        let mut h = Harness::new();
        let ctx = h.ctx.clone();
        shortcuts::assign(&mut h.app.settings.shortcut_overrides, "file.new", "F9", &[]).unwrap();
        h.app.settings_broken = true;
        h.app.reset_shortcut("file.new", &ctx);
        assert!(h.app.toasts.iter().any(|(notice, _)| notice.message.contains("syntax error")));
        h.app.dialog = Some(Dialog::ResetShortcuts);
        h.idle();
        click(&mut h, "Reset all");
        assert!(matches!(h.app.dialog, Some(Dialog::ResetShortcuts)));
        assert!(h.text_containing("syntax error").is_some());
        assert_eq!(shortcuts::label(&h.app.settings.shortcut_overrides, "file.new"), "F9");
        click(&mut h, "Cancel");
        assert!(h.app.dialog.is_none());
    }

    #[test]
    fn failed_shortcut_write_keeps_the_last_saved_binding() {
        let mut h = Harness::new();
        let ctx = h.ctx.clone();
        shortcuts::assign(&mut h.app.settings.shortcut_overrides, "file.new", "F9", &[]).unwrap();
        let next = shortcuts::Overrides::new();
        assert!(!h.app.store_shortcuts_with(next, &ctx, |app| {
            assert!(app.settings.shortcut_overrides.is_empty());
            false
        }));
        assert_eq!(shortcuts::label(&h.app.settings.shortcut_overrides, "file.new"), "F9");
    }

    #[test]
    fn shortcut_cancel_does_not_change_binding_or_document() {
        let mut h = Harness::new();
        h.text("unchanged");
        h.app.open_shortcut_dialog("file.new");
        h.idle();
        h.press(Key::K, CTRL | Modifiers::ALT);
        h.idle();
        h.press(Key::Escape, Modifiers::NONE);
        h.idle();
        assert!(h.app.dialog.is_none());
        assert!(h.app.settings.shortcut_overrides.is_empty());
        assert_eq!(h.doc(0), "unchanged");
    }
}
