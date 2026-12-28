//! サイドバーの「ソース管理」。
use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

use eframe::egui::text::{LayoutJob, TextFormat, TextWrapping};
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Frame, Id, Key, Layout, Modifiers, Rect,
    Response, RichText, Sense, Shape, Stroke, StrokeKind, pos2, vec2,
};

use super::icons::{self, BUTTON_SIZE, Icon};
use super::status::{Commit, Entry, Snapshot};
use super::{CommitFiles, FileStatus, GitAction, GitState, Repo};
use crate::commands::AppAction;
use crate::i18n::{mark, t, t_dyn, tf};
use crate::theme::Theme;

// Convert shortcut tokens before substituting an arbitrary Git branch name.
fn commit_branch_hint(template: std::borrow::Cow<'_, str>, branch: &str) -> String {
    crate::i18n::substitute(&crate::shortcuts::native_hint(template), &[("branch", &branch)])
}

#[cfg(test)]
#[test]
fn commit_key_hint_does_not_rewrite_a_branch_name() {
    let branch = "feature/Ctrl+Enter";
    let hint = commit_branch_hint("Message (Ctrl+Enter to commit on {branch})".into(), branch);
    assert!(hint.ends_with("feature/Ctrl+Enter)"));
    let key = if cfg!(target_os = "macos") { "Cmd+Enter" } else { "Ctrl+Enter" };
    assert!(hint.starts_with(&format!("Message ({key} ")));
}
const ROW_HEIGHT: f32 = 23.0;
/// 一度に並べるファイルの数の上限。
const MAX_ROWS: usize = 2000;
/// これより長引く操作は、実行中であることと中止の方法を出す。
const SLOW: std::time::Duration = std::time::Duration::from_millis(600);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Section {
    Conflicts,
    Staged,
    Changes,
    History,
}

#[derive(Default)]
pub struct PanelState {
    pub message: String,
    amend: Option<Amend>,
    /// IME の変換中。
    composing: bool,
    pub focus_commit: bool,
    /// 空のままコミットしようとした。
    pub hint_message: bool,
    collapsed: HashSet<Section>,
    selected: Option<(Section, String)>,
}

struct Amend {
    /// 「直前のコミットを修正」を選んだときのコミット。
    id: String,
    /// 空欄に自動で入れたメッセージ。手入力の下書きは解除しても残す。
    prefilled: Option<String>,
}

impl PanelState {
    pub(super) fn amend_target(&self) -> Option<&str> {
        self.amend.as_ref().map(|a| a.id.as_str())
    }

    pub(super) fn set_amend(&mut self, commit: Option<&Commit>) {
        if let Some(previous) = self.amend.take().and_then(|a| a.prefilled)
            && self.message == previous
        {
            self.message.clear();
        }
        if let Some(commit) = commit {
            let prefilled = self.message.is_empty().then(|| {
                self.message.clone_from(&commit.message);
                commit.message.clone()
            });
            self.amend = Some(Amend { id: commit.id.clone(), prefilled });
        }
    }
}

fn message_id() -> Id {
    Id::unique("git-commit-message")
}

impl GitState {
    /// サイドバーの「ソース管理」。
    pub fn sidebar_ui(&mut self, ui: &mut egui::Ui, theme: &Theme) -> Vec<AppAction> {
        let mut actions = Vec::new();
        if self.root.is_none() {
            ui.label(RichText::new(t("No folder is open.")).color(theme.text_dim));
            ui.add_space(8.0);
            if wide_button(ui, theme, &t("Open Folder"), None).clicked() {
                actions.push(AppAction::RunCommand("file.openFolder".into()));
            }
            return actions;
        }
        match &self.repo {
            Repo::Loading => {
                ui.label(RichText::new(t("Loading Git status…")).color(theme.text_dim));
            }
            Repo::Failed(error) => {
                ui.label(RichText::new(t("Cannot load Git status.")).color(theme.error));
                ui.add_space(4.0);
                ui.add(egui::Label::new(RichText::new(error).color(theme.text_dim).small()).wrap());
                ui.add_space(8.0);
                if wide_button(ui, theme, &t("Retry"), Some(Icon::Refresh)).clicked() {
                    actions.push(AppAction::Git(GitAction::Refresh));
                }
            }
            Repo::Missing => init_view(ui, theme, &mut actions),
            Repo::Ready(snapshot) => {
                let snapshot = snapshot.clone();
                self.header(ui, theme, &snapshot, &mut actions);
                ui.add_space(6.0);
                self.commit_area(ui, theme, &snapshot, &mut actions);
                ui.add_space(6.0);
                self.lists(ui, theme, &snapshot, &mut actions);
            }
        }
        actions
    }

