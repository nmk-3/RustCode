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
    #[cfg(test)]
    pub fn extensions_ui(&mut self, ui: &mut egui::Ui, theme: &Theme) -> Vec<AppAction> {
        self.extensions_ui_with_settings_error(ui, theme, None)
    }

    pub(crate) fn extensions_ui_with_settings_error(&mut self, ui: &mut egui::Ui, theme: &Theme, settings_error: Option<&str>) -> Vec<AppAction> {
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

        // バーの表示・非表示に関係なく右側に同じ余白を確保する。
        // 詳細を開いてスクロールが必要になってもカードの幅を変えない。
        let scroll = &mut ui.spacing_mut().scroll;
        let gutter = scroll.bar_width + scroll.bar_outer_margin.max(0.0) + 10.0;
        scroll.floating_allocated_width = 0.0;
        // Measure translated links at the same width as the cards. Keep the
        // footer outside the scroll area when there is room for both it and
        // the list; on unusually short panes scroll everything together.
        let footer_width = (ui.available_width() - gutter).max(1.0);
        let links = [
            crate::tr!("Reload").into_owned(),
            crate::tr!("How to Write Plugins").into_owned(),
            crate::tr!("Open Plugins Folder").into_owned(),
        ].map(|label| egui::WidgetText::from(RichText::new(label).color(ui.visuals().hyperlink_color)).into_galley(
            ui, Some(egui::TextWrapMode::Wrap), footer_width, egui::FontSelection::Default,
        ));
        let spacing = ui.spacing().item_spacing.y;
        let footer_height = links.iter().map(|link| link.size().y).sum::<f32>() + spacing * 2.0;
        let gap = 4.0;
        let list_height = ui.available_height() - footer_height - spacing - gap;
        let pin_footer = list_height.is_finite() && list_height >= 48.0;
        let mut list = egui::ScrollArea::vertical().auto_shrink(false);
        if pin_footer {
            list = list.max_height(list_height);
        }
        list.show(ui, |ui| {
            ui.set_width((ui.available_width() - gutter).max(1.0));
            if let Some(error) = settings_error {
                ui.add(egui::Label::new(RichText::new(error).color(theme.warning)).wrap());
                ui.add_space(6.0);
            } else if let Some(error) = self.scan_error() {
                // Display the same diagnostic after the toast disappears.
                // The regular Reload footer is still available; never delete
                // a recovery record or change an owner to clear this banner.
                let error = crate::i18n::sanitize(error);
                let label: String = error.chars().take(512).collect();
                let message = crate::tr!("Cannot read the plugins folder: {error}", error = label);
                ui.add(egui::Label::new(RichText::new(message).color(theme.warning)).wrap());
                ui.add_space(6.0);
            } else if self.scan_retry_pending() {
                ui.add(egui::Label::new(RichText::new(crate::tr!("Loading…")).color(theme.text_dim)).wrap());
                ui.add_space(6.0);
            }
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
                    if settings_error.is_none() && self.scan_finished() {
                        ui.add(egui::Label::new(RichText::new(crate::tr!("No plugins.")).color(theme.text_dim)).wrap());
                        ui.add_space(6.0);
                        if widgets::button(ui, theme, &crate::tr!("Create New"), true).clicked() {
                            actions.push(AppAction::RunCommand("plugins.create".into()));
                        }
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
                        ui.add_space(4.0);
                    }
                }
            }
            if !pin_footer {
                extension_footer(ui, &links, &mut actions);
            }
        });
        if pin_footer {
            ui.add_space(gap);
            extension_footer(ui, &links, &mut actions);
        }
        actions
    }
}

