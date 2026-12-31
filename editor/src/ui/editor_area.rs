//! エディターグループ(左右の分割)と、タブの中身。
use std::borrow::Cow;

use eframe::egui::{self, FontId, Frame, Panel, pos2, vec2};

use super::View;
use super::icons;
use super::tabs::TabOp;
use super::widgets;
use crate::app::{App, IntelRequests, TabContent};
use crate::commands::AppAction;
use crate::i18n::{mark, t_dyn};
use crate::editor::EditorOptions;
use crate::explorer;

/// 左右に分割しても、タブと検索欄を操作できる幅をそれぞれに残す。
pub(super) const MIN_GROUP_WIDTH: f32 = 200.0;

/// egui remembers the divider in points. Keep the user's preferred proportion
/// across window/sidebar resizes, without replacing the native resize handle.
#[derive(Clone, Copy, Default)]
pub(super) struct EditorSplit {
    right_group: Option<u64>,
    last_width: f32,
    ratio: f32,
}

impl EditorSplit {
    fn show_left(
        &mut self,
        ui: &mut egui::Ui,
        left_group: u64,
        right_group: u64,
        frame: Frame,
        contents: impl FnOnce(&mut egui::Ui),
    ) -> egui::Rect {
        let width = ui.available_width();
        let min = MIN_GROUP_WIDTH.min(width / 2.0);
        let fresh = self.right_group != Some(right_group);
        if fresh {
            self.right_group = Some(right_group);
            self.ratio = 0.5;
        }
        let target = (width * self.ratio).clamp(min, width - min);
        let panel = Panel::left(("editor-group", left_group)).resizable(true).frame(frame);
        let reflow = fresh || width != self.last_width;
        let panel = if reflow {
            panel.exact_size(target)
        } else {
            panel.default_size(target).size_range(min..=width - min)
        };
        let rect = panel.show(ui, |ui| {
            // Oversized content must not move the divider; the panel owns its width.
            ui.set_min_width(ui.available_width());
            contents(&mut ui.new_child(egui::UiBuilder::new().max_rect(ui.max_rect())));
        }).response.rect;
        if !reflow && width > 0.0 && (rect.width() - target).abs() > 0.5 {
            // A minimum-width clamp is temporary, not a new user preference.
            self.ratio = (rect.width() / width).clamp(0.0, 1.0);
        }
        self.last_width = width;
        rect
    }
}

impl App {
    pub(crate) fn editor_area(
        &mut self,
        ui: &mut egui::Ui,
        actions: &mut Vec<AppAction>,
        intel: &mut IntelRequests,
    ) {
        self.retain_visible_images();
        let mut ops = Vec::new();
        let frame = Frame::new().fill(self.theme.editor_bg);
        egui::CentralPanel::default().frame(frame).show(ui, |ui| {
            if self.groups.len() == 2 {
                let mut split = self.chrome.editor_split;
                split.show_left(ui, self.groups[0].salt, self.groups[1].salt, frame, |ui| {
                    self.group_ui(ui, 0, actions, intel, &mut ops);
                });
                self.chrome.editor_split = split;
                egui::CentralPanel::default()
                    .frame(frame)
                    .show(ui, |ui| self.group_ui(ui, 1, actions, intel, &mut ops));
            } else {
                self.group_ui(ui, 0, actions, intel, &mut ops);
            }
        });
        self.tab_drag_preview(ui.ctx());
        // グループの数が変わることがあるので、描き終えてから適用する。
        for op in ops {
            self.apply_tab_op(op, ui.ctx());
        }
        self.retain_visible_images();
    }

