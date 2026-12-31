//! メニューの中身と、1 行の描画。どの項目もコマンドを実行する。
use eframe::egui::{self, FontId, Sense, Stroke, pos2, vec2};

use crate::commands::AppAction;
use crate::shortcuts::{self, Overrides};
use crate::i18n::{mark, t_dyn};
use super::widgets;
use crate::theme::{Layer, Theme, tokens};

/// メニューの 1 項目。
#[derive(Clone, Copy)]
pub(crate) enum Entry {
    /// コマンドと、メニューに出す名前。
    Item(&'static str, &'static str),
    Separator,
}

use Entry::{Item, Separator};

/// メニューの幅。長い訳の項目があれば、この上限まで広げる(画面より広くはしない)。
const MIN_WIDTH: f32 = 300.0;
const MAX_WIDTH: f32 = 480.0;
/// 名前の左の余白(チェックの場所)、キーの右の余白、名前とキーの間。
const LABEL_LEFT: f32 = 30.0;
const KEY_RIGHT: f32 = 14.0;
const GAP: f32 = 16.0;
const KEY_SIZE: f32 = 11.5;
const ROW: f32 = 28.0;

pub(crate) const MENUS: &[(&str, &[Entry])] = &[
    (
        mark("File"),
        &[
            Item("file.new", mark("New File")),
            Item("file.open", mark("Open File…")),
            Item("file.openFolder", mark("Open Folder…")),
            Item("file.openRecent", mark("Open Recent Folder…")),
            Separator,
            Item("file.save", mark("Save")),
            Item("file.saveAs", mark("Save As…")),
            Item("file.saveAll", mark("Save All")),
            Item("preferences.toggleAutoSave", mark("Auto Save")),
            Separator,
            Item("file.close", mark("Close Editor")),
            Item("file.closeAll", mark("Close All Editors")),
            Item("file.closeFolder", mark("Close Folder")),
            Item("workspace.manageTrust", mark("Trusted Folders…")),
            Item("workbench.quit", mark("Exit")),
        ],
    ),
    (
        mark("Edit"),
        &[
            Item("edit.undo", mark("Undo")),
            Item("edit.redo", mark("Redo")),
            Separator,
            Item("edit.cut", mark("Cut")),
            Item("edit.copy", mark("Copy")),
            Item("edit.paste", mark("Paste")),
            Separator,
            Item("edit.find", mark("Find")),
            Item("edit.replace", mark("Replace")),
            Item("view.search", mark("Search in Folder")),
            Item("view.replace", mark("Replace in Files")),
            Separator,
            Item("edit.toggleComment", mark("Toggle Line Comment")),
            Item("edit.indentLines", mark("Indent Lines")),
            Item("edit.outdentLines", mark("Outdent Lines")),
            Item("editor.triggerSuggest", mark("Trigger Suggestions")),
            Item("editor.formatDocument", mark("Format Document")),
            Item("editor.renameSymbol", mark("Rename Symbol")),
            Item("editor.quickFix", mark("Quick Fix / Refactor")),
            Separator,
            Item("edit.toUpperCase", mark("Transform to Uppercase")),
            Item("edit.toLowerCase", mark("Transform to Lowercase")),
            Item("edit.sortLines", mark("Sort Lines Ascending")),
            Item("edit.joinLines", mark("Join Lines")),
            Item("edit.trimTrailingWhitespace", mark("Trim Trailing Whitespace")),
        ],
    ),
    (
        mark("Selection"),
        &[
            Item("edit.selectAll", mark("Select All")),
            Item("edit.selectLine", mark("Select Line")),
            Item("edit.selectNextOccurrence", mark("Select Next Occurrence")),
            Separator,
            Item("edit.copyLineUp", mark("Copy Line Up")),
            Item("edit.copyLineDown", mark("Copy Line Down")),
            Item("edit.moveLineUp", mark("Move Line Up")),
            Item("edit.moveLineDown", mark("Move Line Down")),
            Item("edit.deleteLine", mark("Delete Line")),
        ],
    ),
    (
        mark("View"),
        &[
            Item("workbench.commandPalette", mark("Command Palette…")),
            Separator,
            Item("view.explorer", mark("Explorer")),
            Item("view.search", mark("Find")),
            Item("view.scm", mark("Source Control")),
            Item("view.extensions", mark("Extensions")),
            Item("view.problems", mark("Problems")),
            Item("view.output", mark("Output")),
            Separator,
            Item("view.toggleSidebar", mark("Sidebar")),
            Item("view.togglePanel", mark("Panel")),
            Item("view.toggleActivityBar", mark("Activity Bar")),
            Item("view.toggleStatusBar", mark("Status Bar")),
            Item("view.toggleBreadcrumbs", mark("Breadcrumbs")),
            Item("view.toggleZenMode", mark("Zen Mode")),
            Separator,
            Item("view.toggleWordWrap", mark("Word Wrap")),
            Item("view.toggleMinimap", mark("Minimap")),
            Item("view.toggleRenderWhitespace", mark("Render Whitespace")),
            Item("view.toggleIndentGuides", mark("Indent Guides")),
            Separator,
            Item("view.splitEditor", mark("Split Editor")),
            Item("markdown.preview", mark("Open Markdown Preview to the Side")),
            Item("view.zoomIn", mark("Zoom In")),
            Item("view.zoomOut", mark("Zoom Out")),
            Item("view.zoomReset", mark("Reset Zoom")),
        ],
    ),
    (
        mark("Go"),
        &[
            Item("workbench.quickOpen", mark("Go to File…")),
            Item("edit.gotoLine", mark("Go to Line…")),
            Item("editor.goToDefinition", mark("Go to Definition")),
            Item("editor.findReferences", mark("Find All References")),
            Item("editor.documentSymbols", mark("Document Symbols / Outline")),
            Item("editor.workspaceSymbols", mark("Workspace Symbols")),
            Item("edit.jumpToBracket", mark("Go to Matching Bracket")),
            Separator,
            Item("editor.nextProblem", mark("Next Problem")),
            Item("editor.previousProblem", mark("Previous Problem")),
            Item("git.nextChange", mark("Next Change")),
            Item("git.previousChange", mark("Previous Change")),
            Separator,
            Item("view.nextTab", mark("Next Editor")),
            Item("view.previousTab", mark("Previous Editor")),
            Item("file.reopenClosed", mark("Reopen Closed Editor")),
        ],
    ),
    (
        mark("Run"),
        &[
            Item("run.start", mark("Run Current File")),
            Item("run.build", mark("Build")),
            Item("run.test", mark("Test")),
            Separator,
            Item("preferences.toggleLsp", mark("Use Language Server")),
            Item("lsp.restart", mark("Restart Language Server")),
        ],
    ),
    (
        mark("Terminal"),
        &[
            Item("terminal.new", mark("New Terminal")),
            Item("terminal.kill", mark("Kill Current Terminal")),
            Separator,
            Item("view.toggleTerminal", mark("Toggle Terminal")),
        ],
    ),
    (
        mark("Help"),
        &[
            Item("view.welcome", mark("Welcome")),
            Item("workbench.commandPalette", mark("All Commands…")),
            Item("help.shortcuts", mark("Keyboard Shortcuts")),
            Item("help.plugins", mark("How to Write Plugins")),
            Separator,
            Item("help.checkUpdates", mark("Check for Updates")),
            Item("help.about", mark("About RustCode")),
        ],
    ),
];

