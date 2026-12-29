//! ワークスペース全体の検索(担当: workbench エージェント)。
mod engine;
pub(crate) mod replace;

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
use replace::Scope;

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

pub(crate) fn replacement_id() -> Id {
    Id::unique("workspace_replace_text")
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
    search_complete: bool,
    selected: Option<(usize, usize)>,
    replacing: bool,
    replacement: String,
    replace_preview: Option<replace::Plan>,
    replace_job: Option<ReplaceJob>,
    replace_error: Option<String>,
    replace_edited: Option<Instant>,
    replace_focus_requested: bool,
    confirm_scope: Option<Scope>,
    saved_replace_selection: Vec<replace::SavedSelection>,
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

struct ReplaceJob {
    cancel: Arc<AtomicBool>,
    rx: Receiver<Result<replace::Plan, String>>,
}
impl Drop for ReplaceJob {
    fn drop(&mut self) { self.cancel.store(true, Ordering::Relaxed); }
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
    pub(crate) fn replacement_text(&self) -> Option<&str> {
        self.replacing.then_some(self.replacement.as_str())
    }
    pub(crate) fn reviewing_replacements(&self) -> bool {
        self.replace_preview.is_some() || self.replace_job.is_some()
    }

    fn clear_replacement(&mut self) {
        self.replace_job = None;
        if let Some(plan) = self.replace_preview.take() {
            self.saved_replace_selection = plan.save_selection();
        }
        self.replace_error = None;
        self.replace_edited = Some(Instant::now());
        self.confirm_scope = None;
    }

    /// 次の描画で検索ボックスにフォーカスする。
    pub fn focus(&mut self) {
        self.focus_requested = true;
    }

    pub(crate) fn focus_replace(&mut self) {
        if !self.replacing {
            self.replacing = true;
            self.clear_replacement();
        }
        self.focus_requested = true;
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, theme: &Theme, root: Option<&Path>,
        trusted: bool, auto_save: bool, dirty: &[PathBuf]) -> Vec<AppAction> {
        let mut actions = Vec::new();
        if self.root.as_deref() != root {
            self.root = root.map(Path::to_path_buf);
            self.clear();
            self.saved_replace_selection.clear();
            self.edited = Some(Instant::now());
        }
        let ctx = ui.ctx().clone();
        let enter = self.inputs(ui, theme, trusted, auto_save);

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
        if self.replacing && self.replace_ui(ui, theme, trusted, auto_save, dirty, &mut actions) {
            return actions;
        }
        self.result_list(ui, theme, &mut actions);
        actions
    }

    /// VS Code-like compact search widget: the existing search options
    /// remain next to the query, and a disclosure opens the replace field.
    fn inputs(&mut self, ui: &mut egui::Ui, theme: &Theme, trusted: bool, auto_save: bool) -> bool {
        use crate::i18n::t;
        use crate::ui::icons::Icon;
        let id = query_id();
        let mut enter = false;
        let mut changed = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let icon = if self.replacing { Icon::ChevronDown } else { Icon::ChevronRight };
            let tip = if self.replacing { t("Hide Replace") } else { t("Show Replace") };
            if widgets::sized_icon_button(ui, theme, icon, &tip, vec2(18.0, 24.0), false).clicked() {
                self.replacing = !self.replacing;
                self.replace_focus_requested = self.replacing && !self.query.is_empty();
                self.clear_replacement();
            }

            let width = (ui.available_width() - 70.0).max(32.0);
            let edit = egui::TextEdit::singleline(&mut self.query)
                .id(id).hint_text(t("Search")).margin(vec2(6.0, 4.0)).desired_width(width);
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
                self.clear_replacement();
                self.saved_replace_selection.clear();
                self.edited = Some(Instant::now());
            }
            if response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                enter = true;
                response.request_focus();
            }

            for (index, (value, option, tip)) in [
                (&mut self.case_sensitive, SearchOption::Case, crate::i18n::mark("Match Case")),
                (&mut self.whole_word, SearchOption::Word, crate::i18n::mark("Match Whole Word")),
                (&mut self.use_regex, SearchOption::Regex, crate::i18n::mark("Use Regular Expression")),
            ].into_iter().enumerate() {
                let (_, rect) = ui.allocate_space(vec2(21.0, 22.0));
                if option_button(ui, rect, theme, id.with(("option", index)), option, &crate::i18n::t_dyn(tip), *value) {
                    *value = !*value;
                    changed = true;
                }
            }
        });
        if self.replacing {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                ui.add_space(20.0);
                let id = replacement_id();
                let width = (ui.available_width() - 26.0).max(32.0);
                let edit = egui::TextEdit::singleline(&mut self.replacement)
                    .id(id).hint_text(t("Replace"))
                    .margin(vec2(6.0, 4.0)).desired_width(width).char_limit(4096);
                let output = crate::ui::search_menu_edit::show(ui, id, edit);
                if std::mem::take(&mut self.replace_focus_requested) {
                    output.response.response.request_focus();
                }
                if output.response.response.changed() { self.clear_replacement(); }
                // This button only asks for scope confirmation. Actual edits
                // cannot be applied from an incomplete or stale input state.
                let can_confirm = trusted && !auto_save && self.confirm_scope.is_none()
                    && self.replace_preview.as_ref().is_some_and(|p| p.selected_counts().0 != 0);
                let (rect, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
                if replacement_button(ui, theme, rect, id.with("replace-selected"), true,
                    &t("Replace Selected"), can_confirm) {
                    self.confirm_scope = Some(Scope::Selected);
                }
            });
        }
        if changed {
            self.clear();
            self.saved_replace_selection.clear();
            self.edited = Instant::now().checked_sub(DEBOUNCE);
            ui.ctx().request_repaint();
        }
        enter
    }

    fn clear(&mut self) {
        self.clear_replacement();
        self.job = None;
        self.results.clear();
        self.total = 0;
        self.capped = false;
        self.finished = false;
        self.search_complete = false;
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
                    self.search_complete = true;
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
                    if let Some(plan) = &mut self.replace_preview {
                        for result in &mut plan.files { result.collapsed = !collapsed; }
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
            self.clear_replacement();
            self.edited = Instant::now().checked_sub(DEBOUNCE);
            ui.ctx().request_repaint();
        }
    }


    /// Automatically preview saved-file replacement matches after typing
    /// pauses. The list stays in the search sidebar, not a second screen.
    fn replace_ui(&mut self, ui: &mut egui::Ui, theme: &Theme, trusted: bool, auto_save: bool,
        dirty: &[PathBuf], actions: &mut Vec<AppAction>) -> bool {
        use crate::i18n::{t, tf};
        let can_preview = self.search_complete && self.edited.is_none() && self.error.is_none()
            && !self.results.is_empty() && !self.capped
            && !crate::ui::search_menu_edit::composing(ui.ctx(), query_id())
            && !crate::ui::search_menu_edit::composing(ui.ctx(), replacement_id());
        if can_preview && self.replace_preview.is_none() && self.replace_job.is_none() && self.replace_error.is_none() {
            if self.replace_edited.is_none_or(|at| at.elapsed() >= DEBOUNCE) {
                self.start_replacement(ui.ctx());
            } else if let Some(at) = self.replace_edited {
                ui.ctx().request_repaint_after(DEBOUNCE.saturating_sub(at.elapsed()));
            }
        }
        if self.capped {
            ui.label(egui::RichText::new(t("Refine the search before replacing.")).small().color(theme.text_dim));
        }
        if let Some(job) = &self.replace_job {
            match job.rx.try_recv() {
                Ok(Ok(mut plan)) => {
                    for file in &mut plan.files {
                        file.collapsed = self.results.iter().find(|r| r.path == file.path).is_some_and(|r| r.collapsed);
                    }
                    plan.restore_selection(&self.saved_replace_selection);
                    self.replace_preview = Some(plan);
                    self.replace_job = None;
                }
                Ok(Err(error)) => { self.replace_error = Some(error); self.replace_job = None; }
                Err(TryRecvError::Disconnected) => {
                    self.replace_error = Some(t("Replacement preview failed.").into_owned());
                    self.replace_job = None;
                }
                Err(TryRecvError::Empty) => {
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new().size(12.0));
                        ui.label(egui::RichText::new(t("Preview Replacements")).small().color(theme.text_dim));
                    });
                    ui.ctx().request_repaint_after(Duration::from_millis(100));
                    return false;
                }
            }
        }
        if let Some(error) = &self.replace_error {
            ui.label(egui::RichText::new(error).small().color(theme.error));
        }
        let Some(plan) = &mut self.replace_preview else { return false };
        let dirty_file = |file: &replace::FileChange| dirty.iter().any(|path| path == &file.path || path == &file.physical);
        let blocked_file = |file: &replace::FileChange| file.stale || dirty_file(file);
        let mut selection_changed = false;
        for file in &mut plan.files {
            if blocked_file(file) && file.selected_count() != 0 {
                file.select_all(false);
                selection_changed = true;
            }
        }
        if selection_changed { self.confirm_scope = None; }

        let eligible = trusted && !auto_save && can_preview;
        let confirming = self.confirm_scope.is_some();
        let selectable: usize = plan.files.iter().filter(|f| !blocked_file(f)).map(|f| f.matches.len()).sum();
        let (_, selected_hits) = plan.selected_counts();
        ui.horizontal_wrapped(|ui| {
            let mut all = selected_hits == selectable && selectable > 0;
            if ui.add_enabled(!confirming && selectable > 0, egui::Checkbox::new(&mut all, t("Select all"))
                    .indeterminate(selected_hits > 0 && selected_hits < selectable)).changed() {
                for file in &mut plan.files { file.select_all(all && !blocked_file(file)); }
            }
            ui.label(egui::RichText::new(replace::summary(plan, Scope::Selected)).small().color(theme.text_dim));
        });
        if !trusted {
            ui.label(egui::RichText::new(t("Trust this folder to apply replacements.")).small().color(theme.error));
        }
        if auto_save {
            ui.label(egui::RichText::new(t("Turn off Auto Save before applying replacements.")).small().color(theme.error));
        }

        // The compact confirmation is bound to the chosen scope and current
        // preview. While it is visible, selection controls cannot broaden it.
        if let Some(scope) = self.confirm_scope {
            let (files, hits) = plan.scope_counts(scope);
            let scope_ok = match scope {
                Scope::Selected => plan.files.iter().all(|f| f.selected_count() == 0 || !blocked_file(f)),
                Scope::File(f) | Scope::Match(f, _) => plan.files.get(f).is_some_and(|file| !blocked_file(file)),
            };
            let mut apply = false;
            let mut cancel = false;
            egui::Frame::new().fill(theme.widget_bg).stroke(egui::Stroke::new(1.0, theme.widget_border))
                .corner_radius(4.0).inner_margin(egui::Margin::same(7)).show(ui, |ui| {
                    ui.label(egui::RichText::new(t("Replacement preview")).strong().color(theme.text));
                    ui.label(egui::RichText::new(replace::summary(plan, scope)).small().color(theme.text));
                    if let Scope::File(file_index) | Scope::Match(file_index, _) = scope
                        && let Some(file) = plan.files.get(file_index) {
                        let display = file.path.strip_prefix(&plan.root).unwrap_or(&file.path).display().to_string();
                        ui.add(egui::Label::new(egui::RichText::new(&display).small().strong()).truncate()).on_hover_text(&display);
                        if let Scope::Match(_, m) = scope && let Some(row) = file.matches.get(m) {
                            ui.label(egui::RichText::new(tf("Ln {line}, Col {col}", &[("line", &row.line), ("col", &row.col)])).small().color(theme.text_dim));
                        }
                    }
                    ui.label(egui::RichText::new(t("Changes open as unsaved editors. Review them, then Save or Save All.")).small().color(theme.text_dim));
                    ui.horizontal_wrapped(|ui| {
                        apply = ui.add_enabled_ui(eligible && scope_ok && files > 0 && hits > 0, |ui|
                            widgets::compact_button_variant(ui, theme, &t("Apply to Unsaved Editors"), widgets::Variant::Primary)).inner.clicked();
                        cancel = widgets::compact_button_variant(ui, theme, &t("Cancel"), widgets::Variant::Secondary).clicked();
                    });
                });
            if cancel { self.confirm_scope = None; }
            if apply {
                match plan.prepare_scope(scope) {
                    Ok(review) => {
                        // Keep the visible list and other choices. Submitted
                        // targets become stale immediately, even if preflight
                        // later refuses them, and must be explicitly refreshed.
                        plan.mark_submitted(&review);
                        self.confirm_scope = None;
                        actions.push(AppAction::ApplyWorkspaceReplace(Box::new(review)));
                        return true;
                    }
                    Err(error) => { self.confirm_scope = None; self.replace_error = Some(error); }
                }
            }
        }

        let mut requested = None;
        let row_count = plan.files.iter().map(|f| 1 + if f.collapsed { 0 } else { f.matches.len() }).sum::<usize>() + plan.excluded.len();
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical().id_salt("search_results").auto_shrink(false)
            .show_rows(ui, ROW_HEIGHT, row_count, |ui, range| {
                let mut first = 0;
                for (f, file) in plan.files.iter_mut().enumerate() {
                    let end = first + 1 + if file.collapsed { 0 } else { file.matches.len() };
                    let blocked = blocked_file(file);
                    let id = Id::unique(("replace_file", &file.path));
                    for row in range.start.max(first)..range.end.min(end) {
                        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::hover());
                        let y = rect.center().y;
                        let x = rect.left();
                        let right = rect.right();
                        let painter = ui.painter();
                        if ui.rect_contains_pointer(rect) {
                            painter.rect_filled(rect, 2.0, theme.hover);
                        }
                        let button = egui::Rect::from_center_size(pos2(right - 10.0, y), vec2(20.0, ROW_HEIGHT));
                        if row == first {
                            if replacement_button(ui, theme, button, id.with("replace-file"), true, &t("Replace in File"),
                                eligible && !blocked && !confirming) { requested = Some(Scope::File(f)); }
                            let toggle = egui::Rect::from_min_max(rect.min, pos2(x + 14.0, rect.bottom()));
                            let resp = ui.interact(toggle, id.with("collapse"), Sense::click());
                            icons::chevron(ui.painter(), pos2(x + 6.0, y), !file.collapsed, theme.text_dim);
                            if resp.clicked() { file.collapsed = !file.collapsed; }
                            let mut all = file.selected_count() == file.matches.len();
                            let mixed = file.selected_count() > 0 && !all;
                            let check = egui::Rect::from_center_size(pos2(x + 22.0, y), vec2(18.0, ROW_HEIGHT));
                            if replacement_checkbox(ui, theme, check, id.with("select-file"),
                                (all, mixed), !confirming && !blocked, &t("Select file")) {
                                all = !all;
                                file.select_all(all);
                            }
                            let relative = file.path.strip_prefix(&plan.root).unwrap_or(&file.path);
                            let name = relative.file_name().unwrap_or_default().to_string_lossy();
                            let dir = relative.parent().map(|p| p.to_string_lossy()).unwrap_or_default();
                            let title = if file.stale { format!("{name}  ·  {}", t("Refresh required")) }
                                else if blocked { format!("{name}  ·  {}", t("Unsaved editor")) }
                                else if dir.is_empty() { name.to_string() } else { format!("{name}  {dir}") };
                            let cx = right - 35.0;
                            icons::file(ui.painter(), pos2(x + 40.0, y), &name);
                            let label_x = x + 51.0;
                            let label = widgets::fit(ui.painter(), &title, FontId::proportional(12.5),
                                if blocked || !file.selected { theme.text_dim } else { theme.text }, (cx - 13.0 - label_x).max(1.0));
                            ui.painter().galley(pos2(label_x, y - label.size().y / 2.0), label, theme.text);
                            widgets::badge(ui.painter(), pos2(cx, y), file.matches.len(), theme.badge_bg, theme.badge_fg);
                            let title_rect = egui::Rect::from_min_max(pos2(x + 34.0, rect.top()), pos2(cx + 11.0, rect.bottom()));
                            let response = ui.interact(title_rect, id.with("title"), Sense::click()).on_hover_text(relative.display().to_string());
                            if response.clicked() { file.collapsed = !file.collapsed; }
                        } else {
                            let m = row - first - 1;
                            if replacement_button(ui, theme, button, id.with(("replace-match", m)), false, &t("Replace this Match"),
                                eligible && !blocked && !confirming) { requested = Some(Scope::Match(f, m)); }
                            let mut selected = file.selected && file.matches[m].selected;
                            let check = egui::Rect::from_center_size(pos2(x + 34.0, y), vec2(18.0, ROW_HEIGHT));
                            if replacement_checkbox(ui, theme, check, id.with(("select-match", m)),
                                (selected, false), !confirming && !blocked, &t("Select match")) {
                                selected = !selected;
                                file.matches[m].selected = selected;
                                file.selected = file.matches.iter().any(|r| r.selected);
                            }
                            let item = &file.matches[m];
                            let content = egui::Rect::from_min_max(pos2(x + 46.0, rect.top()), pos2(button.left() - 2.0, rect.bottom()));
                            let galley = inline_replace_galley(ui.painter(), theme, file, item, selected, content.width().max(1.0));
                            let at = pos2(content.left(), y - galley.size().y / 2.0);
                            ui.painter().with_clip_rect(content.intersect(ui.clip_rect())).galley(at, galley, theme.text);
                            let resp = ui.interact(content, id.with(("navigate-match", m)), if file.stale { Sense::hover() } else { Sense::click() }).on_hover_ui(|ui| {
                                ui.label(tf("Ln {line}, Col {col}", &[("line", &item.line), ("col", &item.col)]));
                                ui.label(egui::RichText::new(&item.before).color(theme.git_deleted));
                                ui.label(egui::RichText::new(&item.after).color(theme.git_added));
                            });
                            if !file.stale && resp.clicked() {
                                actions.push(AppAction::OpenFileAt { path: file.path.clone(), line: item.line, col: item.col });
                            }
                        }
                    }
                    first = end;
                }
                for (index, (path, reason)) in plan.excluded.iter().enumerate() {
                    if !range.contains(&(first + index)) { continue; }
                    let name = replace::visible_text(&path.strip_prefix(&plan.root).unwrap_or(path).to_string_lossy());
                    ui.add(egui::Label::new(egui::RichText::new(tf("Skipped {file}: {reason}",
                        &[("file", &name), ("reason", reason)])).small().color(theme.text_dim)).truncate());
                }
            });
        for preview in &plan.files {
            if let Some(result) = self.results.iter_mut().find(|r| r.path == preview.path) { result.collapsed = preview.collapsed; }
        }
        if let Some(scope) = requested { self.confirm_scope = Some(scope); }
        true
    }

    fn start_replacement(&mut self, ctx: &egui::Context) {
        self.clear_replacement();
        self.replace_edited = None;
        let Some(root) = self.root.clone() else { return };
        let Ok(needle) = Needle::with_options(&self.query, self.case_sensitive, self.whole_word, self.use_regex) else { return };
        let paths = self.results.iter().map(|f| f.path.clone()).collect();
        let replacement = self.replacement.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let (flag, ctx) = (cancel.clone(), ctx.clone());
        let (tx, rx) = channel();
        schedule_search(&self.workers, move || {
            let result = replace::build(root, paths, &needle, &replacement, &flag);
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        self.replace_job = Some(ReplaceJob { cancel, rx });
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

fn replacement_button(ui: &mut egui::Ui, theme: &Theme, rect: egui::Rect, id: Id,
    all: bool, tip: &str, enabled: bool) -> bool {
    let response = ui.interact(rect, id, if enabled { Sense::click() } else { Sense::hover() })
        .on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand);
    let color = if !enabled { theme.text_dim.gamma_multiply(0.4) }
        else if response.hovered() { theme.text } else { theme.text_dim };
    if enabled && response.hovered() { ui.painter().rect_filled(rect.shrink(1.0), 3.0, theme.selection); }
    crate::editor::paint_replace_icon(ui.painter(), rect, all, color);
    if response.has_focus() { widgets::focus_ring(ui.painter(), theme, rect.shrink(2.0), 3.0); }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, tip));
    enabled && response.clicked()
}

