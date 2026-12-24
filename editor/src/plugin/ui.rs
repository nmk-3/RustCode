//! サイドバーの「拡張機能」(担当: UI)。
use std::rc::Rc;

use eframe::egui::{self, Align, Align2, FontId, Layout, Rect, RichText, Sense, Stroke, pos2, vec2};

use super::consent::permission_section;
use super::contrib::Widget;
use super::{Plugin, PluginHost};
use crate::commands::AppAction;
use crate::theme::{self, Theme};
use crate::ui::{filetype, plugin_widgets, widgets};

impl Plugin {
    /// カードのパネル。毎フレーム呼ぶので、中身は複製せず共有する。
    pub(super) fn panel(&self) -> Rc<Vec<Widget>> {
        self.state.borrow().views.get("").map(|v| v.widgets.clone()).unwrap_or_default()
    }
}

impl PluginHost {
    /// サイドバーの「拡張機能」。ボタン操作は `AppAction` で返す。
    pub fn extensions_ui(&mut self, ui: &mut egui::Ui, theme: &Theme) -> Vec<AppAction> {
        let mut actions = Vec::new();

        let filter_id = egui::Id::unique("extension-filter");
        let mut filter: String = ui.data_mut(|d| d.get_temp(filter_id).unwrap_or_default());
        let edit = ui.add(
            egui::TextEdit::singleline(&mut filter)
                .hint_text(crate::tr!("Search plugins").into_owned())
                .margin(vec2(8.0, 4.0))
                .desired_width(f32::INFINITY),
        );
        if edit.changed() {
            ui.data_mut(|d| d.insert_temp(filter_id, filter.clone()));
        }
        ui.add_space(6.0);
        let needle = filter.trim().to_lowercase();

        // ふだんのスクロールバーは中身の上に浮くので、カードの右端(切り替えスイッチ)に重なる。
        // ここでは、バーの太さと少しの余白を中身の外に確保する。
        let scroll = &mut ui.spacing_mut().scroll;
        scroll.floating_allocated_width = scroll.bar_width + 10.0;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let enabled = self.plugins.iter().filter(|p| p.enabled).count();
            // 折りたためる見出し。件数と、有効なものの数を出す。
            let open_id = egui::Id::unique("extensions-installed-open");
            let mut open: bool = ui.data_mut(|d| d.get_temp(open_id).unwrap_or(true));
            let header = widgets::section_header(ui, theme, "extensions-installed", &crate::tr!("Installed"), Some(self.plugins.len()), &mut open);
            header.on_hover_text(crate::tr!("{count} enabled", count = enabled));
            ui.data_mut(|d| d.insert_temp(open_id, open));
            ui.add_space(4.0);
            if open {
                if self.plugins.is_empty() {
                    ui.add(egui::Label::new(RichText::new(crate::tr!("No plugins.")).color(theme.text_dim)).wrap());
                    ui.add_space(6.0);
                    if widgets::button(ui, theme, &crate::tr!("Create New"), true).clicked() {
                        actions.push(AppAction::RunCommand("plugins.create".into()));
                    }
                } else {
                    let mut matching = self.plugins.iter().filter(|p| {
                        needle.is_empty()
                            || [&p.name, &p.id, &p.description].iter().any(|s| s.to_lowercase().contains(&needle))
                            || p.manifest.as_ref().is_some_and(|m| m.contributes.translations.iter()
                                .any(|spec| spec.name.to_lowercase().contains(&needle) || spec.language.to_lowercase().contains(&needle)))
                    }).peekable();
                    if matching.peek().is_none() {
                        ui.add(egui::Label::new(RichText::new(crate::tr!("No results")).color(theme.text_dim)).wrap());
                        ui.add_space(6.0);
                    }
                    for plugin in matching {
                        ui.push_id(&plugin.dir, |ui| card(ui, theme, plugin, &self.commands, &mut actions));
                        ui.add_space(8.0);
                    }
                }
            }
            // 狭いサイドバーでも、リンクの文字が途中で折れないように 1 行に 1 つ。
            if ui.link(crate::tr!("Reload").into_owned()).clicked() {
                actions.push(AppAction::RunCommand("plugins.reload".into()));
            }
            if ui.link(crate::tr!("How to Write Plugins").into_owned()).clicked() {
                actions.push(AppAction::RunCommand("help.plugins".into()));
            }
            if ui.link(crate::tr!("Open Plugins Folder").into_owned()).clicked() {
                actions.push(AppAction::OpenPluginsFolder);
            }
        });
        actions
    }
}

