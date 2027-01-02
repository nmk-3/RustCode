//! 設定のタブ。変更はすぐに反映する。
use eframe::egui::{
    self, CursorIcon, FontId, Id, Rect, RichText, Sense, Stroke, StrokeKind, UiBuilder, pos2, vec2,
};

use super::filetype;
use super::icons::{self, Icon};
use super::widgets;
use crate::commands::AppAction;
use crate::i18n::{mark, t, t_dyn};
use crate::plugin::SettingsSection;
use crate::plugin::contrib::{SettingKind, SettingSpec};
use crate::settings::Settings;
use crate::theme::{self, Scale, Theme};

const MAX_WIDTH: f32 = 920.0;
const NAV_MIN_WIDTH: f32 = 170.0;
const NAV_TEXT_LEFT: f32 = 12.0;
// Keep labels clear of the theme's expanded 10pt floating scrollbar.
const NAV_TEXT_RIGHT: f32 = 12.0;
const MAX_PLUGIN_TEXT_BYTES: usize = 64 * 1024;

/// 設定タブの表示状態(検索語など)。
#[derive(Clone, Default)]
pub(crate) struct SettingsPage {
    query: String,
    /// 表示する分類。None はすべて。
    category: Option<Category>,
    /// このプラグインの項目だけを出す(検索語を書き換えるまで)。
    only_plugin: Option<String>, // Plugin ID, not its possibly non-unique display name.
    reset_scroll: bool,
    shortcut_filter: super::shortcut_settings::Filter,
    external_picker: super::external_lsp_settings::Picker,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Category {
    Appearance,
    Editor,
    Files,
    Language,
    Shortcuts,
    Updates,
    /// プラグインが宣言した設定。
    Plugins,
}

impl Category {
    const ALL: &'static [Self] = &[
        Self::Appearance,
        Self::Editor,
        Self::Files,
        Self::Language,
        Self::Shortcuts,
        Self::Updates,
    ];

    fn title(self) -> &'static str {
        match self {
            Self::Appearance => mark("Appearance"),
            Self::Editor => mark("Editor"),
            Self::Files => mark("Files"),
            Self::Language => mark("Language Server"),
            Self::Shortcuts => mark("Keyboard Shortcuts"),
            Self::Updates => mark("Updates"),
            Self::Plugins => mark("Plugins"),
        }
    }
}

#[derive(Clone, Copy)]
enum Control {
    Theme,
    /// 表示言語(英語と、言語パックが足した言語)。
    DisplayLanguage,
    Switch(fn(&Settings) -> bool, fn(&mut Settings) -> &mut bool),
    FontSize,
    TabSize,
}

struct Row {
    category: Category,
    title: &'static str,
    description: &'static str,
    /// settings.json の名前(検索にも使う)。
    key: &'static str,
    control: Control,
}

const fn row(
    category: Category,
    title: &'static str,
    description: &'static str,
    key: &'static str,
    control: Control,
) -> Row {
    Row { category, title, description, key, control }
}

macro_rules! switch {
    ($field:ident) => { Control::Switch(|s| s.$field, |s| &mut s.$field) };
}

const ROWS: &[Row] = &[
    row(
        Category::Appearance,
        mark("Display Language"),
        mark("Language of menus, labels and messages. Language packs are added by plugins."),
        "display_language",
        Control::DisplayLanguage,
    ),
    row(Category::Appearance, mark("Color Theme"), mark("Choose the overall colors. Plugins can add more themes."), "theme", Control::Theme),
    row(
        Category::Appearance,
        mark("Activity Bar"),
        mark("Show the view-switching icons on the far left."),
        "show_activity_bar",
        switch!(show_activity_bar),
    ),
    row(
        Category::Appearance,
        mark("Status Bar"),
        mark("Show line number, encoding and other details at the bottom."),
        "show_status_bar",
        switch!(show_status_bar),
    ),
    row(
        Category::Appearance,
        mark("Breadcrumbs"),
        mark("Show the file location below the tabs."),
        "breadcrumbs",
        switch!(breadcrumbs),
    ),
    row(
        Category::Appearance,
        mark("Folder Colors"),
        mark("Color folder icons by their names."),
        "colored_folders",
        switch!(colored_folders),
    ),
    row(Category::Editor, mark("Font Size"), mark("Size of the text in the editor (Ctrl+= / Ctrl+-)."), "font_size", Control::FontSize),
    row(Category::Editor, mark("Tab Size"), mark("Width of one indent step, in characters."), "tab_size", Control::TabSize),
    row(
        Category::Editor,
        mark("Insert Spaces on Tab"),
        mark("When off, a tab character is inserted."),
        "insert_spaces",
        switch!(insert_spaces),
    ),
    row(
        Category::Editor,
        mark("Word Wrap"),
        mark("Wrap long lines at the width of the window (Alt+Z)."),
        "word_wrap",
        switch!(word_wrap),
    ),
    row(
        Category::Editor,
        mark("Minimap"),
        mark("Show a small overview of the whole file on the right."),
        "minimap",
        switch!(minimap),
    ),
    row(
        Category::Editor,
        mark("Render Whitespace"),
        mark("Show spaces and tabs as symbols."),
        "render_whitespace",
        switch!(render_whitespace),
    ),
    row(
        Category::Editor,
        mark("Indent Guides"),
        mark("Show vertical lines at each indent level."),
        "indent_guides",
        switch!(indent_guides),
    ),
    row(
        Category::Files,
        mark("Auto Save"),
        mark("Save automatically when you stop typing."),
        "auto_save",
        switch!(auto_save),
    ),
    row(
        Category::Language,
        mark("Use Language Server"),
        mark("Use completions, diagnostics and go to definition in supported files."),
        "lsp_enabled",
        switch!(lsp_enabled),
    ),
    row(
        Category::Updates,
        mark("Automatic Updates"),
        mark("Check for stable releases on GitHub. Archive editions ask before downloading and install approved updates when you quit RustCode. The Windows installer updates automatically."),
        "auto_update",
        switch!(auto_update),
    ),
];

