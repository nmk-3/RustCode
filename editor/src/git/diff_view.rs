//! 差分タブ: 左右に並べる表示と、1 列の表示。読み込みと色付けは別スレッドで行う。
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use eframe::egui::text::{LayoutJob, TextFormat, TextWrapping};
use eframe::egui::{
    self, Align2, Color32, FontId, Rect, RichText, Sense, Stroke, pos2, vec2,
};
use syntect::easy::HighlightLines;

use super::icons::{self, BUTTON_SIZE, Icon};
use super::lines::{self, Hunk};
use super::status::Entry;
use super::{FileStatus, GitAction, GitState, Repo, entry_of, exec};
use crate::commands::AppAction;
use crate::i18n::{mark, t, t_dyn, tf};
use crate::theme::Theme;

/// これより大きいファイルは表示しない。
const MAX_DIFF_BYTES: usize = 4 * 1024 * 1024;
/// Bound the combined per-line allocations independently of the byte limit.
const MAX_DIFF_LINES: usize = 200_000;
/// これより大きいファイルと長い行は、色分けしない。
const MAX_HIGHLIGHT_BYTES: usize = 512 * 1024;
const MAX_HIGHLIGHT_LINE: usize = 2000;
/// 1 行のうち表示する文字数。
const MAX_SHOWN_CHARS: usize = 1500;
/// 変更の前後に残す行数。
const CONTEXT: usize = 3;

/// 何と何を比べるか。
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Source {
    /// ステージ ↔ 作業ツリー。
    Work,
    /// 最後のコミット ↔ ステージ。
    Staged,
    /// 親 ↔ このコミット。`orig` は名前を変える前の名前。
    Commit { id: String, orig: Option<String> },
}

/// エディターの分割で複製されるので `Clone`。読み込んだ内容は共有する。
#[derive(Clone)]
pub struct DiffView {
    path: PathBuf,
    source: Source,
    slot: Arc<Mutex<Slot>>,
    /// None なら幅で決める。
    inline: Option<bool>,
    /// 開いた「省略した行」(旧側の行番号)。
    expanded: BTreeSet<usize>,
    h_scroll: f32,
    /// 「前後の変更へ」で選んでいる区間。
    current: usize,
    /// 次の描画で見える位置まで送る区間。
    jump: Option<usize>,
    /// 一度読み込んで、最初の変更へ送ったか。
    shown: bool,
    rows: Option<Rows>,
}

/// 並べた行。内容・表示の仕方・開いた場所が同じ間は使い回す。
#[derive(Clone)]
struct Rows {
    data: Arc<Data>,
    inline: bool,
    opened: usize,
    rows: Arc<[Row]>,
}

/// 読み直しが必要かを決めるもの: (状態の版, 色の名前, 暗い配色か, 文字の色)。
type Wanted = (u64, String, bool, Color32);

#[derive(Default)]
struct Slot {
    asked: Option<Wanted>,
    loading: bool,
    data: Option<Arc<Data>>,
}

#[derive(Default)]
struct Line {
    text: String,
    /// (バイト数, 色)。空なら色分けしない。
    spans: Vec<(u32, Color32)>,
    /// 行の中で変わった部分。
    emphasis: Vec<Range<usize>>,
}

