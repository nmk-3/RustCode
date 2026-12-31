use std::sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}};
use eframe::egui::{self, RichText};
use crate::lsp::external::{ExternalServer, PROVIDERS};
use crate::{i18n::{t, tf}, settings::Settings, theme::Theme};
use super::widgets::{self, Variant};

// A stale/closed settings tab must not leave many large-image review jobs.
static REVIEW_RUNNING: AtomicBool = AtomicBool::new(false);
struct ReviewGuard;
impl Drop for ReviewGuard {
    fn drop(&mut self) { REVIEW_RUNNING.store(false, Ordering::Release); }
}

type Review = Arc<Mutex<Option<Result<ExternalServer, String>>>>;

#[derive(Clone, Default)]
pub(super) struct Picker {
    selected: usize,
    initialized: bool,
    editing: bool,
    path: String,
    arguments: String,
    task: Option<Review>,
    reviewed: Option<ExternalServer>,
    error: Option<String>,
}

impl Picker {
    pub(super) fn matches(query: &str) -> bool {
        query.is_empty() || ["language server provider", "external language server", "bundled rx-lsp", "external_lsp_servers"]
            .iter().any(|s| s.contains(query))
            || t("Language server provider").to_lowercase().contains(query)
            || t("External language server").to_lowercase().contains(query)
            || PROVIDERS.iter().any(|(key, label, _)| key.contains(query) || label.to_lowercase().contains(query))
    }

    fn load_draft(&mut self, settings: &Settings) {
        let choice = settings.external_lsp_servers.get(PROVIDERS[self.selected].0);
        self.path = choice.map_or_else(String::new, |s| s.path.clone());
        self.arguments = choice.map_or_else(String::new, |s| s.args.join("\n"));
        self.reviewed = None;
        self.task = None;
        self.error = None;
        self.initialized = true;
        self.editing = false;
    }

    fn poll_review(&mut self) {
        if let Some(task) = &self.task {
            // Settings tabs can be split/duplicated while work is pending.
            // Each clone observes the same exact result; no clone steals it.
            let completed = task.lock().ok().and_then(|slot| slot.clone());
            if let Some(result) = completed {
                self.task = None;
                match result {
                    Ok(approved) => self.reviewed = Some(approved),
                    Err(error) => self.error = Some(error),
                }
            }
        }
    }

    pub(super) fn draw(&mut self, ui: &mut egui::Ui, theme: &Theme, settings: &mut Settings) -> bool {
        if !self.initialized { self.load_draft(settings); }
        self.poll_review();
        let mut changed = false;
        theme.card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(t("Language server provider")).font(crate::theme::semibold(ui.ctx(), 13.5)));
            let old = self.selected;
            // Language, current provider and the explicit configuration action
            // occupy one compact row when there is room; wrap on narrow panes.
            ui.horizontal_wrapped(|ui| {
                ui.add_enabled_ui(self.task.is_none(), |ui| {
                    egui::ComboBox::from_id_salt("language-server-family")
                        .selected_text(PROVIDERS[self.selected].1)
                        .width(ui.available_width().clamp(1.0, 180.0))
                        .show_ui(ui, |ui| {
                            for (index, (_, label, _)) in PROVIDERS.iter().enumerate() {
                                ui.selectable_value(&mut self.selected, index, *label);
                            }
                        });
                });
                if old != self.selected { self.load_draft(settings); }
                let key = PROVIDERS[self.selected].0;
                let external = settings.external_lsp_servers.contains_key(key);
                ui.label(if external { t("External language server") } else { t("Bundled rx-lsp") });
                if !self.editing {
                    let label = if external { t("Edit") } else { t("External language server") };
                    if widgets::compact_button_variant(ui, theme, &label, Variant::Secondary).clicked() {
                        self.load_draft(settings);
                        self.editing = true;
                    }
                }
                if external && self.task.is_none() && widgets::compact_button_variant(ui, theme, &t("Use bundled rx-lsp"), Variant::Secondary).clicked() {
                    settings.external_lsp_servers.remove(key);
                    changed = true;
                    self.load_draft(settings);
                }
            });
            let key = PROVIDERS[self.selected].0;
            if !self.editing {
                if let Some(choice) = settings.external_lsp_servers.get(key) {
                    ui.add(egui::Label::new(RichText::new(&choice.path).small().monospace().color(theme.text_dim)).truncate())
                        .on_hover_text(&choice.path);
                }
                return;
            }