    /// ブランチの名前と、更新・その他の操作。
    fn header(&mut self, ui: &mut egui::Ui, theme: &Theme, snapshot: &Snapshot, actions: &mut Vec<AppAction>) {
        let head = &snapshot.head;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let room = (ui.available_width() - 2.0 * BUTTON_SIZE - 8.0).max(60.0);
            let mut label = if head.detached { format!("({})", head.name) } else { head.name.clone() };
            if head.unborn {
                label.push_str(&format!(" {}", t("(no commits)")));
            }
            let mut tip = t("Switch Branch").into_owned();
            if let Some(upstream) = &head.upstream {
                tip = tf(
                    "Switch Branch\nTracking: {upstream} (unpushed {ahead} / unpulled {behind})",
                    &[("upstream", upstream), ("ahead", &head.ahead), ("behind", &head.behind)],
                );
                if head.ahead > 0 || head.behind > 0 {
                    label.push_str(&format!("  ↓{} ↑{}", head.behind, head.ahead));
                }
            }
            if branch_button(ui, theme, &label, room).on_hover_text(tip).clicked() {
                actions.push(AppAction::Git(GitAction::PickBranch));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let more = icons::button(ui, theme, Icon::More, &t("More Actions"));
                egui::Popup::menu(&more).show(|ui| more_menu(ui, snapshot, actions));
                if icons::button(ui, theme, Icon::Refresh, &t("Refresh")).clicked() {
                    actions.push(AppAction::Git(GitAction::Refresh));
                }
            });
        });
    }

    fn commit_area(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        snapshot: &Snapshot,
        actions: &mut Vec<AppAction>,
    ) {
        let id = message_id();
        let focused = ui.memory(|m| m.has_focus(id));
        ui.input(|i| {
            for event in &i.events {
                match event {
                    egui::Event::Ime(egui::ImeEvent::Preedit { text, .. }) => self.panel.composing = !text.is_empty(),
                    egui::Event::Ime(_) => self.panel.composing = false,
                    _ => {}
                }
            }
        });
        let submit = focused
            && !self.panel.composing
            && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter));

        let head = &snapshot.head;
        let border = if focused { theme.focus_border } else { theme.widget_border };
        Frame::new()
            .fill(theme.widget_bg)
            .stroke(Stroke::new(1.0, border))
            .corner_radius(8)
            .inner_margin(egui::Margin::symmetric(8, 6))
            .show(ui, |ui| {
                egui::ScrollArea::vertical().id_salt("git-message-scroll").max_height(140.0).show(ui, |ui| {
                    let hint = if head.detached {
                        crate::shortcuts::native_hint(t("Message (Ctrl+Enter to commit)")).into_owned()
                    } else {
                        commit_branch_hint(t("Message (Ctrl+Enter to commit on {branch})"), &head.name)
                    };
                    ui.add(
                        egui::TextEdit::multiline(&mut self.panel.message)
                            .id(id)
                            .frame(Frame::NONE)
                            .margin(egui::Margin::ZERO)
                            .desired_width(f32::INFINITY)
                            .desired_rows(2)
                            .hint_text(RichText::new(hint).color(theme.text_dim)),
                    );
                });
            });
        if std::mem::take(&mut self.panel.focus_commit) {
            ui.memory_mut(|m| m.request_focus(id));
        }

        let first = self.panel.message.lines().next().unwrap_or_default().chars().count();
        if !self.panel.message.trim().is_empty() {
            self.panel.hint_message = false;
        }
        if self.panel.hint_message {
            ui.label(RichText::new(t("Enter a commit message")).small().color(theme.warning));
        } else if first > 50 {
            ui.label(RichText::new(tf("The first line is long ({count} characters)", &[("count", &first)])).small().color(theme.text_dim));
        }
        if self.unsaved > 0 {
            ui.horizontal_wrapped(|ui| {
                let text = tf("{count} unsaved files are not included in the commit.", &[("count", &self.unsaved)]);
                ui.label(RichText::new(text).small().color(theme.warning));
                if ui.link(RichText::new(t("Save All")).small()).clicked() {
                    actions.push(AppAction::RunCommand("file.saveAll".into()));
                }
            });
        }
        ui.add_space(4.0);

        let changes = snapshot.entries.iter().any(|e| e.index.is_some() || e.work.is_some());
        let label = if self.busy > 0 {
            t("Running…")
        } else if self.panel.amend.is_some() {
            t("Amend Last Commit")
        } else if snapshot.merging.is_some() {
            t("Commit Merge")
        } else {
            t("Commit")
        };
        let enabled = self.busy == 0 && (changes || self.panel.amend.is_some() || snapshot.merging.is_some());
        let mut commit = submit;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 1.0;
            let width = ui.available_width() - 27.0;
            ui.allocate_ui(vec2(width, 28.0), |ui| {
                ui.set_width(width);
                commit |= primary_button(ui, theme, &label, Icon::Check, enabled, corner(true, false)).clicked();
            });
            let (rect, arrow) = ui.allocate_exact_size(vec2(26.0, 28.0), Sense::click());
            // The menu is independent: Amend can still be chosen with no pending changes.
            let (fill, foreground) = button_colors(theme, arrow.hovered(), true);
            ui.painter().rect_filled(rect, corner(false, true), fill);
            icons::paint(ui.painter(), Icon::Chevron, rect.center(), foreground);
            egui::Popup::menu(&arrow).show(|ui| {
                ui.set_min_width(200.0);
                let mut amend = self.panel.amend.is_some();
                let can_amend = self.busy == 0 && snapshot.amendable_head().is_some();
                if ui.add_enabled(can_amend, egui::Checkbox::new(&mut amend, t("Amend Last Commit"))).changed() {
                    self.panel.set_amend(if amend { snapshot.amendable_head() } else { None });
                }
                if ui.button(t("Stage All and Commit")).clicked() {
                    actions.push(AppAction::Git(GitAction::CommitAll));
                }
            });
        });
        // すぐ終わる操作で表示がちらつかないように、長引いたときだけ出す。
        let waited = self.busy_since.filter(|_| self.busy > 0).map(|since| since.elapsed());
        if let Some(left) = waited.and_then(|w| SLOW.checked_sub(w)) {
            ui.ctx().request_repaint_after(left);
        }
        if waited.is_some_and(|w| w >= SLOW) {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(t("Running a Git operation…")).small().color(theme.text_dim));
                let hint = t("If a hook or network operation does not finish, you can stop it here");
                if ui.link(RichText::new(t("Cancel")).small()).on_hover_text(hint.as_ref()).clicked() {
                    actions.push(AppAction::Git(GitAction::Cancel));
                }
            });
        }
        sync_buttons(ui, theme, snapshot, self.busy == 0, actions);
        if commit {
            actions.push(AppAction::Git(GitAction::Commit));
        }
        if snapshot.merging.is_some() {
            ui.add_space(4.0);
            ui.label(RichText::new(t("A merge is in progress. Resolve the conflicts and commit.")).small().color(theme.warning));
        }
    }

    /// 変更の一覧と履歴。
    fn lists(&mut self, ui: &mut egui::Ui, theme: &Theme, snapshot: &Snapshot, actions: &mut Vec<AppAction>) {
        let conflicted = |e: &&Entry| e.work == Some(FileStatus::Conflicted);
        let conflicts: Vec<&Entry> = snapshot.entries.iter().filter(conflicted).collect();
        let staged: Vec<&Entry> = snapshot.entries.iter().filter(|e| e.index.is_some()).collect();
        let changes: Vec<&Entry> =
            snapshot.entries.iter().filter(|e| e.work.is_some() && !conflicted(e)).collect();

        git_lists_scroll(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if conflicts.is_empty() && staged.is_empty() && changes.is_empty() {
                clean_note(ui, theme);
            }
            if !conflicts.is_empty() {
                self.section(ui, theme, snapshot, Section::Conflicts, &t("Conflicts"), &conflicts, actions);
            }
            if !staged.is_empty() {
                self.section(ui, theme, snapshot, Section::Staged, &t("Staged Changes"), &staged, actions);
            }
            if !changes.is_empty() {
                self.section(ui, theme, snapshot, Section::Changes, &t("Changes"), &changes, actions);
            }
            if snapshot.stashes > 0 {
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    let text = tf("Stashed changes: {count}", &[("count", &snapshot.stashes)]);
                    ui.label(RichText::new(text).small().color(theme.text_dim));
                    if ui.link(RichText::new(t("Restore Latest")).small()).clicked() {
                        actions.push(AppAction::Git(GitAction::StashPop));
                    }
                });
            }
            if !snapshot.history.is_empty() {
                ui.add_space(8.0);
                self.history(ui, theme, snapshot, actions);
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn section(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        snapshot: &Snapshot,
        section: Section,
        title: &str,
        entries: &[&Entry],
        actions: &mut Vec<AppAction>,
    ) {
        let buttons: &[(Icon, &str, GitAction)] = match section {
            Section::Staged => &[(Icon::Minus, mark("Unstage All Changes"), GitAction::UnstageAll)],
            Section::Changes => &[
                (Icon::Plus, mark("Stage All Changes"), GitAction::StageAll),
                (Icon::Discard, mark("Discard All Changes"), GitAction::DiscardAll),
            ],
            _ => &[],
        };
        let open = !self.panel.collapsed.contains(&section);
        if section_header(ui, theme, title, entries.len(), open, buttons, actions) {
            toggle(&mut self.panel.collapsed, section);
        }
        if !open {
            return;
        }
        for entry in entries.iter().take(MAX_ROWS) {
            let selected = self.panel.selected.as_ref().is_some_and(|(s, rel)| *s == section && *rel == entry.rel);
            if change_row(ui, theme, snapshot, section, entry, selected, actions) {
                self.panel.selected = Some((section, entry.rel.clone()));
            }
        }
        if entries.len() > MAX_ROWS {
            let more = tf("and {count} more", &[("count", &(entries.len() - MAX_ROWS))]);
            ui.label(RichText::new(more).small().color(theme.text_dim));
        }
    }

    fn history(&mut self, ui: &mut egui::Ui, theme: &Theme, snapshot: &Snapshot, actions: &mut Vec<AppAction>) {
        let open = !self.panel.collapsed.contains(&Section::History);
        if section_header(ui, theme, &t("History"), snapshot.history.len(), open, &[], actions) {
            toggle(&mut self.panel.collapsed, Section::History);
        }
        if !open {
            return;
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        let last = snapshot.history.len() - 1;
        for (i, commit) in snapshot.history.iter().enumerate() {
            let unsent = snapshot.head.upstream.is_some() && i < snapshot.head.ahead as usize;
            let response = history_row(ui, theme, commit, i == 0, i == last, unsent, now);
            let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
            let response = response.on_hover_ui(|ui| commit_tooltip(ui, theme, commit, unsent, now));
            if response.clicked() {
                self.toggle_commit(ui.ctx(), &commit.id);
            }
            response.context_menu(|ui| {
                if ui.button(t("Show Changed Files")).clicked() && self.expanded.as_deref() != Some(&commit.id) {
                    self.toggle_commit(ui.ctx(), &commit.id);
                }
                if ui.button(t("Copy Commit Hash")).clicked() {
                    ui.ctx().copy_text(commit.id.clone());
                }
                if ui.button(t("Copy Message")).clicked() {
                    ui.ctx().copy_text(commit.message.clone());
                }
                ui.separator();
                if ui.button(t("Create Branch from Here…")).clicked() {
                    actions.push(AppAction::Git(GitAction::BranchFrom(commit.id.clone())));
                }
                if i == 0 && ui.button(t("Undo This Commit…")).clicked() {
                    actions.push(AppAction::Git(GitAction::UndoCommit));
                }
            });
            if self.expanded.as_deref() == Some(commit.id.as_str()) {
                let files = self.commit_files.get(&commit.id).cloned().flatten();
                commit_file_rows(ui, theme, snapshot, &commit.id, files, i == last, actions);
            }
        }
    }
}

// Reserve a permanent gutter for the floating scrollbar, so the content
// never resizes or sits underneath the handle as it appears or expands.
fn git_lists_scroll(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui)) {
    ui.scope(|ui| {
        let scroll = &mut ui.spacing_mut().scroll;
        scroll.floating = true;
        scroll.floating_allocated_width = 0.0;
        scroll.bar_width = 5.0;
        scroll.floating_width = 5.0;
        let gutter = scroll.bar_width + scroll.bar_outer_margin.max(0.0) + 5.0;
        egui::ScrollArea::vertical().id_salt("git-lists").auto_shrink(false).show(ui, |ui| {
            ui.set_width((ui.available_width() - gutter).max(1.0));
            let mut clip = ui.clip_rect();
            clip.max.x = clip.max.x.min(ui.max_rect().right());
            ui.set_clip_rect(clip);
            add_contents(ui);
        });
    });
}

