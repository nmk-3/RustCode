//! コマンドパレット / クイックオープン / テーマ選択。
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Weak};

use eframe::egui::{
    self, Align2, CursorIcon, FontId, Id, Key, Modifiers, Rect, Sense, Stroke, TextFormat, pos2, text::LayoutJob,
    vec2,
};

use crate::explorer::icons as file_icons;
use crate::i18n::{mark, t, t_dyn};
use crate::search::fold;
use crate::theme::{self, Theme};
use crate::ui::{filetype, widgets};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Commands,
    Files,
    Themes,
    /// 最近使ったフォルダー。value はパス。
    Recent,
    /// 信頼しているフォルダー。選ぶと信頼を取り消す。value はパス。
    Trusted,
    /// 言語(色分け)の選択。value は言語名(空は自動判定)。
    Languages,
    /// 表示言語の選択。value は言語の ID(`en`、`ja` など)。
    DisplayLanguages,
}

pub struct Item {
    pub label: String,
    /// コマンドはショートカット、ファイルとフォルダーはパス。
    pub detail: String,
    /// コマンド ID、ファイルパス、テーマ名のいずれか。
    pub value: String,
}

/// パレットで起きたこと。
#[derive(Debug, PartialEq, Eq)]
pub enum PaletteEvent {
    Chosen(Mode, String),
    /// テーマの一覧で選択が動いた(まだ確定していない)。
    Preview(String),
    /// 何も選ばずに閉じた。
    Cancelled(Mode),
    /// ファイルの一覧で `>` を入力した。
    ShowCommands,
    /// ファイルの一覧で `:行番号` を入力して確定した。
    GotoLine(usize),
}

/// 一致した項目と、強調する文字の位置。
struct Found {
    item: usize,
    /// 強調する文字(ラベル側か、詳細側か)。
    in_detail: bool,
    positions: Vec<usize>,
}

#[derive(Default)]
pub struct Palette {
    mode: Option<Mode>,
    query: String,
    composing: bool,
    selected: usize,
    items: Vec<Item>,
    /// Canonical English titles for the built-in prefix of a command list. Other palettes need no per-item storage.
    command_titles: Vec<&'static str>,
    /// 別スレッドで作っている一覧。
    loading: Option<(Receiver<Vec<Item>>, Arc<()>)>,
    /// 最近使った value(新しい順)。一覧の先頭に出す。
    recent: Vec<String>,
    /// 今の値(テーマの一覧で印を付ける)。
    current: String,
    /// 最後に Preview を通知した値。
    previewed: String,
    found: Vec<Found>,
    /// `found` を作ったときの検索語。None は作り直し。
    found_for: Option<String>,
    /// 前のフレームで見えていた行。
    visible: std::ops::Range<usize>,
}

const MAX_FILES: usize = 20_000;
const MAX_SHOWN: usize = 300;
const ROW: f32 = 32.0;
const LIST_HEIGHT: f32 = 420.0;

// Leave code visible during live theme preview on short/small windows. Other
// palettes keep their normal dimensions, as does Themes on a large screen.
fn compact_theme_preview(mode: Mode, screen: Rect) -> bool {
    mode == Mode::Themes && (screen.height() < 560.0 || screen.width() < 740.0)
}

fn palette_width(mode: Mode, screen: Rect) -> f32 {
    let width = (screen.width() - 40.0).min(680.0);
    if compact_theme_preview(mode, screen) { width.min(screen.width() * 0.80) } else { width }
}

fn palette_list_height(mode: Mode, screen: Rect) -> f32 {
    let height = LIST_HEIGHT.min(screen.height() - 140.0).max(ROW * 3.0);
    if compact_theme_preview(mode, screen) {
        let rows = (screen.height() * 0.32 / ROW).floor().clamp(3.0, 5.0);
        height.min(rows * ROW)
    } else {
        height
    }
}

pub fn workspace_files(root: &Path, mut live: impl FnMut() -> bool) -> Option<Vec<Item>> {
    if !live() { return None; }
    let mut items = Vec::new();
    let entries = ignore::WalkBuilder::new(root)
        .hidden(false)
        .require_git(false)
        .filter_entry(|e| !crate::search::is_generated(e.path()))
        .build();
    for entry in entries {
        // The current OS directory operation need not be interruptible.
        if !live() { return None; }
        let Ok(entry) = entry else { continue };
        if !entry.file_type().is_some_and(|kind| kind.is_file()) { continue; }
        let path: PathBuf = entry.into_path();
        let detail = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().into_owned();
        items.push(Item {
            label: path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            detail,
            value: crate::settings::encode_path(&path),
        });
        if items.len() == MAX_FILES { break; }
    }
    Some(items)
}

/// 検索語の変換は一度だけ。候補の名前とパスを調べるときも同じバッファーを使う。
struct FuzzyQuery {
    letters: Vec<char>,
    buffer: Vec<char>,
    paths: bool,
}

impl FuzzyQuery {
    #[cfg(test)]
    fn new(query: &str) -> Self {
        Self::with_paths(query, false)
    }

    fn with_paths(query: &str, paths: bool) -> Self {
        let paths = cfg!(windows) && paths;
        let letters = query.chars().filter(|c| !c.is_whitespace()).map(|c| path_fold(c, paths)).collect();
        Self { letters, buffer: Vec::new(), paths }
    }

