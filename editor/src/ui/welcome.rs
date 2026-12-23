//! ようこそページ。大きな操作カードと、言語の絵つきの最近のフォルダー。
use std::path::Path;

use eframe::egui::{
    self, Align2, CursorIcon, FontId, Id, Rect, RichText, Sense, Stroke, StrokeKind, UiBuilder, pos2, vec2,
};

use super::filetype::{self, Kind};
use super::icons::{self, Icon};
use super::widgets;
use crate::app::App;
use crate::commands::AppAction;
use crate::i18n::{mark, t, t_dyn};
use crate::theme::{self, Layer, Scale, Theme, tokens};

const MAX_WIDTH: f32 = 940.0;
/// これより広ければ 2 列にする。
const TWO_COLUMNS: f32 = 700.0;
const MAX_RECENT: usize = 6;
const CARD_HEIGHT: f32 = 92.0;

/// 開始のカード: (絵, 名前, 説明, コマンド)。
const START: &[(Icon, &str, &str, &str)] = &[
    (Icon::File, mark("New File"), mark("Create an empty file"), "file.new"),
    (Icon::Search, mark("Open File"), mark("Choose a file to open"), "file.open"),
    (Icon::Folder, mark("Open Folder"), mark("Open a project"), "file.openFolder"),
    (Icon::Menu, mark("Command Palette"), mark("Search every action"), "workbench.commandPalette"),
];

const LEARN: &[(Icon, &str, &str, &str)] = &[
    (Icon::Extensions, mark("Create a Plugin"), mark("Add commands and themes with Rhai scripts"), "plugins.create"),
    (Icon::Info, mark("How to Write Plugins"), mark("Available functions and manifest reference (PLUGINS.md)"), "help.plugins"),
    (Icon::Gear, mark("Choose a Color Theme"), mark("Try themes with the up and down keys"), "preferences.theme"),
    (Icon::Menu, mark("Keyboard Shortcuts"), mark("Every action and its keys"), "help.shortcuts"),
];


/// プロジェクトの印になるファイル名と、その言語。
const MARKERS: &[(&str, Kind)] = &[
    ("Cargo.toml", Kind::Rust),
    ("tsconfig.json", Kind::TypeScript),
    ("deno.json", Kind::TypeScript),
    ("package.json", Kind::JavaScript),
    ("pyproject.toml", Kind::Python),
    ("requirements.txt", Kind::Python),
    ("setup.py", Kind::Python),
    ("go.mod", Kind::Go),
    ("pom.xml", Kind::Java),
    ("build.gradle", Kind::Java),
    ("build.gradle.kts", Kind::Kotlin),
    ("CMakeLists.txt", Kind::Cpp),
    ("Gemfile", Kind::Ruby),
    ("composer.json", Kind::Php),
    ("Package.swift", Kind::Swift),
    ("Dockerfile", Kind::Dockerfile),
];

/// フォルダーの直下を見て、使っていそうな言語を最大 3 つ返す。
fn project_kinds(dir: &Path) -> Vec<Kind> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let names: Vec<String> = entries.filter_map(Result::ok).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    let mut kinds: Vec<Kind> = Vec::new();
    for (marker, kind) in MARKERS {
        if names.iter().any(|n| n == marker) && !kinds.contains(kind) {
            // TypeScript があれば JavaScript の印は重ねない。
            if *kind == Kind::JavaScript && kinds.contains(&Kind::TypeScript) {
                continue;
            }
            kinds.push(*kind);
        }
    }
    // 印がなければ、拡張子から推す。
    if kinds.is_empty() {
        for name in &names {
            let kind = filetype::kind_of_file(name);
            let data = matches!(
                kind,
                Kind::Lock | Kind::GitIgnore | Kind::License | Kind::Readme | Kind::Image | Kind::Archive | Kind::Font
                    | Kind::Audio | Kind::Video | Kind::Binary | Kind::Log | Kind::Csv | Kind::Markdown | Kind::Json
                    | Kind::Toml | Kind::Yaml
            );
            if !kind.is_generic() && !data && !kinds.contains(&kind) {
                kinds.push(kind);
            }
        }
    }
    kinds.truncate(3);
    kinds
}

