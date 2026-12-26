//! ワークスペース全体の検索(担当: workbench エージェント)。
mod engine;

pub(crate) use engine::{fold, is_generated};

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

use eframe::egui::{self, FontId, Id, Key, Sense, TextFormat, pos2, text::LayoutJob, vec2};

use crate::commands::AppAction;
use crate::explorer::icons;
use crate::theme::Theme;
use crate::ui::widgets;
use engine::{Match, Msg, Needle};

const ROW_HEIGHT: f32 = 22.0;
/// 入力が止まってから検索を始めるまでの時間。
const DEBOUNCE: Duration = Duration::from_millis(250);

#[derive(Clone, Copy)]
pub(crate) enum SearchOption {
    Case,
    Word,
    Regex,
}

/// Shared Aa / whole-word / .* controls for Find and Workspace Search.
/// Their input and shortcut behavior belongs to the calling view.
pub(crate) fn option_button(
    ui: &mut egui::Ui, rect: egui::Rect, theme: &Theme, id: Id,
    option: SearchOption, tip: &str, on: bool,
) -> bool {
    let response = ui.interact(rect, id, Sense::click())
        .on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand);
    let painter = ui.painter();
    if on {
        painter.rect(rect, 4.0, theme.accent.gamma_multiply(0.35),
            egui::Stroke::new(1.0, theme.focus_border), egui::StrokeKind::Inside);
    } else if response.hovered() {
        painter.rect_filled(rect, 4.0, theme.raised(theme.popup_bg, 0.1));
    }
    if response.has_focus() {
        widgets::focus_ring(painter, theme, rect.shrink(2.0), 4.0);
    }
    let color = theme.text;
    let center = rect.center();
    match option {
        SearchOption::Case | SearchOption::Regex => {
            let label = if matches!(option, SearchOption::Case) { "Aa" } else { ".*" };
            painter.text(center, egui::Align2::CENTER_CENTER, label, FontId::proportional(12.0), color);
        }
        SearchOption::Word => {
            painter.text(center + vec2(0.0, -1.5), egui::Align2::CENTER_CENTER, "ab", FontId::proportional(11.0), color);
            let stroke = egui::Stroke::new(1.3, color);
            for (a, b) in [((-7.0, 4.0), (-7.0, 6.5)), ((-7.0, 6.5), (7.0, 6.5)), ((7.0, 6.5), (7.0, 4.0))] {
                painter.line_segment([center + vec2(a.0, a.1), center + vec2(b.0, b.1)], stroke);
            }
        }
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), on, tip));
    response.clicked()
}

/// 検索語の入力欄。
pub fn query_id() -> Id {
    Id::unique("search_query")
}

#[derive(Default)]
pub struct SearchPanel {
    query: String,
    case_sensitive: bool,
    whole_word: bool,
    use_regex: bool,
    /// 正規表現が不正なときの理由。
    error: Option<String>,
    focus_requested: bool,
    /// 最後に入力が変わった時刻。検索を始めたら None。
    edited: Option<Instant>,
    /// 今の結果がどのフォルダーのものか。
    root: Option<PathBuf>,
    job: Option<Job>,
    workers: Arc<Mutex<Workers>>,
    results: Vec<FileResult>,
    total: usize,
    capped: bool,
    /// 検索を最後まで終えたか。
    finished: bool,
    selected: Option<(usize, usize)>,
}

/// Coalesce superseded requests instead of spawning unbounded readers on slow mounts.
#[derive(Default)]
struct Workers {
    active: usize,
    latest: Option<Box<dyn FnOnce() + Send>>,
}

fn schedule_search(workers: &Arc<Mutex<Workers>>, work: impl FnOnce() + Send + 'static) {
    let mut state = workers.lock().unwrap_or_else(|e| e.into_inner());
    state.latest = Some(Box::new(work));
    if state.active >= 2 { return; }
    state.active += 1;
    drop(state);
    let workers = Arc::clone(workers);
    std::thread::spawn(move || loop {
        let mut state = workers.lock().unwrap_or_else(|e| e.into_inner());
        let Some(work) = state.latest.take() else { state.active -= 1; break };
        drop(state);
        work();
    });
}