    fn find(&mut self, text: &str) -> Option<(usize, Vec<usize>)> {
        self.buffer.clear();
        self.buffer.extend(text.chars().map(|c| path_fold(c, self.paths)));
        fuzzy(&self.letters, &self.buffer)
    }
}

fn path_fold(c: char, paths: bool) -> char {
    if paths && c == '\\' { '/' } else { fold(c) }
}

/// 区切りの直後(単語の先頭)か。
fn word_start(text: &[char], at: usize) -> bool {
    at == 0 || matches!(text[at - 1], ' ' | '_' | '-' | '.' | '/' | '\\' | ':' | '(')
}

/// 部分列マッチ。(点数, 一致した文字の位置)。点数は小さいほど良い。
/// 続けて現れる一致を、飛び飛びの一致より優先する。
fn fuzzy(query: &[char], text: &[char]) -> Option<(usize, Vec<usize>)> {
    if query.len() > text.len() {
        return None;
    }
    if query.is_empty() {
        return Some((text.len(), Vec::new()));
    }
    // 連続した一致。単語の先頭から始まるものがあれば、それを選ぶ。
    let mut starts = text.windows(query.len()).enumerate().filter(|(_, w)| *w == query).map(|(i, _)| i);
    let first = starts.next();
    if let Some(first) = first {
        let at = std::iter::once(first).chain(starts).find(|&i| word_start(text, i)).unwrap_or(first);
        let cost = if word_start(text, at) { at } else { at + 50 };
        return Some((cost * 100 + text.len(), (at..at + query.len()).collect()));
    }
    let mut positions = Vec::new();
    let mut pos = 0;
    let mut cost = 0;
    for (n, q) in query.iter().enumerate() {
        let found = text[pos..].iter().position(|c| c == q)?;
        cost += if n == 0 { found } else { found * 4 };
        if !word_start(text, pos + found) {
            cost += 2;
        }
        positions.push(pos + found);
        pos += found + 1;
    }
    Some(((cost + 200) * 100 + text.len(), positions))
}

impl Palette {
    pub fn open(&mut self, mode: Mode, items: Vec<Item>) {
        self.mode = Some(mode);
        self.items = items;
        self.command_titles = Vec::new();
        self.loading = None;
        self.recent.clear();
        self.current.clear();
        self.previewed.clear();
        self.query.clear();
        self.composing = false;
        self.selected = 0;
        self.visible = 0..0;
        self.found_for = None;
    }

    pub fn open_commands(&mut self, items: Vec<Item>, titles: Vec<&'static str>) {
        self.open(Mode::Commands, items);
        self.command_titles = titles;
    }

    /// 一覧を別スレッドから受け取る。
    pub fn open_loading(&mut self, mode: Mode, items: Receiver<Vec<Item>>) -> Weak<()> {
        self.open(mode, Vec::new());
        let token = Arc::new(());
        let worker = Arc::downgrade(&token);
        self.loading = Some((items, token));
        worker
    }

    /// 最近使ったもの(新しい順)。検索語がないときは先頭に並べる。
    pub fn set_recent(&mut self, recent: Vec<String>) {
        self.recent = recent;
        self.found_for = None;
    }

    /// 今の値を選んだ状態にする(テーマの一覧)。
    pub fn set_current(&mut self, value: &str) {
        self.current = value.to_owned();
        self.previewed = value.to_owned();
        if let Some(i) = self.items.iter().position(|item| item.value == value) {
            self.selected = i;
        }
    }

    pub fn choosing_theme(&self) -> bool {
        self.mode == Some(Mode::Themes)
    }

    pub fn is_open(&self) -> bool {
        self.mode.is_some()
    }

    pub fn close(&mut self) {
        if self.mode == Some(Mode::Files) {
            self.items = Vec::new();
            self.found = Vec::new();
            self.found_for = None;
        }
        self.mode = None;
        self.loading = None;
    }

    /// `:123` の形の行番号。
    fn line_query(&self) -> Option<usize> {
        if self.mode != Some(Mode::Files) {
            return None;
        }
        self.query.strip_prefix(':')?.trim().parse().ok().filter(|&n| n > 0)
    }

    // Reaching the scan cap does not prove that there are more files, so
    // describe possible omissions rather than claiming a truncated count.
    fn file_limit_notice(&self) -> Option<String> {
        (self.mode == Some(Mode::Files) && self.loading.is_none()
            && self.items.len() >= MAX_FILES && self.line_query().is_none())
            .then(|| crate::i18n::tf("Search limit reached ({limit} files). Some files may be missing.", &[("limit", &MAX_FILES)]))
    }

    fn show_file_limit_notice(&self, ui: &mut egui::Ui, theme: &Theme) -> f32 {
        let Some(notice) = self.file_limit_notice() else { return 0.0; };
        let start = ui.cursor().top();
        ui.add(egui::Label::new(egui::RichText::new(notice).size(12.0).color(theme.warning)).wrap());
        ui.add_space(4.0);
        (ui.cursor().top() - start).max(0.0)
    }

    fn receive(&mut self) {
        let Some((receiver, _)) = &self.loading else { return };
        match receiver.try_recv() {
            Ok(items) => {
                self.items = items;
                self.loading = None;
                self.found_for = None;
            }
            Err(TryRecvError::Disconnected) => self.loading = None,
            Err(TryRecvError::Empty) => {}
        }
    }