impl App {
    pub(super) fn welcome(&mut self, ui: &mut egui::Ui, actions: &mut Vec<AppAction>) {
        let mut recent = None;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let available = ui.available_width();
            let margin = if available < 360.0 { 12.0 } else { 32.0 };
            let width = (available - margin * 2.0).clamp(1.0, MAX_WIDTH);
            let left = ui.cursor().left() + (available - width) / 2.0;
            let top = ui.cursor().top() + (ui.available_height() * 0.07).clamp(16.0, 64.0);
            let column = Rect::from_min_size(pos2(left, top), vec2(width, 10.0));
            ui.scope_builder(UiBuilder::new().max_rect(column), |ui| {
                self.welcome_header(ui, width);
                ui.add_space(tokens::space::XXL + 8.0);
                start_cards(ui, &self.theme, width, &self.settings.shortcut_overrides, actions);
                ui.add_space(tokens::space::XXL + 4.0);
                if width >= TWO_COLUMNS {
                    let half = (width - 48.0) / 2.0;
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 48.0;
                        ui.vertical(|ui| {
                            ui.set_width(half);
                            recent = self.recent_section(ui, actions);
                        });
                        ui.vertical(|ui| {
                            ui.set_width(half);
                            self.learn_section(ui, actions);
                            ui.add_space(tokens::space::XL);
                        });
                    });
                } else {
                    recent = self.recent_section(ui, actions);
                    ui.add_space(tokens::space::XXL);
                    self.learn_section(ui, actions);
                    ui.add_space(tokens::space::XL);
                }
                ui.add_space(40.0);
            });
        });
        if let Some(folder) = recent {
            self.open_recent(folder);
        }
    }

    fn welcome_header(&self, ui: &mut egui::Ui, width: f32) {
        let theme = &self.theme;
        if width < 280.0 {
            ui.label(RichText::new("RustCode").font(Scale::Heading.font(ui.ctx())).color(theme.text));
            ui.label(RichText::new(t("A code editor built with Rust, extensible with plugins")).color(theme.text_dim));
            return;
        }
        let logo = if width < 420.0 { 56.0 } else { 76.0 };
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(logo + 12.0, logo + 12.0), Sense::hover());
            icons::app_logo(ui.painter(), Rect::from_center_size(rect.center(), vec2(logo, logo)));
            ui.add_space(10.0);
            ui.vertical(|ui| {
                ui.add_space(6.0);
                ui.label(RichText::new("RustCode").font(theme::semibold(ui.ctx(), Scale::Display.size() + 8.0)).color(theme.text));
                ui.add_space(2.0);
                ui.label(
                    RichText::new(t("A code editor built with Rust, extensible with plugins"))
                        .size(tokens::text_size::BODY + 1.0)
                        .color(theme.text_dim),
                );
            });
        });
    }

    fn recent_section(&self, ui: &mut egui::Ui, actions: &mut Vec<AppAction>) -> Option<std::path::PathBuf> {
        heading(ui, &self.theme, &t("Recent Folders"));
        let folders = &self.settings.recent_folders;
        if folders.is_empty() {
            empty_note(ui, &self.theme, &t("None yet. Folders you open will appear here."));
            return None;
        }
        let mut chosen = None;
        for folder in folders.iter().take(MAX_RECENT) {
            let name = folder.file_name().unwrap_or(folder.as_os_str()).to_string_lossy().into_owned();
            let parent = folder.parent().map(|p| p.display().to_string()).unwrap_or_default();
            let kinds = project_kinds_cached(ui.ctx(), folder);
            if recent_row(ui, &self.theme, &name, &parent, &kinds, self.settings.colored_folders).on_hover_text(folder.display().to_string()).clicked() {
                chosen = Some(folder.clone());
            }
        }
        if folders.len() > MAX_RECENT {
            ui.add_space(4.0);
            if widgets::button_variant(ui, &self.theme, &t("Show All…"), widgets::Variant::Ghost).clicked() {
                actions.push(AppAction::RunCommand("file.openRecent".into()));
            }
        }
        chosen
    }

    fn learn_section(&self, ui: &mut egui::Ui, actions: &mut Vec<AppAction>) {
        heading(ui, &self.theme, &t("Learn"));
        for &(icon, title, description, command) in LEARN {
            if card(ui, &self.theme, icon, &t_dyn(title), &t_dyn(description)) {
                actions.push(AppAction::RunCommand(command.into()));
            }
            ui.add_space(6.0);
        }
    }
}

/// フォルダーの言語を、一度だけ調べて覚えておく。
fn project_kinds_cached(ctx: &egui::Context, folder: &Path) -> Vec<Kind> {
    let id = Id::unique(("project-kinds", folder));
    if let Some(found) = ctx.data(|d| d.get_temp::<Vec<Kind>>(id)) {
        return found;
    }
    // 応答しないネットワークドライブなどで画面が固まらないように、別のスレッドで調べる。
    ctx.data_mut(|d| d.insert_temp(id, Vec::<Kind>::new()));
    let (ctx, folder) = (ctx.clone(), folder.to_path_buf());
    // スレッドを作れなければ、言語の絵を出さないだけ。
    let _ = std::thread::Builder::new().name("project-kinds".into()).spawn(move || {
        let kinds = project_kinds(&folder);
        if !kinds.is_empty() {
            ctx.data_mut(|d| d.insert_temp(id, kinds));
            ctx.request_repaint();
        }
    });
    Vec::new()
}