impl Row {
    /// The caller has already normalized the query for all rows.
    fn matches(&self, query: &str) -> bool {
        // 英語の原文と、表示言語の訳のどちらでも探せる。
        query.is_empty()
            || [self.title, self.description, self.key, self.category.title()].iter().any(|text| {
                text.to_lowercase().contains(query) || t_dyn(text).to_lowercase().contains(query)
            })
    }

    /// 既定値から変えてあるか。
    fn modified(&self, settings: &Settings) -> bool {
        static DEFAULT: std::sync::LazyLock<Settings> = std::sync::LazyLock::new(Settings::default);
        let default = &*DEFAULT;
        match self.control {
            Control::Theme => settings.theme != settings.default_theme,
            Control::DisplayLanguage => settings.language != default.language,
            Control::FontSize => settings.font_size != default.font_size,
            Control::TabSize => settings.tab_size != default.tab_size,
            Control::Switch(get, _) => get(settings) != get(default),
        }
    }

    fn reset(&self, settings: &mut Settings) {
        let default = Settings::default();
        match self.control {
            Control::Theme => settings.default_theme.clone_into(&mut settings.theme),
            Control::DisplayLanguage => settings.language = default.language,
            Control::FontSize => settings.font_size = default.font_size,
            Control::TabSize => settings.tab_size = default.tab_size,
            Control::Switch(get, set) => *set(settings) = get(&default),
        }
    }
}

impl SettingsPage {
    pub(crate) fn show_shortcuts(&mut self) {
        self.reset_scroll = true;
        self.category = Some(Category::Shortcuts);
        self.query.clear();
        self.only_plugin = None;
    }

    /// 指定のプラグインの項目だけを出す。
    pub(crate) fn show_plugin(&mut self, id: &str, name: &str) {
        self.reset_scroll = true;
        self.category = Some(Category::Plugins);
        name.clone_into(&mut self.query);
        self.only_plugin = Some(id.to_owned());
    }