    fn update_matches(&mut self) {
        if self.found_for.as_deref() == Some(self.query.as_str()) {
            return;
        }
        self.found_for = Some(self.query.clone());
        let rank = |value: &str| self.recent.iter().position(|r| r == value).unwrap_or(usize::MAX);
        let by_path = matches!(self.mode, Some(Mode::Files | Mode::Recent | Mode::Trusted));
        let mut query = FuzzyQuery::with_paths(&self.query, by_path);
        let matches = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| {
                if query.letters.is_empty() {
                    let found = Found { item: i, in_detail: false, positions: Vec::new() };
                    return Some(((false, 0), rank(&item.value), found));
                }
                let label = query.find(&item.label);
                let found = |score, in_detail, positions| {
                    (score, rank(&item.value), Found { item: i, in_detail, positions })
                };
                match label {
                    Some((score, positions)) => Some(found((false, score), false, positions)),
                    // パスでも探せる。ラベルの一致より後ろに並べる。
                    None if by_path => {
                        query.find(&item.detail).map(|(s, p)| found((false, s + 1_000_000), true, p))
                    }
                    None => {
                        // Search the English title only as a fallback. Its character positions do not refer to the visible label.
                        let title = *self.command_titles.get(i)?;
                        if title == item.label { return None; }
                        query.find(title).map(|(s, _)| found((true, s), false, Vec::new()))
                    }
                }
            });
        // Item index breaks ties: a result outside a batch's top K cannot enter the final top K.
        let order = |(score, recent, found): &((bool, usize), usize, Found)| (*score, *recent, found.item);
        let mut scored = Vec::new();
        for candidate in matches {
            scored.push(candidate);
            if scored.len() == 2 * MAX_SHOWN {
                scored.select_nth_unstable_by_key(MAX_SHOWN, order);
                scored.truncate(MAX_SHOWN);
            }
        }
        if scored.len() > MAX_SHOWN {
            scored.select_nth_unstable_by_key(MAX_SHOWN, order);
            scored.truncate(MAX_SHOWN);
        }
        scored.sort_unstable_by_key(order);
        self.found = scored.into_iter().map(|s| s.2).collect();
    }

    pub fn ui(&mut self, ctx: &egui::Context, theme: &Theme, themes: &[Theme], colored_folders: bool) -> Option<PaletteEvent> {
        let Some(mode) = self.mode else {
            // 次に開くときにまた下から滑り出せるよう、動きの記録を消す。
            ctx.data_mut(|d| d.remove_temp::<bool>(Id::unique("palette_open_seeded")));
            return None;
        };
        // Candidate navigation and confirmation belong to the IME, including a
        // Commit/Disabled delivered in the same frame as the native key event.
        let mut ime_keys = self.composing;
        let (up, down, page_up, page_down, enter, escape) = ctx.input_mut(|i| {
            for event in &i.events {
                if let egui::Event::Ime(ime) = event {
                    ime_keys = true;
                    self.composing = matches!(ime, egui::ImeEvent::Preedit { text, .. } if !text.is_empty());
                }
            }
            if ime_keys { return (false, false, false, false, false, false); }
            (
                i.consume_key(Modifiers::NONE, Key::ArrowUp),
                i.consume_key(Modifiers::NONE, Key::ArrowDown),
                i.consume_key(Modifiers::NONE, Key::PageUp),
                i.consume_key(Modifiers::NONE, Key::PageDown),
                i.consume_key(Modifiers::NONE, Key::Enter),
                i.consume_key(Modifiers::NONE, Key::Escape),
            )
        });
        if escape {
            self.close();
            return Some(PaletteEvent::Cancelled(mode));
        }
        self.receive();
        let moved = up || down || page_up || page_down;
        let mut chosen = None;
        let mut goto = None;

        let query_id = Id::unique("palette_query");
        let screen = ctx.content_rect();
        let width = palette_width(mode, screen);
        let mut changed = false;
        // 開くとき、少し上から降りてくる(動いている間だけ再描画する)。
        let open_id = Id::unique("palette_open");
        let seeded = Id::unique("palette_open_seeded");
        if ctx.data(|d| d.get_temp::<bool>(seeded)).is_none() {
            widgets::ease(ctx, open_id, false);
            ctx.data_mut(|d| d.insert_temp(seeded, true));
        }
        let open = widgets::ease(ctx, open_id, true);
        let area = egui::Area::new(Id::unique("palette"))
            .order(egui::Order::Foreground)
            .anchor(Align2::CENTER_TOP, [0.0, 44.0 - (1.0 - open) * 12.0])
            .show(ctx, |ui| {
                theme.popup_frame().inner_margin(8.0).show(ui, |ui| {
                    ui.set_width(width);
                    let hint = match mode {
                        Mode::Commands => mark("Type a command name to run"),
                        Mode::Files => mark("Search files by name (type > for commands, : to go to a line)"),
                        Mode::Themes => mark("Select a color theme (use the arrow keys to preview)"),
                        Mode::Recent => mark("Select a folder to open"),
                        Mode::Trusted => mark("Select a folder to revoke trust (Esc to close)"),
                        Mode::Languages => mark("Select a language mode for this file"),
                        Mode::DisplayLanguages => mark("Select a display language"),
                    };
                    let edit = ui.add(
                        egui::TextEdit::singleline(&mut self.query)
                            .id(query_id)
                            .hint_text(t_dyn(hint))
                            .font(FontId::proportional(15.0))
                            .margin(vec2(12.0, 9.0))
                            .desired_width(f32::INFINITY),
                    );
                    edit.request_focus();
                    if edit.changed() {
                        self.selected = 0;
                        changed = true;
                    }
                    // 同じフレームで打った文字を反映してから、絞り込みと確定をする。
                    // 一覧がまだない間の Enter では、何も選ばない。
                    self.update_matches();
                    let last = self.found.len().saturating_sub(1);
                    if up {
                        self.selected = if self.selected == 0 { last } else { self.selected - 1 };
                    }
                    if down {
                        self.selected = if self.selected >= last { 0 } else { self.selected + 1 };
                    }
                    if page_up {
                        self.selected = self.selected.saturating_sub(10);
                    }
                    if page_down {
                        self.selected += 10;
                    }
                    self.selected = self.selected.min(last);
                    if enter {
                        goto = self.line_query();
                        if goto.is_none() {
                            chosen = self.found.get(self.selected).map(|f| f.item);
                        }
                    }
                    ui.add_space(4.0);
                    if let Some(line) = self.line_query() {
                        message(ui, theme, &crate::i18n::tf("Press Enter to go to line {line}", &[("line", &line)]));
                    } else if self.loading.is_some() {
                        message(ui, theme, &t("Loading the file list…"));
                    } else if self.found.is_empty() {
                        self.show_file_limit_notice(ui, theme);
                        message(ui, theme, &t("No matching items"));
                    } else if let Some(i) = self.list(ui, mode, theme, themes, moved || changed, colored_folders) {
                        chosen = Some(i);
                    }
                    hint_bar(ui, theme, self.found.len(), self.items.len());
                });
            });

        if !ime_keys && mode == Mode::Files && changed && self.query.starts_with('>') {
            return Some(PaletteEvent::ShowCommands);
        }
        if let Some(line) = goto {
            self.close();
            ctx.memory_mut(|m| m.surrender_focus(query_id));
            return Some(PaletteEvent::GotoLine(line));
        }
        if changed {
            ctx.request_repaint();
        }

        if chosen.is_some() || area.response.clicked_elsewhere() {
            let choice = chosen.map(|i| self.items[i].value.clone());
            self.close();
            // このフレームで要求したフォーカスを、閉じたあとに残さない。
            ctx.memory_mut(|m| m.surrender_focus(query_id));
            return Some(match choice {
                Some(value) => PaletteEvent::Chosen(mode, value),
                None => PaletteEvent::Cancelled(mode),
            });
        }
        if mode == Mode::Themes
            && let Some(found) = self.found.get(self.selected)
            && self.items[found.item].value != self.previewed
        {
            self.previewed = self.items[found.item].value.clone();
            return Some(PaletteEvent::Preview(self.previewed.clone()));
        }
        None
    }

    /// 一覧を描いて、押された項目を返す。
    fn list(
        &mut self,
        ui: &mut egui::Ui,
        mode: Mode,
        theme: &Theme,
        themes: &[Theme],
        follow: bool,
        colored_folders: bool,
    ) -> Option<usize> {
        let notice_height = self.show_file_limit_notice(ui, theme);
        let height = (palette_list_height(mode, ui.ctx().content_rect()) - notice_height).max(ROW * 3.0);
        let count = self.found.len();
        // Area は前のフレームの大きさに縮めるので、一覧が増えたときの高さを指定しておく。
        let mut area =
            egui::ScrollArea::vertical().id_salt("palette_list").max_height(height).min_scrolled_height(height);
        // 選択が画面の外に出たら、見える位置まで送る。
        let outside = self.selected < self.visible.start + 1 || self.selected + 1 >= self.visible.end;
        if follow && outside {
            let offset = self.selected as f32 * ROW - height / 2.0;
            area = area.vertical_scroll_offset(offset.max(0.0));
        } else if self.visible.is_empty() {
            area = area.vertical_scroll_offset((self.selected as f32 * ROW - height / 2.0).max(0.0));
        }
        let mut chosen = None;
        ui.spacing_mut().item_spacing.y = 0.0;
        area.show_rows(ui, ROW, count, |ui, range| {
            self.visible = range.clone();
            for index in range {
                let Some(found) = self.found.get(index) else { continue };
                let item = &self.items[found.item];
                let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
                let selected = index == self.selected;
                let hover = widgets::ease(ui.ctx(), response.id.with("hover"), response.hovered() && !selected);
                let item_rect = rect.shrink2(vec2(0.0, 1.0));
                if hover > 0.0 {
                    ui.painter().rect_filled(item_rect, theme::tokens::radius::SM + 2.0, theme.hover.gamma_multiply(hover));
                }
                if selected {
                    ui.painter().rect_filled(item_rect, theme::tokens::radius::SM + 2.0, theme.selected_row_on(theme.popup_bg));
                    let bar = Rect::from_center_size(pos2(item_rect.left() + 1.5, item_rect.center().y), vec2(3.0, 16.0));
                    ui.painter().rect_filled(bar, 1.5, theme.accent);
                }
                let recent = self.query.is_empty() && self.recent.contains(&item.value);
                let current = matches!(mode, Mode::Themes | Mode::Languages | Mode::DisplayLanguages) && item.value == self.current;
                let elided = paint_row(ui, rect, mode, theme, themes, item, found, (recent, current, selected), colored_folders);
                let response = if elided && matches!(mode, Mode::Files | Mode::Recent | Mode::Trusted) {
                    response.on_hover_text(&item.detail)
                } else { response };
                if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    chosen = Some(found.item);
                }
            }
        });
        chosen
    }
}