/// アクティビティバーの歯車のメニュー。
pub(crate) const MANAGE: &[Entry] = &[
    Item("workbench.commandPalette", mark("Command Palette…")),
    Separator,
    Item("view.settings", mark("Settings")),
    Item("preferences.theme", mark("Color Theme…")),
    Item("view.extensions", mark("Extensions")),
    Item("help.shortcuts", mark("Keyboard Shortcuts")),
    Separator,
    Item("help.about", mark("About RustCode")),
];

/// チェックや無効の表示が要らないメニュー。
pub(crate) fn items(ui: &mut egui::Ui, theme: &Theme, entries: &[Entry], overrides: &Overrides, actions: &mut Vec<AppAction>) {
    items_with(ui, theme, entries, &|_| None, &|_| true, overrides, actions);
}

fn screen_menu_height(ui: &egui::Ui) -> f32 {
    (ui.ctx().content_rect().height() - 60.0).max(120.0)
}

/// Long top-level menus use the available screen height rather than the default popup height.
pub(crate) fn set_file_menu_height(ui: &mut egui::Ui, title_key: &str) {
    if matches!(title_key, "File" | "Edit" | "View") {
        ui.set_max_height(screen_menu_height(ui));
    }
}

/// `checked` が Some を返す項目は切り替え。`enabled` が false の項目は押せない。
pub(crate) fn items_with(
    ui: &mut egui::Ui,
    theme: &Theme,
    entries: &[Entry],
    checked: &dyn Fn(&str) -> Option<bool>,
    enabled: &dyn Fn(&str) -> bool,
    overrides: &Overrides,
    actions: &mut Vec<AppAction>,
) {
    let width = menu_width(ui, entries, overrides);
    ui.spacing_mut().item_spacing.y = 0.0;
    // 画面が低いときは、メニューの中をスクロールする。
    let height = screen_menu_height(ui);
    let needed: f32 = entries.iter().map(|entry| match entry { Separator => 11.0, Item(..) => ROW }).sum();
    let scroll_hint = needed > height.min(ui.available_height());
    let mut area = egui::ScrollArea::vertical().max_height(height);
    let mut outer_width = width;
    if scroll_hint {
        // A visible non-overlay thumb signals the remaining items without
        // covering the keyboard shortcuts on the right of each menu row.
        {
            let scroll = &mut ui.spacing_mut().scroll;
            scroll.floating = false;
            scroll.bar_width = 5.0;
            scroll.bar_inner_margin = 5.0;
            scroll.bar_outer_margin = 3.0;
            scroll.foreground_color = false;
        }
        {
            let v = ui.visuals_mut();
            v.extreme_bg_color = theme.popup_bg;
            v.widgets.inactive.bg_fill = crate::theme::ensure_contrast(
                crate::theme::mix(theme.popup_bg, theme.text_dim, 0.78), theme.popup_bg, 3.0);
            v.widgets.hovered.bg_fill = crate::theme::ensure_contrast(theme.text_dim, theme.popup_bg, 4.0);
            v.widgets.active.bg_fill = theme.text;
        }
        area = area.scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible);
        // スクロールバーの分はメニューを広げる。行を削ると、いちばん長い項目が「…」になる。
        outer_width = (width + ui.spacing().scroll.allocated_width())
            .min((ui.ctx().content_rect().width() - 24.0).max(160.0));
    }
    ui.set_width(outer_width);
    area.show(ui, |ui| {
        let width = ui.available_width().min(width);
        for entry in entries {
            match *entry {
                Separator => {
                    let (rect, _) = ui.allocate_exact_size(vec2(width, 11.0), Sense::hover());
                    ui.painter().hline(rect.shrink2(vec2(10.0, 0.0)).x_range(), rect.center().y, Stroke::new(1.0, theme.border_soft()));
                }
                Item(id, label) => {
                    if row(ui, theme, width, &t_dyn(label), &shortcuts::shown(overrides, id), checked(id), enabled(id)) {
                        actions.push(AppAction::RunCommand(id.into()));
                        ui.close();
                    }
                }
            }
        }
    });
}