    /// 設定を変えたら true(呼び出し側で保存して反映する)。
    /// プラグインの設定の変更は `actions` に返す。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn ui(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        settings: &mut Settings,
        themes: &[Theme],
        plugins: &[SettingsSection],
        shortcut_ctx: super::shortcut_settings::Context<'_>,
        actions: &mut Vec<AppAction>,
    ) -> bool {
        let mut changed = false;
        if plugins.is_empty() && self.category == Some(Category::Plugins) {
            self.category = None;
            if self.only_plugin.take().is_some() {
                self.query.clear();
            }
            self.reset_scroll = true;
        }
        let area = ui.available_rect_before_wrap();
        let inset = if area.width() < 320.0 { 8.0 } else { 24.0 };
        let width = (area.width() - inset * 2.0).clamp(1.0, MAX_WIDTH);
        let left = area.left() + (area.width() - width) / 2.0;
        let short = area.height() < 240.0;
        let shortcuts = self.category == Some(Category::Shortcuts);
        let compact_shortcuts = shortcuts && (area.height() < 390.0 || width < 400.0);
        let compact = short || compact_shortcuts;
        let nav = width >= 600.0;
        let top = area.top() + if compact { 6.0 } else { 16.0 };
        let column = Rect::from_min_max(pos2(left, top), pos2(left + width, area.bottom()));
        // 高さや幅で配置が変わっても、検索欄の ID(=入力先)は変えない。分割した画面とは重ならない。
        let search_id = ui.scope_id().with("settings-search");
        ui.scope_builder(UiBuilder::new().max_rect(column), |ui| {
            if !compact {
                let font = Scale::Heading.font(ui.ctx());
                ui.label(RichText::new(t("Settings")).font(font));
                ui.add_space(8.0);
            }
            let mut search = |ui: &mut egui::Ui| {
                let response = ui.add(
                    egui::TextEdit::singleline(&mut self.query)
                        .id(search_id)
                        .hint_text(if shortcuts { t("Search keyboard shortcuts") } else { t("Search settings") })
                        .margin(vec2(8.0, 5.0))
                        .desired_width(f32::INFINITY),
                );
                if response.changed() {
                    self.only_plugin = None;
                }
            };
            let switch_label = if shortcuts { t("All Settings") } else { t("Keyboard Shortcuts") };
            let switch_width = super::shortcut_settings::compact_button_width(ui, &switch_label);
            let room = ui.available_width();
            let gap = ui.spacing().item_spacing.x;
            let mut switch = false;
            // In a short shortcut pane, put navigation beside search when both
            // translated controls fit. Preserve a usable search field and fall
            // back to a separate navigation row for longer translations.
            let combined = compact_shortcuts && !nav && room - switch_width - gap >= 110.0;
            if combined {
                ui.horizontal(|ui| {
                    ui.allocate_ui_with_layout(vec2(room - switch_width - gap, 26.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        search(ui);
                    });
                    ui.allocate_ui_with_layout(vec2(switch_width, 26.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        switch = widgets::compact_button_variant(ui, theme, &switch_label, widgets::Variant::Ghost).clicked();
                    });
                });
            } else {
                search(ui);
            }
            ui.add_space(if compact { 3.0 } else { 10.0 });
            widgets::divider(ui, theme);

            if !nav && !combined {
                switch = widgets::compact_button_variant(ui, theme, &switch_label, widgets::Variant::Ghost).clicked();
            }
            if switch {
                if shortcuts {
                    self.category = None;
                    self.query.clear();
                    self.reset_scroll = true;
                } else {
                    self.show_shortcuts();
                }
            }
            ui.horizontal_top(|ui| {
                if nav {
                    let entries = Self::navigation_labels(ui, theme, !plugins.is_empty());
                    let longest = entries.iter().map(|(_, label)| label.size().x).fold(0.0, f32::max);
                    let nav_width = navigation_width(longest, width);
                    ui.vertical(|ui| {
                        ui.set_width(nav_width);
                        ui.add_space(8.0);
                        egui::ScrollArea::vertical().id_salt("settings-nav").auto_shrink(false).show(ui, |ui| {
                            self.navigation(ui, theme, entries);
                        });
                    });
                    ui.add_space(12.0);
                }
                ui.vertical(|ui| {
                    let shortcut_gutter = if self.category == Some(Category::Shortcuts) {
                        // Reserve the same gutter even when filtering removes the scrollbar.
                        let style = &mut ui.spacing_mut().scroll;
                        let gutter = style.floating_allocated_width.max(style.bar_width + style.bar_outer_margin.max(0.0) + 6.0);
                        style.floating_allocated_width = 0.0;
                        Some(gutter)
                    } else {
                        None
                    };
                    let mut scroll = egui::ScrollArea::vertical().id_salt("settings-content").auto_shrink(false);
                    if std::mem::take(&mut self.reset_scroll) {
                        scroll = scroll.vertical_scroll_offset(0.0);
                    }
                    scroll.show(ui, |ui| {
                        if let Some(gutter) = shortcut_gutter {
                            ui.set_width((ui.available_width() - gutter).max(1.0));
                        }
                        changed |= self.rows(ui, theme, settings, themes, plugins, shortcut_ctx, actions, !nav);
                    });
                });
            });
        });
        changed
    }

    fn navigation_labels(ui: &egui::Ui, theme: &Theme, plugins: bool) -> Vec<(Option<Category>, std::sync::Arc<egui::Galley>)> {
        std::iter::once((None, mark("All Settings")))
            .chain(Category::ALL.iter().map(|&c| (Some(c), c.title())))
            .chain(plugins.then_some((Some(Category::Plugins), Category::Plugins.title())))
            .map(|(category, title)| (category, ui.painter().layout_no_wrap(t_dyn(title), FontId::proportional(13.0), theme.text)))
            .collect()
    }

    fn navigation(&mut self, ui: &mut egui::Ui, theme: &Theme, entries: Vec<(Option<Category>, std::sync::Arc<egui::Galley>)>) {
        for (category, full) in entries {
            let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
            let selected = self.category == category;
            let hover = widgets::ease(ui.ctx(), response.id.with("hover"), response.hovered() && !selected);
            let on = widgets::ease(ui.ctx(), response.id.with("on"), selected);
            let pill = rect.shrink2(vec2(0.0, 1.0));
            ui.painter().rect_filled(pill, 6.0, theme.hover.gamma_multiply(hover * 0.8));
            if on > 0.0 {
                ui.painter().rect_filled(pill, 6.0, theme.selected_row_on(theme.layer(crate::theme::Layer::Base)).gamma_multiply(on));
                let bar = Rect::from_center_size(pos2(pill.left() + 1.5, pill.center().y), vec2(3.0, 14.0 * on));
                ui.painter().rect_filled(bar, 1.5, theme.accent);
            }
            let color = widgets::blend(theme.text_dim, theme.text, on.max(hover));
            let at = pos2(rect.left() + NAV_TEXT_LEFT, rect.center().y);
            response.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, ui.is_enabled(), selected, full.text()));
            if response.has_focus() {
                widgets::focus_ring(ui.painter(), theme, pill.shrink(2.0), 5.0);
            }
            let room = rect.width() - NAV_TEXT_LEFT - NAV_TEXT_RIGHT;
            let (galley, response) = if full.size().x > room {
                let fitted = widgets::fit(ui.painter(), full.text(), FontId::proportional(13.0), color, room);
                (fitted, response.on_hover_text(full.text()))
            } else {
                (full, response)
            };
            ui.painter().galley_with_override_text_color(pos2(at.x, at.y - galley.size().y / 2.0), galley, color);
            if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                let was_plugin_link = self.only_plugin.take().is_some();
                self.reset_scroll |= self.category != category || was_plugin_link;
                if was_plugin_link || category == Some(Category::Shortcuts) || self.category == Some(Category::Shortcuts) {
                    self.query.clear();
                }
                self.category = category;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn rows(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        settings: &mut Settings,
        themes: &[Theme],
        plugins: &[SettingsSection],
        shortcut_ctx: super::shortcut_settings::Context<'_>,
        actions: &mut Vec<AppAction>,
        ignore_category: bool,
    ) -> bool {
        if self.category == Some(Category::Shortcuts) {
            super::shortcut_settings::draw(ui, theme, settings, shortcut_ctx, &self.query, &mut self.shortcut_filter, actions);
            return false;
        }
        let mut changed = false;
        let mut shown = 0;
        let query = self.query.trim().to_lowercase();
        let filter = self.category.filter(|_| !ignore_category && query.is_empty());
        let only = self.only_plugin.as_deref();
        for &category in Category::ALL {
            if only.is_some() {
                break;
            }
            if filter.is_some_and(|c| c != category) {
                continue;
            }
            let mut rows = ROWS.iter().filter(|r| r.category == category && r.matches(&query)).peekable();
            let provider_card = category == Category::Language && super::external_lsp_settings::Picker::matches(&query);
            if rows.peek().is_none() && !provider_card {
                continue;
            }
            ui.add_space(12.0);
            let font = Scale::Title.font(ui.ctx());
            ui.label(RichText::new(t_dyn(category.title())).font(font));
            ui.add_space(4.0);
            for row in rows {
                shown += 1;
                changed |= setting(ui, theme, row, settings, themes);
            }
            if provider_card {
                shown += 1;
                changed |= self.external_picker.draw(ui, theme, settings);
            }
        }
        if filter.is_none_or(|c| c == Category::Plugins) {
            let plugins = plugins.iter().filter(|s| only.is_none_or(|id| s.plugin == id));
            shown += plugin_rows(ui, theme, plugins, &query, actions);
        }
        if only.is_none() && filter.is_none() && !query.is_empty()
            && ("keyboard shortcuts".contains(&query) || t("Keyboard Shortcuts").to_lowercase().contains(&query)) {
            shown += 1;
            if widgets::compact_button_variant(ui, theme, &t("Keyboard Shortcuts"), widgets::Variant::Secondary).clicked() {
                self.show_shortcuts();
            }
        }
        if shown == 0 {
            ui.add_space(16.0);
            ui.label(RichText::new(t("No settings match.")).color(theme.text_dim));
        }
        ui.add_space(24.0);
        changed
    }
}