/// 一覧の下の、キー操作の案内と件数。
fn hint_bar(ui: &mut egui::Ui, theme: &Theme, shown: usize, total: usize) {
    ui.add_space(4.0);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
    ui.painter().hline(rect.x_range(), rect.top(), Stroke::new(1.0, theme.border_soft()));
    let painter = ui.painter();
    let y = rect.center().y + 1.0;
    let mut x = rect.left() + 8.0;
    for (keys, label) in [("↑+↓", t("Navigate")), ("Enter", t("Select")), ("Esc", t("Close"))] {
        let used = widgets::keycaps_width(painter, keys);
        widgets::keycaps(painter, theme, pos2(x + used, y), keys);
        x += used + 6.0;
        let galley = painter.layout_no_wrap(label.into_owned(), FontId::proportional(11.5), theme.text_dim);
        painter.galley(pos2(x, y - galley.size().y / 2.0), galley.clone(), theme.text_dim);
        x += galley.size().x + 14.0;
    }
    let count = if shown < total {
        crate::i18n::tf("{shown} / {total} items", &[("shown", &shown), ("total", &total)])
    } else {
        crate::i18n::tf("{total} items", &[("total", &total)])
    };
    painter.text(pos2(rect.right() - 8.0, y), Align2::RIGHT_CENTER, count, FontId::proportional(11.5), theme.text_dim);
}