#[derive(Default)]
struct Data {
    old: Vec<Line>,
    new: Vec<Line>,
    hunks: Vec<Hunk>,
    added: usize,
    removed: usize,
    note: Option<&'static str>,
    problem: Option<String>,
    /// 1 か所ずつステージできる。
    can_apply: bool,
    /// 作業ツリーにファイルがある。
    exists: bool,
    /// 一番長い行の幅(半角の文字数)。
    columns: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Row {
    Lines {
        old: Option<usize>,
        new: Option<usize>,
        /// 変更の区間の番号と、その最初の行かどうか。
        hunk: Option<(usize, bool)>,
    },
    /// 省略した、変わっていない行。
    Fold { start: usize, count: usize },
}

impl DiffView {
    pub(super) fn new(path: PathBuf, source: Source) -> Self {
        Self {
            path,
            source,
            slot: Arc::default(),
            inline: None,
            expanded: BTreeSet::new(),
            h_scroll: 0.0,
            current: 0,
            jump: None,
            shown: false,
            rows: None,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn source(&self) -> &Source {
        &self.source
    }

    /// タブの見出し。
    pub fn title(&self) -> String {
        let name = self.path.file_name().unwrap_or(self.path.as_os_str()).to_string_lossy().into_owned();
        let side = match &self.source {
            Source::Work => t("Working Tree"),
            Source::Staged => t("Staged"),
            Source::Commit { id, .. } => Cow::Borrowed(id.get(..7).unwrap_or(id)),
        };
        format!("{name} ({side})")
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, theme: &Theme, git: &GitState, font_size: f32) -> Vec<AppAction> {
        let message = |ui: &mut egui::Ui, text: &str| {
            ui.centered_and_justified(|ui| ui.label(RichText::new(text).color(theme.text_dim)));
        };
        let snapshot = match &git.repo {
            Repo::Ready(snapshot) => snapshot,
            Repo::Loading if git.root.is_some() => {
                message(ui, &t("Loading…"));
                return Vec::new();
            }
            _ => {
                message(ui, &t("No Git repository is open."));
                return Vec::new();
            }
        };
        let Some(rel) = snapshot.relative(&self.path) else {
            message(ui, &t("This file is outside the open repository."));
            return Vec::new();
        };
        // コミットの中身は変わらず、今の状態にも左右されない。
        let committed = matches!(self.source, Source::Commit { .. });
        let entry = if committed { None } else { entry_of(snapshot, &rel).cloned() };
        let epoch = if committed { 0 } else { git.epoch };
        let rel = entry.as_ref().map_or(rel, |e| e.rel.clone());
        self.request(ui.ctx(), theme, epoch, snapshot.top.clone(), rel.clone(), entry.clone());
        let data = self.slot.lock().unwrap_or_else(PoisonError::into_inner).data.clone();
        let Some(data) = data else {
            message(ui, &t("Loading diff…"));
            return Vec::new();
        };
        if !self.shown {
            self.shown = true;
            self.jump = (!data.hunks.is_empty()).then_some(0);
        }

        // 読み直して変更の数が減ることがある。
        self.current = self.current.min(data.hunks.len().saturating_sub(1));
        let mut actions = Vec::new();
        let inline = self.inline.unwrap_or(ui.available_width() < 640.0);
        self.toolbar(ui, theme, &rel, entry.as_ref(), &data, inline, &mut actions);
        let y = ui.cursor().top();
        ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, theme.border));
        ui.add_space(1.0);
        if let Some(problem) = &data.problem {
            message(ui, problem);
            return actions;
        }
        if let Some(note) = data.note {
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                ui.label(RichText::new(t_dyn(note)).color(theme.text_dim));
            });
        }
        self.body(ui, theme, &data, inline, font_size, &mut actions);
        actions
    }

    /// 古ければ別スレッドで読み直す。読み終わるまでは前の内容を出す。
    fn request(
        &mut self,
        ctx: &egui::Context,
        theme: &Theme,
        epoch: u64,
        top: PathBuf,
        rel: String,
        entry: Option<Entry>,
    ) {
        let wanted: Wanted = (epoch, theme.syntax_key().to_owned(), theme.dark, theme.text);
        let mut slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
        if slot.loading || slot.asked.as_ref() == Some(&wanted) {
            return;
        }
        slot.asked = Some(wanted.clone());
        slot.loading = true;
        drop(slot);
        let (slot, ctx, source) = (self.slot.clone(), ctx.clone(), self.source.clone());
        std::thread::spawn(move || {
            let data = load(&top, &rel, entry.as_ref(), &source, &wanted);
            let mut slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
            slot.data = Some(Arc::new(data));
            slot.loading = false;
            ctx.request_repaint();
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn toolbar(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        rel: &str,
        entry: Option<&Entry>,
        data: &Data,
        inline: bool,
        actions: &mut Vec<AppAction>,
    ) {
        let count = data.hunks.len();
        let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
        let sides = match self.source {
            Source::Work => t("Staged ↔ Working Tree"),
            Source::Staged => t("Last Commit ↔ Staged"),
            Source::Commit { .. } => t("Parent Commit ↔ This Commit"),
        };
        let text = format!("{rel}  ·  {sides}");
        let added = format!("+{}", data.added);
        let removed = format!("−{}", data.removed);

        // Draw the actual controls first. Their count depends on the source and
        // file status, and the change counter can grow to several digits.
        let mut right = ui.new_child(egui::UiBuilder::new().id_salt("diff-toolbar-right").max_rect(bar)
            .layout(egui::Layout::right_to_left(egui::Align::Center)));
        right.set_clip_rect(bar.intersect(ui.clip_rect()));
        right.spacing_mut().item_spacing.x = 2.0;
        right.add_space(6.0);
        let paths = vec![self.path.clone()];
        if self.source == Source::Staged {
            if entry.is_some_and(|e| e.index.is_some())
                && icons::button(&mut right, theme, Icon::Minus, &t("Unstage File")).clicked()
            {
                actions.push(AppAction::Git(GitAction::Unstage(paths)));
            }
        } else if entry.is_some_and(|e| e.work.is_some()) {
            if icons::button(&mut right, theme, Icon::Plus, &t("Stage File")).clicked() {
                actions.push(AppAction::Git(GitAction::Stage(paths.clone())));
            }
            if entry.is_some_and(|e| !e.submodule && e.work != Some(FileStatus::Conflicted))
                && icons::button(&mut right, theme, Icon::Discard, &t("Discard File Changes")).clicked()
            {
                actions.push(AppAction::Git(GitAction::Discard(paths)));
            }
        }
        if data.exists && icons::button(&mut right, theme, Icon::OpenFile, &t("Open File")).clicked() {
            actions.push(AppAction::OpenFile(self.path.clone()));
        }
        right.separator();
        let (icon, tip) = if inline {
            (Icon::SideBySide, t("View Side by Side"))
        } else {
            (Icon::Inline, t("View Inline"))
        };
        let layout_button = icons::button(&mut right, theme, icon, &tip);
        if layout_button.clicked() {
            self.inline = Some(!inline);
            self.jump = (count > 0).then_some(self.current.min(count.saturating_sub(1)));
        }
        right.add_enabled_ui(count > 0, |ui| {
            if icons::button(ui, theme, Icon::Down, &t("Next Change")).clicked() {
                self.current = (self.current + 1) % count.max(1);
                self.jump = Some(self.current);
            }
            if icons::button(ui, theme, Icon::Up, &t("Previous Change")).clicked() {
                self.current = (self.current + count.max(1) - 1) % count.max(1);
                self.jump = Some(self.current);
            }
        });
        let position = (count > 0).then(|| format!("{}/{count}", self.current.min(count - 1) + 1));
        let summary = format!("{text}\n{added}  {removed} {}", position.as_deref().unwrap_or(""));
        if let Some(position) = &position {
            let font = egui::TextStyle::Small.resolve(right.style());
            let width = right.painter().layout_no_wrap(position.clone(), font, theme.text_dim).size().x;
            if right.available_width() >= width + 4.0 {
                right.label(RichText::new(position).small().color(theme.text_dim));
            }
        }

        // Bound the left label to the real leftover width, not a guessed 210px.
        // All information remains available from the toolbar even in a split.
        let left_edge = bar.left() + 10.0;
        let right_edge = right.min_rect().left() - 4.0;
        drop(right);
        let labelled = right_edge - left_edge >= 12.0;
        if labelled {
            let rect = Rect::from_min_max(pos2(left_edge, bar.top()), pos2(right_edge, bar.bottom()));
            let mut left = ui.new_child(egui::UiBuilder::new().id_salt("diff-toolbar-left").max_rect(rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)));
            left.set_clip_rect(rect.intersect(ui.clip_rect()));
            left.spacing_mut().item_spacing.x = 4.0;
            if left.available_width() >= 36.0 {
                let (icon, _) = left.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                let name = self.path.file_name().unwrap_or_default().to_string_lossy();
                crate::ui::filetype::paint_file(left.painter(), icon.center(), 16.0, &name);
            }
            let font = egui::TextStyle::Body.resolve(left.style());
            let style = |color| TextFormat { font_id: font.clone(), color, ..Default::default() };
            let mut info = LayoutJob::default();
            info.append(&added, 0.0, style(theme.git_added));
            info.append(&removed, 4.0, style(theme.git_deleted));
            info.append(&text, 4.0, style(theme.text_dim));
            left.add(egui::Label::new(info).truncate().show_tooltip_when_elided(false)).on_hover_text(&summary);
        }
        // The layout toggle also offers the complete information if no label fits.
        if !labelled {
            layout_button.on_hover_text(summary);
        }
    }

    fn body(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        data: &Arc<Data>,
        inline: bool,
        font_size: f32,
        actions: &mut Vec<AppAction>,
    ) {
        let rows = self.rows(data, inline);
        let font = FontId::monospace(font_size);
        let char_width = ui.fonts_mut(|f| f.glyph_width(&font, '0')).max(1.0);
        let height = (font_size * 1.5).round();
        let digits = data.old.len().max(data.new.len()).max(1).to_string().len().max(3);
        let number = digits as f32 * char_width + 8.0;
        let gutter = if inline { number * 2.0 + 20.0 } else { number + 20.0 };
        let width = ui.available_width();
        let text_width = (if inline { width } else { width / 2.0 } - gutter - 8.0).max(20.0);
        let longest = data.columns.min(MAX_SHOWN_CHARS * 2) as f32 * char_width;
        let overflow = (longest - text_width + 40.0).max(0.0);
        if ui.rect_contains_pointer(ui.available_rect_before_wrap()) {
            self.h_scroll -= ui.input(|i| i.smooth_scroll_delta().x);
        }
        self.h_scroll = self.h_scroll.clamp(0.0, overflow);

        let bar = if overflow > 0.0 { 10.0 } else { 0.0 };
        let view_height = (ui.available_height() - bar).max(height);
        let mut area = egui::ScrollArea::vertical()
            .id_salt(("git-diff", &self.path, &self.source))
            .max_height(view_height)
            .auto_shrink(false);
        if let Some(hunk) = self.jump.take()
            && let Some(row) = rows.iter().position(|r| matches!(r, Row::Lines { hunk: Some((h, _)), .. } if *h == hunk))
        {
            self.current = hunk;
            area = area.vertical_scroll_offset(row.saturating_sub(CONTEXT) as f32 * height);
        }
        let layout = Layout { height, number, gutter, font, scroll: self.h_scroll };
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            area.show_rows(ui, height, rows.len(), |ui, visible| {
                for row in &rows[visible] {
                    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
                    match *row {
                        Row::Fold { start, count } => {
                            if fold_row(ui, theme, rect, &response, count) {
                                self.expanded.insert(start);
                            }
                        }
                        Row::Lines { old, new, hunk } => {
                            self.line_row(ui, theme, data, &layout, inline, rect, &response, old, new, hunk, actions);
                        }
                    }
                }
            });
        });
        if overflow > 0.0 {
            self.horizontal_bar(ui, theme, overflow, text_width);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn line_row(
        &self,
        ui: &mut egui::Ui,
        theme: &Theme,
        data: &Data,
        layout: &Layout,
        inline: bool,
        rect: Rect,
        response: &egui::Response,
        old: Option<usize>,
        new: Option<usize>,
        hunk: Option<(usize, bool)>,
        actions: &mut Vec<AppAction>,
    ) {
        let changed = hunk.is_some();
        let old_line = old.and_then(|i| data.old.get(i).map(|l| (i, l)));
        let new_line = new.and_then(|i| data.new.get(i).map(|l| (i, l)));
        if inline {
            let (side, line) = match (old_line, new_line) {
                (Some((_, l)), None) => (changed.then_some(false), Some(l)),
                (_, Some((_, l))) => (changed.then_some(true), Some(l)),
                _ => (None, None),
            };
            paint_half(ui, theme, layout, rect, line, side, &[old, new]);
        } else {
            let middle = rect.center().x.round();
            let left = Rect::from_min_max(rect.min, pos2(middle, rect.bottom()));
            let right = Rect::from_min_max(pos2(middle, rect.top()), rect.max);
            paint_half(ui, theme, layout, left, old_line.map(|(_, l)| l), changed.then_some(false), &[old]);
            paint_half(ui, theme, layout, right, new_line.map(|(_, l)| l), changed.then_some(true), &[new]);
            ui.painter().vline(middle, rect.y_range(), Stroke::new(1.0, theme.border));
        }

        let Some(found) = hunk.and_then(|(h, _)| data.hunks.get(h).map(|x| (h, x))) else {
            if response.double_clicked()
                && let Some((i, _)) = new_line
            {
                actions.push(self.open_at(i));
            }
            return;
        };
        let (index, range) = found;
        let staged = self.source == Source::Staged;
        let apply = || {
            let text = |lines: &[Line], range: &Range<usize>| {
                let seen = lines.get(range.clone()).unwrap_or_default();
                seen.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n")
            };
            AppAction::Git(GitAction::Hunk {
                path: self.path.clone(),
                old: range.old.clone(),
                new: range.new.clone(),
                seen: (text(&data.old, &range.old), text(&data.new, &range.new)),
                stage: !staged,
            })
        };
        let tip = if staged { t("Unstage This Change") } else { t("Stage Only This Change") };
        if index == self.current {
            let bar = Rect::from_min_size(rect.min, vec2(2.0, rect.height()));
            ui.painter().rect_filled(bar, 0.0, theme.accent);
        }
        // 区間の最初の行の右端に、この区間だけを操作するボタン。
        if data.can_apply && hunk.is_some_and(|(_, first)| first) {
            let center = pos2(rect.right() - BUTTON_SIZE / 2.0 - 4.0, rect.center().y);
            let back = Rect::from_center_size(center, vec2(BUTTON_SIZE, rect.height()));
            ui.painter().rect_filled(back, 6.0, theme.popup_bg);
            let icon = if staged { Icon::Minus } else { Icon::Plus };
            let id = ui.scope_id().with(("git-hunk", index));
            if icons::button_at(ui, theme, icon, center, id, &tip).clicked() {
                actions.push(apply());
            }
        }
        let line = new_line.map_or(range.new.start, |(i, _)| i);
        if response.double_clicked() {
            actions.push(self.open_at(line));
        }
        // The popup remembers where the row was right-clicked, even after the mouse
        // moves onto the menu item. Never substitute the opposite half for a blank side.
        let menu = egui::Popup::context_menu(response);
        let menu_id = menu.get_id();
        menu.show(|ui| {
            if data.can_apply && ui.button(tip.as_ref()).clicked() {
                actions.push(apply());
            }
            if ui.button(t("Open This Line in Editor")).clicked() {
                actions.push(self.open_at(line));
            }
            let clicked_left = egui::Popup::position_of_id(ui.ctx(), menu_id)
                .is_some_and(|pos| pos.x < rect.center().x.round());
            let copy = copy_side(inline, clicked_left, old_line, new_line);
            if let Some((_, l)) = copy
                && ui.button(t("Copy Line")).clicked()
            {
                ui.ctx().copy_text(l.text.clone());
            }
        });
    }

    fn rows(&mut self, data: &Arc<Data>, inline: bool) -> Arc<[Row]> {
        let opened = self.expanded.len();
        if let Some(cache) = &self.rows
            && Arc::ptr_eq(&cache.data, data)
            && (cache.inline, cache.opened) == (inline, opened)
        {
            return cache.rows.clone();
        }
        let rows: Arc<[Row]> = build_rows(data, inline, &self.expanded).into();
        self.rows = Some(Rows { data: data.clone(), inline, opened, rows: rows.clone() });
        rows
    }

    fn open_at(&self, line: usize) -> AppAction {
        AppAction::OpenFileAt { path: self.path.clone(), line: line + 1, col: 1 }
    }

    fn horizontal_bar(&mut self, ui: &mut egui::Ui, theme: &Theme, overflow: f32, visible: f32) {
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 10.0), Sense::click_and_drag());
        let thumb = (rect.width() * visible / (visible + overflow)).clamp(30.0_f32.min(rect.width()), rect.width());
        let travel = (rect.width() - thumb).max(1.0);
        if response.dragged() {
            self.h_scroll = (self.h_scroll + response.drag_delta().x * overflow / travel).clamp(0.0, overflow);
        }
        let x = rect.left() + travel * self.h_scroll / overflow;
        let color = theme.text_dim.gamma_multiply(if response.hovered() || response.dragged() { 0.8 } else { 0.45 });
        let bar = Rect::from_min_size(pos2(x, rect.top() + 2.0), vec2(thumb, 6.0));
        ui.painter().rect_filled(bar, 3.0, color);
    }
}