/// 実行中の検索。破棄するとスレッドにキャンセルを伝える。
struct Job {
    cancel: Arc<AtomicBool>,
    rx: Receiver<Msg>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

struct FileResult {
    path: PathBuf,
    name: String,
    dir: String,
    matches: Vec<Match>,
    collapsed: bool,
    first_row: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    File(usize),
    Match(usize, usize),
}

fn index_result_rows(files: &mut [FileResult]) -> usize {
    crate::ui::grouped_rows::index_rows(files, |file, row| {
        file.first_row = row;
        if file.collapsed { 0 } else { file.matches.len() }
    })
}

fn visible_result_rows(files: &[FileResult], range: Range<usize>) -> impl Iterator<Item = Row> {
    crate::ui::grouped_rows::visible_rows(files, range, |file| file.first_row)
        .map(|(file, item)| match item {
            Some(item) => Row::Match(file, item),
            None => Row::File(file),
        })
}

impl SearchPanel {
    pub(crate) fn query_text(&self) -> &str { &self.query }

    /// 次の描画で検索ボックスにフォーカスする。
    pub fn focus(&mut self) {
        self.focus_requested = true;
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, theme: &Theme, root: Option<&Path>) -> Vec<AppAction> {
        let mut actions = Vec::new();
        if self.root.as_deref() != root {
            self.root = root.map(Path::to_path_buf);
            self.clear();
            self.edited = Some(Instant::now());
        }
        let ctx = ui.ctx().clone();
        let enter = self.inputs(ui, theme);

        if root.is_none() {
            ui.add_space(8.0);
            ui.add(egui::Label::new(egui::RichText::new(crate::i18n::t("Open a folder to search the files in it.")).color(theme.text_dim)).wrap());
            ui.add_space(6.0);
            if widgets::button(ui, theme, &crate::i18n::t("Open Folder"), true).clicked() {
                actions.push(AppAction::RunCommand("file.openFolder".into()));
            }
            return actions;
        }
        if let Some(error) = &self.error {
            ui.add(egui::Label::new(egui::RichText::new(error).color(theme.error)).wrap());
        }

        match self.edited {
            _ if enter => self.start(&ctx),
            Some(at) if at.elapsed() >= DEBOUNCE => self.start(&ctx),
            Some(at) => ctx.request_repaint_after(DEBOUNCE.saturating_sub(at.elapsed())),
            None => {}
        }
        self.receive(&ctx);
        self.status(ui, theme);
        self.result_list(ui, theme, &mut actions);
        actions
    }