fn message(ui: &mut egui::Ui, theme: &Theme, text: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW + 6.0), Sense::hover());
    let font = FontId::proportional(13.0);
    ui.painter().text(rect.left_center() + vec2(8.0, 0.0), Align2::LEFT_CENTER, text, font, theme.text_dim);
}

/// `positions` の文字を強調して `job` に足す。`dim_before` 文字目より前は薄くする。
fn highlighted(
    job: &mut LayoutJob,
    text: &str,
    positions: &[usize],
    size: f32,
    color: egui::Color32,
    accent: egui::Color32,
    dim_before: (usize, egui::Color32),
) {
    let mut run = String::new();
    let mut style = (color, false);
    let flush = |job: &mut LayoutJob, run: &mut String, style: (egui::Color32, bool)| {
        if !run.is_empty() {
            let mut format = TextFormat { font_id: FontId::proportional(size), color: style.0, ..Default::default() };
            if style.1 {
                format.underline = Stroke::new(1.0, style.0);
            }
            job.append(run, 0.0, format);
            run.clear();
        }
    };
    let mut next = positions.iter().peekable();
    for (i, c) in text.chars().enumerate() {
        let hit = next.peek() == Some(&&i);
        if hit {
            next.next();
        }
        let base = if i < dim_before.0 { dim_before.1 } else { color };
        let wanted = if hit { (accent, true) } else { (base, false) };
        if wanted != style {
            flush(job, &mut run, style);
            style = wanted;
        }
        run.push(c);
    }
    flush(job, &mut run, style);
}

#[allow(clippy::too_many_arguments)]
fn paint_row(
    ui: &egui::Ui,
    rect: Rect,
    mode: Mode,
    theme: &Theme,
    themes: &[Theme],
    item: &Item,
    found: &Found,
    (recent, current, selected): (bool, bool, bool),
    colored_folders: bool,
) -> bool {
    let painter = ui.painter();
    let y = rect.center().y;
    let accent = if theme.dark {
        theme::mix(theme.accent, egui::Color32::WHITE, 0.45)
    } else {
        theme::mix(theme.accent, egui::Color32::BLACK, 0.15)
    };
    // 選択中の行は背景が濃いので、薄い文字も読める濃さまで寄せる。
    let dim = if selected {
        theme::ensure_contrast(theme.text_dim, theme.selected_row_on(theme.popup_bg), 4.5)
    } else {
        theme.text_dim
    };
    let mut x = rect.left() + 8.0;
    match mode {
        Mode::Files => {
            file_icons::file(painter, pos2(x + 8.0, y), &item.label);
            x += 24.0;
        }
        Mode::Recent | Mode::Trusted => {
            file_icons::folder_named(painter, pos2(x + 8.0, y), false, &item.label, colored_folders);
            x += 24.0;
        }
        Mode::Languages => {
            let center = pos2(x + 8.0, y);
            if item.value.is_empty() {
                let rect = Rect::from_center_size(center, vec2(filetype::DEFAULT_SIZE, filetype::DEFAULT_SIZE));
                filetype::paint_kind(painter, rect, filetype::Kind::Auto, filetype::background(filetype::is_dark(painter)));
            } else {
                filetype::paint_language(painter, center, filetype::DEFAULT_SIZE, &item.value);
            }
            x += 24.0;
        }
        Mode::Themes => {
            // 背景と、主な 2 色の見本。
            if let Some(t) = themes.iter().find(|t| t.name == item.value) {
                let swatch = Rect::from_center_size(pos2(x + 14.0, y), vec2(28.0, 16.0));
                painter.rect(swatch, 4.0, t.editor_bg, Stroke::new(1.0, theme.text_dim), egui::StrokeKind::Inside);
                painter.circle_filled(pos2(swatch.left() + 9.0, y), 3.5, t.accent);
                painter.circle_filled(pos2(swatch.left() + 19.0, y), 3.5, t.text);
            }
            x += 36.0;
        }
        Mode::Commands | Mode::DisplayLanguages => x += 2.0,
    }

    let mut right = rect.right() - 8.0;
    if mode == Mode::Commands {
        let used = widgets::keycaps(painter, theme, pos2(right, y), &item.detail);
        right -= used + if used > 0.0 { 8.0 } else { 0.0 };
    }
    let note = if current { t("In use") } else if recent { t("Recent") } else { "".into() };
    if !note.is_empty() {
        let galley = painter.layout_no_wrap(note.into_owned(), FontId::proportional(11.0), dim);
        right -= galley.size().x;
        painter.galley(pos2(right, y - galley.size().y / 2.0), galley, dim);
        right -= 8.0;
    }

    let mut job = LayoutJob::default();
    let positions: &[usize] = if found.in_detail { &[] } else { &found.positions };
    // 「分類: 名前」の分類は薄く表示する。
    let category = match mode {
        Mode::Commands => item.label.find(": ").map_or(0, |i| item.label[..i].chars().count() + 1),
        _ => 0,
    };
    highlighted(&mut job, &item.label, positions, 13.0, theme.text, accent, (category, dim));
    if matches!(mode, Mode::Files | Mode::Recent | Mode::Trusted) {
        job.append("", 10.0, TextFormat::default());
        let positions: &[usize] = if found.in_detail { &found.positions } else { &[] };
        highlighted(&mut job, &item.detail, positions, 12.0, dim, accent, (0, dim));
    }
    job.wrap = egui::text::TextWrapping::truncate_at_width((right - x).max(8.0));
    let galley = painter.layout_job(job);
    let elided = galley.elided;
    let clip = Rect::from_min_max(pos2(x, rect.top()), pos2(right.max(x), rect.bottom()));
    painter
        .with_clip_rect(clip.intersect(painter.clip_rect()))
        .galley(pos2(x, y - galley.size().y / 2.0), galley, theme.text);
    elided
}