struct Layout {
    height: f32,
    number: f32,
    gutter: f32,
    font: FontId,
    scroll: f32,
}

fn tint(color: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
}

/// 片側の 1 行。`changed` は追加(true)か削除(false)の色を付けるとき。
/// `numbers` は行番号の列(1 列の表示では 2 つ)。
fn paint_half(
    ui: &egui::Ui,
    theme: &Theme,
    layout: &Layout,
    rect: Rect,
    line: Option<&Line>,
    changed: Option<bool>,
    numbers: &[Option<usize>],
) {
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let Some(line) = line else {
        // 相手側にしかない行の場所は、斜線で埋める。
        painter.rect_filled(rect, 0.0, tint(theme.text_dim, 12));
        let stroke = Stroke::new(1.0, tint(theme.text_dim, 45));
        let step = 9.0;
        // 行をまたいで線がつながるように、位置をそろえる。
        let start = rect.left() - rect.height();
        let mut x = start - (start + rect.bottom()).rem_euclid(step);
        while x < rect.right() {
            painter.line_segment([pos2(x, rect.bottom()), pos2(x + rect.height(), rect.top())], stroke);
            x += step;
        }
        return;
    };
    let color = changed.map(|added| if added { theme.git_added } else { theme.git_deleted });
    if let Some(color) = color {
        painter.rect_filled(rect, 0.0, tint(color, 40));
        let gutter = Rect::from_min_size(rect.min, vec2(layout.gutter, rect.height()));
        painter.rect_filled(gutter, 0.0, tint(color, 30));
    }
    let y = rect.center().y;
    let number_font = FontId::monospace(layout.font.size * 0.9);
    for (column, number) in numbers.iter().enumerate() {
        if let Some(number) = number {
            let x = rect.left() + layout.number * (column + 1) as f32 - 2.0;
            let color = if changed.is_some() { theme.line_number_active } else { theme.line_number };
            painter.text(pos2(x, y), Align2::RIGHT_CENTER, number + 1, number_font.clone(), color);
        }
    }
    let sign_x = rect.left() + layout.number * numbers.len() as f32 + 9.0;
    if let Some(added) = changed {
        let sign = if added { "+" } else { "−" };
        painter.text(pos2(sign_x, y), Align2::CENTER_CENTER, sign, layout.font.clone(), theme.text);
    }
    let text_left = rect.left() + layout.gutter;
    let clip = Rect::from_min_max(pos2(text_left, rect.top()), rect.max);
    let painter = painter.with_clip_rect(clip.intersect(painter.clip_rect()));
    let emphasis = color.map_or(Color32::TRANSPARENT, |c| tint(c, 90));
    let galley = painter.layout_job(line_job(line, &layout.font, theme.text, emphasis));
    let at = pos2(text_left + 4.0 - layout.scroll, rect.top() + (layout.height - galley.size().y) / 2.0);
    painter.galley(at, galley, theme.text);
}