/// 開いたコミットの、変わったファイル。押すと差分を開く。
fn commit_file_rows(
    ui: &mut egui::Ui,
    theme: &Theme,
    snapshot: &Snapshot,
    id: &str,
    files: Option<CommitFiles>,
    last: bool,
    actions: &mut Vec<AppAction>,
) {
    let row = |ui: &mut egui::Ui| {
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
        // 履歴の線をつなげる。
        if !last {
            let line = Stroke::new(1.5, theme.text_dim.gamma_multiply(0.7));
            ui.painter().line_segment([pos2(rect.left() + 8.0, rect.top()), pos2(rect.left() + 8.0, rect.bottom())], line);
        }
        (rect, response)
    };
    let note = |ui: &mut egui::Ui, text: &str| {
        let (rect, _) = row(ui);
        let at = pos2(rect.left() + 24.0, rect.center().y);
        ui.painter().text(at, Align2::LEFT_CENTER, text, FontId::proportional(12.0), theme.text_dim);
    };
    let files = match files {
        None => return note(ui, &t("Loading…")),
        Some(Err(e)) => return note(ui, &e),
        Some(Ok(files)) if files.is_empty() => return note(ui, &t("No changed files")),
        Some(Ok(files)) => files,
    };
    for file in files.iter().take(MAX_ROWS) {
        let (rect, response) = row(ui);
        if !ui.is_rect_visible(rect) {
            continue;
        }
        if response.hovered() {
            let back = Rect::from_min_max(pos2(rect.left() + 18.0, rect.top()), rect.max);
            ui.painter().rect_filled(back, 6.0, theme.hover);
        }
        let y = rect.center().y;
        let (dir, name) = file.rel.rsplit_once('/').unwrap_or(("", &file.rel));
        crate::explorer::icons::file(ui.painter(), pos2(rect.left() + 30.0, y), name);
        let color = file.status.color(theme);
        ui.painter().text(
            pos2(rect.right() - 10.0, y),
            Align2::CENTER_CENTER,
            file.status.letter(),
            FontId::proportional(12.0),
            color,
        );
        let mut job = LayoutJob::default();
        job.append(name, 0.0, format(12.5, theme.text));
        if !dir.is_empty() {
            job.append(dir, 7.0, format(11.5, theme.text_dim));
        }
        let galley = ui.painter().layout_job(elided(job, rect.width() - 62.0));
        ui.painter().galley(pos2(rect.left() + 40.0, y - galley.size().y / 2.0), galley, theme.text);
        let tip = match &file.orig {
            Some(orig) => tf("{orig} → {path} ({status})", &[("orig", orig), ("path", &file.rel), ("status", &file.status.describe())]),
            None => tf("{path} ({status})", &[("path", &file.rel), ("status", &file.status.describe())]),
        };
        if response.on_hover_text(tip).clicked() {
            actions.push(AppAction::OpenCommitDiff {
                path: snapshot.as_opened(snapshot.top.join(&file.rel)),
                orig: file.orig.clone(),
                id: id.to_owned(),
            });
        }
    }
}