    /// 検索欄を描く。Enter が押されたら true。
    fn inputs(&mut self, ui: &mut egui::Ui, theme: &Theme) -> bool {
        let id = query_id();
        let mut enter = false;
        let edit = egui::TextEdit::singleline(&mut self.query)
            .id(id)
            .hint_text(crate::i18n::t("Search"))
            .margin(vec2(8.0, 4.0))
            .desired_width(f32::INFINITY);
        let mut output = crate::ui::search_menu_edit::show(ui, id, edit);
        let response = &output.response.response;
        if std::mem::take(&mut self.focus_requested) {
            response.request_focus();
            use egui::text::{CCursor, CCursorRange};
            let end = CCursor::new(self.query.chars().count());
            output.state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(0), end)));
            output.state.clone().store(ui.ctx(), id);
        }
        if response.changed() {
            self.edited = Some(Instant::now());
        }
        if response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            enter = true;
            response.request_focus();
        }

        let mut changed = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (index, (value, option, tip)) in [
                (&mut self.case_sensitive, SearchOption::Case, crate::i18n::mark("Match Case")),
                (&mut self.whole_word, SearchOption::Word, crate::i18n::mark("Match Whole Word")),
                (&mut self.use_regex, SearchOption::Regex, crate::i18n::mark("Use Regular Expression")),
            ].into_iter().enumerate() {
                let (_, rect) = ui.allocate_space(vec2(22.0, 20.0));
                if option_button(ui, rect, theme, id.with(("option", index)), option, &crate::i18n::t_dyn(tip), *value) {
                    *value = !*value;
                    changed = true;
                }
            }
        });
        if changed {
            self.clear();
            self.edited = Instant::now().checked_sub(DEBOUNCE);
            ui.ctx().request_repaint();
        }
        enter
    }

    fn clear(&mut self) {
        self.job = None;
        self.results.clear();
        self.total = 0;
        self.capped = false;
        self.finished = false;
        self.selected = None;
        self.error = None;
    }

    fn start(&mut self, ctx: &egui::Context) {
        self.edited = None;
        self.clear();
        let Some(root) = self.root.clone() else { return };
        if self.query.is_empty() {
            return;
        }
        let needle = match Needle::with_options(&self.query, self.case_sensitive, self.whole_word, self.use_regex) {
            Ok(needle) => needle,
            Err(error) => {
                self.error = Some(crate::i18n::tf("Invalid regular expression: {error}", &[("error", &error)]));
                return;
            }
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = channel();
        let (flag, ctx) = (cancel.clone(), ctx.clone());
        schedule_search(&self.workers, move || {
            engine::run(&root, &needle, &flag, |msg| {
                let sent = tx.send(msg).is_ok();
                ctx.request_repaint();
                sent
            });
            ctx.request_repaint();
        });
        self.job = Some(Job { cancel, rx });
    }

    fn receive(&mut self, ctx: &egui::Context) {
        let Some(job) = &self.job else { return };
        // 1 フレームで取り込む量を制限して、UI を止めない。
        for _ in 0..200 {
            match job.rx.try_recv() {
                Ok(Msg::File(hit)) => {
                    let root = self.root.as_deref().unwrap_or(Path::new(""));
                    let relative = hit.path.strip_prefix(root).unwrap_or(&hit.path);
                    let name = relative.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    let dir = relative.parent().map(|p| p.display().to_string()).unwrap_or_default();
                    self.total += hit.matches.len();
                    self.results.push(FileResult {
                        path: hit.path,
                        name,
                        dir,
                        matches: hit.matches,
                        collapsed: false,
                        first_row: 0,
                    });
                }
                Ok(Msg::Done { capped }) => {
                    self.capped = capped;
                    self.finished = true;
                    self.job = None;
                    return;
                }
                Err(TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(100));
                    return;
                }
                Err(TryRecvError::Disconnected) => {
                    self.finished = true;
                    self.job = None;
                    return;
                }
            }
        }
        ctx.request_repaint();
    }

    fn status(&mut self, ui: &mut egui::Ui, theme: &Theme) {
        if self.query.is_empty() || self.edited.is_some() || self.error.is_some() {
            return;
        }
        let mut refresh = false;
        ui.horizontal_wrapped(|ui| {
            let text = if self.job.is_some() {
                ui.add(egui::Spinner::new().size(12.0));
                crate::i18n::tf("Searching… {count} results", &[("count", &self.total)])
            } else if self.total == 0 && self.finished {
                crate::i18n::t("No results").into_owned()
            } else {
                crate::i18n::tf("{count} results in {files} files", &[("count", &self.total), ("files", &self.results.len())])
            };
            ui.label(egui::RichText::new(text).small().color(theme.text_dim));
            // Wrap whole link widgets to the next row, not the last glyph of a link.
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            let link_color = theme.accent_text(theme.side_bar);
            if self.job.is_none() && ui.link(egui::RichText::new(crate::i18n::t("Search Again")).small().color(link_color)).clicked() {
                refresh = true;
            }
            if !self.results.is_empty() {
                let collapsed = self.results.iter().all(|r| r.collapsed);
                let label = if collapsed { crate::i18n::t("Expand") } else { crate::i18n::t("Collapse") };
                if ui.link(egui::RichText::new(label).small().color(link_color)).clicked() {
                    for result in &mut self.results {
                        result.collapsed = !collapsed;
                    }
                }
            }
        });
        if self.capped {
            let notice = crate::i18n::tf(
                "Too many results. Only the first {count} are shown. Refine your search.",
                &[("count", &engine::MAX_MATCHES)],
            );
            ui.label(egui::RichText::new(notice).small().color(ui.visuals().warn_fg_color));
        }
        if refresh {
            self.edited = Instant::now().checked_sub(DEBOUNCE);
            ui.ctx().request_repaint();
        }
    }

    fn result_list(&mut self, ui: &mut egui::Ui, theme: &Theme, actions: &mut Vec<AppAction>) {
        let row_count = index_result_rows(&mut self.results);
        let mut clicked = None;
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical().id_salt("search_results").auto_shrink(false).show_rows(
            ui,
            ROW_HEIGHT,
            row_count,
            |ui, range| {
                for row in visible_result_rows(&self.results, range) {
                    let size = vec2(ui.available_width(), ROW_HEIGHT);
                    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
                    let selected = matches!(row, Row::Match(f, m) if self.selected == Some((f, m)));
                    if selected {
                        ui.painter().rect_filled(rect, 2.0, theme.selection);
                    } else if resp.hovered() {
                        ui.painter().rect_filled(rect, 2.0, theme.hover);
                    }
                    let y = rect.center().y;
                    match row {
                        Row::File(f) => {
                            let file = &self.results[f];
                            let painter = ui.painter();
                            icons::chevron(painter, pos2(rect.left() + 6.0, y), !file.collapsed, theme.text_dim);
                            let center = pos2(rect.right() - 14.0, y);
                            widgets::badge(painter, center, file.matches.len(), theme.badge_bg, theme.badge_fg);
                            icons::file(painter, pos2(rect.left() + 22.0, y), &file.name);
                            let x = rect.left() + 34.0;
                            let clip = rect.with_max_x(center.x - 16.0).intersect(painter.clip_rect());
                            let room = (clip.right() - x).max(0.0);
                            let dir_font = FontId::proportional(11.5);
                            let dir = widgets::fit(painter, &file.dir, dir_font.clone(), theme.text_dim, room * 0.35);
                            let gap = if file.dir.is_empty() { 0.0 } else { 8.0 };
                            let name = widgets::fit(painter, &file.name, FontId::proportional(13.0), theme.text,
                                room - dir.size().x - gap);
                            let dir_x = x + name.size().x + gap;
                            let painter = painter.with_clip_rect(clip);
                            painter.galley(pos2(x, y - name.size().y / 2.0), name, theme.text);
                            if gap > 0.0 {
                                let dir = if dir.elided {
                                    widgets::fit(&painter, &file.dir, dir_font, theme.text_dim, clip.right() - dir_x)
                                } else { dir };
                                painter.galley(pos2(dir_x, y - dir.size().y / 2.0), dir, theme.text_dim);
                            }
                        }
                        Row::Match(f, m) => {
                            let hit = &self.results[f].matches[m];
                            let left = rect.left() + 34.0;
                            let room = (rect.right() - 4.0 - left).max(1.0);
                            let galley = match_galley(ui.painter(), theme, hit, room);
                            let at = pos2(left, y - galley.size().y / 2.0);
                            ui.painter().with_clip_rect(rect.intersect(ui.clip_rect())).galley(at, galley, theme.text);
                        }
                    }
                    let resp = match row {
                        Row::File(f) => resp.on_hover_text(self.results[f].path.display().to_string()),
                        Row::Match(f, m) => resp.on_hover_ui(|ui| {
                            let hit = &self.results[f].matches[m];
                            ui.label(crate::i18n::tf("Ln {line}, Col {col}", &[("line", &hit.line), ("col", &hit.col)]));
                            ui.add(egui::Label::new(&hit.preview).wrap());
                        }),
                    };
                    if resp.clicked() {
                        clicked = Some(row);
                    }
                }
            },
        );
        match clicked {
            Some(Row::File(f)) => self.results[f].collapsed = !self.results[f].collapsed,
            Some(Row::Match(f, m)) => {
                self.selected = Some((f, m));
                let file = &self.results[f];
                let hit = &file.matches[m];
                actions.push(AppAction::OpenFileAt { path: file.path.clone(), line: hit.line, col: hit.col });
            }
            None => return,
        }
        ui.ctx().request_repaint();
    }
}