fn extension_footer(ui: &mut egui::Ui, links: &[std::sync::Arc<egui::Galley>; 3], actions: &mut Vec<AppAction>) {
    if ui.link(links[0].clone()).clicked() {
        actions.push(AppAction::RunCommand("plugins.reload".into()));
    }
    if ui.link(links[1].clone()).clicked() {
        actions.push(AppAction::RunCommand("help.plugins".into()));
    }
    if ui.link(links[2].clone()).clicked() {
        actions.push(AppAction::OpenPluginsFolder);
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

// The header already shows the native language. Drop only the represented
// native label (or one of the approved bundled bilingual names) from the
// expanded title; never hide an arbitrary suffix in a third-party pack name.
fn expanded_card_name<'a>(name: &'a str, pack: Option<&str>) -> &'a str {
    let Some(pack) = pack else { return name };
    let Some((english, native)) = name.split_once(" / ") else { return name };
    let bundled_bilingual = matches!((english, native),
        ("Chinese (Simplified) Language Pack", "\u{7b80}\u{4f53}\u{4e2d}\u{6587} \u{8bed}\u{8a00}\u{5305}")
        | ("Chinese (Traditional) Language Pack", "\u{7e41}\u{9ad4}\u{4e2d}\u{6587} \u{8a9e}\u{8a00}\u{5957}\u{4ef6}")
        | ("Japanese Language Pack", "\u{65e5}\u{672c}\u{8a9e} \u{8a00}\u{8a9e}\u{30d1}\u{30c3}\u{30af}")
        | ("Korean Language Pack", "\u{d55c}\u{ad6d}\u{c5b4} \u{c5b8}\u{c5b4} \u{d329}"));
    if native == pack || bundled_bilingual { english } else { name }
}

fn card_title(ui: &mut egui::Ui, theme: &Theme, plugin: &Plugin, title: &str) -> egui::Response {
    let galley = widgets::fit(
        ui.painter(), title, theme::semibold(ui.ctx(), 13.0), theme.text, ui.available_width().max(1.0),
    );
    ui.add(egui::Label::new(galley).sense(Sense::click()).show_tooltip_when_elided(false))
        .on_hover_ui(|ui| { ui.label(card_identity(plugin)); })
}