/// 送信先とずれているときの「取り込む」「送信」、まだ公開していないブランチの「公開」。
fn sync_buttons(ui: &mut egui::Ui, theme: &Theme, snapshot: &Snapshot, ready: bool, actions: &mut Vec<AppAction>) {
    let head = &snapshot.head;
    if head.unborn || head.detached {
        return;
    }
    let mut buttons = Vec::new();
    if head.upstream.is_some() {
        if head.behind > 0 {
            buttons.push((tf("↓ Pull ({count})", &[("count", &head.behind)]), GitAction::Pull));
        }
        if head.ahead > 0 {
            buttons.push((tf("↑ Push ({count})", &[("count", &head.ahead)]), GitAction::Push));
        }
    } else if snapshot.remotes {
        buttons.push((t("↑ Publish Branch").into_owned(), GitAction::Push));
    }
    if buttons.is_empty() {
        return;
    }
    ui.add_space(4.0);
    ui.add_enabled_ui(ready, |ui| {
        ui.horizontal_wrapped(|ui| {
            for (label, action) in buttons {
                if crate::ui::widgets::button(ui, theme, &label, false).clicked() {
                    actions.push(AppAction::Git(action));
                }
            }
        });
    });
}

fn toggle(set: &mut HashSet<Section>, section: Section) {
    if !set.remove(&section) {
        set.insert(section);
    }
}

fn more_menu(ui: &mut egui::Ui, snapshot: &Snapshot, actions: &mut Vec<AppAction>) {
    ui.set_min_width(210.0);
    let changed = !snapshot.entries.is_empty();
    let staged = snapshot.entries.iter().any(|e| e.index.is_some());
    let mut item = |ui: &mut egui::Ui, enabled: bool, text: &str, action: GitAction| {
        if ui.add_enabled(enabled, egui::Button::new(text)).clicked() {
            actions.push(AppAction::Git(action));
        }
    };
    item(ui, true, &t("Switch or Create Branch…"), GitAction::PickBranch);
    ui.separator();
    item(ui, snapshot.remotes, &t("Fetch"), GitAction::Fetch);
    item(ui, snapshot.head.upstream.is_some(), &t("Pull"), GitAction::Pull);
    item(ui, snapshot.remotes && !snapshot.head.unborn, &t("Push"), GitAction::Push);
    ui.separator();
    item(ui, changed, &t("Stage All Changes"), GitAction::StageAll);
    item(ui, staged, &t("Unstage All Changes"), GitAction::UnstageAll);
    item(ui, changed, &t("Discard All Changes…"), GitAction::DiscardAll);
    ui.separator();
    item(ui, changed && !snapshot.head.unborn, &t("Stash Changes"), GitAction::Stash);
    item(ui, snapshot.stashes > 0, &t("Restore Stashed Changes"), GitAction::StashPop);
    ui.separator();
    item(ui, !snapshot.head.unborn, &t("Undo Last Commit…"), GitAction::UndoCommit);
}