fn match_galley(painter: &egui::Painter, theme: &Theme, hit: &Match, width: f32) -> Arc<egui::Galley> {
    let font = FontId::proportional(12.5);
    let mut marked = format(font.clone(), theme.text);
    marked.background = theme.find_match_current;
    let plain = format(font.clone(), theme.text_dim);
    let Range { start, end } = hit.highlight;
    let build = |from, ellipsis, truncate| {
        let mut job = LayoutJob::default();
        if ellipsis { job.append("…", 0.0, plain.clone()); }
        job.append(&hit.preview[from..start], 0.0, plain.clone());
        job.append(&hit.preview[start..end], 0.0, marked.clone());
        job.append(&hit.preview[end..], 0.0, plain.clone());
        if truncate {
            job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(1.0));
        }
        painter.layout_job(job)
    };
    let full = build(0, false, false);
    if full.size().x <= width {
        return full;
    }

    // Use the actual font (including proportional/CJK fallback glyphs) rather
    // than a guessed character count. Do at most one additional layout for a
    // visible result row; the search worker's bounded preview stays unchanged.
    let ellipsis = painter.layout_no_wrap("…".into(), font, theme.text_dim).size().x;
    let (from, show_ellipsis) = engine::fit_preview_start(hit, width, ellipsis,
        |index| full.pos_from_cursor(egui::text::CCursor::new(index)).left());
    build(from, show_ellipsis, true)
}