/// 構文の色と、行内の変更の背景を重ねる。
fn line_job(line: &Line, font: &FontId, text_color: Color32, emphasis: Color32) -> LayoutJob {
    let mut end = line.text.len();
    if let Some((i, _)) = line.text.char_indices().nth(MAX_SHOWN_CHARS) {
        end = i;
    }
    let text = &line.text[..end];
    // 色か背景が変わる位置で区切る。
    let mut cuts = vec![0, text.len()];
    let mut at = 0;
    for &(len, _) in &line.spans {
        at += len as usize;
        cuts.push(at);
    }
    cuts.extend(line.emphasis.iter().flat_map(|r| [r.start, r.end]));
    cuts.retain(|&c| c <= text.len() && text.is_char_boundary(c));
    cuts.sort_unstable();
    cuts.dedup();

    let mut job = LayoutJob::default();
    let (mut span, mut span_end) = (0, line.spans.first().map_or(0, |s| s.0 as usize));
    for pair in cuts.windows(2) {
        let (from, to) = (pair[0], pair[1]);
        while from >= span_end && span + 1 < line.spans.len() {
            span += 1;
            span_end += line.spans[span].0 as usize;
        }
        let color = line.spans.get(span).filter(|_| from < span_end).map_or(text_color, |s| s.1);
        let marked = line.emphasis.iter().any(|r| r.start <= from && from < r.end);
        let background = if marked { emphasis } else { Color32::TRANSPARENT };
        job.append(&text[from..to], 0.0, TextFormat { font_id: font.clone(), color, background, ..Default::default() });
    }
    if end < line.text.len() {
        job.append("…", 0.0, TextFormat { font_id: font.clone(), color: text_color, ..Default::default() });
    }
    job.wrap = TextWrapping { max_width: f32::INFINITY, ..Default::default() };
    job
}