fn init_view(ui: &mut egui::Ui, theme: &Theme, actions: &mut Vec<AppAction>) {
    ui.add_space(12.0);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 74.0), Sense::hover());
    // 枝分かれする履歴の絵。
    let (painter, c) = (ui.painter(), rect.center());
    let line = Stroke::new(2.0, theme.text_dim);
    painter.line_segment([c + vec2(-22.0, -30.0), c + vec2(-22.0, 30.0)], line);
    painter.add(Shape::line(
        vec![c + vec2(-22.0, 14.0), c + vec2(0.0, 6.0), c + vec2(20.0, -4.0), c + vec2(20.0, -16.0)],
        line,
    ));
    for (x, y, color) in [(-22.0, -24.0, theme.text_dim), (-22.0, 24.0, theme.text_dim), (20.0, -18.0, theme.accent)] {
        painter.circle(c + vec2(x, y), 7.0, theme.side_bar, Stroke::new(2.5, color));
    }
    ui.add_space(8.0);
    ui.label(t("This folder is not managed by Git yet."));
    ui.add_space(4.0);
    ui.label(
        RichText::new(t("Initializing records the history of your changes so you can review earlier states at any time."))
            .small()
            .color(theme.text_dim),
    );
    ui.add_space(12.0);
    if wide_button(ui, theme, &t("Initialize Repository"), Some(Icon::Branch)).clicked() {
        actions.push(AppAction::Git(GitAction::Init));
    }
}

fn clean_note(ui: &mut egui::Ui, theme: &Theme) {
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
        icons::paint(ui.painter(), Icon::Check, rect.center(), theme.git_added);
        ui.label(RichText::new(t("No changes")).color(theme.text_dim));
    });
}

fn corner(left: bool, right: bool) -> CornerRadius {
    let (l, r) = (if left { 6 } else { 0 }, if right { 6 } else { 0 });
    CornerRadius { nw: l, sw: l, ne: r, se: r }
}

fn button_colors(theme: &Theme, hovered: bool, enabled: bool) -> (Color32, Color32) {
    if !enabled {
        let fill = theme.side_bar.lerp_to_gamma(theme.text, 0.10);
        return (fill, crate::theme::ensure_contrast(theme.text_dim, fill, 4.5));
    }
    let fill = if hovered { theme.button_bg.lerp_to_gamma(Color32::WHITE, 0.12) } else { theme.button_bg };
    (fill, theme.button_fg)
}

/// 幅いっぱいの主ボタン。
fn wide_button(ui: &mut egui::Ui, theme: &Theme, text: &str, icon: Option<Icon>) -> Response {
    paint_button(ui, theme, text, icon, true, corner(true, true))
}

/// 右に別の部品を付けられる主ボタン。押せない見た目でも、押せば理由を知らせられる。
fn primary_button(
    ui: &mut egui::Ui,
    theme: &Theme,
    text: &str,
    icon: Icon,
    enabled: bool,
    rounding: CornerRadius,
) -> Response {
    paint_button(ui, theme, text, Some(icon), enabled, rounding)
}

fn paint_button(
    ui: &mut egui::Ui,
    theme: &Theme,
    text: &str,
    icon: Option<Icon>,
    enabled: bool,
    rounding: CornerRadius,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
    let (fill, foreground) = button_colors(theme, response.hovered(), enabled);
    ui.painter().rect_filled(rect, rounding, fill);
    if response.has_focus() {
        let stroke = Stroke::new(1.0, theme.focus_border);
        ui.painter().rect_stroke(rect, rounding, stroke, StrokeKind::Outside);
    }
    let icon_width = if icon.is_some() { 20.0 } else { 0.0 };
    let job = LayoutJob::single_section(text.to_owned(), format(13.0, foreground));
    let galley = ui.painter().layout_job(elided(job, rect.width() - icon_width - 8.0));
    let left = rect.center().x - (galley.size().x + icon_width) / 2.0;
    if let Some(icon) = icon {
        icons::paint(ui.painter(), icon, pos2(left + 7.0, rect.center().y), foreground);
    }
    let at = pos2(left + icon_width, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(at, galley, foreground);
    response
}

/// 1 行に収まらなければ「…」で切る。
pub(super) fn elided(mut job: LayoutJob, width: f32) -> LayoutJob {
    job.wrap = TextWrapping { max_width: width.max(0.0), max_rows: 1, break_anywhere: true, ..Default::default() };
    job
}

pub(super) fn format(size: f32, color: Color32) -> TextFormat {
    TextFormat { font_id: FontId::proportional(size), color, ..Default::default() }
}

fn branch_button(ui: &mut egui::Ui, theme: &Theme, label: &str, room: f32) -> Response {
    let job = elided(LayoutJob::single_section(label.to_owned(), format(13.0, theme.text)), room - 28.0);
    let galley = ui.painter().layout_job(job);
    let (rect, response) = ui.allocate_exact_size(vec2(galley.size().x + 28.0, BUTTON_SIZE), Sense::click());
    if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect, 6.0, theme.hover);
    }
    icons::paint(ui.painter(), Icon::Branch, pos2(rect.left() + 11.0, rect.center().y), theme.accent);
    let at = pos2(rect.left() + 22.0, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(at, galley, theme.text);
    response
}