/// いちばん長い項目が入る幅。
fn menu_width(ui: &egui::Ui, entries: &[Entry], overrides: &Overrides) -> f32 {
    let measure = |text: &str, size: f32| {
        ui.painter().layout_no_wrap(text.to_owned(), FontId::proportional(size), egui::Color32::WHITE).size().x
    };
    let needed = entries.iter().fold(MIN_WIDTH, |widest, entry| match *entry {
        Item(id, label) => widest.max(
            LABEL_LEFT + measure(&t_dyn(label), tokens::text_size::BODY) + GAP + measure(&shortcuts::shown(overrides, id), KEY_SIZE) + KEY_RIGHT,
        ),
        Separator => widest,
    });
    needed.ceil().min(MAX_WIDTH).min((ui.ctx().content_rect().width() - 24.0).max(160.0))
}

fn row(ui: &mut egui::Ui, theme: &Theme, width: f32, label: &str, key: &str, checked: Option<bool>, enabled: bool) -> bool {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(vec2(width, ROW), sense);
    let hover = widgets::ease(ui.ctx(), response.id.with("hover"), enabled && (response.hovered() || response.has_focus()));
    // 行の背景は左右に余白を取った角丸。
    let item = rect.shrink2(vec2(4.0, 1.0));
    if hover > 0.0 {
        ui.painter().rect_filled(item, tokens::radius::SM, theme.selected_row_on(theme.layer(Layer::Overlay)).gamma_multiply(hover));
    }
    let (color, dim) = if enabled {
        (theme.text, theme.text_dim)
    } else {
        (theme.text_dim.gamma_multiply(0.6), theme.text_dim.gamma_multiply(0.6))
    };
    let y = rect.center().y;
    let painter = ui.painter();
    if checked == Some(true) {
        let at = |x: f32, dy: f32| pos2(rect.left() + x, y + dy);
        let tick = if enabled { theme.accent_text(theme.popup_bg) } else { dim };
        painter.add(egui::Shape::line(vec![at(12.0, 0.0), at(15.0, 3.5), at(20.5, -3.5)], Stroke::new(1.6, tick)));
    }
    let key = painter.layout_no_wrap(key.to_owned(), FontId::proportional(KEY_SIZE), dim);
    let key_width = key.size().x;
    let key_at = pos2(rect.right() - KEY_RIGHT - key_width, y - key.size().y / 2.0);
    painter.galley(key_at, key, dim);
    // 上限の幅でも入らない名前は、キーの手前で「…」にする。
    let room = rect.width() - LABEL_LEFT - KEY_RIGHT - if key_width > 0.0 { key_width + GAP } else { 0.0 };
    let name = widgets::fit(painter, label, FontId::proportional(tokens::text_size::BODY), color, room);
    let elided = name.elided;
    painter.galley(pos2(rect.left() + LABEL_LEFT, y - name.size().y / 2.0), name, color);
    let response = if elided { response.on_hover_text(label) } else { response };
    enabled && response.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::BUILTIN_COMMANDS;

    #[test]
    fn long_translations_never_run_into_the_shortcut() {
        use crate::i18n::{Pack, set_language, set_packs};
        let long = "Закомментировать/раскомментировать строку и ещё немного слов".to_owned();
        let longer = long.repeat(3);
        for label in [long, longer] {
            let table = [("Toggle Line Comment".to_owned(), label)].into_iter().collect();
            set_packs(vec![Pack { language: "xx".into(), name: "X".into(), table }]);
            set_language("xx");
            let ctx = egui::Context::default();
            let theme = Theme::builtin().remove(0);
            let entries = [Item("edit.toggleComment", "Toggle Line Comment")];
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(640.0, 400.0))),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| items(ui, &theme, &entries, &Overrides::new(), &mut Vec::new()));
            output.textures_delta.clear();
            let texts: Vec<egui::Rect> = output
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some(t.visual_bounding_rect()),
                    _ => None,
                })
                .collect();
            assert_eq!(texts.len(), 2, "{texts:?}");
            assert!(!texts[0].intersects(texts[1]), "{texts:?}");
            assert!(texts.iter().all(|r| r.right() <= 640.0), "{texts:?}");
        }
        set_language("en");
        set_packs(vec![]);
    }

    #[test]
    fn overflowing_menus_use_the_same_subtle_scrollbar() {
        for name in ["Dark Modern", "Light Modern"] {
            let theme = Theme::builtin().into_iter().find(|theme| theme.name == name).unwrap();
            for title in ["File", "Edit"] {
                let (_, entries) = MENUS.iter().find(|(key, _)| *key == title).unwrap();
                let ctx = egui::Context::default();
                theme.apply(&ctx);
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(640.0, 400.0))),
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ui| {
                    items(ui, &theme, entries, &Overrides::new(), &mut Vec::new());
                    let scroll = &ui.spacing().scroll;
                    assert!(!scroll.floating);
                    assert_eq!(scroll.bar_width, 5.0);
                    assert!(crate::theme::contrast(ui.visuals().widgets.inactive.bg_fill, theme.popup_bg) >= 2.99);
                });
                output.textures_delta.clear();
            }
            // Short menus retain the ordinary floating style and don't reserve track width.
            let ctx = egui::Context::default();
            theme.apply(&ctx);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1280.0, 800.0))),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                items(ui, &theme, &[Item("edit.undo", "Undo")], &Overrides::new(), &mut Vec::new());
                assert!(ui.spacing().scroll.floating);
                assert_eq!(ui.spacing().scroll.bar_width, 10.0);
            });
            output.textures_delta.clear();
        }
    }

    #[test]
    fn scrolling_edit_menu_does_not_cut_its_longest_name() {
        use crate::i18n::{Pack, set_language, set_packs};
        let long = "Закомментировать/раскомментировать строку".to_owned();
        let table = [("Toggle Line Comment".to_owned(), long.clone())].into_iter().collect();
        set_packs(vec![Pack { language: "xx".into(), name: "X".into(), table }]);
        set_language("xx");
        let ctx = egui::Context::default();
        let theme = Theme::builtin().remove(0);
        let (_, entries) = MENUS.iter().find(|(title, _)| *title == "Edit").unwrap();
        let mut found = None;
        // 低い画面なので、縦のスクロールバーが出る。
        for _ in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(640.0, 400.0))),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| items(ui, &theme, entries, &Overrides::new(), &mut Vec::new()));
            output.textures_delta.clear();
            found = output.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == long => Some(t.galley.elided),
                _ => None,
            });
        }
        assert_eq!(found, Some(false));
        set_language("en");
        set_packs(vec![]);
    }

    #[test]
    fn file_menu_keeps_file_actions_and_preferences_remain_in_manage() {
        let (_, file) = MENUS.iter().find(|(title, _)| *title == "File").unwrap();
        let ids: Vec<_> = file.iter().map(|entry| match entry {
            Item(id, _) => Some(*id),
            Separator => None,
        }).collect();
        assert_eq!(ids, [
            Some("file.new"), Some("file.open"), Some("file.openFolder"),
            Some("file.openRecent"), None,
            Some("file.save"), Some("file.saveAs"), Some("file.saveAll"),
            Some("preferences.toggleAutoSave"), None,
            Some("file.close"), Some("file.closeAll"), Some("file.closeFolder"),
            Some("workspace.manageTrust"), Some("workbench.quit"),
        ]);
        for id in ["view.settings", "preferences.theme"] {
            assert!(MANAGE.iter().any(|entry| matches!(entry, Item(found, _) if *found == id)));
            assert!(BUILTIN_COMMANDS.iter().any(|command| command.0 == id));
        }
        assert_eq!(BUILTIN_COMMANDS.iter().find(|command| command.0 == "view.settings").unwrap().2, "Ctrl+,");
    }

    #[test]
    fn every_menu_item_runs_an_existing_command() {
        let entries = MENUS.iter().flat_map(|m| m.1).chain(MANAGE);
        for entry in entries {
            if let Item(id, label) = entry {
                assert!(BUILTIN_COMMANDS.iter().any(|c| c.0 == *id), "{id} ({label})");
            }
        }
        assert_eq!(MENUS.len(), 8);
    }

    #[test]
    fn file_menu_uses_available_height_and_scrolls_when_needed() {
        for (height, menu, last, initially_visible) in [
            (800.0, "File", "Exit", true),
            (400.0, "File", "Exit", false),
            (800.0, "Edit", "Trim Trailing Whitespace", true),
            (400.0, "Edit", "Trim Trailing Whitespace", false),
            (800.0, "View", "Reset Zoom", true),
            (400.0, "View", "Reset Zoom", false),
        ] {
            let (_, entries) = MENUS.iter().find(|(title, _)| *title == menu).unwrap();
            let ctx = egui::Context::default();
            let theme = Theme::dark_modern();
            theme.apply(&ctx);
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1000.0, height));
            let mut time = 0.0;
            let mut draw = |events| {
                time += 0.05;
                let input = egui::RawInput { screen_rect: Some(screen), time: Some(time), focused: true, events, ..Default::default() };
                let mut output = ctx.run_ui(input, |ui| {
                    egui::Area::new(egui::Id::unique("file-menu-height"))
                        .fixed_pos(pos2(10.0, 35.0))
                        .default_height(400.0)
                        .show(ui.ctx(), |ui| {
                            set_file_menu_height(ui, menu);
                            items(ui, &theme, entries, &Overrides::new(), &mut Vec::new());
                        });
                });
                output.textures_delta.clear();
                output.shapes.iter().any(|clipped| matches!(&clipped.shape, egui::Shape::Text(t)
                    if t.galley.text() == last && clipped.clip_rect.contains_rect(t.visual_bounding_rect())
                    && screen.contains_rect(t.visual_bounding_rect())))
            };
            for _ in 0..4 { draw(Vec::new()); }
            let last_visible = draw(Vec::new());
            if initially_visible {
                assert!(last_visible, "{menu}: {last} should fit without scrolling");
            } else {
                assert!(!last_visible, "{menu}: {last} should initially be below the scroll area");
                let position = pos2(120.0, 150.0);
                draw(vec![egui::Event::PointerMoved(position)]);
                draw(vec![egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point, delta: vec2(0.0, -600.0), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel, modifiers: egui::Modifiers::NONE,
                }]);
                let mut visible = false;
                for _ in 0..20 { visible |= draw(Vec::new()); }
                assert!(visible, "{menu}: {last} should be accessible after scrolling");
            }
        }
    }
}