    fn apply_tab_op(&mut self, op: TabOp, ctx: &egui::Context) {
        match op {
            TabOp::Activate(g, i) => self.activate_tab(g, i),
            TabOp::Close(g, i) => self.request_close_tab(g, i),
            TabOp::Move { key, group, index } => {
                self.chrome.dragged_tab = None;
                self.move_tab(key, group, index);
            }
            TabOp::CloseMany(keys) => self.queue_close(keys),
            TabOp::Split(g, i) => {
                self.activate_tab(g, i);
                self.split_editor();
            }
            TabOp::NewFile(g) => {
                self.focus_group(g);
                self.new_file();
            }
            TabOp::CopyText(text) => ctx.copy_text(text),
            TabOp::Reveal(path) => {
                self.sidebar = Some(View::Explorer);
                let active = self.active_file_doc().and_then(|i| self.docs[i].path.clone());
                self.explorer.reveal_while_editing(&path, false, active.as_deref());
            }
            TabOp::RevealInWindows(path) => {
                if let Err(e) = explorer::reveal_in_file_manager(&path) {
                    self.notify(explorer::file_manager_error(&e));
                }
            }
            TabOp::Command(id, g) => {
                self.focus_group(g);
                self.run_command(id, Some(ctx));
            }
            TabOp::Plugin(item, g) => {
                self.focus_group(g);
                self.run_plugin_command_with(&item.command, item.arg);
            }
        }
    }

    fn group_ui(
        &mut self,
        ui: &mut egui::Ui,
        g: usize,
        actions: &mut Vec<AppAction>,
        intel: &mut IntelRequests,
        ops: &mut Vec<TabOp>,
    ) {
        // 押した側のグループを操作対象にする(上に浮いているものを押した場合は除く)。
        let rect = ui.max_rect();
        let pressed = ui.input(|i| i.pointer.any_pressed().then(|| i.pointer.interact_pos()).flatten());
        if let Some(pos) = pressed
            && rect.contains(pos)
            && ui.ctx().layer_id_at(pos) == Some(ui.layer_id())
        {
            self.focused = g;
        }
        // 2 つ目のグループは、左に境目の線を引く。
        if g == 1 {
            ui.painter().vline(rect.left() + 0.5, rect.y_range(), (1.0, self.theme.border));
        }
        self.tab_bar(ui, g, ops);
        self.breadcrumbs(ui, g);
        egui::CentralPanel::default()
            .frame(Frame::new().fill(self.theme.editor_bg))
            .show(ui, |ui| self.tab_content(ui, g, actions, intel));
    }