fn setting(ui: &mut egui::Ui, theme: &Theme, row: &Row, settings: &mut Settings, themes: &[Theme]) -> bool {
    let mut changed = false;
    let modified = row.modified(settings);
    let response = theme
        .card_frame()
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                let font = theme::semibold(ui.ctx(), 13.5);
                if row.key == "lsp_enabled" {
                    let (rect, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                    filetype::paint_kind(ui.painter(), rect, filetype::Kind::Rust, filetype::background(theme.dark));
                }
                ui.label(RichText::new(t_dyn(row.title)).font(font));
                ui.label(RichText::new(row.key).small().color(theme.text_dim));
                if modified && ui.link(RichText::new(t("Reset to default")).small()).clicked() {
                    row.reset(settings);
                    changed = true;
                }
            });
            let description: std::borrow::Cow<'_, str> = t_dyn(row.description).into();
            let description = match row.key {
                "font_size" => crate::shortcuts::tip(&settings.shortcut_overrides, "view.zoomOut",
                    crate::shortcuts::tip(&settings.shortcut_overrides, "view.zoomIn", description)),
                "word_wrap" => crate::shortcuts::tip(&settings.shortcut_overrides, "view.toggleWordWrap", description),
                _ => description,
            };
            ui.add(egui::Label::new(RichText::new(description).color(theme.text_dim)).wrap());
            ui.add_space(4.0);
            match row.control {
                Control::Switch(_, field) => {
                    ui.horizontal(|ui| {
                        let value = field(settings);
                        changed |= widgets::toggle(ui, theme, value, &t_dyn(row.title)).changed();
                        ui.label(if *value { t("On") } else { t("Off") });
                    });
                }
                Control::FontSize => {
                    changed |= font_size_slider(ui, &mut settings.font_size).changed();
                }
                Control::TabSize => {
                    ui.horizontal_wrapped(|ui| {
                        let sizes = [2usize, 4, 8];
                        let labels: Vec<String> = sizes.iter().map(|s| s.to_string()).collect();
                        let current = sizes.iter().position(|s| *s == settings.tab_size).unwrap_or(usize::MAX);
                        if let Some(index) = widgets::segmented(ui, theme, "tab-size", &labels, current) {
                            settings.tab_size = sizes[index];
                            changed = true;
                        }
                        ui.add_space(8.0);
                        changed |= ui.add(egui::DragValue::new(&mut settings.tab_size).range(1..=16)).changed();
                    });
                }
                Control::Theme => changed |= theme_cards(ui, theme, settings, themes),
                Control::DisplayLanguage => changed |= language_picker(ui, theme, settings),
            }
        })
        .response;
    modified_edge(ui, theme, response.rect, modified, Id::unique(("setting-edge", row.key)));
    ui.add_space(8.0);
    changed
}

fn font_size_slider(ui: &mut egui::Ui, size: &mut f32) -> egui::Response {
    ui.spacing_mut().slider_width = ui.spacing().slider_width.min((ui.available_width() - 66.0).max(50.0));
    // Settings already sanitize the valid range. Always-clamping also
    // snaps an existing fractional value to the step grid on every draw.
    // Keep the stored value until an actual slider or value-field edit.
    ui.add(egui::Slider::new(size, 8.0..=32.0)
        .clamping(egui::SliderClamping::Edits)
        .step_by(1.0).suffix(" px"))
}

/// 既定値から変えた項目の左端に、アクセント色の縦の印を出す。
fn modified_edge(ui: &mut egui::Ui, theme: &Theme, card: Rect, modified: bool, id: Id) {
    let hovered = ui.rect_contains_pointer(card);
    let t = widgets::ease(ui.ctx(), id, hovered || modified);
    if t > 0.0 {
        let color = if modified { theme.accent } else { theme.border_strong() };
        let edge = Rect::from_min_max(card.left_top() + vec2(0.0, 12.0), card.left_bottom() + vec2(3.0, -12.0));
        ui.painter().rect_filled(edge, 1.5, color.gamma_multiply(t));
    }
}

/// 検索語に合う設定。プラグイン名が合えば、そのプラグインのすべて。
fn matching<'a>(section: &'a SettingsSection, query: &'a str) -> impl Iterator<Item = &'a (SettingSpec, serde_json::Value)> {
    let contains = move |text: &str| text.to_lowercase().contains(query);
    let all = query.is_empty() || contains(&section.name) || contains(&section.plugin) || contains("plugins") || contains(&t_dyn("Plugins"));
    section.settings.iter().filter(move |(s, _)| {
        all || contains(&s.title) || contains(&s.description) || contains(&format!("{}.{}", section.plugin, s.key))
    })
}