/// 見出し。押されたら(開閉のために) true。
fn section_header(
    ui: &mut egui::Ui,
    theme: &Theme,
    title: &str,
    count: usize,
    open: bool,
    buttons: &[(Icon, &str, GitAction)],
    actions: &mut Vec<AppAction>,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
    let hovered = ui.rect_contains_pointer(rect);
    let hover_t = crate::ui::widgets::ease(ui.ctx(), response.id.with("hover"), hovered);
    if hover_t > 0.0 {
        ui.painter().rect_filled(rect.shrink2(vec2(2.0, 0.0)), 6.0, theme.hover.gamma_multiply(hover_t));
    }
    let y = rect.center().y;
    crate::explorer::icons::chevron(ui.painter(), pos2(rect.left() + 7.0, y), open, theme.text_dim);
    // 件数の丸。
    let number = ui.painter().layout_no_wrap(count.to_string(), FontId::proportional(10.5), theme.text);
    let width = (number.size().x + 10.0).max(17.0);
    let badge = Rect::from_min_size(pos2(rect.right() - width - 4.0, y - 8.0), vec2(width, 16.0));
    ui.painter().rect_filled(badge, 8.0, theme.accent_soft(theme.hover, 0.28));
    ui.painter().galley(badge.center() - number.size() / 2.0, number, theme.text);

    let mut right = badge.left() - 4.0;
    if hovered {
        for (icon, tip, action) in buttons.iter().rev() {
            let center = pos2(right - BUTTON_SIZE / 2.0, y);
            let id = response.id.with(tip);
            if icons::button_at(ui, theme, *icon, center, id, &t_dyn(tip)).clicked() {
                actions.push(AppAction::Git(action.clone()));
            }
            right -= BUTTON_SIZE;
        }
    }
    let job = LayoutJob::single_section(title.to_owned(), format(12.0, theme.side_bar_heading));
    let galley = ui.painter().layout_job(elided(job, right - rect.left() - 20.0));
    ui.painter().galley(pos2(rect.left() + 17.0, y - galley.size().y / 2.0), galley, theme.side_bar_heading);
    response.clicked()
}

/// 変更のあるファイル 1 行。押されたら true。
fn change_row(
    ui: &mut egui::Ui,
    theme: &Theme,
    snapshot: &Snapshot,
    section: Section,
    entry: &Entry,
    selected: bool,
    actions: &mut Vec<AppAction>,
) -> bool {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return false;
    }
    let path = snapshot.top.join(entry.rel.trim_end_matches('/'));
    // git の操作は `path`(実体の場所)、エディターで開くのは `shown`(開いたフォルダーの名前)。
    let shown = snapshot.as_opened(path.clone());
    let staged = section == Section::Staged;
    let status = if staged { entry.index } else { entry.work }.unwrap_or(FileStatus::Modified);
    let response = ui.interact(rect, Id::unique(("git-row", section, &entry.rel)), Sense::click());
    let hovered = ui.rect_contains_pointer(rect) || response.context_menu_opened();
    let hover_t = crate::ui::widgets::ease(ui.ctx(), response.id.with("hover"), hovered);
    let pill = rect.shrink2(vec2(2.0, 0.5));
    if hover_t > 0.0 {
        ui.painter().rect_filled(pill, 6.0, theme.hover.gamma_multiply(hover_t));
    }
    if selected {
        ui.painter().rect_filled(pill, 6.0, theme.selected_row());
    }

    let trimmed = entry.rel.trim_end_matches('/');
    let (dir, name) = trimmed.rsplit_once('/').unwrap_or(("", trimmed));
    let y = rect.center().y;
    crate::explorer::icons::file(ui.painter(), pos2(rect.left() + 11.0, y), name);

    let letter = status.color(theme);
    ui.painter().text(
        pos2(rect.right() - 10.0, y),
        Align2::CENTER_CENTER,
        status.letter(),
        FontId::proportional(12.0),
        letter,
    );

    let buttons: &[(Icon, &str)] = match section {
        Section::Staged => &[(Icon::OpenFile, mark("Open File")), (Icon::Minus, mark("Unstage"))],
        Section::Conflicts => &[(Icon::OpenFile, mark("Open File")), (Icon::Plus, mark("Mark as Resolved (Stage)"))],
        _ => &[(Icon::OpenFile, mark("Open File")), (Icon::Discard, mark("Discard Changes")), (Icon::Plus, mark("Stage"))],
    };
    // 削除したファイルは開けない。
    let allowed = |icon: Icon| {
        !(matches!(icon, Icon::OpenFile) && (status == FileStatus::Deleted || entry.submodule)
            || matches!(icon, Icon::Discard) && entry.submodule)
    };
    let mut right = rect.right() - 20.0;
    let mut used = None;
    if hovered {
        for (icon, tip) in buttons.iter().rev().filter(|(icon, _)| allowed(*icon)) {
            let center = pos2(right - BUTTON_SIZE / 2.0, y);
            if icons::button_at(ui, theme, *icon, center, response.id.with(tip), &t_dyn(tip)).clicked() {
                used = Some(*icon);
            }
            right -= BUTTON_SIZE;
        }
    }

    let mut job = LayoutJob::default();
    let mut name_format = format(13.0, if selected { theme.text } else { letter });
    if status == FileStatus::Deleted {
        name_format.strikethrough = Stroke::new(1.0, letter);
    }
    let folder = if entry.rel.ends_with('/') { "/" } else { "" };
    job.append(&format!("{name}{folder}"), 0.0, name_format);
    if !dir.is_empty() {
        job.append(dir, 7.0, format(11.5, theme.text_dim));
    }
    let galley = ui.painter().layout_job(elided(job, right - rect.left() - 24.0));
    ui.painter().galley(pos2(rect.left() + 22.0, y - galley.size().y / 2.0), galley, theme.text);

    let response = match &entry.orig {
        Some(orig) => response.on_hover_text(tf("{orig} → {path} ({status})", &[("orig", orig), ("path", &entry.rel), ("status", &status.describe())])),
        None => response.on_hover_text(tf("{path} ({status})", &[("path", &entry.rel), ("status", &status.describe())])),
    };
    let paths = vec![path.clone()];
    let act = |icon: Icon| match icon {
        Icon::OpenFile => AppAction::OpenFile(shown.clone()),
        Icon::Minus => AppAction::Git(GitAction::Unstage(paths.clone())),
        Icon::Discard => AppAction::Git(GitAction::Discard(paths.clone())),
        _ => AppAction::Git(GitAction::Stage(paths.clone())),
    };
    response.context_menu(|ui| {
        if section != Section::Conflicts && ui.button(t("Open Changes")).clicked() {
            actions.push(AppAction::OpenDiff { path: shown.clone(), staged });
        }
        for (icon, tip) in buttons.iter().filter(|(icon, _)| allowed(*icon)) {
            if ui.button(t_dyn(tip)).clicked() {
                actions.push(act(*icon));
            }
        }
        ui.separator();
        if ui.button(t("Copy Path")).clicked() {
            ui.ctx().copy_text(path.display().to_string());
        }
    });

    if let Some(icon) = used {
        actions.push(act(icon));
    } else if response.clicked() {
        // 競合は、エディターで直す。
        actions.push(match section {
            Section::Conflicts if !entry.submodule => AppAction::OpenFile(shown.clone()),
            _ => AppAction::OpenDiff { path: shown.clone(), staged },
        });
        return true;
    }
    false
}