    fn tab_content(
        &mut self,
        ui: &mut egui::Ui,
        g: usize,
        actions: &mut Vec<AppAction>,
        intel: &mut IntelRequests,
    ) {
        self.reference_peek_ui(ui,g);
        let active = self.groups[g].active;
        let salt = self.groups[g].salt;
        let doc_id = match self.groups[g].tabs.get(active).map(|t| &t.content) {
            Some(TabContent::Text(id)) => Some(*id),
            _ => None,
        };
        if let Some(doc_id) = doc_id {
            let Some(i) = self.index_of(doc_id) else { return };
            let markers = self.git_line_markers(i, ui.ctx());
            let focus_allowed = g == self.focused;
            let group = &mut self.groups[g];
            let doc = &mut self.docs[i];
            let path = doc.path.clone();
            let contributions = self.plugins.editor_contributions();
            let decorations = path.as_deref().map(|p| self.plugins.decoration_lists(p)).unwrap_or_default();
            let plugin_diagnostics = path.as_deref().map(|p| self.plugins.file_diagnostics(p)).unwrap_or_default();
            let language = path.as_deref().map_or(&[][..], |p| self.lsp.diagnostics(p));
            // 言語サーバーの診断と、プラグインの指摘を同じように描く。
            let diagnostics = if plugin_diagnostics.is_empty() {
                Cow::Borrowed(language)
            } else {
                Cow::Owned(language.iter().cloned().chain(plugin_diagnostics).collect())
            };
            let menus = self.plugins.menus();
            let options = EditorOptions {
                theme: &self.theme,
                font_size: self.settings.font_size,
                word_wrap: self.settings.word_wrap,
                minimap: self.settings.minimap,
                tab_size: self.settings.tab_size,
                insert_spaces: self.settings.insert_spaces,
                render_whitespace: self.settings.render_whitespace,
                indent_guides: self.settings.indent_guides,
                line_markers: &markers,
                diagnostics: &diagnostics,
                lsp: path.as_deref().is_some_and(|p| self.lsp.handles(p)),
                hover_generation: path.as_deref().and_then(|p| self.lsp.hover_generation(p)),
                focus_allowed,
                contributions: &contributions,
                decorations: &decorations,
                menus: &menus,
            };
            let response = group.editor.ui(ui, doc, &options);
            group.cursor = response.cursor;
            if let Some(command) = response.command {
                actions.push(AppAction::RunCommand(command.into()));
            }
            if let Some(item) = response.menu {
                actions.push(AppAction::PluginCommand { id: item.command, arg: item.arg });
            }
            intel.extend(response.intel.into_iter().map(|request| (salt, doc_id, request)));
            if let Some(notice) = response.notice {
                self.notify(notice);
            }
            return;
        }

        // The previously shown text document can still be open (or shown
        // in another pane). Discard just this pane's reconstructible layout.
        self.groups[g].editor.release_hidden_layout();

        // テーマとプラグインの設定は、設定のタブを出すときだけ集める。
        let (themes, plugin_settings) = match self.groups[g].tabs.get(active).map(|t| &t.content) {
            Some(TabContent::Settings(_)) => (self.themes(), self.plugin_settings_sections()),
            _ => Default::default(),
        };
        let mut settings_changed = false;
        let mut welcome = false;
        let mut empty = false;
        ui.push_id(("group-content", salt), |ui| {
            match self.groups[g].tabs.get_mut(active).map(|t| &mut t.content) {
                Some(TabContent::Settings(page)) => {
                    settings_changed =
                        page.ui(ui, &self.theme, &mut self.settings, &themes, &plugin_settings,
                            super::shortcut_settings::Context { plugins: &self.plugins, writable: !self.settings_broken }, actions);
                }
                Some(TabContent::Diff(view)) => {
                    actions.extend(view.ui(ui, &self.theme, &self.git, self.settings.font_size));
                }
                Some(TabContent::Preview { doc, state }) => {
                    if let Some(doc) = self.docs.iter().find(|d| d.id == *doc) {
                        let size = self.settings.font_size;
                        // 本文を読む画面なので、文字を選んでコピーできるようにする。
                        ui.style_mut().interaction.selectable_labels = true;
                        actions.extend(state.ui(ui, &self.theme, &doc.text, doc.revision, size));
                    }
                }
                Some(TabContent::Image(path)) => self.image_previews.ui(ui, &self.theme, path),
                Some(TabContent::Welcome) => welcome = true,
                Some(TabContent::Text(_)) | None => empty = true,
            }
        });
        // 何も開いていないとき: 最初はようこそ、フォルダーを開いていれば操作の案内。
        if welcome || (empty && self.explorer.root().is_none()) {
            self.welcome(ui, actions);
        } else if empty {
            self.watermark(ui);
        }
        if settings_changed {
            self.settings.sanitize();
            self.chrome_settings_changed(ui.ctx());
        }
    }