/// 省略した行。押されたら true。
fn fold_row(ui: &egui::Ui, theme: &Theme, rect: Rect, response: &egui::Response, count: usize) -> bool {
    let fill = if response.hovered() { theme.hover } else { tint(theme.accent, 18) };
    ui.painter().rect_filled(rect, 0.0, fill);
    let color = if response.hovered() { theme.text } else { theme.text_dim };
    let at = pos2(rect.left() + 18.0, rect.center().y);
    icons::paint(ui.painter(), Icon::Chevron, at, color);
    let text = tf("Show {count} unchanged lines", &[("count", &count)]);
    ui.painter().text(at + vec2(14.0, 0.0), Align2::LEFT_CENTER, text, FontId::proportional(12.0), color);
    response.clicked()
}

fn build_rows(data: &Data, inline: bool, expanded: &BTreeSet<usize>) -> Vec<Row> {
    let mut rows = Vec::new();
    let (mut old, mut new) = (0, 0);
    // 変わっていない行を、次の区間の手前まで足す。
    let same = |rows: &mut Vec<Row>, old: usize, new: usize, len: usize, head: usize, tail: usize| {
        let mut skip = head..len.saturating_sub(tail);
        // 1 行だけの省略は、そのまま出すのと手間が変わらない。
        if skip.len() < 2 || expanded.contains(&old) {
            skip = 0..0;
        }
        for i in 0..len {
            if !skip.contains(&i) {
                rows.push(Row::Lines { old: Some(old + i), new: Some(new + i), hunk: None });
            } else if i == skip.start {
                rows.push(Row::Fold { start: old, count: skip.len() });
            }
        }
    };
    for (index, hunk) in data.hunks.iter().enumerate() {
        let len = hunk.old.start.saturating_sub(old);
        same(&mut rows, old, new, len, if index == 0 { 0 } else { CONTEXT }, CONTEXT);
        let start = rows.len();
        let line = |o: Option<usize>, n: Option<usize>| Row::Lines { old: o, new: n, hunk: Some((index, false)) };
        if inline {
            rows.extend(hunk.old.clone().map(|o| line(Some(o), None)));
            rows.extend(hunk.new.clone().map(|n| line(None, Some(n))));
        } else {
            for i in 0..hunk.old.len().max(hunk.new.len()) {
                let pick = |r: &Range<usize>| (i < r.len()).then(|| r.start + i);
                rows.push(line(pick(&hunk.old), pick(&hunk.new)));
            }
        }
        if let Some(Row::Lines { hunk: Some((_, first)), .. }) = rows.get_mut(start) {
            *first = true;
        }
        (old, new) = (hunk.old.end, hunk.new.end);
    }
    let len = data.old.len().saturating_sub(old);
    // 違いがなければ、全部を見せる。
    if data.hunks.is_empty() {
        same(&mut rows, old, new, len, len, 0);
    } else {
        same(&mut rows, old, new, len, CONTEXT, 0);
    }
    rows
}

