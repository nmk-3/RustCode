//! A compact searchable list of built-in command bindings.
use super::{
    icons::{self, Icon},
    widgets,
};
use crate::{
    commands::{AppAction, BUILTIN_COMMANDS},
    i18n::{t, t_dyn},
    settings::Settings,
    shortcuts,
    theme::Theme,
};
use eframe::egui::{self, Align, CursorIcon, FontId, Layout, Rect, RichText, Sense, pos2, vec2};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Filter {
    #[default]
    All,
    Assigned,
    Modified,
}

#[derive(Clone, Copy)]
pub(crate) struct Context<'a> {
    pub(super) plugins: &'a crate::plugin::PluginHost,
    pub(super) writable: bool,
}

// Use the same font and horizontal padding as the compact buttons. This
// allows localized filters and Reset All to share a row only when they fit.
pub(super) fn compact_button_width(ui: &egui::Ui, text: &str) -> f32 {
    (ui.painter().layout_no_wrap(text.to_owned(), crate::theme::Scale::Body.font(ui.ctx()), ui.visuals().text_color()).size().x + 16.0).max(60.0)
}

pub(super) fn draw(
    ui: &mut egui::Ui,
    theme: &Theme,
    settings: &Settings,
    context: Context<'_>,
    query: &str,
    filter: &mut Filter,
    actions: &mut Vec<AppAction>,
) {
    let compact = ui.available_width() < 400.0 || ui.clip_rect().height() < 300.0;
    let help = t("Change keybindings for commands. Changes take effect immediately.");
    ui.add_space(if compact { 2.0 } else { 8.0 });
    let title = |ui: &mut egui::Ui| {
        ui.add(egui::Label::new(RichText::new(t("Keyboard Shortcuts")).strong().size(15.0)).wrap());
    };
    let reset = |ui: &mut egui::Ui, actions: &mut Vec<AppAction>| {
        if ui
            .add_enabled_ui(
                context.writable && !settings.shortcut_overrides.is_empty(),
                |ui| {
                    widgets::compact_button_variant(
                        ui,
                        theme,
                        &t("Reset all"),
                        widgets::Variant::Secondary,
                    )
                    .clicked()
                },
            )
            .inner
        {
            actions.push(AppAction::ResetAllShortcuts);
        }
    };
    let width = ui.available_width();
    if compact {
        let reset_width = compact_button_width(ui, &t("Reset all")).min((width * 0.48).max(1.0));
        let title_width = (width - reset_width - ui.spacing().item_spacing.x).max(1.0);
        ui.horizontal(|ui| {
            let title = t("Keyboard Shortcuts");
            let galley = widgets::fit(ui.painter(), &title, crate::theme::semibold(ui.ctx(), 14.0), theme.text, title_width);
            let (rect, response) = ui.allocate_exact_size(vec2(title_width, 24.0), Sense::hover());
            ui.painter().with_clip_rect(rect.intersect(ui.clip_rect())).galley(
                pos2(rect.left(), rect.center().y - galley.size().y / 2.0), galley, theme.text,
            );
            response.on_hover_text(format!("{title}\n{help}"));
            ui.allocate_ui_with_layout(vec2(reset_width, 24.0), Layout::right_to_left(Align::Center),
                |ui| reset(ui, actions));
        });
    } else if width >= 300.0 {
        ui.horizontal(|ui| {
            ui.allocate_ui_with_layout(
                vec2(width * 0.65, 26.0),
                Layout::left_to_right(Align::Center),
                title,
            );
            ui.allocate_ui_with_layout(
                vec2((ui.available_width()).max(1.0), 26.0),
                Layout::right_to_left(Align::Center),
                |ui| reset(ui, actions),
            );
        });
    } else {
        title(ui);
        reset(ui, actions);
    }
    if !compact {
        ui.add(egui::Label::new(RichText::new(help).color(theme.text_dim)).wrap());
    }
    if !context.writable {
        ui.add(egui::Label::new(RichText::new(t("settings.json has a syntax error. Settings will not be rewritten until you fix and save it.")).color(theme.warning)).wrap());
    }
    ui.add_space(if compact { 2.0 } else { 8.0 });
    let labels = [
        t("All Commands").into_owned(),
        t("Assigned").into_owned(),
        t("Modified").into_owned(),
    ];
    let filters = [Filter::All, Filter::Assigned, Filter::Modified];
    let filter_width = labels.iter().map(|label| compact_button_width(ui, label)).sum::<f32>()
        + ui.spacing().item_spacing.x * 2.0;
    if compact && filter_width > width {
        let index = filters.iter().position(|value| *value == *filter).unwrap_or(0);
        egui::ComboBox::from_id_salt("shortcut-filter")
            .selected_text(&labels[index])
            .width(width.min(220.0))
            .truncate()
            .show_ui(ui, |ui| {
                for (index, label) in labels.iter().enumerate() {
                    ui.selectable_value(filter, filters[index], label);
                }
            });
    } else {
        ui.horizontal_wrapped(|ui| {
            for (index, label) in labels.iter().enumerate() {
                if widgets::compact_button_variant(
                    ui,
                    theme,
                    label,
                    if *filter == filters[index] {
                        widgets::Variant::Primary
                    } else {
                        widgets::Variant::Secondary
                    },
                )
                .clicked()
                {
                    *filter = filters[index];
                }
            }
        });
    }
    ui.add_space(if compact { 4.0 } else { 10.0 });
    let wide = ui.available_width() >= 540.0;
    if wide {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
        let p = ui.painter();
        for (label, x) in [
            (t("Command"), rect.left() + 10.0),
            (t("Keybinding"), rect.left() + rect.width() * 0.47),
            (t("Source"), rect.left() + rect.width() * 0.76),
        ] {
            let room = if x < rect.left() + rect.width() * 0.47 {
                rect.width() * 0.45
            } else if x < rect.left() + rect.width() * 0.76 {
                rect.width() * 0.27
            } else {
                rect.width() * 0.19 - 45.0
            };
            let galley = widgets::fit(
                p,
                &label,
                FontId::proportional(12.0),
                theme.text_dim,
                room.max(1.0),
            );
            p.galley(
                pos2(x, rect.center().y - galley.size().y / 2.0),
                galley,
                theme.text_dim,
            );
        }
        widgets::divider(ui, theme);
    }
    let query = query.trim().to_lowercase();
    let mut shown = 0usize;
    let mut draw_row = |id: &str,
                        title_local: &str,
                        binding: &str,
                        source: &str,
                        editable_id: Option<&'static str>,
                        modified: bool| {
        let protected = editable_id.is_none();
        ui.push_id((id, binding), |ui| {
            let width = ui.available_width();
            let height = if wide { 34.0 } else { 56.0 };
            let (rect, row) = ui.allocate_exact_size(
                vec2(width, height),
                if protected {
                    Sense::hover()
                } else {
                    Sense::click()
                },
            );
            if !ui.is_rect_visible(rect) {
                return;
            }
            let fill = if row.hovered() || row.has_focus() {
                theme.hover
            } else if shown.is_multiple_of(2) {
                theme.raised(theme.editor_bg, 0.025)
            } else {
                theme.editor_bg
            };
            ui.painter().rect_filled(rect, 3.0, fill);
            if modified {
                ui.painter().rect_filled(
                    Rect::from_min_size(rect.left_top() + vec2(0.0, 4.0), vec2(3.0, height - 8.0)),
                    1.0,
                    theme.accent,
                );
            }
            let reset_rect = Rect::from_center_size(
                pos2(rect.right() - 14.0, rect.center().y),
                vec2(24.0, 24.0),
            );
            let edit_rect = Rect::from_center_size(
                pos2(rect.right() - 42.0, rect.center().y),
                vec2(24.0, 24.0),
            );
            let p = ui.painter().with_clip_rect(rect);
            let title_y = if wide {
                rect.center().y
            } else {
                rect.top() + 12.0
            };
            let title_space = if wide {
                width * 0.47 - 16.0
            } else {
                width - 16.0
            };
            let galley = widgets::fit(
                &p,
                title_local,
                FontId::proportional(13.0),
                theme.text,
                title_space.max(1.0),
            );
            let elided = galley.elided;
            p.galley(
                pos2(rect.left() + 10.0, title_y - galley.size().y / 2.0),
                galley,
                theme.text,
            );
            let key_x = if wide {
                rect.left() + width * 0.47
            } else {
                rect.left() + 10.0
            };
            let key_y = if wide {
                rect.center().y
            } else {
                rect.top() + 35.0
            };
            let key_budget = if wide {
                width * 0.29 - 12.0
            } else {
                (width - 76.0).max(1.0)
            };
            let caps = widgets::keycaps_width(&p, binding);
            if !binding.is_empty() && caps <= key_budget {
                widgets::keycaps(&p, theme, pos2(key_x + caps, key_y), binding);
            } else {
                let value = if binding.is_empty() { "—" } else { binding };
                let g = widgets::fit(
                    &p,
                    value,
                    FontId::proportional(12.0),
                    theme.text_dim,
                    key_budget.max(1.0),
                );
                p.galley(pos2(key_x, key_y - g.size().y / 2.0), g, theme.text_dim);
            }
            if wide {
                let x = rect.left() + width * 0.76;
                let color = if modified {
                    theme.accent_text(fill)
                } else {
                    theme.text_dim
                };
                let g = widgets::fit(
                    &p,
                    source,
                    FontId::proportional(12.0),
                    color,
                    (edit_rect.left() - x - 4.0).max(1.0),
                );
                p.galley(pos2(x, rect.center().y - g.size().y / 2.0), g, color);
            }
            if !protected {
                icons::paint(&p, Icon::Pencil, edit_rect.center(), theme.text_dim, 0.8);
            }
            let mut reset = false;
            if modified {
                let reset_id = row.id.with("reset");
                let response = if context.writable {
                    ui.interact(reset_rect, reset_id, Sense::click())
                } else {
                    ui.new_child(egui::UiBuilder::new().max_rect(reset_rect).disabled())
                        .interact(reset_rect, reset_id, Sense::click())
                }
                .on_hover_text(t("Reset to default"));
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::Role::Button,
                        context.writable,
                        t("Reset to default"),
                    )
                });
                if response.hovered() {
                    p.rect_filled(reset_rect, 4.0, theme.hover);
                }
                icons::paint(
                    &p,
                    Icon::Refresh,
                    reset_rect.center(),
                    if context.writable {
                        theme.text_dim
                    } else {
                        theme.text_dim.gamma_multiply(0.5)
                    },
                    0.8,
                );
                reset = response.clicked();
            }
            row.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::Role::Button,
                    !protected,
                    format!("{title_local}: {binding}"),
                )
            });
            let row = if elided || protected || caps > key_budget {
                row.on_hover_text(format!("{title_local}\n{binding}\n{source}"))
            } else {
                row
            };
            if let Some(id) = editable_id {
                if reset {
                    actions.push(AppAction::ResetShortcut(id));
                } else if row.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    actions.push(AppAction::EditShortcut(id));
                }
            }
        });
        shown += 1;
    };
    for &(id, title, _) in BUILTIN_COMMANDS {
        let binding = shortcuts::label(&settings.shortcut_overrides, id);
        let modified = settings.shortcut_overrides.contains_key(id);
        if (*filter == Filter::Assigned && binding.is_empty())
            || (*filter == Filter::Modified && !modified)
        {
            continue;
        }
        let title_local = t_dyn(title);
        let shown_binding = shortcuts::native_label(binding);
        if !matches_query(&query, &[id, title, &title_local, binding, &shown_binding]) {
            continue;
        }
        let editable = shortcuts::editable(id);
        let source = if !editable {
            t("Protected")
        } else if modified {
            t("Custom")
        } else if binding.is_empty() {
            t("Unassigned")
        } else {
            t("Default")
        };
        draw_row(
            id,
            &title_local,
            &shown_binding,
            &source,
            editable.then_some(id),
            modified,
        );
    }
    if *filter != Filter::Modified {
        visit_plugin_bindings(
            context.plugins.keybindings(),
            context.plugins.commands(),
            &query,
            |id, title, binding, owner| {
                draw_row(id, title, binding, owner, None, false);
            },
        );
    }
    if shown == 0 {
        ui.add(egui::Label::new(t("No shortcuts match.")).wrap());
    }
    ui.add_space(10.0);
    ui.add(
        egui::Label::new(
            RichText::new(t(
                "Standard text-field and operating-system shortcuts stay protected.",
            ))
            .small()
            .color(theme.text_dim),
        )
        .wrap(),
    );
}

