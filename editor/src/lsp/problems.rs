//! 下部パネルの「問題」タブ(担当: lsp エージェント)。
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{
    self, Color32, FontId, Pos2, Rect, Sense, Shape, Stroke, TextEdit, pos2, vec2,
};

use super::{Diagnostic, LanguageService, Severity};
use crate::commands::AppAction;
use crate::theme::Theme;

const ROW: f32 = 22.0;

pub fn severity_color(severity: Severity, theme: &Theme) -> Color32 {
    match severity {
        Severity::Error => theme.error,
        Severity::Warning => theme.warning,
        Severity::Info => theme.info,
        Severity::Hint => theme.text_dim,
    }
}

/// 重大度の印。エラーは丸に×、警告は三角に!、情報は丸に i。
pub fn severity_icon(painter: &egui::Painter, center: Pos2, severity: Severity, theme: &Theme) {
    let color = severity_color(severity, theme);
    let ink = Stroke::new(1.4, theme.panel_bg);
    let at = |dx: f32, dy: f32| center + vec2(dx, dy);
    match severity {
        Severity::Error => {
            painter.circle_filled(center, 6.5, color);
            painter.line_segment([at(-2.4, -2.4), at(2.4, 2.4)], ink);
            painter.line_segment([at(-2.4, 2.4), at(2.4, -2.4)], ink);
        }
        Severity::Warning => {
            let points = vec![at(0.0, -6.5), at(7.0, 5.8), at(-7.0, 5.8)];
            painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
            painter.line_segment([at(0.0, -2.0), at(0.0, 1.8)], ink);
            painter.circle_filled(at(0.0, 3.9), 0.9, ink.color);
        }
        Severity::Info => {
            painter.circle_filled(center, 6.5, color);
            painter.line_segment([at(0.0, -0.8), at(0.0, 3.4)], ink);
            painter.circle_filled(at(0.0, -3.2), 1.0, ink.color);
        }
        Severity::Hint => {
            for dx in [-4.0, 0.0, 4.0] {
                painter.circle_filled(at(dx, 2.0), 1.2, color);
            }
        }
    }
}

#[derive(Clone, Default)]
struct PanelState {
    hide_errors: bool,
    hide_warnings: bool,
    hide_infos: bool,
    query: String,
    /// 折りたたんだファイル。
    collapsed: BTreeSet<String>,
}

impl PanelState {
    fn hidden(&self, severity: Severity) -> bool {
        match severity {
            Severity::Error => self.hide_errors,
            Severity::Warning => self.hide_warnings,
            Severity::Info | Severity::Hint => self.hide_infos,
        }
    }
}

struct File<'a> {
    path: &'a Path,
    shown: String,
    key: String,
    worst: Severity,
    list: Vec<&'a Diagnostic>,
    first_row: usize,
}

#[derive(Debug, PartialEq, Eq)]
enum Row {
    File(usize),
    Item(usize, usize),
}

/// 言語サーバーの診断と、プラグインの指摘を、ファイルごとにまとめる。
fn merged<'a>(
    service: &'a LanguageService,
    plugin: &'a [(PathBuf, Vec<Diagnostic>)],
) -> Vec<(&'a Path, Vec<&'a Diagnostic>)> {
    let mut files: BTreeMap<String, (&Path, Vec<&Diagnostic>)> = BTreeMap::new();
    #[cfg(windows)]
    let mut aliases: BTreeMap<String, Option<&Path>> = BTreeMap::new();
    for (path, list) in service.all_diagnostics() {
        let key = super::path_key(path);
        #[cfg(windows)]
        aliases.entry(key.to_ascii_lowercase()).and_modify(|known| {
            if *known != Some(path) { *known = None; }
        }).or_insert(Some(path));
        files.entry(key).or_insert_with(|| (path, Vec::new())).1.extend(list);
    }
    for (path, list) in plugin {
        let key = super::path_key(path);
        #[cfg(windows)]
        let key = if !files.contains_key(&key) {
            aliases.get(&key.to_ascii_lowercase()).and_then(|known| *known)
                .filter(|known| super::diagnostic_alias(known, path))
                .map_or(key, super::path_key)
        } else { key };
        files.entry(key).or_insert_with(|| (path, Vec::new())).1.extend(list);
    }
    files.into_values().collect()
}