fn replacement_checkbox(ui: &mut egui::Ui, theme: &Theme, rect: egui::Rect, id: Id,
    state: (bool, bool), enabled: bool, tip: &str) -> bool {
    let (checked, mixed) = state;
    let response = ui.interact(rect, id, if enabled { Sense::click() } else { Sense::hover() })
        .on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand);
    let square = egui::Rect::from_center_size(rect.center(), vec2(12.0, 12.0));
    let color = if enabled { theme.text } else { theme.text_dim };
    let fill = if response.hovered() && enabled { theme.hover } else { theme.widget_bg };
    let painter = ui.painter();
    painter.rect(square, 2.0, fill, egui::Stroke::new(1.0, theme.widget_border), egui::StrokeKind::Inside);
    if checked || mixed {
        let at = square.center();
        let stroke = egui::Stroke::new(1.3, color);
        if mixed { painter.line_segment([at - vec2(3.0, 0.0), at + vec2(3.0, 0.0)], stroke); }
        else {
            painter.line_segment([at + vec2(-3.0, 0.0), at + vec2(-0.8, 2.4)], stroke);
            painter.line_segment([at + vec2(-0.8, 2.4), at + vec2(3.5, -2.8)], stroke);
        }
    }
    if response.has_focus() { widgets::focus_ring(painter, theme, square, 2.0); }
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, enabled, checked, tip));
    enabled && response.clicked()
}