/// プラグインごとに決まる色。
fn color_of(name: &str) -> egui::Color32 {
    let palette = [0x3b82c4, 0x8b63c9, 0xc4683b, 0x3f9d6b, 0xb8557f, 0x8a8a35];
    let hash = name.bytes().fold(0usize, |h, b| h.wrapping_mul(31).wrapping_add(usize::from(b)));
    let color: u32 = palette[hash % palette.len()];
    egui::Color32::from_rgb((color >> 16) as u8, (color >> 8) as u8, color as u8)
}

// Only a single-purpose, single-language pack can use its own language
// name as the display title. General plugins keep their declared identity.
fn single_pack_name(plugin: &Plugin) -> Option<&str> {
    let m = plugin.manifest.as_deref()?;
    let c = &m.contributes;
    let [language] = c.translations.as_slice() else { return None };
    // A pack with an unrelated declared name must not lose that identity.
    m.name.split_once(" / ").filter(|(_, native)| native.starts_with(&language.name))?;
    (m.runtime == super::manifest::RuntimeKind::Rhai
        && m.main.is_none() && m.command.is_empty() && m.permissions.is_empty()
        && m.commands.is_empty() && m.settings.is_empty() && m.themes.is_empty()
        && c.commands.is_empty() && c.themes.is_empty() && c.views.is_empty()
        && c.menus.is_empty() && c.snippets.is_empty() && c.languages.is_empty()
        && c.keybindings.is_empty()).then_some(language.name.as_str())
}

fn card_identity(plugin: &Plugin) -> String {
    let mut identity = plugin.name.clone();
    if !plugin.id.is_empty() {
        identity.push('\n');
        identity.push_str(&plugin.id);
    }
    if !plugin.author.is_empty() {
        identity.push('\n');
        identity.push_str(&plugin.author);
    }
    identity
}

fn card_title(ui: &mut egui::Ui, theme: &Theme, plugin: &Plugin, title: &str) {
    let font = theme::semibold(ui.ctx(), 13.0);
    let mut job = egui::text::LayoutJob::simple(title.to_owned(), font, theme.text, ui.available_width().max(1.0));
    job.wrap.max_rows = 2;
    let galley = ui.painter().layout_job(job);
    let elided = galley.elided;
    let response = ui.add(egui::Label::new(galley).show_tooltip_when_elided(false));
    if elided || title != plugin.name {
        response.on_hover_text(card_identity(plugin));
    }
}