/// 絞り込んだ結果を、エラーのあるファイルから順に並べる。
fn collect<'a>(
    sources: Vec<(&'a Path, Vec<&'a Diagnostic>)>,
    root: Option<&Path>,
    state: &PanelState,
) -> Vec<File<'a>> {
    let query = state.query.trim().to_lowercase();
    let mut files: Vec<File> = sources
        .into_iter()
        .filter_map(|(path, mut list)| {
            let shown = root.and_then(|r| path.strip_prefix(r).ok()).unwrap_or(path);
            let shown = shown.to_string_lossy().into_owned();
            let name_matches = query.is_empty() || shown.to_lowercase().contains(&query);
            if !name_matches || state.hide_errors || state.hide_warnings || state.hide_infos {
                list.retain(|d| {
                    !state.hidden(d.severity)
                        && (name_matches
                            || d.message.to_lowercase().contains(&query)
                            || d.code.to_lowercase().contains(&query)
                            || d.source.to_lowercase().contains(&query))
                });
            }
            let worst = list.iter().map(|d| d.severity).min()?;
            Some(File { path, shown, key: super::path_key(path), worst, list, first_row: 0 })
        })
        .collect();
    files.sort_by(|a, b| (a.worst, &a.shown).cmp(&(b.worst, &b.shown)));
    files
}