fn heading(ui: &mut egui::Ui, theme: &Theme, text: &str) {
    let font = theme::semibold(ui.ctx(), tokens::text_size::TITLE + 1.0);
    ui.label(RichText::new(text).font(font).color(theme.text));
    ui.add_space(8.0);
}

fn empty_note(ui: &mut egui::Ui, theme: &Theme, text: &str) {
    theme.card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(text).color(theme.text_dim));
    });
}

/// 開始の大きなカードを並べる。
fn start_cards(ui: &mut egui::Ui, theme: &Theme, width: f32, overrides: &crate::shortcuts::Overrides, actions: &mut Vec<AppAction>) {
    let columns = if width >= 700.0 { 4 } else if width >= 320.0 { 2 } else { 1 };
    let gap = 12.0;
    let card_width = (width - gap * (columns as f32 - 1.0)) / columns as f32;
    for row in START.chunks(columns) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for &(icon, label, description, command) in row {
                if action_card(ui, theme, vec2(card_width, CARD_HEIGHT), icon, &t_dyn(label), &t_dyn(description), &crate::shortcuts::shown(overrides, command)) {
                    actions.push(AppAction::RunCommand(command.into()));
                }
            }
        });
        ui.add_space(gap - ui.spacing().item_spacing.y);
    }
}