fn inline_piece(text: &str, limit: usize) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    for c in chars.by_ref().take(limit) {
        match c {
            '\n' => out.push('↵'),
            '\t' => out.push('⇥'),
            c if c.is_control() || crate::i18n::is_hidden(c) => out.extend(c.escape_unicode()),
            c => out.push(c),
        }
    }
    if chars.next().is_some() { out.push('…'); }
    out
}

fn inline_replace_galley(painter: &egui::Painter, theme: &Theme, file: &replace::FileChange,
    row: &replace::PreviewRow, selected: bool, width: f32) -> Arc<egui::Galley> {
    let before = &file.original[..row.old_span.start];
    let begin = before.char_indices().rev().take_while(|(_, c)| *c != '\n').take(22)
        .last().map_or(before.len(), |(i, _)| i);
    let after = &file.original[row.old_span.end..];
    let context = after.char_indices().take_while(|(_, c)| *c != '\n').take(65)
        .last().map_or("", |(i, c)| &after[..i + c.len_utf8()]);
    let mut prefix = inline_piece(&before[begin..], 22);
    if begin > 0 && !before[..begin].ends_with('\n') { prefix.insert(0, '…'); }
    let removed = inline_piece(&file.original[row.old_span.clone()], 80);
    let inserted = inline_piece(&file.text[row.new_span.clone()], 80);
    let suffix = inline_piece(context, 65);
    let font = FontId::proportional(12.5);
    let plain = format(font.clone(), theme.text_dim);
    let old_color = if selected { theme.git_deleted } else { theme.text_dim };
    let new_color = if selected { theme.git_added } else { theme.text_dim };
    let mut old = format(font.clone(), old_color);
    old.strikethrough = egui::Stroke::new(1.0, old_color);
    if selected { old.background = old_color.gamma_multiply(0.14); }
    let mut new = format(font.clone(), new_color);
    if selected { new.background = new_color.gamma_multiply(0.16); }
    let center = painter.layout_no_wrap(format!("{removed}{inserted}"), font.clone(), theme.text);
    let prefix_width = painter.layout_no_wrap(prefix.clone(), font.clone(), theme.text_dim).size().x;
    let reserve = (width - center.size().x - 8.0).max(0.0);
    if prefix_width > reserve {
        // In a narrow sidebar keep the pending edit at the left, not hidden
        // behind context. The full before/after pair is always hoverable.
        prefix.clear();
    }
    let mut job = LayoutJob::default();
    job.append(&prefix, 0.0, plain.clone());
    job.append(&removed, 0.0, old);
    if !inserted.is_empty() { job.append(&inserted, 2.0, new); }
    job.append(&suffix, 0.0, plain);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    painter.layout_job(job)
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