const HISTORY_BADGE_HEIGHT: f32 = 16.0;
const HISTORY_BADGE_PADDING: f32 = 4.0;
const HISTORY_BADGE_GAP: f32 = 4.0;

struct HistoryLayout {
    subject: std::sync::Arc<egui::Galley>,
    time: std::sync::Arc<egui::Galley>,
    badges: Vec<std::sync::Arc<egui::Galley>>,
    badge_bg: Color32,
    badge_fg: Color32,
}

impl HistoryLayout {
    fn metadata_height(&self) -> f32 {
        self.time.size().y.max(HISTORY_BADGE_HEIGHT)
    }

    #[cfg(test)]
    fn metadata_width(&self) -> f32 {
        self.time.size().x + self.badges.iter().map(|badge| {
            badge.size().x + HISTORY_BADGE_PADDING * 2.0 + HISTORY_BADGE_GAP
        }).sum::<f32>()
    }
}

/// Give the subject the full row width; keep time and references on a
/// separate, bounded metadata line. The subject may use up to two lines.
fn history_layout(ui: &egui::Ui, theme: &Theme, commit: &Commit, first: bool, now: i64, width: f32) -> HistoryLayout {
    let width = width.max(1.0);
    let mut title = format(13.0, theme.text);
    if first {
        title.font_id = crate::theme::semibold(ui.ctx(), 13.0);
    }
    let mut subject = LayoutJob::single_section(commit.subject.clone(), title);
    subject.wrap = TextWrapping { max_width: width, max_rows: 2, ..Default::default() };
    let subject = ui.painter().layout_job(subject);
    let time = ui.painter().layout_job(elided(
        LayoutJob::single_section(relative_time(now, commit.time), format(11.0, theme.text_dim)), width,
    ));
    let badge_bg = theme.accent_soft(theme.side_bar, 0.18);
    let badge_fg = crate::theme::ensure_contrast(theme.accent_text(badge_bg), badge_bg, 4.5);
    let mut remaining = width - time.size().x;
    let mut badges = Vec::new();
    for name in &commit.refs {
        let name = name.strip_prefix("HEAD -> ").or_else(|| name.strip_prefix("tag: ")).unwrap_or(name);
        if name == "HEAD" || name.ends_with("/HEAD") {
            continue;
        }
        let room = remaining - HISTORY_BADGE_GAP - HISTORY_BADGE_PADDING * 2.0;
        // On the narrowest sidebar, keep the date and existing complete badges
        // readable. The tooltip still includes every full reference.
        if room < 12.0 {
            break;
        }
        let badge = ui.painter().layout_job(elided(
            LayoutJob::single_section(name.to_owned(), format(10.5, badge_fg)), room,
        ));
        if badge.size().x > room {
            break;
        }
        remaining -= badge.size().x + HISTORY_BADGE_PADDING * 2.0 + HISTORY_BADGE_GAP;
        let elided = badge.elided;
        badges.push(badge);
        if elided {
            break;
        }
    }
    HistoryLayout { subject, time, badges, badge_bg, badge_fg }
}

