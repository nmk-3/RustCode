//! タブの下のパンくずリスト。フォルダーを押すとツリーで選び、ファイルを押すと移動の一覧を出す。
use std::path::{Path, PathBuf};

use eframe::egui::{self, Align2, CursorIcon, FontId, Frame, Id, Panel, Sense, pos2, vec2};

use super::View;
use super::icons::{self, Icon};
use crate::app::App;
use crate::explorer::icons as file_icons;

const HEIGHT: f32 = 24.0;

/// クリックされたパンくずだけパスに直す。元の Path の成分を順に使い、表示名から復元しない。
fn crumb_path(base: Option<&Path>, shown: &Path, index: usize) -> PathBuf {
    let mut at = base.map_or_else(PathBuf::new, Path::to_path_buf);
    for part in shown.components().take(index + 1) {
        at.push(part);
    }
    at
}

fn crumb_parts(shown: &Path) -> Vec<(usize, std::borrow::Cow<'_, str>)> {
    shown.components().enumerate()
        .filter(|(_, component)| !matches!(component, std::path::Component::RootDir))
        .map(|(index, component)| (index, component.as_os_str().to_string_lossy())).collect()
}

impl App {
    pub(super) fn breadcrumbs(&mut self, ui: &mut egui::Ui, g: usize) {
        if !self.settings.breadcrumbs {
            return;
        }
        let group = &self.groups[g];
        let Some(doc) = group.active_tab().and_then(|t| t.content.doc_id()) else { return };
        let Some(path) = self.index_of(doc).and_then(|i| self.docs[i].path.as_deref()) else { return };
        let salt = group.salt;
        let root = self.explorer.root();
        let relative = root.and_then(|r| crate::paths::explorer_relative(path, r));
        let base = root.filter(|_| relative.is_some());
        let shown = relative.unwrap_or(path);

        let parts = crumb_parts(shown);

        let mut clicked = None;
        let theme = &self.theme;
        Panel::top(("breadcrumbs", salt))
            .exact_size(HEIGHT)
            .show_separator_line(false)
            .frame(Frame::new().fill(theme.editor_bg))
            .show(ui, |ui| {
                let bar = ui.max_rect();
                ui.shrink_clip_rect(bar);
                let font = FontId::proportional(12.5);
                let widths: Vec<f32> = parts
                    .iter()
                    .map(|(_, name)| {
                        ui.painter().layout_no_wrap(name.as_ref().to_owned(), font.clone(), theme.text_dim).size().x
                    })
                    .collect();
                // 入りきらないときは、前の階層から省く。
                let step = |w: f32| w + 24.0;
                let mut skip = 0;
                let mut total: f32 = widths.iter().map(|&w| step(w)).sum::<f32>() + 40.0;
                while total > bar.width() && skip + 1 < parts.len() {
                    total -= step(widths[skip]);
                    skip += 1;
                }
                let y = bar.center().y;
                let mut x = bar.left() + 12.0;
                if skip > 0 {
                    ui.painter().text(pos2(x, y), Align2::LEFT_CENTER, "…", font.clone(), theme.text_dim);
                    x += 14.0;
                }
                for (i, (component_index, name)) in parts.iter().enumerate().skip(skip) {
                    let name = name.as_ref();
                    let last = i + 1 == parts.len();
                    let icon = if last { 20.0 } else { 0.0 };
                    let width = (widths[i] + icon + 6.0).min(bar.right() - x - 4.0);
                    if width <= 0.0 {
                        break;
                    }
                    let rect = egui::Rect::from_min_size(pos2(x, bar.top() + 2.0), vec2(width, HEIGHT - 4.0));
                    let actionable = last || base.is_some();
                    let sense = if actionable { Sense::click() } else { Sense::hover() };
                    let response = ui.interact(rect, Id::unique(("crumb", salt, i)), sense);
                    let hover = super::widgets::ease(ui.ctx(), response.id.with("hover"), actionable && response.hovered());
                    if hover > 0.0 {
                        ui.painter().rect_filled(rect, 6.0, theme.hover.gamma_multiply(hover));
                    }
                    let rest = if last { theme.text } else { theme.text_dim };
                    let color = super::widgets::blend(rest, theme.text, hover);
                    if last {
                        file_icons::file(ui.painter(), pos2(x + 10.0, y), name);
                    }
                    let label = super::widgets::fit(ui.painter(), name, font.clone(), color, rect.width() - icon - 6.0);
                    let response = if label.elided { response.on_hover_text(name) } else { response };
                    ui.painter().galley(pos2(x + 3.0 + icon, y - label.size().y / 2.0), label, color);
                    x = rect.right() + 2.0;
                    if !last {
                        icons::paint(ui.painter(), Icon::ChevronRight, pos2(x + 6.0, y), theme.text_dim, 0.7);
                        x += 14.0;
                    }
                    if actionable && response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        clicked = Some((*component_index, last));
                    }
                }
            });

        match clicked {
            Some((_, true)) => {
                let ctx = ui.ctx().clone();
                self.run_command("workbench.quickOpen", Some(&ctx));
            }
            Some((index, false)) => {
                let folder = crumb_path(base, shown, index);
                if self.explorer.root().is_some_and(|r| folder.starts_with(r)) {
                    self.sidebar = Some(View::Explorer);
                    let active = self.active_file_doc().and_then(|i| self.docs[i].path.clone());
                    self.explorer.reveal_while_editing(&folder, true, active.as_deref());
                }
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audit_absolute_crumbs_omit_root_separator() {
        #[cfg(windows)]
        let absolute = Path::new(r"C:\Users\日本語\file.rs");
        #[cfg(not(windows))]
        let absolute = Path::new("/Users/日本語/file.rs");
        let parts = crumb_parts(absolute);
        assert!(!parts.iter().any(|(_, name)| name == "/" || name == "\\"), "{parts:?}");
        let (index, name) = parts.last().unwrap();
        assert_eq!(name, "file.rs");
        assert_eq!(crumb_path(None, absolute, *index), absolute);
    }

    #[test]
    fn clicked_crumb_uses_original_path_components() {
        let root = Path::new("workspace");
        let shown = Path::new("日本語/深い/file.rs");
        assert_eq!(crumb_path(Some(root), shown, 0), root.join("日本語"));
        assert_eq!(crumb_path(Some(root), shown, 1), root.join("日本語/深い"));
        assert_eq!(crumb_path(Some(root), shown, 2), root.join(shown));
        #[cfg(windows)]
        let absolute = Path::new(r"\\server\share\日本語\file.rs");
        #[cfg(not(windows))]
        let absolute = Path::new("/日本語/file.rs");
        let mut expected = PathBuf::new();
        for (i, component) in absolute.components().enumerate() {
            expected.push(component);
            assert_eq!(crumb_path(None, absolute, i), expected);
        }
    }
}