// Index only file headers, not every diagnostic. The scroll area asks for one
// contiguous range; find its first file once, then step through the visible rows.
fn index_rows(files: &mut [File<'_>], collapsed: &BTreeSet<String>) -> usize {
    crate::ui::grouped_rows::index_rows(files, |file, row| {
        file.first_row = row;
        if collapsed.contains(&file.key) { 0 } else { file.list.len() }
    })
}

fn visible_rows(files: &[File<'_>], range: std::ops::Range<usize>) -> impl Iterator<Item = Row> {
    crate::ui::grouped_rows::visible_rows(files, range, |file| file.first_row)
        .map(|(file, item)| match item {
            Some(item) => Row::Item(file, item),
            None => Row::File(file),
        })
}

fn one_line(job: &mut LayoutJob, width: f32) {
    job.wrap.max_width = width.max(20.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
}

fn format(color: Color32, size: f32) -> TextFormat {
    TextFormat { font_id: FontId::proportional(size), color, ..Default::default() }
}

/// 件数付きの表示切り替え。
fn toggle(ui: &mut egui::Ui, theme: &Theme, severity: Severity, count: usize, hidden: &mut bool, tip: &str) {
    let font = FontId::proportional(12.0);
    let color = if *hidden { theme.text_dim } else { theme.text };
    let text = ui.painter().layout_no_wrap(count.to_string(), font, color);
    let (rect, response) = ui.allocate_exact_size(vec2(30.0 + text.size().x, 20.0), Sense::click());
    if response.hovered() || !*hidden {
        let fill = if response.hovered() { theme.hover } else { theme.widget_bg };
        ui.painter().rect_filled(rect, 4.0, fill);
    }
    let icon = pos2(rect.left() + 12.0, rect.center().y);
    severity_icon(ui.painter(), icon, severity, theme);
    if *hidden {
        let slash = [icon + vec2(-7.0, 7.0), icon + vec2(7.0, -7.0)];
        ui.painter().line_segment(slash, Stroke::new(1.5, theme.text_dim));
    }
    ui.painter().galley(pos2(rect.left() + 23.0, rect.center().y - text.size().y / 2.0), text, color);
    if response.on_hover_text(tip).clicked() {
        *hidden = !*hidden;
    }
}

/// `root` は開いているフォルダー(パスを短く見せる)。行を選んだら `OpenFileAt` を返す。
pub fn problems_ui(
    ui: &mut egui::Ui,
    theme: &Theme,
    service: &LanguageService,
    plugin: &[(PathBuf, Vec<Diagnostic>)],
    root: Option<&Path>,
) -> Vec<AppAction> {
    let mut actions = Vec::new();
    let id = egui::Id::unique("rustcode-problems");
    let mut state: PanelState = ui.data(|d| d.get_temp(id)).unwrap_or_default();

    let mut totals = [0usize; 3];
    let sources = merged(service, plugin);
    for diagnostic in sources.iter().flat_map(|(_, list)| list.iter().copied()) {
        totals[match diagnostic.severity {
            Severity::Error => 0,
            Severity::Warning => 1,
            Severity::Info | Severity::Hint => 2,
        }] += 1;
    }
    ui.horizontal_wrapped(|ui| {
        toggle(ui, theme, Severity::Error, totals[0], &mut state.hide_errors, &crate::i18n::t("Toggle errors"));
        toggle(ui, theme, Severity::Warning, totals[1], &mut state.hide_warnings, &crate::i18n::t("Toggle warnings"));
        toggle(ui, theme, Severity::Info, totals[2], &mut state.hide_infos, &crate::i18n::t("Toggle information"));
        if ui.available_width() < 108.0 {
            ui.end_row();
        } else {
            ui.add_space(8.0);
        }
        ui.add(
            TextEdit::singleline(&mut state.query)
                .hint_text(crate::i18n::t("Filter (message, code, file name)"))
                // 入力欄は左右の余白の分だけ外に広がる。
                .desired_width((ui.available_width() - 8.0).clamp(0.0, 260.0)),
        );
        if let Some(status) = service.status() {
            ui.add_space(8.0);
            ui.label(egui::RichText::new(status).color(theme.text_dim).size(12.0));
        }
    });
    ui.add_space(2.0);

    let mut files = collect(sources, root, &state);
    let row_count = index_rows(&mut files, &state.collapsed);
    if row_count == 0 {
        let message = if totals.iter().sum::<usize>() == 0 {
            crate::i18n::t("No problems have been detected.")
        } else {
            crate::i18n::t("No problems match the filter.")
        };
        ui.add_space(6.0);
        ui.label(egui::RichText::new(message).color(theme.text_dim));
    }

    let mut toggled = None;
    ui.spacing_mut().item_spacing.y = 0.0;
    egui::ScrollArea::vertical().id_salt("problems-rows").min_scrolled_height(0.0).auto_shrink(false).show_rows(
        ui,
        ROW,
        row_count,
        |ui, visible| {
            for row in visible_rows(&files, visible) {
                let width = ui.available_width();
                let (rect, response) = ui.allocate_exact_size(vec2(width, ROW), Sense::click());
                if response.hovered() {
                    ui.painter().rect_filled(rect, 0.0, theme.hover);
                }
                let painter = ui.painter_at(rect.intersect(ui.clip_rect()));
                match row {
                    Row::File(i) => {
                        let file = &files[i];
                        let open = !state.collapsed.contains(&file.key);
                        file_row(&painter, theme, rect, file, open);
                        if response.clicked() {
                            toggled = Some(file.key.clone());
                        }
                    }
                    Row::Item(i, j) => {
                        let file = &files[i];
                        let diagnostic = file.list[j];
                        item_row(&painter, theme, rect, diagnostic);
                        let start = diagnostic.span.start;
                        if response.clicked() {
                            // The merged UI may contain both LSP and plugin diagnostics for
                            // the same file. Preserve origin, not the untrusted source label.
                            let plugin_path = plugin.iter().find_map(|(path, list)| {
                                list.iter().any(|d| std::ptr::eq(d, diagnostic)).then_some(path)
                            });
                            actions.push(match plugin_path {
                                Some(path) => AppAction::OpenPluginDiagnosticAt {
                                    path: path.clone(), line: start.line, col: start.col,
                                },
                                None => AppAction::OpenFileAt {
                                    path: file.path.to_path_buf(), line: start.line, col: start.col,
                                },
                            });
                        }
                        response.context_menu(|ui| {
                            if ui.button(crate::i18n::t("Copy Message")).clicked() {
                                ui.ctx().copy_text(diagnostic.message.clone());
                                ui.close();
                            }
                        });
                        response.on_hover_text(&diagnostic.message);
                    }
                }
            }
        },
    );
    if let Some(name) = toggled
        && !state.collapsed.remove(&name)
    {
        state.collapsed.insert(name);
    }
    ui.data_mut(|d| d.insert_temp(id, state));
    actions
}

fn file_row(painter: &egui::Painter, theme: &Theme, rect: Rect, file: &File, open: bool) {
    let y = rect.center().y;
    let arrow = pos2(rect.left() + 9.0, y);
    let stroke = Stroke::new(1.3, theme.text_dim);
    let points = if open {
        vec![arrow + vec2(-4.0, -2.0), arrow + vec2(0.0, 2.0), arrow + vec2(4.0, -2.0)]
    } else {
        vec![arrow + vec2(-2.0, -4.0), arrow + vec2(2.0, 0.0), arrow + vec2(-2.0, 4.0)]
    };
    painter.add(Shape::line(points, stroke));
    let (directory, name) = match file.shown.rfind(['\\', '/']) {
        Some(at) => (&file.shown[..at], &file.shown[at + 1..]),
        None => ("", file.shown.as_str()),
    };
    // ファイルの絵と、その一番重い指摘の印。
    crate::explorer::icons::file(painter, pos2(rect.left() + 27.0, y), name);
    let mark = pos2(rect.left() + 34.5, y + 5.5);
    painter.circle_filled(mark, 4.2, theme.panel_bg);
    painter.circle_filled(mark, 3.0, severity_color(file.worst, theme));
    let mut job = LayoutJob::default();
    job.append(name, 0.0, format(theme.text, 13.0));
    job.append(directory, 8.0, format(theme.text_dim, 12.0));
    one_line(&mut job, rect.width() - 90.0);
    let galley = painter.layout_job(job);
    let left = rect.left() + 43.0;
    let end = left + galley.size().x;
    painter.galley(pos2(left, y - galley.size().y / 2.0), galley, theme.text);

    let count = painter.layout_no_wrap(file.list.len().to_string(), FontId::proportional(11.0), theme.badge_fg);
    let size = vec2((count.size().x + 10.0).max(24.0), 15.0);
    let badge = Rect::from_min_size(pos2(end + 8.0, y - size.y / 2.0), size);
    painter.rect_filled(badge, 7.5, theme.badge_bg);
    painter.galley(badge.center() - count.size() / 2.0, count, theme.badge_fg);
}

fn item_row(painter: &egui::Painter, theme: &Theme, rect: Rect, diagnostic: &Diagnostic) {
    let y = rect.center().y;
    severity_icon(painter, pos2(rect.left() + 42.0, y), diagnostic.severity, theme);
    let mut job = LayoutJob::default();
    let message = diagnostic.message.lines().next().unwrap_or("");
    job.append(message, 0.0, format(theme.text, 13.0));
    let origin = match (diagnostic.source.as_str(), diagnostic.code.as_str()) {
        (source, "") => source.to_owned(),
        (source, code) => format!("{source}({code})"),
    };
    job.append(&origin, 10.0, format(theme.text_dim, 12.0));
    let start = diagnostic.span.start;
    let at = crate::i18n::tf("[Ln {line}, Col {col}]", &[("line", &start.line), ("col", &start.col)]);
    job.append(&at, 10.0, format(theme.text_dim, 12.0));
    one_line(&mut job, rect.width() - 64.0);
    let galley = painter.layout_job(job);
    painter.galley(pos2(rect.left() + 56.0, y - galley.size().y / 2.0), galley, theme.text);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filtering_keeps_diagnostic_order_and_sorts_files_by_visible_severity() {
        let make = |severity, message: &str, code: &str| Diagnostic {
            severity, message: message.into(), code: code.into(), source: "Rust".into(),
            span: Default::default(), unnecessary: false,
        };
        let warning = make(Severity::Warning, "w", "C123");
        let error = make(Severity::Error, "データ", "E");
        let info = make(Severity::Info, "i", "");
        let paths = [Path::new("b.rs"), Path::new("a.rs")];
        let sources = || vec![(paths[0], vec![&warning, &error]), (paths[1], vec![&info])];
        let mut state = PanelState::default();
        let files = collect(sources(), None, &state);
        assert_eq!(files.iter().map(|f| f.shown.as_str()).collect::<Vec<_>>(), ["b.rs", "a.rs"]);
        assert_eq!(files[0].list, [&warning, &error]);
        let mut files = files;
        assert_eq!(index_rows(&mut files, &state.collapsed), 5);
        assert_eq!(visible_rows(&files, 2..5).collect::<Vec<_>>(), [Row::Item(0, 1), Row::File(1), Row::Item(1, 0)]);
        assert_eq!(index_rows(&mut files, &BTreeSet::from(["b.rs".into()])), 3);
        assert_eq!(visible_rows(&files, 0..3).collect::<Vec<_>>(), [Row::File(0), Row::File(1), Row::Item(1, 0)]);
        assert_eq!(visible_rows(&files, 1..2).next(), Some(Row::File(1)));
        assert_eq!(visible_rows(&[], 0..0).next(), None);
        state.hide_errors = true;
        for query in ["   ", "B.RS", "c123", " RUST "] {
            state.query = query.into();
            let files = collect(sources(), None, &state);
            assert_eq!(files[0].list, [&warning]);
            assert_eq!(files[0].worst, Severity::Warning);
            assert_eq!(files.len(), if matches!(query, "B.RS" | "c123") { 1 } else { 2 });
        }
        state.query = "データ".into();
        assert!(collect(sources(), None, &state).is_empty());
    }
}