fn history_row(
    ui: &mut egui::Ui,
    theme: &Theme,
    commit: &Commit,
    first: bool,
    last: bool,
    unsent: bool,
    now: i64,
) -> Response {
    let width = ui.available_width();
    let layout = history_layout(ui, theme, commit, first, now, width - 28.0);
    let height = (layout.subject.size().y + layout.metadata_height() + 12.0).max(38.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let painter = ui.painter().with_clip_rect(rect);
    let row = rect.shrink2(vec2(1.0, 0.5));
    if response.hovered() || response.context_menu_opened() || response.has_focus() {
        painter.rect_filled(row, 5.0, theme.hover);
    } else if first {
        painter.rect_filled(row, 5.0, theme.accent_soft(theme.side_bar, 0.08));
    }
    let dot = pos2(rect.left() + 8.0, rect.top() + 11.5);
    let line = Stroke::new(1.5, theme.text_dim.gamma_multiply(0.7));
    if !first {
        painter.line_segment([pos2(dot.x, rect.top()), dot], line);
    }
    if !last {
        painter.line_segment([dot, pos2(dot.x, rect.bottom())], line);
    }
    let color = if unsent { theme.warning } else { theme.accent };
    let center = if first { color } else { theme.side_bar };
    painter.circle(dot, 4.0, center, Stroke::new(1.8, color));

    let x = rect.left() + 20.0;
    let y = rect.top() + 4.0;
    let meta_y = y + layout.subject.size().y + 2.0;
    let meta_center = meta_y + layout.metadata_height() / 2.0;
    painter.galley(pos2(x, y), layout.subject, theme.text);
    let mut badge_x = x + layout.time.size().x + HISTORY_BADGE_GAP;
    painter.galley(pos2(x, meta_center - layout.time.size().y / 2.0), layout.time, theme.text_dim);
    for badge in layout.badges {
        let size = vec2(badge.size().x + HISTORY_BADGE_PADDING * 2.0, HISTORY_BADGE_HEIGHT);
        let badge_rect = Rect::from_min_size(pos2(badge_x, meta_center - size.y / 2.0), size);
        painter.rect_filled(badge_rect, 4.0, layout.badge_bg);
        painter.galley(badge_rect.center() - badge.size() / 2.0, badge, layout.badge_fg);
        badge_x += size.x + HISTORY_BADGE_GAP;
    }
    if !last {
        let divider = Stroke::new(1.0, crate::theme::mix(theme.side_bar, theme.text_dim, 0.15));
        painter.line_segment([pos2(x, rect.bottom() - 0.5), pos2(rect.right() - 6.0, rect.bottom() - 0.5)], divider);
    }
    response
}

fn commit_tooltip(ui: &mut egui::Ui, theme: &Theme, commit: &Commit, unsent: bool, now: i64) {
    ui.set_max_width(320.0);
    ui.label(RichText::new(&commit.subject).strong());
    let who = format!("{} · {}", commit.author, relative_time(now, commit.time));
    ui.label(RichText::new(who).color(theme.text_dim));
    ui.label(RichText::new(&commit.short).monospace().color(theme.text_dim));
    if !commit.refs.is_empty() {
        ui.label(RichText::new(commit.refs.join(", ")).small().color(theme.text_dim));
    }
    if unsent {
        ui.label(RichText::new(t("This commit has not been pushed yet")).small().color(theme.warning));
    }
}

pub(super) fn relative_time(now: i64, time: i64) -> String {
    let seconds = (now - time).max(0);
    match seconds {
        0..60 => t("just now").into_owned(),
        60..3600 => tf("{count}m ago", &[("count", &(seconds / 60))]),
        3600..86_400 => tf("{count}h ago", &[("count", &(seconds / 3600))]),
        86_400..2_592_000 => tf("{count}d ago", &[("count", &(seconds / 86_400))]),
        2_592_000..31_536_000 => tf("{count}mo ago", &[("count", &(seconds / 2_592_000))]),
        _ => tf("{count}y ago", &[("count", &(seconds / 31_536_000))]),
    }
}

#[cfg(test)]
mod button_tests {
    use super::*;

    #[test]
    fn unavailable_commit_is_distinct_and_readable_in_every_builtin_theme() {
        for theme in Theme::builtin() {
            let (fill, label) = button_colors(&theme, false, false);
            assert!(crate::theme::contrast(label, fill) >= 4.5);
            assert_eq!(button_colors(&theme, true, false), (fill, label));
            assert_ne!(fill, theme.button_bg);
            assert_eq!(button_colors(&theme, false, true), (theme.button_bg, theme.button_fg));
        }
    }

    #[test]
    fn git_list_width_and_clip_stay_clear_of_the_scrollbar() {
        for width in [180.0, 320.0, 600.0] {
            let ctx = egui::Context::default();
            Theme::dark_modern().apply(&ctx);
            let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 300.0));
            let mut short_width = 0.0;
            for frame in 0..12 {
                let mut actual_width = 0.0;
                let input = egui::RawInput { screen_rect: Some(screen), time: Some(f64::from(frame) * 0.1), ..Default::default() };
                let mut output = ctx.run_ui(input, |ui| {
                    let outer_right = ui.available_rect_before_wrap().right();
                    git_lists_scroll(ui, |ui| {
                        actual_width = ui.available_width();
                        assert!(outer_right - ui.max_rect().right() >= 10.0);
                        assert!(ui.clip_rect().right() <= ui.max_rect().right());
                        ui.allocate_exact_size(vec2(actual_width, if frame < 6 { 20.0 } else { 900.0 }), Sense::hover());
                    });
                });
                output.textures_delta.clear();
                if frame == 5 {
                    short_width = actual_width;
                }
                if frame >= 6 {
                    assert!((short_width - actual_width).abs() < 0.01, "width changed: {short_width} -> {actual_width}");
                }
            }
        }
    }

    #[test]
    fn history_subject_wraps_to_two_lines_and_metadata_stays_separate() {
        let ctx = egui::Context::default();
        let theme = Theme::dark_modern();
        theme.apply(&ctx);
        let commit = Commit {
            short: "1234567".into(), id: "1234567890".into(), author: "Test".into(), time: 0,
            refs: vec!["HEAD -> main".into(), "tag: v0.3.2".into(), "origin/main".into(), "very-long-ref-name".repeat(20)],
            subject: "Prepare v0.3.2 with improved LSP, editor stability and Apple Silicon support".into(),
            message: String::new(),
        };
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let narrow = history_layout(ui, &theme, &commit, true, 5 * 3600, 210.0);
            assert_eq!(narrow.subject.rows.len(), 2);
            assert_eq!(narrow.time.rows.len(), 1);
            assert!(!narrow.badges.is_empty());
            assert!(narrow.badges.iter().all(|badge| badge.rows.len() == 1));
            assert!(narrow.subject.size().x <= 211.0 && narrow.metadata_width() <= 211.0);
            assert!(narrow.time.text().starts_with(&relative_time(5 * 3600, 0)));
            let wide = history_layout(ui, &theme, &commit, false, 5 * 3600, 1000.0);
            assert_eq!(wide.subject.rows.len(), 1);
            let mut short_commit = commit.clone();
            short_commit.subject = "Update README".into();
            let short = history_layout(ui, &theme, &short_commit, true, 5 * 3600, 210.0);
            assert_eq!(short.subject.rows.len(), 1);
            assert!(short.subject.size().y < narrow.subject.size().y);
        });
        output.textures_delta.clear();
    }
}