/// プラグインの設定を並べて、出した数を返す。
fn plugin_rows<'a>(
    ui: &mut egui::Ui,
    theme: &Theme,
    plugins: impl Iterator<Item = &'a SettingsSection>,
    query: &str,
    actions: &mut Vec<AppAction>,
) -> usize {
    let mut shown = 0;
    for section in plugins {
        let mut settings = matching(section, query).peekable();
        if settings.peek().is_none() {
            continue;
        }
        ui.add_space(12.0);
        let font = Scale::Title.font(ui.ctx());
        ui.add(egui::Label::new(RichText::new(&section.name).font(font)).wrap());
        ui.label(RichText::new(t("Plugin settings")).small().color(theme.text_dim));
        ui.add_space(4.0);
        for (spec, value) in settings {
            shown += 1;
            ui.push_id(("plugin-setting", &section.plugin, &spec.key), |ui| {
                if let Some(value) = plugin_setting(ui, theme, &section.plugin, spec, value) {
                    actions.push(AppAction::PluginSetting {
                        plugin: section.plugin.clone(),
                        key: spec.key.clone(),
                        value,
                    });
                }
            });
        }
    }
    shown
}

/// 整数は整数のまま渡す。
fn number(value: f64) -> serde_json::Value {
    if value.fract() == 0.0 && value.abs() < 9e15 {
        serde_json::Value::from(value as i64)
    } else {
        serde_json::Value::from(value)
    }
}

/// 値を変えたら新しい値。
fn plugin_setting(
    ui: &mut egui::Ui,
    theme: &Theme,
    plugin: &str,
    spec: &SettingSpec,
    value: &serde_json::Value,
) -> Option<serde_json::Value> {
    let mut new = None;
    let default = spec.default_value();
    let modified = *value != default && value.as_f64().is_none_or(|v| default.as_f64() != Some(v));
    let response = theme
        .card_frame()
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                let font = theme::semibold(ui.ctx(), 13.5);
                ui.label(RichText::new(&spec.title).font(font));
                ui.label(RichText::new(format!("{plugin}.{}", spec.key)).small().color(theme.text_dim));
                if modified && ui.link(RichText::new(t("Reset to default")).small()).clicked() {
                    new = Some(default.clone());
                }
            });
            if !spec.description.is_empty() {
                ui.add(egui::Label::new(RichText::new(&spec.description).color(theme.text_dim)).wrap());
            }
            ui.add_space(4.0);
            match spec.kind {
                SettingKind::Boolean => {
                    ui.horizontal(|ui| {
                        let mut on = value.as_bool().unwrap_or(false);
                        if widgets::toggle(ui, theme, &mut on, &spec.title).changed() {
                            new = Some(on.into());
                        }
                        ui.label(if on { t("On") } else { t("Off") });
                    });
                }
                SettingKind::Number => {
                    let mut current = value.as_f64().unwrap_or(0.0);
                    let range = spec.min.unwrap_or(f64::MIN)..=spec.max.unwrap_or(f64::MAX);
                    if ui.add(egui::DragValue::new(&mut current).range(range).speed(0.5)).changed() {
                        new = Some(number(current));
                    }
                }
                SettingKind::String | SettingKind::Text => {
                    let mut text = value.as_str().unwrap_or("").to_owned();
                    let edit = if spec.kind == SettingKind::Text {
                        egui::TextEdit::multiline(&mut text).desired_rows(4)
                    } else {
                        egui::TextEdit::singleline(&mut text)
                    };
                    if ui.add(edit.desired_width(ui.available_width().min(360.0))).changed() {
                        // 保存できる大きさ(plugin/settings.rs の上限)を超える分は、入力の時点で切る。
                        text.truncate(text.floor_char_boundary(MAX_PLUGIN_TEXT_BYTES));
                        new = Some(text.into());
                    }
                }
                SettingKind::Select => {
                    let current = value.as_str().unwrap_or("");
                    let width = ui.available_width().min(240.0);
                    egui::ComboBox::from_id_salt("select").selected_text(current).width(width).truncate().show_ui(ui, |ui| {
                        for option in &spec.options {
                            if ui.selectable_label(option == current, option).clicked() && option != current {
                                new = Some(option.clone().into());
                            }
                        }
                    });
                }
            }
        })
        .response;
    modified_edge(ui, theme, response.rect, modified, Id::unique(("setting-edge", plugin, &spec.key)));
    ui.add_space(8.0);
    new
}

/// 表示言語の選択。言語の名前は、その言語自身の名前で出す。
fn language_picker(ui: &mut egui::Ui, theme: &Theme, settings: &mut Settings) -> bool {
    let mut changed = false;
    let languages = crate::i18n::selectable_languages();
    let same = |id: &str| id.eq_ignore_ascii_case(&settings.language);
    let missing = !languages.iter().any(|l| same(&l.id));
    let shown = languages.iter().find(|l| same(&l.id)).map_or_else(|| settings.language.clone(), |l| l.name.clone());
    let mut chosen = None;
    let width = ui.available_width().min(240.0);
    egui::ComboBox::from_id_salt("display-language").selected_text(shown).width(width).truncate().show_ui(ui, |ui| {
        for language in &languages {
            let selected = same(&language.id);
            if ui.selectable_label(selected, &language.name).clicked() && !selected {
                chosen = Some(language.id.clone());
            }
        }
    });
    if let Some(id) = chosen {
        settings.language = id;
        changed = true;
    }
    if missing {
        let note = crate::i18n::t("The language pack for this language is not installed, so English is shown.");
        ui.add(egui::Label::new(RichText::new(note).small().color(theme.text_dim)).wrap());
    } else if languages.len() == 2 {
        // 言語パックが 1 つもないときだけ、控えめに入れ方を示す。
        let note = crate::i18n::t("Install a language pack from Extensions to add more languages.");
        ui.add(egui::Label::new(RichText::new(note).small().color(theme.text_dim)).wrap());
    }
    changed
}