/// Check the combined budget before collecting line slices, highlights or rows.
fn within_line_budget(before: &str, after: &str, limit: usize) -> bool {
    let old_count = before.split_terminator('\n').take(limit.saturating_add(1)).count();
    if old_count > limit {
        return false;
    }
    let remaining = limit - old_count;
    after.split_terminator('\n').take(remaining.saturating_add(1)).count() <= remaining
}

fn load(top: &Path, rel: &str, entry: Option<&Entry>, source: &Source, wanted: &Wanted) -> Data {
    let problem = |text: &str| Data { problem: Some(text.to_owned()), ..Data::default() };
    if rel.ends_with('/') || entry.is_some_and(|e| e.submodule) {
        return problem(&t("Diffs of folders (other repositories) cannot be shown."));
    }
    let work = entry.and_then(|e| e.work);
    let conflicted = work == Some(FileStatus::Conflicted);
    let orig = entry.and_then(|e| e.orig.as_deref()).unwrap_or(rel);
    let specs = match source {
        Source::Staged => vec![format!("HEAD:{orig}"), format!(":{rel}")],
        Source::Commit { id, orig } => {
            vec![format!("{id}^:{}", orig.as_deref().unwrap_or(rel)), format!("{id}:{rel}")]
        }
        Source::Work if conflicted => vec![format!("HEAD:{rel}")],
        Source::Work => vec![format!(":{rel}")],
    };
    let file = std::fs::metadata(top.join(rel)).ok().filter(std::fs::Metadata::is_file);
    // 大きすぎるファイルは、読み込む前に断る。
    if *source == Source::Work && file.as_ref().is_some_and(|m| m.len() > MAX_DIFF_BYTES as u64) {
        return problem(&t("The file is too large, so no diff is shown."));
    }
    let mut blobs = match exec::bounded_blobs(top, &specs, MAX_DIFF_BYTES) {
        Ok(exec::BlobBatch::Ready(blobs)) => blobs.into_iter(),
        Ok(exec::BlobBatch::TooLarge) => return problem(&t("The file is too large, so no diff is shown.")),
        Err(e) => return problem(&exec::describe(&e)),
    };
    let old = blobs.next().flatten();
    // リンクはたどらず、git と同じように行き先の文字列を中身にする。
    let link = *source == Source::Work
        && std::fs::symlink_metadata(top.join(rel)).is_ok_and(|m| m.file_type().is_symlink());
    let new = if *source != Source::Work {
        blobs.next().flatten()
    } else if link {
        match std::fs::read_link(top.join(rel)) {
            #[cfg(windows)]
            Ok(target) => Some(target.to_string_lossy().replace('\\', "/").into_bytes()),
            #[cfg(unix)]
            Ok(target) => {
                use std::os::unix::ffi::OsStrExt;
                Some(target.as_os_str().as_bytes().to_vec())
            }
            Err(e) => return problem(&tf("Cannot read: {error}", &[("error", &e)])),
        }
    } else {
        // Metadata is only a hint: bound the actual read if the work file grows in the meantime.
        let read = std::fs::File::open(top.join(rel)).and_then(|file| {
            use std::io::Read;
            let mut bytes = Vec::new();
            file.take(MAX_DIFF_BYTES as u64 + 1).read_to_end(&mut bytes)?;
            Ok(bytes)
        });
        match read {
            Ok(bytes) => Some(bytes),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return problem(&tf("Cannot read: {error}", &[("error", &e)])),
        }
    };
    let mut can_apply = old.is_some()
        && new.is_some()
        && !conflicted
        && !link
        && match source {
            Source::Staged => matches!(entry.and_then(|e| e.index), Some(FileStatus::Modified | FileStatus::Renamed)),
            Source::Work => work == Some(FileStatus::Modified),
            Source::Commit { .. } => false,
        };
    let missing = (old.is_none(), new.is_none());
    let (old, new) = (old.unwrap_or_default(), new.unwrap_or_default());
    if old.len() > MAX_DIFF_BYTES || new.len() > MAX_DIFF_BYTES {
        return problem(&t("The file is too large, so no diff is shown."));
    }
    let Some(pair) = super::ops::decode_diff(&old, &new) else {
        return problem(&t("Diffs of binary files cannot be shown."));
    };

    if !within_line_budget(&pair.before, &pair.after, MAX_DIFF_LINES) {
        return problem(&t("The file is too large, so no diff is shown."));
    }
    let (old_lines, new_lines) = (lines::display_lines(&pair.before), lines::display_lines(&pair.after));
    let hunks = lines::diff_lines(&old_lines, &new_lines);
    let note = match missing {
        (true, false) => Some(mark("This is a new file.")),
        (false, true) => Some(mark("This file was deleted.")),
        _ if !hunks.is_empty() => None,
        _ if old == new => Some(mark("There are no changes.")),
        _ => Some(mark("The only differences are line endings, encoding, or the final newline.")),
    };
    // 文字コードが違うと、一部だけの差し替えはできない(ファイル全体ならできる)。
    let note = if can_apply && !pair.compatible {
        can_apply = false;
        Some(super::ops::ENCODING_DIFFERS)
    } else {
        note
    };
    let mut old_side = highlight(rel, &old_lines, old.len(), wanted);
    let mut new_side = highlight(rel, &new_lines, new.len(), wanted);
    for hunk in &hunks {
        for (o, n) in hunk.old.clone().zip(hunk.new.clone()) {
            (old_side[o].emphasis, new_side[n].emphasis) = lines::intraline(old_lines[o], new_lines[n]);
        }
    }
    let columns = |line: &&str| line.chars().take(MAX_SHOWN_CHARS).map(|c| match c {
        '\t' => 4,
        c if c.is_ascii() => 1,
        _ => 2,
    }).sum::<usize>();
    Data {
        columns: old_lines.iter().chain(&new_lines).map(columns).max().unwrap_or(0),
        added: hunks.iter().map(|h| h.new.len()).sum(),
        removed: hunks.iter().map(|h| h.old.len()).sum(),
        old: old_side,
        new: new_side,
        hunks,
        note,
        problem: None,
        can_apply,
        exists: file.is_some(),
    }
}