fn card(ui: &mut egui::Ui, theme: &Theme, plugin: &Plugin, registered: &[super::PluginCommand], actions: &mut Vec<AppAction>) {
    let expand_id = ui.scope_id().with("extensions-detail");
    let mut expanded: bool = ui.data_mut(|d| d.get_temp(expand_id).unwrap_or(false));
    let failed = plugin.error.is_some() || plugin.runtime_error.is_some();
    let border = if failed { theme.error.gamma_multiply(0.7) } else { theme.border_soft() };
    let shown = egui::Frame::new()
        .fill(theme.raised(theme.side_bar, 0.04))
        .stroke(Stroke::new(1.0, border))
        .corner_radius(theme::tokens::radius::MD)
        .inner_margin(8.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(5.0, 3.0);
            let pack = single_pack_name(plugin);
            let title = pack.unwrap_or(&plugin.name);
            ui.horizontal(|ui| {
                // 名前の 1 文字目を使ったアイコン。
                let size = 32.0;
                let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
                let fill = if plugin.enabled { color_of(&plugin.name) } else { theme.widget_bg };
                ui.painter().rect_filled(rect, 7.0, fill);
                let initial: String = title.chars().take(1).collect();
                let font = theme::semibold(ui.ctx(), 16.0);
                let ink = if plugin.enabled { egui::Color32::WHITE } else { theme.text_dim };
                // The native initial (including a CJK glyph) stays within the
                // approved 32pt tile rather than bleeding into the title row.
                ui.painter().with_clip_rect(rect.shrink(2.0).intersect(ui.clip_rect()))
                    .text(rect.center(), Align2::CENTER_CENTER, initial, font, ink);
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
                    let icon = if expanded { crate::ui::icons::Icon::ChevronDown } else { crate::ui::icons::Icon::ChevronRight };
                    let tip = if expanded { crate::tr!("Collapse") } else { crate::tr!("Expand") };
                    if widgets::icon_button(ui, theme, icon, &tip).clicked() {
                        expanded = !expanded;
                    }
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        if card_title(ui, theme, plugin, title).clicked() {
                            expanded = !expanded;
                        }
                        let meta = if plugin.manifest.as_ref().is_some_and(|m| !m.contributes.translations.is_empty()) {
                            crate::tr!("Language Pack").into_owned()
                        } else {
                            plugin.author.clone()
                        };
                        if !meta.is_empty() {
                            ui.add(egui::Label::new(RichText::new(meta).small().color(theme.text_dim)).truncate());
                        }
                    });
                });
            });
            if expanded {
                ui.add_space(6.0);
                widgets::divider(ui, theme);
                ui.add_space(3.0);
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    let name = expanded_card_name(&plugin.name, pack);
                    ui.add(egui::Label::new(RichText::new(name).size(13.0).color(theme.text)).wrap())
                        .on_hover_ui(|ui| { ui.label(card_identity(plugin)); });
                    let mut meta = Vec::new();
                    let version = plugin.display_version();
                    if !version.is_empty() {
                        meta.push(format!("v{version}"));
                    }
                    if !plugin.author.is_empty() {
                        meta.push(plugin.author.clone());
                    }
                    if !plugin.enabled {
                        meta.push(crate::tr!("Disabled").into_owned());
                    }
                    if !meta.is_empty() {
                        ui.add(egui::Label::new(RichText::new(meta.join(" · ")).size(11.5).color(theme.text_dim)).wrap());
                    }
                    if !plugin.description.is_empty() {
                        ui.add_space(6.0);
                        if pack.is_some()
                            && let Some((first, second)) = plugin.description.split_once(" / ")
                        {
                            // Native description first; keep the English
                            // reference visually separate and fully readable.
                            ui.add(egui::Label::new(RichText::new(second).size(13.0).color(theme.text)).wrap());
                            ui.add_space(4.0);
                            ui.add(egui::Label::new(RichText::new(first).size(11.5).color(theme.text_dim)).wrap());
                        } else {
                            ui.add(egui::Label::new(RichText::new(&plugin.description).size(13.0).color(theme.text)).wrap());
                        }
                    }
                });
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
            if expanded {
                ui.add_space(6.0);
                widgets::divider(ui, theme);
                ui.add_space(2.0);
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
            }
        });
    ui.data_mut(|d| d.insert_temp(expand_id, expanded));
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
    fn cards_expand_details_without_hiding_declared_identity() {
        let canonical = "Japanese Language Pack / \u{65e5}\u{672c}\u{8a9e} \u{8a00}\u{8a9e}\u{30d1}\u{30c3}\u{30af}";
        assert_eq!(expanded_card_name(canonical, Some("\u{65e5}\u{672c}\u{8a9e}")), "Japanese Language Pack");
        let extra = "Demo Language Pack / Fran\u{e7}ais Extra";
        assert_eq!(expanded_card_name(extra, Some("Fran\u{e7}ais")), extra);
        assert_eq!(expanded_card_name(extra, None), extra);

        // Exercise both a pure language pack and an ordinary plugin with
        // settings. Keep the click semantics and the expanded-only links.
        for is_pack in [true, false] {
            let name = if is_pack { "French Language Pack / Fran\u{e7}ais" } else { "Demo settings plugin" };
            let header = if is_pack { "Fran\u{e7}ais" } else { name };
            let mut plugin = Plugin::new("demo".into(), std::path::PathBuf::from("demo"), name.into());
            plugin.id = "demo".into();
            plugin.version = "1.2.3".into();
            if is_pack {
                plugin.official_language_version = Some("1.2.4".into());
            }
            plugin.author = "RustCode".into();
            plugin.description = if is_pack { "English reference / Texte local" } else { "Plugin description" }.into();
            let mut manifest = format!("id = \"demo\"\nname = \"{name}\"\n");
            manifest.push_str(if is_pack {
                "[[contributes.translations]]\nlanguage = \"fr\"\nname = \"Fran\u{e7}ais\"\nfile = \"fr.json\"\n"
            } else {
                "[[settings]]\nkey = \"level\"\ntype = \"number\"\ntitle = \"Level\"\ndefault = 3\n"
            });
            plugin.manifest = Some(Rc::new(toml::from_str(&manifest).unwrap()));

            let ctx = egui::Context::default();
            let theme = Theme::dark_modern();
            theme.apply(&ctx);
            let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(300.0, 400.0));
            let mut time = 0.0;
            let mut draw = |events: Vec<egui::Event>| {
                time += 0.05;
                let input = egui::RawInput { screen_rect: Some(screen), time: Some(time), focused: true, events, ..Default::default() };
                let mut output = ctx.run_ui(input, |ui| {
                    card(ui, &theme, &plugin, &[], &mut Vec::new());
                });
                output.textures_delta.clear();
                output.shapes.iter().filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) => Some((text.galley.text().to_owned(), text.visual_bounding_rect())),
                    _ => None,
                }).collect::<Vec<_>>()
            };
            let has = |items: &[(String, Rect)], label: &str| items.iter().any(|(text, _)| text == label);
            let source = crate::tr!("Open Source");
            let settings = crate::tr!("Settings");
            let mut collapsed = draw(Vec::new());
            for _ in 0..3 { collapsed = draw(Vec::new()); }
            assert!(has(&collapsed, header));
            if is_pack {
                assert!(has(&collapsed, &crate::tr!("Language Pack")));
            }
            assert!(!has(&collapsed, &source));
            assert!(!has(&collapsed, "v1.2.3 \u{b7} RustCode"));
            let pos = collapsed.iter().find(|(text, _)| text == header).unwrap().1.center();
            let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
            draw(vec![egui::Event::PointerMoved(pos), button(true)]);
            draw(vec![button(false)]);
            let mut expanded = draw(vec![egui::Event::PointerMoved(pos2(299.0, 399.0))]);
            for _ in 0..3 { expanded = draw(Vec::new()); }
            assert!(has(&expanded, &source));
            assert!(has(&expanded, if is_pack { "v1.2.4 \u{b7} RustCode" } else { "v1.2.3 \u{b7} RustCode" }));
            if is_pack {
                assert!(!has(&expanded, "v1.2.3 \u{b7} RustCode"));
                assert!(has(&expanded, "French Language Pack"));
                assert!(has(&expanded, "Texte local"));
                assert!(has(&expanded, "English reference"));
                assert!(!has(&expanded, &settings));
            } else {
                assert!(has(&expanded, "Plugin description"));
                assert!(has(&expanded, &settings));
            }
            assert!(!expanded.iter().any(|(text, _)| text.starts_with("Permissions")));
        }
    }

    #[test]
    fn extension_footer_uses_theme_hyperlink_color_and_keeps_all_actions() {
        crate::i18n::set_language("en");
        for theme in [Theme::dark_modern(), Theme::light()] {
            let ctx = egui::Context::default();
            theme.apply(&ctx);
            let link_color = theme.accent_text(theme.editor_bg);
            assert_ne!(link_color, theme.text);
            let mut host = PluginHost::default();
            let mut time = 0.0;
            let mut draw = |events| {
                time += 0.1;
                let mut actions = Vec::new();
                let mut output = ctx.run_ui(egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(270.0, 400.0))),
                    time: Some(time), focused: true, events, ..Default::default()
                }, |ui| actions.extend(host.extensions_ui(ui, &theme)));
                output.textures_delta.clear();
                let positions = ["Reload", "How to Write Plugins", "Open Plugins Folder"].map(|label| {
                    output.shapes.iter().find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.text() == label => {
                            assert_eq!(text.fallback_color, link_color);
                            assert!(text.galley.job.sections.iter().all(|section| section.format.color == link_color));
                            Some(text.visual_bounding_rect().center())
                        }
                        _ => None,
                    }).expect("visible footer link")
                });
                (positions, actions)
            };
            let (positions, _) = draw(Vec::new());
            for (index, pos) in positions.into_iter().enumerate() {
                let button = |pressed| egui::Event::PointerButton {
                    pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
                };
                draw(vec![egui::Event::PointerMoved(pos), button(true)]);
                let (_, actions) = draw(vec![button(false)]);
                match index {
                    0 => assert!(matches!(actions.as_slice(), [AppAction::RunCommand(id)] if id == "plugins.reload")),
                    1 => assert!(matches!(actions.as_slice(), [AppAction::RunCommand(id)] if id == "help.plugins")),
                    2 => assert!(matches!(actions.as_slice(), [AppAction::OpenPluginsFolder])),
                    _ => unreachable!(),
                }
            }
        }
    }

    #[test]
    fn extension_footer_stays_at_the_bottom_for_empty_single_and_long_lists() {
        for width in [180.0, 320.0] {
            for height in [260.0, 600.0] {
                let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(width, height));
                let mut expected: Option<f32> = None;
                for count in [0, 1, 12] {
                    let ctx = egui::Context::default();
                    let theme = Theme::dark_modern();
                    theme.apply(&ctx);
                    let mut host = PluginHost::default();
                    for index in 0..count {
                        let id = format!("demo-{index}");
                        let mut plugin = Plugin::new(id.clone(), std::path::PathBuf::from(&id), id.clone());
                        plugin.id = id;
                        host.plugins.push(plugin);
                    }
                    let mut footer = None;
                    for frame in 0..6 {
                        let mut output = ctx.run_ui(egui::RawInput {
                            screen_rect: Some(screen), time: Some(f64::from(frame) * 0.1), ..Default::default()
                        }, |ui| { host.extensions_ui(ui, &theme); });
                        output.textures_delta.clear();
                        let link_rect = |label: &str| output.shapes.iter().find_map(|shape| match &shape.shape {
                            egui::Shape::Text(text) if text.galley.text() == label => {
                                let rect = text.visual_bounding_rect();
                                (shape.clip_rect.intersect(screen).contains(rect.min)
                                    && shape.clip_rect.intersect(screen).contains(rect.max)).then_some(rect)
                            }
                            _ => None,
                        }).expect("visible footer link");
                        let reload = link_rect("Reload");
                        let guide = link_rect("How to Write Plugins");
                        let folder = link_rect("Open Plugins Folder");
                        assert!(reload.bottom() <= guide.top() && guide.bottom() <= folder.top());
                        assert!(screen.bottom() - folder.bottom() < 30.0,
                            "footer was not at the bottom: {width}x{height}, {count}, {folder:?}");
                        let card_fill = theme.raised(theme.side_bar, 0.04);
                        for card in output.shapes.iter().filter_map(|shape| match &shape.shape {
                            egui::Shape::Rect(rect) if rect.fill == card_fill && rect.stroke.width == 1.0 =>
                                Some(rect.rect.intersect(shape.clip_rect)),
                            _ => None,
                        }).filter(|rect| rect.is_positive()) {
                            assert!(card.bottom() <= reload.top() + 0.5, "card overlaps footer");
                        }
                        footer = Some(folder.bottom());
                    }
                    let bottom = footer.unwrap();
                    if let Some(reference) = expected {
                        assert!((bottom - reference).abs() < 0.5_f32, "footer moved for {count} plugins");
                    } else {
                        expected = Some(bottom);
                    }
                }
            }
        }
    }
    #[test]
    fn extension_footer_can_be_scrolled_and_clicked_in_a_very_short_pane() {
        let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(270.0, 112.0));
        let ctx = egui::Context::default();
        let theme = Theme::dark_modern();
        theme.apply(&ctx);
        let mut host = PluginHost::default();
        let mut plugin = Plugin::new("demo".into(), std::path::PathBuf::from("demo"), "Demo".into());
        plugin.id = "demo".into();
        host.plugins.push(plugin);
        let mut time = 0.0;
        let mut draw = |events| {
            time += 0.05;
            let mut actions = Vec::new();
            let mut output = ctx.run_ui(egui::RawInput {
                screen_rect: Some(screen), time: Some(time), focused: true, events, ..Default::default()
            }, |ui| actions.extend(host.extensions_ui(ui, &theme)));
            output.textures_delta.clear();
            let link = output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == "Open Plugins Folder" => {
                    let rect = text.visual_bounding_rect();
                    (shape.clip_rect.intersect(screen).contains(rect.min)
                        && shape.clip_rect.intersect(screen).contains(rect.max)).then_some(rect.center())
                }
                _ => None,
            });
            (link, actions)
        };
        for _ in 0..4 { draw(Vec::new()); }
        let at = pos2(80.0, 80.0);
        draw(vec![egui::Event::PointerMoved(at)]);
        draw(vec![egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point, delta: vec2(0.0, -2000.0),
            phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        }]);
        let mut position = None;
        for _ in 0..20 { position = draw(Vec::new()).0; }
        let pos = position.expect("footer link must remain reachable by scrolling");
        let button = |pressed| egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
        };
        draw(vec![egui::Event::PointerMoved(pos), button(true)]);
        let (_, actions) = draw(vec![button(false)]);
        assert!(matches!(actions.as_slice(), [AppAction::OpenPluginsFolder]));
    }
    #[test]
    fn expanding_plugin_keeps_card_width_when_scrollbar_appears() {
        let mut host = PluginHost::default();
        let mut plugin = Plugin::new("demo".into(), std::path::PathBuf::from("demo"), "Demo plugin".into());
        plugin.id = "demo".into();
        plugin.author = "RustCode".into();
        plugin.description = "Detailed plugin description with multiple words. ".repeat(55);
        host.plugins.push(plugin);

        for width in [240.0, 320.0, 440.0] {
            let ctx = egui::Context::default();
            let theme = Theme::dark_modern();
            theme.apply(&ctx);
            let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 340.0));
            let card_fill = theme.raised(theme.side_bar, 0.04);
            let mut time = 0.0;
            let mut draw = |events: Vec<egui::Event>| {
                time += 0.05;
                let input = egui::RawInput { screen_rect: Some(screen), time: Some(time), focused: true, events, ..Default::default() };
                let mut output = ctx.run_ui(input, |ui| {
                    host.extensions_ui(ui, &theme);
                });
                output.textures_delta.clear();
                let card = output.shapes.iter().find_map(|shape| match &shape.shape {
                    egui::Shape::Rect(rect) if rect.fill == card_fill && rect.stroke.width == 1.0 => Some(rect.rect),
                    _ => None,
                }).expect("plugin card");
                let title = output.shapes.iter().find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == "Demo plugin" => Some(text.visual_bounding_rect()),
                    _ => None,
                }).expect("plugin title");
                (card, title)
            };
            let mut collapsed = draw(Vec::new());
            for _ in 0..3 { collapsed = draw(Vec::new()); }
            assert!(collapsed.0.height() < 100.0);
            let pos = collapsed.1.center();
            let button = |pos, pressed| egui::Event::PointerButton {
                pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
            };
            draw(vec![egui::Event::PointerMoved(pos), button(pos, true)]);
            let mut expanded = draw(vec![button(pos, false)]);
            for _ in 0..5 { expanded = draw(Vec::new()); }
            assert!(expanded.0.height() > screen.height(), "expanded content must overflow");
            assert!((collapsed.0.width() - expanded.0.width()).abs() < 0.5,
                "width {width}: collapsed {}, expanded {}", collapsed.0.width(), expanded.0.width());
            assert!((collapsed.0.left() - expanded.0.left()).abs() < 0.5);
            let pos = expanded.1.center();
            draw(vec![egui::Event::PointerMoved(pos), button(pos, true)]);
            let mut closed = draw(vec![button(pos, false)]);
            for _ in 0..5 { closed = draw(Vec::new()); }
            assert!(closed.0.height() < 100.0);
            assert!((closed.0.width() - collapsed.0.width()).abs() < 0.5);
        }
    }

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