/// テーマの見本を並べる。押すと切り替える。
fn theme_cards(ui: &mut egui::Ui, theme: &Theme, settings: &mut Settings, themes: &[Theme]) -> bool {
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
        for candidate in themes {
            let (rect, response) = ui.allocate_exact_size(vec2(150.0, 112.0), Sense::click());
            let selected = settings.theme == candidate.name;
            preview(ui.painter(), rect.with_max_y(rect.bottom() - 20.0), candidate);
            let border = if selected {
                Stroke::new(2.0, theme.accent)
            } else if response.hovered() {
                Stroke::new(1.5, theme.text_dim)
            } else {
                Stroke::new(1.0, theme.border_strong())
            };
            ui.painter().rect_stroke(rect.with_max_y(rect.bottom() - 20.0), 8.0, border, StrokeKind::Outside);
            response.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, ui.is_enabled(), selected, &candidate.name));
            if response.has_focus() {
                widgets::focus_ring(ui.painter(), theme, rect.shrink(2.0), 6.0);
            }
            let color = if selected { theme.text } else { theme.text_dim };
            let at = pos2(rect.left() + 2.0, rect.bottom() - 8.0);
            let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
            let space = rect.width() - if selected { 21.0 } else { 4.0 };
            let name = widgets::fit(&painter, &candidate.name, FontId::proportional(12.0), color, space);
            let response = if name.elided { response.on_hover_text(&candidate.name) } else { response };
            painter.galley(pos2(at.x, at.y - name.size().y / 2.0), name, color);
            if selected {
                icons::paint(&painter, Icon::ChevronRight, pos2(rect.right() - 8.0, at.y), theme.accent, 0.7);
            }
            if response.on_hover_cursor(CursorIcon::PointingHand).clicked() && !selected {
                settings.theme = candidate.name.clone();
                changed = true;
            }
        }
    });
    changed
}

/// テーマの色で描いた小さなエディター。
pub(crate) fn preview(painter: &egui::Painter, rect: Rect, theme: &Theme) {
    let painter = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
    painter.rect_filled(rect, 8.0, theme.layer(crate::theme::Layer::Base));
    let at = |x: f32, y: f32| rect.min + vec2(x, y);
    let block = |x: f32, y: f32, w: f32, h: f32, color| {
        painter.rect_filled(Rect::from_min_size(at(x, y), vec2(w, h)), 1.0, color);
    };
    let height = rect.height();
    // Use the outer rounded silhouette, clipped to each horizontal band.
    // Rounding a short band by itself cannot reproduce the card's corners.
    let band = |top: f32, bottom: f32, color| {
        let clip = rect.with_min_y(rect.top() + top).with_max_y(rect.top() + bottom);
        painter.with_clip_rect(clip).rect_filled(rect, 8.0, color);
    };
    band(0.0, 9.0, theme.title_bar);
    block(0.0, 9.0, 10.0, height - 16.0, theme.activity_bar);
    block(10.0, 9.0, 26.0, height - 16.0, theme.side_bar);
    band(height - 7.0, height, theme.status_bar);
    for (i, width) in [18.0, 14.0, 20.0, 12.0].into_iter().enumerate() {
        block(14.0, 16.0 + i as f32 * 8.0, width, 3.0, theme.text_dim);
    }
    block(40.0, 9.0, 34.0, 9.0, theme.tab_inactive);
    block(40.0, 9.0, 34.0, 2.0, theme.tab_active_border);
    // 本文らしい色の帯。
    let lines = [
        (44.0, [(20.0, theme.accent), (34.0, theme.text)]),
        (52.0, [(30.0, theme.git_added), (18.0, theme.text_dim)]),
        (52.0, [(16.0, theme.warning), (40.0, theme.text)]),
        (44.0, [(28.0, theme.error), (14.0, theme.text)]),
        (44.0, [(12.0, theme.accent), (24.0, theme.git_modified)]),
    ];
    for (i, (indent, parts)) in lines.into_iter().enumerate() {
        let mut x = indent;
        for (width, color) in parts {
            block(x, 24.0 + i as f32 * 9.0, width, 3.5, color);
            x += width + 4.0;
        }
    }
}