fn card(ui: &mut egui::Ui, theme: &Theme, plugin: &Plugin, registered: &[super::PluginCommand], actions: &mut Vec<AppAction>) {
    let failed = plugin.error.is_some() || plugin.runtime_error.is_some();
    let border = if failed { theme.error.gamma_multiply(0.7) } else { theme.border_soft() };
    let shown = egui::Frame::new()
        .fill(theme.raised(theme.side_bar, 0.04))
        .stroke(Stroke::new(1.0, border))
        .corner_radius(theme::tokens::radius::MD)
        .inner_margin(12.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let pack = single_pack_name(plugin);
            let title = pack.unwrap_or(&plugin.name);
            ui.horizontal(|ui| {
                // 名前の 1 文字目を使ったアイコン。
                let size = if ui.available_width() < 190.0 { 30.0 } else { 38.0 };
                let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
                let fill = if plugin.enabled { color_of(&plugin.name) } else { theme.widget_bg };
                ui.painter().rect_filled(rect, 9.0, fill);
                // 上から下へ、わずかに明るくして厚みを出す。
                ui.painter().rect_filled(rect.with_max_y(rect.center().y), egui::CornerRadius { nw: 9, ne: 9, sw: 0, se: 0 }, egui::Color32::from_white_alpha(if plugin.enabled { 22 } else { 6 }));
                let initial: String = title.chars().take(1).collect();
                let font = theme::semibold(ui.ctx(), 16.0);
                ui.painter().text(rect.center(), Align2::CENTER_CENTER, initial, font, if plugin.enabled { egui::Color32::WHITE } else { theme.text_dim });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    // 定義が壊れているものは ID が分からないので切り替えられない。
                    let mut enabled = plugin.enabled;
                    let response = ui
                        .add_enabled_ui(!plugin.id.is_empty(), |ui| widgets::toggle(ui, theme, &mut enabled, &plugin.name))
                        .inner
                        .on_hover_ui(|ui| {
                            ui.label(if plugin.enabled { crate::tr!("Disable") } else { crate::tr!("Enable") });
                            if pack.is_some() { ui.label(card_identity(plugin)); }
                        });
                    if response.changed() {
                        actions.push(AppAction::SetPluginEnabled { id: plugin.id.clone(), enabled });
                    }
                    ui.with_layout(Layout::top_down(Align::Min), |ui| card_title(ui, theme, plugin, title));
                });
            });
            // Show category and state before version/author and across the full
            // card width, not squeezed between the icon and the switch.
            let mut meta = Vec::new();
            if plugin.manifest.as_ref().is_some_and(|m| !m.contributes.translations.is_empty()) {
                meta.push(crate::tr!("Language Pack").into_owned());
            }
            if !plugin.enabled {
                meta.push(crate::tr!("Disabled").into_owned());
            }
            if !plugin.version.is_empty() {
                meta.push(format!("v{}", plugin.version));
            }
            if !plugin.author.is_empty() {
                meta.push(plugin.author.clone());
            }
            if !meta.is_empty() {
                let text = meta.join(" · ");
                ui.add(egui::Label::new(RichText::new(&text).small().color(theme.text_dim)).truncate());
            }
            if !plugin.description.is_empty() {
                ui.add_space(4.0);
                // Bilingual language packs use ' / ' to separate descriptions.
                // Render each as a paragraph rather than letting the separator
                // and next language wrap mid-line. Keep the full original on hover.
                if pack.is_some()
                    && let Some((first, second)) = plugin.description.split_once(" / ")
                {
                    ui.add(egui::Label::new(first).wrap()).on_hover_text(&plugin.description);
                    ui.add(egui::Label::new(second).wrap()).on_hover_text(&plugin.description);
                } else {
                    ui.add(egui::Label::new(&plugin.description).wrap());
                }
            }
            for error in plugin.error.iter().chain(plugin.runtime_error.iter()) {
                ui.add_space(4.0);
                let text = RichText::new(error).color(theme.error);
                ui.add(egui::Label::new(text).wrap().selectable(true));
            }
            permission_section(ui, theme, plugin, actions);
            language_chips(ui, theme, plugin);
            if plugin.enabled {
                let commands = plugin.commands.iter().filter(|c| !c.hidden);
                if commands.clone().next().is_some() {
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        for command in commands {
                            // 「分類: 名前」は名前だけを出す。
                            let title = command.title.split_once(": ").map_or(command.title.as_str(), |t| t.1);
                            let button = egui::Button::new(RichText::new(title).font(FontId::proportional(12.0)));
                            // The manifest may declare a rejected key or an alias. Use the
                            // registered label (same as the palette), only while hovered.
                            let response = ui.add(button).on_hover_ui(|ui| {
                                let key = registered.iter().find(|c| c.id == command.id)
                                    .map_or("", |c| c.keybinding.as_str());
                                if key.is_empty() {
                                    ui.label(&command.title);
                                } else {
                                    ui.label(format!("{} ({})", command.title, crate::shortcuts::native_label(key)));
                                }
                            });
                            if response.clicked() {
                                actions.push(AppAction::RunCommand(command.id.clone()));
                            }
                        }
                    });
                }
                if !plugin.panel().is_empty() {
                    ui.add_space(6.0);
                    widgets::divider(ui, theme);
                    let state = plugin.state.borrow().views.get("").cloned().unwrap_or_default();
                    for event in plugin_widgets::show(ui, theme, &plugin.id, "", &state) {
                        actions.push(AppAction::PluginUi(Box::new(event)));
                    }
                }
            }
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                let has_settings = plugin.manifest.as_ref().is_some_and(|m| !m.settings.is_empty());
                let link_color = theme.accent_text(theme.raised(theme.side_bar, 0.04));
                if plugin.enabled && has_settings && ui.link(RichText::new(crate::tr!("Settings")).small().color(link_color)).clicked() {
                    actions.push(AppAction::OpenPluginSettings(plugin.id.clone()));
                }
                if ui.link(RichText::new(crate::tr!("Open Source")).small().color(link_color)).clicked() {
                    let dir = &plugin.dir;
                    // 後に開いたほうが前に出るので、定義を先にする。
                    for name in ["plugin.toml", "main.rhai", "main.py", "main.js", "main.mjs", "main.ts"] {
                        let file = dir.join(name);
                        if file.is_file() {
                            actions.push(AppAction::OpenFile(file));
                        }
                    }
                }
            });
        });
    // ホバーすると、縁がアクセント色に変わる。
    let hover = crate::ui::widgets::ease(ui.ctx(), shown.response.id.with("hover"), shown.response.contains_pointer());
    if hover > 0.0 && !failed {
        ui.painter().rect_stroke(
            shown.response.rect,
            theme::tokens::radius::MD,
            Stroke::new(1.0, theme.accent.gamma_multiply(0.7 * hover)),
            egui::StrokeKind::Inside,
        );
    }
}

