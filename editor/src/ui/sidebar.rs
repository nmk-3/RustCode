//! サイドバー。
use eframe::egui::{self, Align, Frame, Layout, Margin, Panel, RichText};

use super::View;
use super::icons::Icon;
use super::plugin_widgets;
use super::widgets;
use crate::app::App;
use crate::commands::AppAction;
use crate::i18n::{mark, t, t_dyn, tf};
use crate::theme::Scale;

impl App {
    pub(crate) fn side_bar(&mut self, ui: &mut egui::Ui, actions: &mut Vec<AppAction>) {
        let Some(view) = self.sidebar else { return };
        // 狭い窓でも、エディターの分が残るように上限を狭める。
        let reserved = self.groups.len() as f32 * super::editor_area::MIN_GROUP_WIDTH;
        let limit = (ui.available_width() - reserved).clamp(180.0, 600.0);
        Panel::left("sidebar")
            .default_size(270.0_f32.min(limit))
            .size_range(180.0..=limit)
            .resizable(true)
            .frame(Frame::new().fill(self.theme.side_bar))
            .show(ui, |ui| {
                self.side_bar_header(ui, view, actions);
                let active = self.active_file_doc().and_then(|i| self.docs[i].path.clone());
                // ツリーは端まで塗るので余白なし。ほかの画面は内側に余白を置く。
                let margin = match view {
                    View::Explorer => Margin::ZERO,
                    View::Search | View::Scm | View::Extensions | View::Plugin(_) => {
                        Margin { left: 12, right: 8, top: 0, bottom: 4 }
                    }
                };
                Frame::new().inner_margin(margin).show(ui, |ui| {
                    actions.extend(match view {
                        View::Explorer => {
                            self.outline_sidebar(ui);
                            self.explorer.plugin_menus = self.plugins.menus();
                            self.explorer.diagnostics = self.diagnostic_marks();
                            self.explorer.ui(ui, &self.theme, active.as_deref(), &mut self.git, self.settings.colored_folders)
                        }
                        View::Search => {
                            let reviewing = self.search.reviewing_replacements();
                            let dirty = if reviewing {
                                self.docs.iter().enumerate().filter(|(i, _)| self.changed_after_save(*i))
                                    .filter_map(|(_, doc)| doc.path.clone()).collect::<Vec<_>>()
                            } else { Vec::new() };
                            let trusted = reviewing && self.explorer.root().is_some_and(|root| self.trust.trusted(root));
                            self.search.ui(ui, &self.theme, self.explorer.root(), trusted, self.settings.auto_save, &dirty)
                        },
                        View::Scm => self.git.sidebar_ui(ui, &self.theme),
                        View::Extensions => {
                            let settings_error = self.settings_broken.then(|| {
                                let path = crate::i18n::sanitize(&self.settings_file.display().to_string());
                                format!("{} · {} · {}", tf("Cannot save settings: {error}", &[("error", &path)]),
                                    t("Preferences: Open settings.json"), t("Plugins: Reload"))
                            });
                            self.plugins.extensions_ui_with_settings_error(ui, &self.theme, settings_error.as_deref())
                        },
                        View::Plugin(key) => self.plugin_view_ui(ui, key),
                    });
                    ui.take_available_space();
                });
            });
    }

    /// ファイルとフォルダー(`path_key`)ごとの (エラー数, 警告数)。フォルダーには中のファイルの分を足す。
    fn diagnostic_marks(&self) -> std::collections::HashMap<String, (usize, usize)> {
        use crate::lsp::Severity;
        let mut marks: std::collections::HashMap<String, (usize, usize)> = Default::default();
        let root = self.explorer.root();
        let plugin_counts = self.plugins.file_diagnostic_counts();
        // Avoid walking the Explorer's already-cached directory entries in the
        // ordinary clean/no-diagnostics case.
        if plugin_counts.is_empty() && self.lsp.all_diagnostics().next().is_none() {
            return marks;
        }
        #[cfg(windows)]
        let aliases = self.explorer.diagnostic_aliases();
        #[cfg(windows)]
        let known_path = |path: &std::path::Path| {
            aliases.get(&crate::lsp::path_key(path).to_ascii_lowercase())
                .and_then(|known| *known)
                .filter(|known| crate::lsp::diagnostic_alias(known, path))
        };
        let mut add = |path: &std::path::Path, list: &[crate::lsp::Diagnostic]| {
            let errors = list.iter().filter(|d| d.severity == Severity::Error).count();
            let warnings = list.iter().filter(|d| d.severity == Severity::Warning).count();
            #[cfg(windows)]
            let path = known_path(path).unwrap_or(path);
            add_marks(&mut marks, root, path, (errors, warnings));
        };
        for (path, list) in self.lsp.all_diagnostics() {
            add(path, list);
        }
        for (path, counts) in plugin_counts {
            #[cfg(windows)]
            let path = known_path(&path).unwrap_or(&path);
            #[cfg(not(windows))]
            let path = &path;
            add_marks(&mut marks, root, path, counts);
        }
        marks
    }