fn matches_query(query: &str, terms: &[&str]) -> bool {
    query.is_empty() || terms.iter().any(|term| term.to_lowercase().contains(query))
}

fn visit_plugin_bindings(
    bindings: &[(egui::KeyboardShortcut, String)],
    commands: &[crate::plugin::PluginCommand],
    query: &str,
    mut visit: impl FnMut(&str, &str, &str, &str),
) {
    if bindings.is_empty() {
        return;
    }
    // The registration result excludes conflicts. Commands may have alternate keys;
    // omit hidden commands, as in the command palette.
    let titles: std::collections::HashMap<_, _> = commands
        .iter()
        .map(|c| (c.id.as_str(), c.title.as_str()))
        .collect();
    for (key, id) in bindings {
        let Some(&title) = titles.get(id.as_str()) else {
            continue;
        };
        let binding = shortcuts::display(*key);
        let owner = id
            .strip_prefix("plugin.")
            .and_then(|rest| rest.split_once('.'))
            .map_or(id.as_str(), |(owner, _)| owner);
        let shown_binding = shortcuts::native_label(&binding);
        if matches_query(query, &[id, title, &binding, &shown_binding, owner]) {
            visit(id, title, &shown_binding, owner);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{commands::parse_shortcut, plugin::PluginCommand};

    #[test]
    fn registered_plugin_aliases_are_visible_and_searchable_but_hidden_and_rejected_are_not() {
        let id = "plugin.demo.print";
        let commands = [PluginCommand {
            id: id.into(),
            title: "Print".into(),
            keybinding: "F9".into(),
        }];
        let bindings = [("F7", id), ("F8", id), ("F6", "plugin.demo.hidden")]
            .map(|(key, id)| (parse_shortcut(key).unwrap(), id.to_owned()));
        let results = |query: &str| {
            let mut hits = Vec::new();
            visit_plugin_bindings(&bindings, &commands, query, |_, title, key, owner| {
                assert_eq!((title, owner), ("Print", "demo"));
                hits.push(key.to_owned());
            });
            hits
        };
        assert_eq!(results("demo"), ["F7", "F8"]);
        assert_eq!(results("print"), ["F7", "F8"]);
        assert_eq!(results("f8"), ["F8"]);
        assert!(results("f9").is_empty());
        assert!(results("hidden").is_empty());
    }
}