fn highlight(rel: &str, lines: &[&str], bytes: usize, wanted: &Wanted) -> Vec<Line> {
    let (_, theme_name, dark, text_color) = wanted;
    let plain = || lines.iter().map(|&l| Line { text: l.to_owned(), ..Line::default() }).collect();
    if lines.is_empty() || bytes > MAX_HIGHLIGHT_BYTES {
        return plain();
    }
    let Some(theme) = crate::editor::diff_syntax_theme(theme_name, *dark) else { return plain() };
    let set = crate::editor::builtin_syntax_set();
    let name = rel.rsplit('/').next().unwrap_or(rel);
    let extension = name.rsplit_once('.').map_or(name, |(_, e)| e);
    let Some(syntax) = set.find_syntax_by_extension(name).or_else(|| set.find_syntax_by_extension(extension)) else {
        return plain();
    };
    let mut highlighter = HighlightLines::new(syntax, theme);
    lines
        .iter()
        .map(|&text| {
            let mut line = Line { text: text.to_owned(), ..Line::default() };
            if text.len() <= MAX_HIGHLIGHT_LINE
                && let Ok(regions) = highlighter.highlight_line(&format!("{text}\n"), set)
            {
                line.spans = regions
                    .into_iter()
                    .map(|(style, piece)| {
                        let c = style.foreground;
                        // テーマ既定の前景色は、エディターの文字色に置き換える。
                        let color = if theme.settings.foreground == Some(c) {
                            *text_color
                        } else {
                            Color32::from_rgb(c.r, c.g, c.b)
                        };
                        (piece.len() as u32, color)
                    })
                    .collect();
            }
            line
        })
        .collect()
}

fn copy_side<T>(inline: bool, left: bool, old: Option<T>, new: Option<T>) -> Option<T> {
    if inline { new.or(old) } else if left { old } else { new }
}