    /// 画面の名前と、その画面でよく使う操作。
    fn side_bar_header(&mut self, ui: &mut egui::Ui, view: View, actions: &mut Vec<AppAction>) {
        let title = match view {
            View::Explorer => t("Explorer").into_owned(),
            View::Search => t("Search").into_owned(),
            View::Scm => t("Source Control").into_owned(),
            View::Extensions => t("Extensions").into_owned(),
            // 組み込みの画面と見分けられるように、プラグインの ID を添える。
            View::Plugin(key) => {
                self.plugins.view(key).map(|v| format!("{} — {}", v.spec.title, v.plugin)).unwrap_or_default()
            }
        };
        let buttons: &[(Icon, &str, &str)] = match view {
            View::Explorer => &[(Icon::Search, mark("Go to File (Ctrl+P)"), "workbench.quickOpen")],
            View::Search | View::Plugin(_) => &[],
            View::Scm => &[(Icon::Branch, mark("Git: Refresh"), "git.refresh")],
            View::Extensions => &[
                (Icon::Plus, mark("Create New Plugin"), "plugins.create"),
                (Icon::Folder, mark("Install from Folder"), "plugins.install"),
            ],
        };
        Frame::new().inner_margin(Margin { left: 14, right: 6, top: 6, bottom: 4 }).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.set_height(22.0);
                ui.spacing_mut().item_spacing.x = 2.0;
                let font = Scale::Small.font(ui.ctx());
                let width = (ui.available_width() - buttons.len() as f32 * 28.0 - 2.0).max(1.0);
                let color = self.theme.side_bar_heading;
                let label = widgets::fit(ui.painter(), &title, font, color, width);
                let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 22.0), egui::Sense::hover());
                if label.elided {
                    response.on_hover_text(title);
                }
                let at = egui::pos2(rect.left(), rect.center().y - label.size().y / 2.0);
                ui.painter().galley(at, label, color);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    for &(icon, tip, command) in buttons.iter().rev() {
                        if widgets::icon_button(ui, &self.theme, icon, &crate::shortcuts::tip(&self.settings.shortcut_overrides, command, t_dyn(tip).into())).clicked() {
                            actions.push(AppAction::RunCommand(command.into()));
                        }
                    }
                });
            });
        });
    }

    /// プラグインの画面の中身(下部パネルからも使う)。
    pub(crate) fn plugin_view_ui(&mut self, ui: &mut egui::Ui, key: u64) -> Vec<AppAction> {
        let Some(view) = self.plugins.view(key) else {
            ui.label(RichText::new(t("The plugin for this view is disabled.")).color(self.theme.text_dim));
            return Vec::new();
        };
        let (plugin, id) = (view.plugin.clone(), view.spec.id.clone());
        if let Some((approval, problem)) = self.plugins.view_problem(&plugin) {
            let mut actions = Vec::new();
            let color = if approval { self.theme.text_dim } else { self.theme.error };
            ui.add(egui::Label::new(RichText::new(problem).color(color)).wrap().selectable(true));
            ui.add_space(8.0);
            if approval {
                if widgets::button(ui, &self.theme, &t("Review Permissions"), true).clicked() {
                    actions.push(AppAction::ReviewPermissions(plugin));
                }
            } else if widgets::button(ui, &self.theme, &t("Reload"), false).clicked() {
                actions.push(AppAction::RunCommand("plugins.reload".into()));
            }
            return actions;
        }
        let state = self.plugins.view_state(&plugin, &id);
        if state.widgets.is_empty() {
            ui.label(RichText::new(t("There is nothing to show yet.")).color(self.theme.text_dim));
        }
        egui::ScrollArea::vertical()
            .id_salt(("plugin-view", key))
            .auto_shrink(false)
            .show(ui, |ui| plugin_widgets::show(ui, &self.theme, &plugin, &id, &state))
            .inner
            .into_iter()
            .map(|event| AppAction::PluginUi(Box::new(event)))
            .collect()
    }
}

/// `path` とその親フォルダー(`root` の中だけ)に、(エラー数, 警告数) を足す。
fn add_marks(
    marks: &mut std::collections::HashMap<String, (usize, usize)>,
    root: Option<&std::path::Path>,
    path: &std::path::Path,
    (errors, warnings): (usize, usize),
) {
    if errors + warnings == 0 {
        return;
    }
    for ancestor in path.ancestors() {
        if root.is_some_and(|r| !ancestor.starts_with(r)) {
            break;
        }
        let entry = marks.entry(crate::lsp::path_key(ancestor)).or_default();
        entry.0 += errors;
        entry.1 += warnings;
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::add_marks;
    use crate::lsp::path_key;

    #[test]
    fn diagnostics_roll_up_into_parent_folders_inside_the_root() {
        let root = Path::new("C:/work/app");
        let mut marks = Default::default();
        add_marks(&mut marks, Some(root), Path::new("C:/work/app/src/a.rs"), (2, 1));
        add_marks(&mut marks, Some(root), Path::new("C:/work/app/src/b.rs"), (0, 3));
        add_marks(&mut marks, Some(root), Path::new("C:/work/app/ok.rs"), (0, 0));
        assert_eq!(marks[&path_key(Path::new("C:/work/app/src/a.rs"))], (2, 1));
        assert_eq!(marks[&path_key(Path::new("C:/work/app/src"))], (2, 4));
        assert_eq!(marks[&path_key(root)], (2, 4));
        // ルートの外や、問題のないファイルは載せない。
        assert!(!marks.contains_key(&path_key(Path::new("C:/work"))));
        assert!(!marks.contains_key(&path_key(Path::new("C:/work/app/ok.rs"))));
    }
}