            ui.separator();
            // The warning is visible throughout configuration and final review,
            // but does not consume space when the bundled server is selected.
            ui.add(egui::Label::new(RichText::new(t("External language servers run with your OS permissions. They can read files, execute project code and access the network. Only enable an executable you trust. No server is installed or downloaded automatically.")).color(theme.text)).wrap());
            if self.reviewed.is_none() {
                ui.add_enabled_ui(self.task.is_none(), |ui| {
                    ui.label(t("Executable path"));
                    if ui.add(egui::TextEdit::singleline(&mut self.path).desired_width(ui.available_width()).char_limit(4096)).changed() {
                        self.reviewed = None;
                        self.error = None;
                    }
                    egui::CollapsingHeader::new(t("Arguments (one per line)"))
                        .id_salt(("external-lsp-arguments", key))
                        .default_open(!self.arguments.is_empty())
                        .show(ui, |ui| {
                            if ui.add(egui::TextEdit::multiline(&mut self.arguments).desired_rows(2)
                                .desired_width(ui.available_width()).char_limit(32 * 4096)).changed() {
                                self.reviewed = None;
                                self.error = None;
                            }
                        });
                    ui.horizontal_wrapped(|ui| {
                        if widgets::compact_button_variant(ui, theme, &t("Review external server"), Variant::Secondary).clicked() {
                            self.reviewed = None;
                            self.error = None;
                            match ExternalServer::args_from_lines(&self.arguments) {
                                Err(error) => self.error = Some(error.to_string()),
                                Ok(args) => {
                                    if REVIEW_RUNNING.compare_exchange(false,true,Ordering::AcqRel,Ordering::Acquire).is_err() {
                                        self.error = Some("An executable review is already running.".into());
                                    } else {
                                        let guard = ReviewGuard;
                                        let path = self.path.clone();
                                        let task: Review = Arc::new(Mutex::new(None));
                                        let worker = Arc::clone(&task);
                                        let ctx = ui.ctx().clone();
                                        let spawn = std::thread::Builder::new().name("lsp-image-review".into()).spawn(move || {
                                            let _guard = guard;
                                            let result = ExternalServer::review(&path, args).map_err(|e| e.to_string());
                                            if let Ok(mut slot) = worker.lock() { *slot = Some(result); }
                                            ctx.request_repaint();
                                        });
                                        match spawn {
                                            Ok(_) => self.task = Some(task),
                                            Err(error) => self.error = Some(error.to_string()),
                                        }
                                    }
                                }
                            }
                        }
                        if self.task.is_none() && widgets::compact_button_variant(ui, theme, &t("Cancel"), Variant::Secondary).clicked() {
                            self.load_draft(settings);
                        }
                    });
                });
            }
            if self.task.is_some() {
                ui.label(t("Reviewing…"));
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(150));
            }
            if let Some(error) = &self.error {
                ui.add(egui::Label::new(RichText::new(tf("Cannot inspect executable: {error}", &[("error", error)])).color(theme.error)).wrap());
            }
            if let Some(reviewed) = self.reviewed.clone() {
                ui.label(t("Review the path and arguments, then enable."));
                ui.add(egui::Label::new(RichText::new(&reviewed.path).monospace()).wrap());
                // JSON quoting makes literal spaces and argument boundaries clear.
                ui.add(egui::Label::new(RichText::new(serde_json::to_string(&reviewed.args).unwrap_or_default()).monospace()).wrap());
                ui.horizontal_wrapped(|ui| {
                    if widgets::compact_button_variant(ui, theme, &t("Enable external server"), Variant::Primary).clicked() {
                        settings.external_lsp_servers.insert(key.to_owned(), reviewed);
                        changed = true;
                        self.load_draft(settings);
                    }
                    if widgets::compact_button_variant(ui, theme, &t("Cancel"), Variant::Secondary).clicked() {
                        self.reviewed = None;
                    }
                });
            }
        });
        ui.add_space(8.0);
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compact_picker_hides_draft_and_requires_exact_explicit_review() {
        use egui::{Event, Modifiers, PointerButton, Pos2, Rect, Shape, vec2};
        crate::i18n::set_language("en");
        let ctx = egui::Context::default();
        let theme = Theme::dark_modern();
        theme.apply(&ctx);
        let mut picker = Picker::default();
        let mut settings = Settings::default();
        let temp = tempfile::tempdir().unwrap();
        let executable = temp.path().join("synthetic-review.exe");
        std::fs::write(&executable, b"fixture for fingerprint review only").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        }

        let mut time = 0.0;
        let mut draw = |picker: &mut Picker, settings: &mut Settings, width, events| {
            time += 0.1;
            let mut changed = false;
            let mut output = ctx.run_ui(egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 600.0))),
                time: Some(time), focused: true, events, ..Default::default()
            }, |ui| { changed = picker.draw(ui, &theme, settings); });
            output.textures_delta.clear();
            let mut texts = Vec::new();
            fn collect(shape: &Shape, texts: &mut Vec<(String, Rect)>) {
                match shape {
                    Shape::Text(text) => texts.push((text.galley.text().into(), text.visual_bounding_rect())),
                    Shape::Vec(shapes) => for shape in shapes { collect(shape, texts); },
                    _ => {}
                }
            }
            for shape in &output.shapes { collect(&shape.shape, &mut texts); }
            (texts, changed)
        };
        let find = |texts: &[(String, Rect)], label: &str| texts.iter().find(|(text, _)| text == label).unwrap().1.center();
        let has = |texts: &[(String, Rect)], label: &str| texts.iter().any(|(text, _)| text.contains(label));
        let click_events = |pos, pressed| vec![
            Event::PointerMoved(pos),
            Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE },
        ];
        let (texts, changed) = draw(&mut picker, &mut settings, 650.0, Vec::new());
        assert!(!changed && settings.external_lsp_servers.is_empty());
        assert!(!has(&texts, "Executable path") && !has(&texts, "OS permissions"));
        let rust = find(&texts, "Rust");
        let bundled = find(&texts, "Bundled rx-lsp");
        let external = find(&texts, "External language server");
        assert!((rust.y - bundled.y).abs() < 8.0 && (external.y - bundled.y).abs() < 8.0);
        let (narrow, _) = draw(&mut picker, &mut settings, 250.0, Vec::new());
        assert!(has(&narrow, "Bundled rx-lsp") && has(&narrow, "External language server"));
        let (texts, _) = draw(&mut picker, &mut settings, 650.0, Vec::new());
        let at = find(&texts, "External language server");
        draw(&mut picker, &mut settings, 650.0, click_events(at, true));
        let (texts, changed) = draw(&mut picker, &mut settings, 650.0, click_events(at, false));
        assert!(picker.editing && !changed && settings.external_lsp_servers.is_empty());
        assert!(has(&texts, "OS permissions") && has(&texts, "Executable path"));

        picker.path = executable.to_string_lossy().into_owned();
        picker.arguments = "--stdio\nargument with spaces".into();
        let (texts, _) = draw(&mut picker, &mut settings, 650.0, Vec::new());
        let at = find(&texts, "Review external server");
        draw(&mut picker, &mut settings, 650.0, click_events(at, true));
        draw(&mut picker, &mut settings, 650.0, click_events(at, false));
        assert!(settings.external_lsp_servers.is_empty());
        let mut reviewed_text = Vec::new();
        for _ in 0..100 {
            let (texts, changed) = draw(&mut picker, &mut settings, 650.0, Vec::new());
            assert!(!changed && settings.external_lsp_servers.is_empty());
            if picker.reviewed.is_some() { reviewed_text = texts; break; }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let approved = picker.reviewed.clone().expect("worker completed review");
        assert_eq!(approved.args, ["--stdio", "argument with spaces"]);
        assert!(has(&reviewed_text, "OS permissions") && has(&reviewed_text, "argument with spaces"));
        assert!(!has(&reviewed_text, "Executable path"));
        let at = find(&reviewed_text, "Enable external server");
        draw(&mut picker, &mut settings, 650.0, click_events(at, true));
        let (_, changed) = draw(&mut picker, &mut settings, 650.0, click_events(at, false));
        assert!(changed && !picker.editing);
        assert_eq!(settings.external_lsp_servers["rust"], approved);
        let (texts, _) = draw(&mut picker, &mut settings, 650.0, Vec::new());
        assert!(has(&texts, "Edit") && !has(&texts, "OS permissions"));
        let at = find(&texts, "Use bundled rx-lsp");
        draw(&mut picker, &mut settings, 650.0, click_events(at, true));
        let (_, changed) = draw(&mut picker, &mut settings, 650.0, click_events(at, false));
        assert!(changed && settings.external_lsp_servers.is_empty());
    }

    #[test]
    fn duplicated_settings_tabs_both_finish_the_same_review() {
        let task = Arc::new(Mutex::new(None));
        let mut left = Picker { task:Some(task.clone()), ..Picker::default() };
        let mut right = left.clone();
        *task.lock().unwrap() = Some(Ok(ExternalServer::default()));
        left.poll_review();
        right.poll_review();
        assert!(left.task.is_none() && right.task.is_none());
        assert_eq!(left.reviewed,right.reviewed);
        assert!(right.reviewed.is_some());
    }
}