    /// エディターが空のときの、薄いマークとよく使うキー。
    fn watermark(&self, ui: &mut egui::Ui) {
        let rect = ui.max_rect();
        let center = rect.center();
        let painter = ui.painter();
        let faint = self.theme.raised(self.theme.editor_bg, 0.09);
        let key_ink = crate::theme::ensure_contrast(self.theme.text_dim, faint, 4.5);
        let logo = egui::Rect::from_center_size(center - vec2(0.0, 90.0), vec2(110.0, 110.0));
        if rect.height() > 340.0 {
            icons::app_logo(painter, logo);
            painter.rect_filled(logo.expand(1.0), 26.0, self.theme.editor_bg.gamma_multiply(0.82));
        }
        let rows = [
            (mark("All Commands"), "workbench.commandPalette"),
            (mark("Go to File"), "workbench.quickOpen"),
            (mark("Search in Folder"), "view.search"),
            (mark("Toggle Terminal"), "view.toggleTerminal"),
            (mark("New File"), "file.new"),
        ];
        // 低いときは、重ならない数の行だけを出す。
        let count = ((rect.height() / 20.0) as usize).min(rows.len());
        let step = (rect.height() / rows.len() as f32).clamp(20.0, 28.0);
        let first = if rect.height() > 340.0 {
            center.y + 6.0
        } else {
            center.y - step * count.saturating_sub(1) as f32 / 2.0
        };
        let keys = rows.map(|(_, id)| {
            let key = crate::shortcuts::shown(&self.settings.shortcut_overrides, id);
            painter.layout_no_wrap(key.into_owned(), FontId::proportional(11.5), key_ink)
        });
        let widest = keys.iter().map(|k| k.size().x).fold(0.0, f32::max);
        let key_x = (center.x + 12.0).min(rect.right() - widest - 20.0);
        let gap = if rect.width() < 320.0 { 8.0 } else { 20.0 };
        // 名前を置く幅もないほど狭いときは、案内を出さない。
        if key_x - gap - rect.left() - 8.0 < 16.0 {
            return;
        }
        for (i, ((label, _), galley)) in rows.into_iter().zip(keys).take(count).enumerate() {
            let y = first + i as f32 * step;
            let space = key_x - gap - rect.left() - 8.0;
            let text = widgets::fit(painter, &t_dyn(label), FontId::proportional(13.0), self.theme.text_dim, space);
            painter.galley(pos2(key_x - gap - text.size().x, y - text.size().y / 2.0), text, self.theme.text_dim);
            let cap = egui::Rect::from_min_size(pos2(key_x, y - 10.0), galley.size() + vec2(12.0, 5.0));
            painter.rect_filled(cap, 4.0, faint);
            painter.galley(cap.center() - galley.size() / 2.0, galley, key_ink);
        }
    }
}

#[cfg(test)]
mod split_tests {
    use super::*;

    #[test]
    fn native_split_drag_resize_and_reopen_keep_proportions() {
        use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect};
        let ctx = egui::Context::default();
        let mut split = EditorSplit::default();
        let mut draw = |width, right, events| {
            let mut rect = Rect::NOTHING;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 500.0))),
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                rect = split.show_left(ui, 1, right, Frame::NONE, |ui| {
                    // A long tab/content must not resize the user's split.
                    ui.allocate_space(vec2(1600.0, 20.0));
                });
            });
            output.textures_delta.clear();
            rect
        };
        let expect = |rect: Rect, width: f32| assert!((rect.width() - width).abs() <= 1.0, "{rect:?}, expected {width}");
        let initial = draw(1200.0, 2, vec![]);
        expect(initial, 600.0);
        expect(draw(800.0, 2, vec![]), 400.0);
        let handle = pos2(400.0, 100.0);
        let dragged = pos2(480.0, handle.y);
        let button = |pos, pressed| Event::PointerButton {
            pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE,
        };
        draw(800.0, 2, vec![Event::PointerMoved(handle)]);
        draw(800.0, 2, vec![button(handle, true)]);
        draw(800.0, 2, vec![Event::PointerMoved(dragged)]);
        draw(800.0, 2, vec![button(dragged, false)]);
        expect(draw(800.0, 2, vec![]), 480.0);
        expect(draw(1200.0, 2, vec![]), 720.0);
        expect(draw(350.0, 2, vec![]), 175.0);
        expect(draw(350.0, 2, vec![]), 175.0);
        expect(draw(1200.0, 2, vec![]), 720.0);
        expect(draw(1200.0, 3, vec![]), 600.0);
    }
}