#[cfg(test)]
mod tests {
    use super::*;

    fn score(query: &str, text: &str) -> Option<usize> {
        FuzzyQuery::new(query).find(text).map(|f| f.0)
    }

    #[test]
    fn workspace_listing_cancel_close_reopen_and_drop() {
        let mut palette = Palette::default();
        let make_rx = || std::sync::mpsc::channel::<Vec<Item>>().1;
        let mut begin = || palette.open_loading(Mode::Files, make_rx());
        let old = begin();
        let current = begin();
        assert!(old.upgrade().is_none() && current.upgrade().is_some());
        palette.items.push(Item { label: "file".into(), detail: "file".into(), value: "file".into() });
        palette.close();
        assert!(current.upgrade().is_none() && palette.items.is_empty());
        let on_mode = palette.open_loading(Mode::Files, make_rx());
        palette.open(Mode::Commands, Vec::new());
        assert!(on_mode.upgrade().is_none());
        let on_drop = palette.open_loading(Mode::Files, make_rx());
        drop(palette);
        assert!(on_drop.upgrade().is_none());
    }

    #[test]
    fn workspace_walker_preserves_results_and_aborts_without_partial_list() {
        let temp = crate::paths::TempDir::new("perf3-quick-open");
        let a = temp.file("a.txt", "a");
        let b = temp.file("b.rs", "b");
        let mut actual: Vec<_> = workspace_files(&temp.0, || true).unwrap().into_iter().map(|item| item.value).collect();
        actual.sort();
        let mut expected = vec![crate::settings::encode_path(&a), crate::settings::encode_path(&b)];
        expected.sort();
        assert_eq!(actual, expected);
        let mut checks = 0;
        assert!(workspace_files(&temp.0, || { checks += 1; checks <= 2 }).is_none());
        assert_eq!(checks, 3);
    }

    #[test]
    fn small_theme_preview_leaves_more_editor_visible_without_changing_other_palettes() {
        for screen in [vec2(640.0, 400.0), vec2(800.0, 500.0)] {
            let screen = Rect::from_min_size(egui::Pos2::ZERO, screen);
            assert!(palette_width(Mode::Themes, screen) <= screen.width() * 0.8);
            assert!(palette_list_height(Mode::Themes, screen) <= 5.0 * ROW);
            assert!(palette_list_height(Mode::Themes, screen) >= 3.0 * ROW);
            assert!(palette_list_height(Mode::Themes, screen) < palette_list_height(Mode::Commands, screen));
            assert_eq!(palette_width(Mode::Commands, screen), (screen.width() - 40.0).min(680.0));
        }
        let large = Rect::from_min_size(egui::Pos2::ZERO, vec2(1280.0, 800.0));
        assert_eq!(palette_width(Mode::Themes, large), 680.0);
        assert_eq!(palette_list_height(Mode::Themes, large), LIST_HEIGHT);
    }

    #[test]
    fn file_limit_notice_is_only_shown_for_the_capped_file_list() {
        let mut palette = Palette::default();
        let item = || Item { label: "file.rs".into(), detail: "src/file.rs".into(), value: "file.rs".into() };
        palette.open(Mode::Files, (0..MAX_FILES - 1).map(|_| item()).collect());
        assert!(palette.file_limit_notice().is_none());
        palette.items.push(item());
        assert!(palette.file_limit_notice().unwrap().contains(&MAX_FILES.to_string()));
        palette.query = "not-matching".into();
        palette.update_matches();
        assert!(palette.found.is_empty());
        assert!(palette.file_limit_notice().is_some());
        palette.query = ":42".into();
        assert!(palette.file_limit_notice().is_none());
        palette.open(Mode::Commands, (0..MAX_FILES).map(|_| item()).collect());
        assert!(palette.file_limit_notice().is_none());
        let (sender, receiver) = std::sync::mpsc::channel();
        let _ = palette.open_loading(Mode::Files, receiver);
        assert!(palette.file_limit_notice().is_none());
        sender.send((0..MAX_FILES).map(|_| item()).collect()).unwrap();
        palette.receive();
        assert!(palette.file_limit_notice().is_some());
        palette.open(Mode::Files, vec![item()]);
        assert!(palette.file_limit_notice().is_none());
    }