// Preserve the default width for short labels and leave at least two thirds for settings on narrow panes.
fn navigation_width(longest_label: f32, pane_width: f32) -> f32 {
    (longest_label.ceil() + NAV_TEXT_LEFT + NAV_TEXT_RIGHT).max(NAV_MIN_WIDTH).min(pane_width / 3.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_fits_translated_labels_without_crowding_narrow_panes() {
        assert_eq!(navigation_width(105.0, 920.0), NAV_MIN_WIDTH);
        assert!(navigation_width(189.5, 920.0) - NAV_TEXT_LEFT - NAV_TEXT_RIGHT >= 189.5);
        assert_eq!(navigation_width(310.0, 600.0), 200.0);
    }

    #[test]
    fn reset_all_leaves_room_for_the_expanded_settings_scrollbar() {
        for width in [380.0, 1280.0] {
            let ctx = egui::Context::default();
            let theme = Theme::dark_modern();
            theme.apply(&ctx);
            let plugins = crate::plugin::PluginHost::default();
            let context = super::super::shortcut_settings::Context { plugins: &plugins, writable: true };
            let mut settings = Settings::default();
            let mut page = SettingsPage::default();
            page.show_shortcuts();
            let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 650.0));
            let mut right = 0.0;
            let mut bar = 0.0;
            let mut reset_right = None;
            for frame in 0..6 {
                let input = egui::RawInput { screen_rect: Some(screen), time: Some(f64::from(frame) * 0.1), ..Default::default() };
                let mut output = ctx.run_ui(input, |ui| {
                    let area = ui.available_rect_before_wrap();
                    right = area.center().x + (area.width() - 48.0).min(MAX_WIDTH) * 0.5;
                    bar = ui.spacing().scroll.bar_width;
                    page.ui(ui, &theme, &mut settings, &[], &[], context, &mut Vec::new());
                });
                output.textures_delta.clear();
                reset_right = output.shapes.iter().find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == "Reset all" => Some(text.visual_bounding_rect().right() + 8.0),
                    _ => None,
                });
            }
            let reset_right = reset_right.expect("Reset All should be visible");
            assert!(right - reset_right >= bar + 2.0, "width={width} column={right} reset={reset_right} bar={bar}");
        }
    }

    #[test]
    fn filtering_shortcuts_keeps_header_positions_when_scrollbar_disappears() {
        for width in [380.0, 790.0, 1280.0] {
            let ctx = egui::Context::default();
            let theme = Theme::dark_modern();
            theme.apply(&ctx);
            let plugins = crate::plugin::PluginHost::default();
            let context = super::super::shortcut_settings::Context { plugins: &plugins, writable: true };
            let mut settings = Settings::default();
            let mut page = SettingsPage::default();
            page.show_shortcuts();
            let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 650.0));
            let mut frame = 0;
            let mut render = |page: &mut SettingsPage| {
                let mut positions = None;
                for _ in 0..8 {
                    frame += 1;
                    let input = egui::RawInput { screen_rect: Some(screen), time: Some(f64::from(frame) * 0.1), ..Default::default() };
                    let mut output = ctx.run_ui(input, |ui| {
                        page.ui(ui, &theme, &mut settings, &[], &[], context, &mut Vec::new());
                    });
                    output.textures_delta.clear();
                    let label = |name: &str| output.shapes.iter().find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.text() == name => Some(text.visual_bounding_rect().left()),
                        _ => None,
                    });
                    positions = Some((label("Reset all").expect("reset action"), label("Keybinding")));
                }
                positions.unwrap()
            };
            let full = render(&mut page);
            page.query = "no-such-shortcut-123456789".into();
            let empty = render(&mut page);
            page.query.clear();
            let restored = render(&mut page);
            for positions in [empty, restored] {
                assert!((positions.0 - full.0).abs() < 0.5, "width={width}: {full:?} vs {positions:?}");
                assert_eq!(positions.1.is_some(), full.1.is_some(), "column layout changed at {width}");
                if let (Some(a), Some(b)) = (positions.1, full.1) {
                    assert!((a - b).abs() < 0.5, "column moved at {width}: {a} vs {b}");
                }
            }
        }
    }
    #[test]
    fn drawing_font_size_setting_does_not_round_or_dirty_other_settings() {
        let row = ROWS.iter().find(|row| matches!(row.control, Control::FontSize)).unwrap();
        for (size, ppp, language) in [(14.25, 1.0, "en"), (17.5, 1.5, "ja"), (18.0, 2.0, "auto")] {
            let ctx = egui::Context::default();
            ctx.set_pixels_per_point(ppp);
            let theme = Theme::dark_modern();
            theme.apply(&ctx);
            let mut settings = Settings { font_size: size, language: language.into(),
                word_wrap: true, minimap: false, ..Default::default() };
            let before = serde_json::to_value(&settings).unwrap();
            let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(500.0, 300.0));
            for frame in 0..3 {
                let input = egui::RawInput { screen_rect: Some(screen), time: Some(f64::from(frame) * 0.1), ..Default::default() };
                let mut output = ctx.run_ui(input, |ui| {
                    assert!(!setting(ui, &theme, row, &mut settings, &[]), "passive draw must not schedule a save");
                });
                output.textures_delta.clear();
                assert_eq!(serde_json::to_value(&settings).unwrap(), before);
            }
        }
    }

    #[test]
    fn explicit_font_size_slider_edit_still_changes_and_rounds() {
        let ctx = egui::Context::default();
        let mut size = 14.25;
        let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(500.0, 300.0));
        let frame = |size: &mut f32, time, events, focus| {
            let input = egui::RawInput { screen_rect: Some(screen), time: Some(time), events, ..Default::default() };
            let mut changed = false;
            let mut output = ctx.run_ui(input, |ui| {
                let response = font_size_slider(ui, size);
                changed = response.changed();
                if focus { response.request_focus(); }
            });
            output.textures_delta.clear();
            changed
        };
        assert!(!frame(&mut size, 0.0, Vec::new(), true));
        assert_eq!(size, 14.25);
        // Let egui register the rail's directional focus lock on a passive
        // focused frame before the actual key edit.
        assert!(!frame(&mut size, 0.05, Vec::new(), false));
        assert_eq!(size, 14.25);
        let right = egui::Event::Key { key: egui::Key::ArrowRight, physical_key: None,
            pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
        assert!(frame(&mut size, 0.1, vec![right], false));
        assert_eq!(size, 15.0);
        assert!(!frame(&mut size, 0.2, Vec::new(), false));
        assert_eq!(size, 15.0);
    }

    #[test]
    fn font_size_slider_mouse_rail_and_numeric_entry_remain_editable() {
        // Only a stand-alone in-memory widget and ordinary pointer/key
        // events; no application settings file is read or written here.
        let ctx = egui::Context::default();
        let mut size = 14.25;
        let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(500.0, 300.0));
        let frame = |size: &mut f32, time, events| {
            let input = egui::RawInput { screen_rect: Some(screen), time: Some(time), events, ..Default::default() };
            let mut rect = Rect::NOTHING;
            let mut rail_width = 0.0;
            let mut changed = false;
            let mut output = ctx.run_ui(input, |ui| {
                let response = font_size_slider(ui, size);
                rail_width = ui.spacing().slider_width;
                rect = response.rect;
                changed = response.changed();
            });
            output.textures_delta.clear();
            let number = output.shapes.iter().find_map(|item| match &item.shape {
                egui::Shape::Text(text) if text.galley.text().ends_with(" px") => Some(text.visual_bounding_rect().center()),
                _ => None,
            });
            (changed, rect, rail_width, number)
        };
        let button = |pos, pressed| egui::Event::PointerButton {
            pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE,
        };
        let (changed, rect, width, _) = frame(&mut size, 0.0, Vec::new());
        assert!(!changed);
        assert_eq!(size, 14.25);
        let right = pos2(rect.left() + width * 0.8, rect.center().y);
        let left = pos2(rect.left() + width * 0.3, rect.center().y);
        let (changed, _, _, _) = frame(&mut size, 0.1, vec![egui::Event::PointerMoved(right), button(right, true)]);
        assert!(changed && (14.25..=32.0).contains(&size) && size > 14.25 && size.fract() == 0.0);
        let previous = size;
        let (changed, _, _, _) = frame(&mut size, 0.2, vec![egui::Event::PointerMoved(left)]);
        assert!(changed && (8.0..previous).contains(&size) && size.fract() == 0.0);
        frame(&mut size, 0.3, vec![button(left, false)]);
        let (changed, _, _, number) = frame(&mut size, 0.4, Vec::new());
        assert!(!changed);

        // Start from an ordinary integer after the mouse edit. This checks
        // explicit input, not the distinct unverified focus/blur-only case
        // of arbitrary-precision preexisting fractional values.
        let field = number.expect("numeric value field");
        frame(&mut size, 0.5, vec![egui::Event::PointerMoved(field), button(field, true)]);
        frame(&mut size, 0.6, vec![button(field, false)]);
        frame(&mut size, 0.7, Vec::new());
        let all = egui::Event::Key { key: egui::Key::A, physical_key: None, pressed: true,
            repeat: false, modifiers: egui::Modifiers { ctrl: true, command: true, ..Default::default() } };
        let (typed, _, _, _) = frame(&mut size, 0.8, vec![all, egui::Event::Text("29".into())]);
        let enter = egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true,
            repeat: false, modifiers: egui::Modifiers::NONE };
        let (committed, _, _, _) = frame(&mut size, 0.9, vec![enter]);
        assert!(typed || committed, "a real value edit must report a change");
        assert_eq!(size, 29.0);
        assert!(!frame(&mut size, 1.0, Vec::new()).0);
    }

    #[test]
    fn rows_can_be_searched_and_reset() {
        let query = "  MiNiMaP  ".trim().to_lowercase();
        assert!(ROWS.iter().any(|r| r.matches(&query)));
        assert!(ROWS.iter().any(|r| r.matches("wrap")));
        assert!(ROWS.iter().any(|r| r.matches("auto_update") && r.category == Category::Updates));
        assert!(!ROWS.iter().any(|r| r.matches("no such setting")));
        for row in ROWS {
            let mut settings = Settings::default();
            assert!(!row.modified(&settings), "{}", row.key);
            match row.control {
                Control::Theme => settings.theme = "Nord".into(),
                Control::DisplayLanguage => settings.language = "ja".into(),
                Control::FontSize => settings.font_size = 20.0,
                Control::TabSize => settings.tab_size = 2,
                Control::Switch(_, field) => {
                    let value = field(&mut settings);
                    *value = !*value;
                }
            }
            assert!(row.modified(&settings), "{}", row.key);
            row.reset(&mut settings);
            assert!(!row.modified(&settings), "{}", row.key);
        }
    }

    #[test]
    fn default_theme_indicator_and_reset_use_the_native_baseline() {
        let row = ROWS.iter().find(|row| matches!(row.control, Control::Theme)).unwrap();
        let mut settings = Settings { theme: "Light Modern".into(), default_theme: "Light Modern", ..Default::default() };
        assert!(!row.modified(&settings));
        settings.theme = "Dark Modern".into();
        assert!(row.modified(&settings));
        row.reset(&mut settings);
        assert_eq!(settings.theme, "Light Modern");
        assert!(!row.modified(&settings));
    }

    #[test]
    fn preview_bands_follow_the_rounded_card_not_square_corner_strips() {
        for theme in [Theme::dark(), Theme::light()] {
            let ctx = egui::Context::default();
            let rect = Rect::from_min_size(pos2(20.0, 20.0), vec2(150.0, 92.0));
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(300.0, 200.0))),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| preview(ui.painter(), rect, &theme));
            output.textures_delta.clear();
            for (clip, color) in [
                (rect.with_max_y(rect.top() + 9.0), theme.title_bar),
                (rect.with_min_y(rect.bottom() - 7.0), theme.status_bar),
            ] {
                assert!(output.shapes.iter().any(|clipped| {
                    clipped.clip_rect == clip
                        && matches!(&clipped.shape, egui::Shape::Rect(shape)
                            if shape.rect == rect && shape.corner_radius == egui::CornerRadius::same(8)
                                && shape.fill == color)
                }), "band must be clipped from the complete rounded card: {clip:?}");
            }
        }
    }
}