/// 絵・名前・説明・ショートカットのある、大きな押せるカード。
fn action_card(
    ui: &mut egui::Ui,
    theme: &Theme,
    size: egui::Vec2,
    icon: Icon,
    label: &str,
    description: &str,
    keys: &str,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let hover = widgets::ease(ui.ctx(), response.id.with("hover"), response.hovered() || response.has_focus());
    let painter = ui.painter();
    if hover > 0.0 {
        painter.add(theme.elevation(theme::Elevation::Low).as_shape(rect, tokens::radius::MD + 2.0));
    }
    let fill = widgets::blend(theme.layer(Layer::Raised), theme.raised(theme.layer(Layer::Raised), 0.05), hover);
    let stroke = Stroke::new(1.0, widgets::blend(theme.border_soft(), theme.accent.gamma_multiply(0.8), hover));
    painter.rect(rect, tokens::radius::MD + 2.0, fill, stroke, StrokeKind::Inside);
    // 絵のタイル。
    let tile = Rect::from_min_size(rect.min + vec2(14.0, 14.0), vec2(34.0, 34.0));
    painter.rect_filled(tile, tokens::radius::SM + 2.0, theme.accent_soft(fill, 0.16 + 0.1 * hover));
    icons::paint(painter, icon, tile.center(), theme.accent_text(fill), 1.3);
    // ショートカットは右上に。
    if !keys.is_empty() && size.x > 150.0 && widgets::keycaps_width(painter, keys) < size.x - 66.0 {
        widgets::keycaps(painter, theme, pos2(rect.right() - 12.0, rect.top() + 24.0), keys);
    }
    let clip = painter.with_clip_rect(rect.shrink(4.0).intersect(painter.clip_rect()));
    let title_font = theme::semibold(ui.ctx(), tokens::text_size::EMPHASIS);
    let title = widgets::fit(&clip, label, title_font, theme.text, rect.width() - 28.0);
    let response = if title.elided { response.on_hover_text(label) } else { response };
    clip.galley(pos2(rect.left() + 14.0, rect.bottom() - 32.0 - title.size().y / 2.0), title, theme.text);
    let dim = theme::ensure_contrast(theme.text_dim, theme.raised(theme.layer(Layer::Raised), 0.05), 4.5);
    let room = rect.width() - 28.0;
    let text = widgets::fit(&clip, description, FontId::proportional(tokens::text_size::SMALL), dim, room);
    clip.galley(pos2(rect.left() + 14.0, rect.bottom() - 14.0 - text.size().y / 2.0), text, dim);
    response.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// 最近のフォルダーの 1 行: フォルダーの絵、名前、場所、言語の絵。
fn recent_row(ui: &mut egui::Ui, theme: &Theme, name: &str, parent: &str, kinds: &[Kind], colored_folders: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
    let hover = widgets::ease(ui.ctx(), response.id.with("hover"), response.hovered() || response.has_focus());
    let painter = ui.painter();
    if hover > 0.0 {
        painter.rect_filled(rect, tokens::radius::MD, theme.hover.gamma_multiply(hover));
    }
    super::filetype::paint_folder(painter, pos2(rect.left() + 22.0, rect.center().y), 22.0, name, false, colored_folders);
    // 右端の言語の絵。
    let mut right = rect.right() - 12.0;
    let bg = filetype::background(theme.dark);
    for kind in kinds.iter().rev() {
        let at = Rect::from_center_size(pos2(right - 8.0, rect.center().y), vec2(16.0, 16.0));
        filetype::paint_kind(painter, at, *kind, bg);
        right -= 22.0;
    }
    let text_right = right - 6.0;
    let clip = painter.with_clip_rect(
        Rect::from_min_max(pos2(rect.left() + 40.0, rect.top()), pos2(text_right.max(rect.left() + 44.0), rect.bottom()))
            .intersect(painter.clip_rect()),
    );
    let title = Scale::Label.font(ui.ctx());
    let color = widgets::blend(theme.text, theme.accent_text(theme.editor_bg), hover);
    clip.text(pos2(rect.left() + 44.0, rect.center().y - 8.0), Align2::LEFT_CENTER, name, title, color);
    clip.text(
        pos2(rect.left() + 44.0, rect.center().y + 9.0),
        Align2::LEFT_CENTER,
        parent,
        FontId::proportional(tokens::text_size::CAPTION + 0.5),
        theme.text_dim,
    );
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// 説明つきの押せる枠。
fn card(ui: &mut egui::Ui, theme: &Theme, icon: Icon, title: &str, description: &str) -> bool {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, 58.0), Sense::click());
    let hover = widgets::ease(ui.ctx(), response.id.with("hover"), response.hovered() || response.has_focus());
    let painter = ui.painter();
    let fill = widgets::blend(theme.layer(Layer::Raised), theme.raised(theme.layer(Layer::Raised), 0.05), hover);
    let stroke = Stroke::new(1.0, widgets::blend(theme.border_soft(), theme.accent.gamma_multiply(0.8), hover));
    painter.rect(rect, tokens::radius::MD, fill, stroke, StrokeKind::Inside);
    let tile = Rect::from_center_size(pos2(rect.left() + 29.0, rect.center().y), vec2(32.0, 32.0));
    painter.rect_filled(tile, tokens::radius::SM + 2.0, theme.accent_soft(fill, 0.16));
    icons::paint(painter, icon, tile.center(), theme.accent_text(fill), 1.2);
    let clipped = painter.with_clip_rect(rect.shrink(8.0).intersect(painter.clip_rect()));
    let x = rect.left() + 54.0;
    let title_font = theme::semibold(ui.ctx(), tokens::text_size::EMPHASIS);
    let heading = widgets::fit(&clipped, title, title_font, theme.text, rect.right() - 12.0 - x);
    let response = if heading.elided { response.on_hover_text(title) } else { response };
    clipped.galley(pos2(x, rect.top() + 20.0 - heading.size().y / 2.0), heading, theme.text);
    let font = FontId::proportional(tokens::text_size::SMALL);
    // ホバーで地が明るく(暗く)なっても読める色にする。
    let dim = theme::ensure_contrast(theme.text_dim, theme.raised(theme.layer(Layer::Raised), 0.05), 4.5);
    let room = rect.right() - 12.0 - x;
    let text = widgets::fit(&clipped, description, font, dim, room);
    clipped.galley(pos2(x, rect.top() + 40.0 - text.size().y / 2.0), text, dim);
    response.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_languages_come_from_marker_files() {
        let dir = std::env::temp_dir().join(format!("rustcode-welcome-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["Cargo.toml", "package.json", "tsconfig.json", "pyproject.toml", "go.mod"] {
            std::fs::write(dir.join(name), "").unwrap();
        }
        let kinds = project_kinds(&dir);
        assert_eq!(kinds.len(), 3);
        assert!(kinds.contains(&Kind::Rust));
        // TypeScript があれば JavaScript は重ねない。
        assert!(!kinds.contains(&Kind::JavaScript));
        std::fs::remove_dir_all(&dir).ok();
        assert!(project_kinds(&dir).is_empty());
    }

    #[test]
    fn every_tip_and_start_card_has_a_shortcut_or_command() {
        use crate::commands::BUILTIN_COMMANDS;
        for (_, _, _, command) in START.iter().chain(LEARN) {
            assert!(BUILTIN_COMMANDS.iter().any(|c| c.0 == *command), "{command}");
        }
    }
}