/// このプラグインが足した言語を、絵と名前で並べる。
fn language_chips(ui: &mut egui::Ui, theme: &Theme, plugin: &Plugin) {
    let Some(manifest) = plugin.manifest.as_ref().filter(|_| plugin.enabled) else { return };
    let languages = &manifest.contributes.languages;
    if languages.is_empty() {
        return;
    }
    ui.add_space(6.0);
    // 1 つの言語は 1 つのかたまり(絵 + 名前)として並べ、入りきらなければ次の行へ送る。
    let widest = ui.max_rect().width();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
        for language in languages {
            let emblem = filetype::emblem_of_spec(language);
            language_chip(ui, theme, &emblem, &language.name, widest);
        }
    });
}

/// 言語の絵と名前の小さなラベル。長い名前は「…」で省き、マウスを置くと全部を出す。
fn language_chip(ui: &mut egui::Ui, theme: &Theme, emblem: &filetype::Emblem, name: &str, widest: f32) {
    let fill = theme.raised(theme.raised(theme.side_bar, 0.04), 0.07);
    let ink = theme::ensure_contrast(theme.text_dim, fill, 4.5);
    let font = FontId::proportional(theme::tokens::text_size::CAPTION);
    let galley = widgets::fit(ui.painter(), name, font, ink, (widest - 40.0).max(32.0));
    let size = vec2(6.0 + 16.0 + 5.0 + galley.size().x + 8.0, 22.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_filled(rect, 11.0, fill);
    let icon = Rect::from_center_size(pos2(rect.left() + 6.0 + 8.0, rect.center().y), vec2(16.0, 16.0));
    filetype::paint_emblem(ui.painter(), icon, emblem, theme::mix(fill, theme.side_bar, 0.5));
    ui.painter().galley(pos2(icon.right() + 5.0, rect.center().y - galley.size().y / 2.0), galley, ink);
    response.on_hover_text(crate::tr!("Language: {name}", name = name));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_single_purpose_language_packs_use_the_native_language_name() {
        let doc = r#"id = "demo"
name = "Chinese (Simplified) Language Pack / 简体中文"
[[contributes.translations]]
language = "zh-CN"
name = "简体中文"
file = "zh-CN.json"
"#;
        let mut plugin = Plugin::new("demo".into(), std::path::PathBuf::from("demo"), "Demo".into());
        plugin.manifest = Some(Rc::new(toml::from_str(doc).unwrap()));
        assert_eq!(single_pack_name(&plugin), Some("简体中文"));
        let unrelated = doc.replace("Chinese (Simplified) Language Pack / 简体中文", "My own unique plugin");
        plugin.manifest = Some(Rc::new(toml::from_str(&unrelated).unwrap()));
        assert_eq!(single_pack_name(&plugin), None);
        let scripted = format!("main = \"main.rhai\"\n{doc}");
        plugin.manifest = Some(Rc::new(toml::from_str(&scripted).unwrap()));
        assert_eq!(single_pack_name(&plugin), None);
        let multiple = format!("{doc}\n[[contributes.translations]]\nlanguage = \"ja\"\nname = \"日本語\"\nfile = \"ja.json\"\n");
        plugin.manifest = Some(Rc::new(toml::from_str(&multiple).unwrap()));
        assert_eq!(single_pack_name(&plugin), None);
    }
}