#[cfg(test)]
mod tests {
    #[test]
    fn narrow_toolbar_keeps_the_actual_stage_control_and_change_counter_in_bounds() {
        let theme = crate::theme::Theme::dark_modern();
        let rel = "src/main.rs";
        let entry = Entry {
            rel: rel.into(), orig: None, index: Some(FileStatus::Modified),
            work: Some(FileStatus::Modified), submodule: false,
        };
        let data = Data {
            exists: true, added: 1234567, removed: 7654321,
            hunks: (0..1200).map(|i| Hunk { old: i..i + 1, new: i..i + 1 }).collect(),
            ..Default::default()
        };
        for width in [200.0, 260.0, 640.0] {
            let ctx = egui::Context::default();
            let path = PathBuf::from(rel);
            let mut view = DiffView::new(path.clone(), Source::Work);
            let mut actions = Vec::new();
            let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(width, 200.0));
            let mut frame = |events| {
                let input = egui::RawInput { screen_rect: Some(screen), focused: true, events, ..Default::default() };
                let mut output = ctx.run_ui(input, |ui| {
                    egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| {
                        view.toolbar(ui, &theme, rel, Some(&entry), &data, false, &mut actions);
                    });
                });
                output.textures_delta.clear();
                output
            };
            let _ = frame(Vec::new());
            let output = frame(Vec::new());
            let mut labels = Vec::new();
            fn collect(shape: &egui::Shape, clip: Rect, out: &mut Vec<(String, Rect)>) {
                match shape {
                    egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| collect(shape, clip, out)),
                    egui::Shape::Text(text) => {
                        let shown = text.visual_bounding_rect().intersect(clip);
                        if shown.is_positive() {
                            out.push((text.galley.text().to_owned(), shown));
                        }
                    }
                    _ => {}
                }
            }
            for shape in output.shapes {
                collect(&shape.shape, shape.clip_rect, &mut labels);
            }
            assert!(labels.iter().all(|(_, rect)| screen.expand(1.0).contains_rect(*rect)), "{width}");
            if let (Some(left), Some(right)) = (
                labels.iter().find(|(text, _)| text.contains(rel)),
                labels.iter().find(|(text, _)| text == "1/1200"),
            ) {
                assert!(left.1.right() <= right.1.left() + 1.0, "{width}: {labels:?}");
            }
            if width == 640.0 {
                assert!(labels.iter().any(|(text, _)| text.contains(rel)));
                assert!(labels.iter().any(|(text, _)| text == "1/1200"));
            }
            let at = pos2(width - 19.0, 15.0);
            let click = |pressed| egui::Event::PointerButton {
                pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
            };
            let _ = frame(vec![egui::Event::PointerMoved(at), click(true)]);
            let _ = frame(vec![click(false)]);
            // No repository commands are executed: exercise only the toolbar's
            // emitted action, including the split-sized width.
            assert!(matches!(&actions[..], [AppAction::Git(GitAction::Stage(paths))] if paths.as_slice() == std::slice::from_ref(&path)), "{width}: {actions:?}");
        }
    }

    #[test]
    fn light_modern_diff_matches_editor_syntax_for_comment_keyword_and_string() {
        let theme = Theme::builtin().into_iter().find(|t| t.name == "Light Modern").unwrap();
        let wanted = (0, theme.syntax_key().to_owned(), theme.dark, theme.text);
        let code = "let message = \"Hello\"; // comment";
        let lines = highlight("src/main.rs", &[code], code.len(), &wanted);
        let job = crate::editor::code_job("rust", code, theme.syntax_key(), theme.text, FontId::monospace(14.0));
        for token in ["let", "Hello", "comment"] {
            let pos = code.find(token).unwrap();
            let editor = job.sections.iter()
                .find(|s| (s.byte_range.start.0..s.byte_range.end.0).contains(&pos))
                .expect("editor highlighted the token").format.color;
            let mut end = 0;
            let diff = lines[0].spans.iter().find_map(|&(len, color)| {
                end += len as usize;
                (pos < end).then_some(color)
            });
            assert_eq!(diff, Some(editor), "{token}");
        }
    }

    #[test]
    fn copy_uses_the_opening_side_not_a_nonempty_neighbor() {
        let old = Some("old");
        let new = Some("new");
        assert_eq!(super::copy_side(false, true, old, new), old);
        assert_eq!(super::copy_side(false, false, old, new), new);
        assert_eq!(super::copy_side(false, true, None, new), None);
        assert_eq!(super::copy_side(false, false, old, None), None);
        assert_eq!(super::copy_side(true, false, old, None), old);
        assert_eq!(super::copy_side(true, true, old, new), new);
    }

    use super::*;

    fn data(old: usize, hunks: Vec<Hunk>) -> Data {
        Data { old: (0..old).map(|_| Line::default()).collect(), hunks, ..Data::default() }
    }

    #[test]
    fn unchanged_lines_are_folded_around_changes() {
        let d = data(40, vec![Hunk { old: 10..11, new: 10..11 }, Hunk { old: 30..30, new: 30..32 }]);
        let rows = build_rows(&d, false, &BTreeSet::new());
        let folds: Vec<_> = rows.iter().filter_map(|r| match r {
            Row::Fold { start, count } => Some((*start, *count)),
            _ => None,
        }).collect();
        assert_eq!(folds, [(0, 7), (11, 13), (30, 7)]);
        // 開くと全部の行が出る: 40 行と、追加の 2 行。
        let open = build_rows(&d, false, &BTreeSet::from([0, 11, 30]));
        assert_eq!(open.len(), 42);
        // 1 列では、置き換えた行は 2 行になる。
        assert_eq!(build_rows(&d, true, &BTreeSet::from([0, 11, 30])).len(), 43);
    }

    #[test]
    fn line_budget_handles_combined_sides_and_line_endings() {
        assert!(within_line_budget("", "", 0));
        assert!(within_line_budget("日本語\r\n", "one\ntwo", 3));
        assert!(!within_line_budget("日本語\r\n", "one\ntwo", 2));
        assert!(!within_line_budget("\n\n", "", 1));
        assert!(!within_line_budget("", "x", 0));
    }

    #[test]
    fn marked_ranges_do_not_split_characters() {
        let line = Line {
            text: "日本語のtext".into(),
            spans: vec![(6, Color32::RED), (100, Color32::BLUE)],
            emphasis: vec![3..9, 13..14],
        };
        let job = line_job(&line, &FontId::monospace(12.0), Color32::WHITE, Color32::GREEN);
        assert_eq!(job.text, "日本語のtext");
        let marked: Vec<&str> = job
            .sections
            .iter()
            .filter(|s| s.format.background == Color32::GREEN)
            .map(|s| &job.text[s.byte_range.start.0..s.byte_range.end.0])
            .collect();
        assert_eq!(marked, ["本", "語", "e"]);
    }
}