    #[test]
    fn capped_file_notice_and_footer_fit_small_and_normal_windows() {
        fn text_rect(shape: &egui::Shape, needle: &str) -> Option<Rect> {
            match shape {
                egui::Shape::Text(text) if text.galley.text().contains(needle) => Some(text.visual_bounding_rect()),
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|s| text_rect(s, needle)),
                _ => None,
            }
        }
        for size in [vec2(640.0, 400.0), vec2(800.0, 500.0), vec2(1280.0, 800.0)] {
            let screen = Rect::from_min_size(egui::Pos2::ZERO, size);
            let ctx = egui::Context::default();
            let theme = Theme::dark_modern();
            let mut palette = Palette::default();
            palette.open(Mode::Files, (0..MAX_FILES).map(|i| Item {
                label: format!("file{i}.rs"), detail: format!("src/file{i}.rs"), value: i.to_string(),
            }).collect());
            let notice = palette.file_limit_notice().unwrap();
            for query in ["", "missing-file"] {
                palette.query = query.into();
                let mut output = egui::FullOutput::default();
                for frame in 0..5 {
                    output = ctx.run_ui(egui::RawInput {
                        screen_rect: Some(screen), time: Some(f64::from(frame) * 0.1 + if query.is_empty() { 0.0 } else { 1.0 }),
                        focused: true, ..Default::default()
                    }, |ui| { palette.ui(ui.ctx(), &theme, &[], false); });
                    output.textures_delta.clear();
                }
                let bounds = |needle: &str| output.shapes.iter().find_map(|s| text_rect(&s.shape, needle));
                let limit_rect = bounds(&notice).expect("visible limit notice");
                let count_rect = bounds(&format!("{MAX_FILES} items")).expect("visible item count");
                assert!(screen.expand(1.0).contains_rect(limit_rect), "{size:?} {limit_rect:?}");
                assert!(screen.expand(1.0).contains_rect(count_rect), "{size:?} {count_rect:?}");
                assert!(limit_rect.bottom() < count_rect.top(), "{size:?}: notice overlaps footer");
                if !query.is_empty() {
                    let empty = bounds("No matching items").expect("empty results label");
                    assert!(limit_rect.bottom() < empty.top());
                }
            }
        }
    }

    #[test]
    fn fuzzy_prefers_contiguous_and_rejects_missing() {
        assert!(score("main", "main.rs") < score("main", "my_admin.rs"));
        assert!(score("term", "表示: ターミナル term") < score("term", "toggle every row map"));
        assert_eq!(score("zz", "main.rs"), None);
    }

    #[test]
    fn english_command_titles_are_fallbacks_not_duplicate_or_highlighted_labels() {
        let item = |id: &str, label: &str| Item { value: id.into(), label: label.into(), detail: String::new() };
        let mut palette = Palette::default();
        palette.open_commands(
            vec![item("preferences.theme", "基本設定: 配色テーマ"), item("plugin.example.theme", "Theme Preview")],
            vec!["Preferences: Color Theme"],
        );
        palette.query = "tHeMe".into();
        palette.update_matches();
        assert_eq!(palette.found.iter().map(|f| f.item).collect::<Vec<_>>(), [1, 0]);
        assert_eq!(palette.found[0].positions, [0, 1, 2, 3, 4]);
        assert!(palette.found[1].positions.is_empty());
        assert_eq!(palette.items[palette.found[1].item].value, "preferences.theme");
        palette.query = "テーマ".into();
        palette.update_matches();
        assert_eq!(palette.found.len(), 1);
        assert_eq!(palette.found[0].item, 0);
        assert!(!palette.found[0].positions.is_empty());

        palette.open(Mode::Files, vec![item("preferences.theme", "無題")]);
        palette.query = "theme".into();
        palette.update_matches();
        assert!(palette.found.is_empty());
    }

    #[test]
    fn matched_positions_are_character_indices() {
        assert_eq!(FuzzyQuery::new("保存").find("ファイル: 保存").unwrap().1, [6, 7]);
        assert_eq!(FuzzyQuery::new("fb").find("foo_bar").unwrap().1, [0, 4]);
        assert_eq!(FuzzyQuery::new("İ").find("aİb").unwrap().1, [1]);
        // 単語の先頭の一致を選ぶ。
        assert_eq!(FuzzyQuery::new("ab").find("cab ab").unwrap().1, [4, 5]);
    }

    #[test]
    fn recent_items_come_first_and_ties_keep_order() {
        let item = |v: &str| Item { label: v.into(), detail: String::new(), value: v.into() };
        let mut palette = Palette::default();
        palette.open(Mode::Commands, vec![item("a.one"), item("b.two"), item("c.three")]);
        palette.set_recent(vec!["c.three".into()]);
        palette.update_matches();
        let order: Vec<usize> = palette.found.iter().map(|f| f.item).collect();
        assert_eq!(order, [2, 0, 1]);
    }

    #[test]
    fn capped_results_respect_score_recent_order_and_path_highlights() {
        let mut palette = Palette::default();
        let items = (0..MAX_SHOWN + 5)
            .map(|i| Item { label: "a.rs".into(), detail: "日本語/a.rs".into(), value: i.to_string() })
            .collect();
        palette.open(Mode::Files, items);
        palette.set_recent(vec![MAX_SHOWN.to_string()]);
        palette.query = " A ".into();
        palette.update_matches();
        let order: Vec<_> = palette.found.iter().map(|f| f.item).collect();
        assert_eq!(order, std::iter::once(MAX_SHOWN).chain(0..MAX_SHOWN - 1).collect::<Vec<_>>());
        palette.query = "日語".into();
        palette.update_matches();
        assert_eq!(palette.found.len(), MAX_SHOWN);
        assert!(palette.found.iter().all(|f| f.in_detail && f.positions == [0, 2]));
    }

    #[test]
    fn later_batches_can_displace_early_matches_without_losing_highlights_or_tie_order() {
        let mut palette = Palette::default();
        let last = 3 * MAX_SHOWN + 7;
        let recent = 2 * MAX_SHOWN;
        let items = (0..=last).map(|i| Item {
            label: if i == last { "日本語" } else { "file" }.into(),
            detail: "dir/日本語".into(),
            value: i.to_string(),
        }).collect();
        palette.open(Mode::Files, items);
        palette.set_recent(vec![recent.to_string(), "1".into(), recent.to_string()]);
        for query in ["日語", "   "] {
            palette.query = query.into();
            palette.update_matches();
            let found: Vec<_> = palette.found.iter().map(|f| f.item).collect();
            let mut expected = Vec::new();
            if query == "日語" {
                expected.push(last); // Label matches outrank even recently used path matches.
            }
            expected.extend([recent, 1]);
            expected.extend((0..).filter(|&i| i != 1).take(MAX_SHOWN - expected.len()));
            assert_eq!(found, expected);
            if query == "日語" {
                assert!(!palette.found[0].in_detail && palette.found[0].positions == [0, 2]);
                assert!(palette.found[1..].iter().all(|f| f.in_detail && f.positions == [4, 6]));
            } else {
                assert!(palette.found.iter().all(|f| !f.in_detail && f.positions.is_empty()));
            }
        }
    }

    #[test]
    fn text_typed_in_the_same_frame_as_enter_is_used() {
        let ctx = egui::Context::default();
        let theme = Theme::dark_modern();
        let item = |v: &str| Item { label: v.into(), detail: String::new(), value: v.into() };
        let frame = |palette: &mut Palette, events: Vec<egui::Event>| {
            let mut out = None;
            let input = egui::RawInput { focused: true, events, ..Default::default() };
            let mut output = ctx.run_ui(input, |ui| out = out.take().or(palette.ui(ui.ctx(), &theme, &[], false)));
            output.textures_delta.clear();
            out
        };
        let enter = egui::Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        // The same Enter that commits preedit text must not dispatch a command.
        let mut ime_palette = Palette::default();
        ime_palette.open(Mode::Commands, vec![item("日本")]);
        frame(&mut ime_palette, vec![]);
        frame(&mut ime_palette, vec![]);
        frame(&mut ime_palette, vec![egui::Event::Ime(egui::ImeEvent::Preedit { text: "に".into(), active_range_chars: None })]);
        assert!(frame(&mut ime_palette, vec![egui::Event::Ime(egui::ImeEvent::Commit("日本".into())), enter.clone()]).is_none());
        assert!(ime_palette.is_open());
        // Releasing the key and pressing Enter again must confirm normally.
        frame(&mut ime_palette, vec![egui::Event::Key {
            key: Key::Enter, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::NONE,
        }]);
        assert!(matches!(frame(&mut ime_palette, vec![enter.clone()]), Some(PaletteEvent::Chosen(Mode::Commands, _))));

        for (typed, expected) in [("b", Some("beta")), (":42", None)] {
            let mut palette = Palette::default();
            palette.open(Mode::Files, vec![item("alpha"), item("beta")]);
            frame(&mut palette, Vec::new());
            frame(&mut palette, Vec::new());
            let event = frame(&mut palette, vec![egui::Event::Text(typed.into()), enter.clone()]);
            match (event, expected) {
                (Some(PaletteEvent::Chosen(_, value)), Some(expected)) => assert_eq!(value, expected),
                (Some(PaletteEvent::GotoLine(line)), None) => assert_eq!(line, 42),
                _ => panic!("{typed}: 打った内容で確定していない"),
            }
        }
    }

    #[test]
    fn line_numbers_are_recognized_only_in_the_file_list() {
        let mut palette = Palette::default();
        palette.open(Mode::Files, Vec::new());
        palette.query = ":42".into();
        assert_eq!(palette.line_query(), Some(42));
        palette.query = ":0".into();
        assert_eq!(palette.line_query(), None);
        palette.open(Mode::Commands, Vec::new());
        palette.query = ":42".into();
        assert_eq!(palette.line_query(), None);
    }
}

#[cfg(all(test, windows))]
#[test]
fn windows_palette_path_separator_matches_both_spellings() {
    let mut a = FuzzyQuery::with_paths("src/main", true);
    assert!(a.find(r"src\main.rs").is_some());
    let mut b = FuzzyQuery::with_paths(r"src\main", true);
    assert!(b.find("src/main.rs").is_some());
    let mut command = FuzzyQuery::new("src/main");
    assert!(command.find(r"src\main.rs").is_none());
}