fn format(font: FontId, color: egui::Color32) -> TextFormat {
    TextFormat { font_id: font, color, ..Default::default() }
}

#[cfg(test)]
mod worker_tests {
    use super::*;

    #[test]
    fn result_rows_keep_file_and_match_indices_when_collapsed() {
        let file = |name: &str, count, collapsed| FileResult {
            path: PathBuf::from(name), name: name.into(), dir: String::new(),
            matches: (0..count).map(|i| Match {
                line: i + 1, col: 1, preview: "x".into(), highlight: 0..1,
            }).collect(), collapsed, first_row: 0,
        };
        let mut files = [file("a", 3, false), file("b", 2, true), file("c", 1, false)];
        assert_eq!(index_result_rows(&mut files), 7);
        assert_eq!(visible_result_rows(&files, 2..7).collect::<Vec<_>>(), [
            Row::Match(0, 1), Row::Match(0, 2), Row::File(1), Row::File(2), Row::Match(2, 0),
        ]);
        files[0].collapsed = true;
        files[1].collapsed = false;
        assert_eq!(index_result_rows(&mut files), 6);
        assert_eq!(visible_result_rows(&files, 0..6).collect::<Vec<_>>(), [
            Row::File(0), Row::File(1), Row::Match(1, 0), Row::Match(1, 1),
            Row::File(2), Row::Match(2, 0),
        ]);
        assert_eq!(visible_result_rows(&[], 0..0).next(), None);
    }

    #[test]
    fn result_galley_keeps_match_glyphs_on_screen_with_narrow_prefix() {
        let ctx = egui::Context::default();
        let theme = Theme::dark_modern();
        let prefix = "W".repeat(24);
        let hit = Match {
            line: 1, col: 25,
            preview: format!("{prefix}MARK{}", "suffix".repeat(12)),
            highlight: prefix.len()..prefix.len() + 4,
        };
        let mut output = ctx.run_ui(Default::default(), |ui| {
            for width in [100.0, 160.0, 230.0] {
                let galley = match_galley(ui.painter(), &theme, &hit, width);
                assert!(galley.size().x <= width + 1.0);
                let painted: String = galley.rows[0].glyphs.iter().map(|glyph| glyph.chr).collect();
                assert!(painted.contains("MARK"), "{width}: {painted}");
            }
        });
        output.textures_delta.clear();
    }

    #[test]
    fn saturated_readers_keep_only_the_latest_pending_search() {
        let workers = Arc::new(Mutex::new(Workers::default()));
        let (ready_tx, ready_rx) = channel();
        let mut release = Vec::new();
        for _ in 0..2 {
            let (tx, rx) = channel::<()>();
            release.push(tx);
            let ready = ready_tx.clone();
            schedule_search(&workers, move || { ready.send(()).unwrap(); let _ = rx.recv(); });
            ready_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        let (done_tx, done_rx) = channel();
        for generation in 0..10 {
            let done = done_tx.clone();
            schedule_search(&workers, move || { done.send(generation).unwrap(); });
        }
        drop(done_tx);
        drop(release);
        assert_eq!(done_rx.recv_timeout(Duration::from_secs(5)).unwrap(), 9);
        assert!(matches!(done_rx.recv_timeout(Duration::from_secs(5)), Err(std::sync::mpsc::RecvTimeoutError::Disconnected)));
    }
}