/// A native action belongs to the document, workspace and terminal that the menu
/// was presenting. Compare paths by value; allocate only on a workspace switch.
#[cfg(any(target_os = "macos", test))]
#[derive(Default)]
pub(crate) struct NativeMenuContext {
    target: Option<(crate::app::MenuInputTarget, Option<usize>)>,
    workspace: Option<std::path::PathBuf>,
}

#[cfg(any(target_os = "macos", test))]
impl NativeMenuContext {
    pub(crate) fn refresh(
        &mut self, destination: crate::app::MenuInputTarget, terminal: Option<usize>, root: Option<&std::path::Path>,
    ) -> bool {
        let target = (destination, terminal);
        let target_changed = self.target.replace(target) != Some(target);
        if self.workspace.as_deref() != root {
            self.workspace = root.map(std::path::Path::to_path_buf);
            return true;
        }
        target_changed
    }
}

/// Native menu selections do not transfer focus like an egui menu click. Never send
/// editing commands (including clipboard actions) to a document behind another input.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn targets_editor(id: &str) -> bool {
    id.starts_with("edit.") || id.starts_with("editor.")
        || matches!(id, "markdown.preview" | "git.nextChange" | "git.previousChange")
}

#[cfg(test)]
mod native_menu_tests {
    use super::*;

    #[test]
    fn native_menus_protect_background_documents_without_disabling_application_actions() {
        for cmd in crate::commands::EDITOR_KEY_COMMANDS {
            assert!(targets_editor(cmd), "unguarded editor binding: {cmd}");
        }
        for cmd in ["edit.cut", "edit.copy", "edit.paste", "edit.undo", "edit.redo", "edit.selectAll"] {
            assert!(targets_editor(cmd));
        }
        for cmd in ["file.open", "workbench.commandPalette", "terminal.new", "view.search", "preferences.theme"] {
            assert!(!targets_editor(cmd));
        }
    }
}
