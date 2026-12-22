//! 確認ダイアログ、ブランチの選択、作成者の設定。
use std::borrow::Cow;
use std::path::PathBuf;

use eframe::egui::text::LayoutJob;
use eframe::egui::{
    self, Align, Color32, Frame, Id, Key, Layout, Modifiers, RichText, Sense, pos2, vec2,
};

use super::icons::{self, BUTTON_SIZE, Icon};
use super::ops::{Op, Target};
use super::panel::{elided, format};
use super::status::Branch;
use super::GitState;
use crate::commands::AppAction;
use crate::i18n::{mark, t, t_dyn, tf};
use crate::theme::Theme;

/// 確認の一覧に出すファイルの数。
const MAX_ITEMS: usize = 100;

pub enum Dialog {
    Confirm(Box<Confirm>),
    Branches(Picker),
    Identity { name: String, email: String, then: Box<Op> },
}

pub struct Confirm {
    title: &'static str,
    body: String,
    items: Vec<String>,
    /// 実行するボタンと操作。なければ「閉じる」だけ。
    accept: Option<(&'static str, Op)>,
    /// 取り返しのつかない操作。
    danger: bool,
    /// 実行すると、このフォルダーを信頼する。
    trust: Option<(PathBuf, Option<Vec<u8>>)>,
}

#[derive(Default)]
pub struct Picker {
    filter: String,
    selected: usize,
    composing: bool,
    /// このコミットから新しいブランチを作る。
    from: Option<String>,
    focused_once: bool,
}

/// ブランチの選択で決まったこと。
enum Picked {
    Switch { name: String, remote: bool },
    Create(String),
    Delete(String),
}

impl Dialog {
    /// `title` と `accept` のラベルは英語の原文(`mark`)。表示するときに訳す。
    fn confirm(title: &'static str, body: impl Into<String>, accept: Option<(&'static str, Op)>) -> Self {
        Self::Confirm(Box::new(Confirm { title, body: body.into(), items: Vec::new(), accept, danger: false, trust: None }))
    }

    pub fn identity(then: Op) -> Self {
        Self::Identity { name: String::new(), email: String::new(), then: Box::new(then) }
    }

    pub fn branches(from: Option<String>) -> Self {
        Self::Branches(Picker { from, ..Picker::default() })
    }

    pub fn stash_and_switch(name: String, remote: bool) -> Self {
        let body = tf(
            "Switching to {name} now would overwrite and lose your uncommitted changes.\nStash your changes and then switch? You can restore stashed changes from Source Control.",
            &[("name", &name)],
        );
        Self::confirm(mark("Cannot Switch"), body, Some((mark("Stash and Switch"), Op::StashAndSwitch { name, remote })))
    }

    pub fn discard(targets: Vec<Target>, unsaved: usize) -> Self {
        let trashed = targets.iter().filter(|t| t.untracked).count();
        let mut body = tf("{count} changes will be discarded.", &[("count", &targets.len())]);
        if trashed > 0 {
            body.push_str(&tf(
                "\n{count} untracked files will be moved to the Recycle Bin.",
                &[("count", &trashed)],
            ));
        }
        if trashed < targets.len() {
            body.push_str(&t(
                "\nThe current content is moved to the Recycle Bin, then restored to what git has recorded.",
            ));
        }
        if unsaved > 0 {
            body.push_str(&t("\nUnsaved content in the editor is kept as is."));
        }
        let items = targets.iter().map(|t| t.rel.clone()).collect();
        let accept = Some((mark("Discard Changes"), Op::Discard(targets)));
        Self::Confirm(Box::new(Confirm { title: mark("Discard Changes"), body, items, accept, danger: true, trust: None }))
    }

    pub fn undo_commit(id: String, subject: String, pushed: bool) -> Self {
        let mut body = tf(
            "\"{subject}\" will be undone.\nIts changes stay staged.",
            &[("subject", &subject)],
        );
        if pushed {
            body.push_str(&t(
                "\n\nThis commit may already have been pushed. Undoing it will make your branch differ from the remote.",
            ));
        }
        Self::confirm(mark("Undo Last Commit"), body, Some((mark("Undo Last Commit"), Op::UndoCommit(id))))
    }

    /// `top` のリポジトリにあるプログラムを実行してよいか確かめる。
    pub fn trust(top: PathBuf, git_dir: Option<Vec<u8>>, programs: Vec<String>, then: Op) -> Self {
        let top_display = top.display();
        let body = if programs.is_empty() {
            tf("{path}\nGit write operations require a trusted folder. Continue only if you trust its author.", &[("path", &top_display)])
        } else {
            tf("{path}\nThis operation may run the following programs specified inside the repository.\nContinue only if you trust its author.", &[("path", &top_display)])
        };
        let accept = Some((mark("Trust and Run"), then));
        Self::Confirm(Box::new(Confirm {
            title: mark("Do you trust this repository?"),
            body,
            items: programs,
            accept,
            danger: false,
            trust: Some((top, git_dir)),
        }))
    }

    pub fn diverged() -> Self {
        let body = t("Both your branch and the remote have new commits.\nMerge them and pull?");
        Self::confirm(mark("History Has Diverged"), body, Some((mark("Merge and Pull"), Op::Pull { merge: true })))
    }

    pub fn publish(remote: &str, branch: &str) -> Self {
        let body = tf(
            "Branch {branch} does not exist on the remote yet.\nPublish it to {remote}?",
            &[("branch", &branch), ("remote", &remote)],
        );
        Self::confirm(mark("Publish Branch"), body, Some((mark("Publish"), Op::Push { publish: true })))
    }

    pub fn mark_resolved(paths: Vec<String>) -> Self {
        let body = t("The conflicts will be staged as resolved.\nMake sure no markers such as <<<<<<< remain in the files.");
        Self::confirm(mark("Resolve Conflicts"), body, Some((mark("Mark as Resolved"), Op::Stage(paths))))
    }

    pub fn commit_all(commit: Op) -> Self {
        let body = t("There are no staged changes.\nStage all changes and commit?");
        Self::confirm(mark("Commit All"), body, Some((mark("Commit All"), commit)))
    }

    pub fn nothing_to_commit() -> Self {
        Self::confirm(mark("Commit"), t("There are no changes to commit."), None)
    }

    pub fn resolve_first() -> Self {
        let body = t("Some files have conflicts.\nFix their contents, click \"Mark as Resolved\", then commit.");
        Self::confirm(mark("Cannot Commit"), body, None)
    }

    fn switch_with_unsaved(name: String, remote: bool, unsaved: usize) -> Self {
        let body = tf(
            "There are {count} unsaved files.\nUnsaved content stays in the editor, but it will differ from the files on the branch you switch to.",
            &[("count", &unsaved)],
        );
        Self::confirm(mark("Unsaved Files"), body, Some((mark("Switch"), Op::Switch { name, remote })))
    }

    fn delete_branch(name: String) -> Self {
        let body = tf(
            "Delete branch {name}?\nIt will not be deleted if it has unmerged commits.",
            &[("name", &name)],
        );
        Self::Confirm(Box::new(Confirm {
            title: mark("Delete Branch"),
            body,
            items: Vec::new(),
            accept: Some((mark("Delete Branch"), Op::DeleteBranch(name))),
            danger: true,
            trust: None,
        }))
    }
}

impl GitState {
    pub(super) fn open_dialog(&mut self, ctx: &egui::Context, dialog: Dialog) {
        if self.dialog.is_none() {
            self.dialog_return = ctx.memory(|m| m.focused());
        }
        // 下の入力欄がキーを受け取らないようにする。
        if let Some(id) = ctx.memory(|m| m.focused()) {
            ctx.memory_mut(|m| m.surrender_focus(id));
        }
        self.dialog = Some(dialog);
        ctx.request_repaint();
    }

    /// 確認ダイアログなど、パネルの外に出すもの。毎フレーム呼ばれる。
    pub fn overlay_ui(&mut self, ctx: &egui::Context, theme: &Theme) -> Vec<AppAction> {
        let Some(mut dialog) = self.dialog.take() else { return Vec::new() };
        let mut keep = true;
        let mut run = None;
        let mut picked = None;
        let mut trusted = None;
        let branches = self.snapshot().map(|s| s.branches.clone()).unwrap_or_default();
        let frame = Frame::popup(&ctx.global_style())
            .fill(theme.popup_bg)
            .inner_margin(16.0)
            .corner_radius(8);
        let modal = egui::Modal::new(Id::unique("git-dialog")).frame(frame).show(ctx, |ui| match &mut dialog {
            Dialog::Confirm(confirm) => {
                ui.set_width(400.0);
                heading(ui, &t_dyn(confirm.title));
                ui.add(egui::Label::new(&confirm.body).wrap());
                if !confirm.items.is_empty() {
                    item_list(ui, theme, &confirm.items);
                }
                ui.add_space(14.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| match &confirm.accept {
                    Some((label, op)) => {
                        let fill = if confirm.danger { theme.error } else { theme.button_bg };
                        let color = if confirm.danger { Color32::WHITE } else { theme.button_fg };
                        let button = egui::Button::new(RichText::new(t_dyn(label)).color(color)).fill(fill);
                        if ui.add(button).clicked() {
                            trusted.clone_from(&confirm.trust);
                            run = Some(op.clone());
                            keep = false;
                        }
                        if ui.button(t("Cancel")).clicked() {
                            keep = false;
                        }
                    }
                    None => {
                        if ui.button(t("Close")).clicked() {
                            keep = false;
                        }
                    }
                });
            }
            Dialog::Branches(picker) => {
                ui.set_width(420.0);
                picked = picker.ui(ui, theme, &branches);
            }
            Dialog::Identity { name, email, then } => {
                ui.set_width(380.0);
                heading(ui, &t("Set Author"));
                ui.label(t("Enter the name and email address to record in commits."));
                ui.label(RichText::new(t("This applies to this repository only.")).small().color(theme.text_dim));
                ui.add_space(8.0);
                let field = |ui: &mut egui::Ui, label: &str, value: &mut String| {
                    ui.label(RichText::new(label).small());
                    ui.add(egui::TextEdit::singleline(value).desired_width(f32::INFINITY))
                };
                field(ui, &t("Name"), name);
                field(ui, &t("Email address"), email);
                ui.add_space(14.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let ready = !name.trim().is_empty() && !email.trim().is_empty();
                    if ui.add_enabled(ready, egui::Button::new(t("Save and Commit"))).clicked() {
                        run = Some(Op::Identity {
                            name: name.trim().to_owned(),
                            email: email.trim().to_owned(),
                            then: then.clone(),
                        });
                        keep = false;
                    }
                    if ui.button(t("Cancel")).clicked() {
                        keep = false;
                    }
                });
            }
        });
        if modal.should_close() {
            keep = false;
        }

        let mut next = None;
        match picked {
            Some(Picked::Switch { name, remote }) if self.unsaved > 0 => {
                next = Some(Dialog::switch_with_unsaved(name, remote, self.unsaved));
            }
            Some(Picked::Switch { name, remote }) => run = Some(Op::Switch { name, remote }),
            Some(Picked::Create(name)) => {
                let from = match &dialog {
                    Dialog::Branches(picker) => picker.from.clone(),
                    _ => None,
                };
                run = Some(Op::CreateBranch { name, from });
            }
            Some(Picked::Delete(name)) => next = Some(Dialog::delete_branch(name)),
            None => {}
        }
        if run.is_some() {
            keep = false;
        }
        if let Some(next) = next {
            // `open_dialog` は使わない。取り出し中なので、戻り先が消える欄で上書きされる。
            if let Some(id) = ctx.memory(|m| m.focused()) {
                ctx.memory_mut(|m| m.surrender_focus(id));
            }
            self.dialog = Some(next);
            ctx.request_repaint();
        } else if keep {
            self.dialog = Some(dialog);
        } else {
            // 閉じたら、出す前の欄にフォーカスを戻す。
            if let Some(id) = ctx.memory(|m| m.focused()) {
                ctx.memory_mut(|m| m.surrender_focus(id));
            }
            if let Some(id) = self.dialog_return.take() {
                ctx.memory_mut(|m| m.request_focus(id));
            }
            ctx.request_repaint();
        }
        if let Some(op) = run {
            self.start_checked(op, ctx, trusted);
        }
        Vec::new()
    }
}

fn heading(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(15.0).strong());
    ui.add_space(8.0);
}

fn item_list(ui: &mut egui::Ui, theme: &Theme, items: &[String]) {
    ui.add_space(8.0);
    Frame::new().fill(theme.editor_bg).corner_radius(4).inner_margin(8.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        egui::ScrollArea::vertical().max_height(150.0).show(ui, |ui| {
            for item in items.iter().take(MAX_ITEMS) {
                ui.add(egui::Label::new(RichText::new(item).monospace().small()).truncate());
            }
            if items.len() > MAX_ITEMS {
                ui.label(RichText::new(tf("and {count} more", &[("count", &(items.len() - MAX_ITEMS))])).small());
            }
        });
    });
}

impl Picker {
    fn ui(&mut self, ui: &mut egui::Ui, theme: &Theme, branches: &[Branch]) -> Option<Picked> {
        heading(ui, &if self.from.is_some() { t("Create Branch from Commit") } else { t("Switch Branch") });

        let mut ime = false;
        ui.input(|i| {
            for event in &i.events {
                if let egui::Event::Ime(event) = event {
                    ime = true;
                    self.composing = matches!(event, egui::ImeEvent::Preedit { text, .. } if !text.is_empty());
                }
            }
        });
        let (mut up, mut down, mut enter) = (false, false, false);
        if !self.composing && !ime {
            ui.input_mut(|i| {
                up = i.consume_key(Modifiers::NONE, Key::ArrowUp);
                down = i.consume_key(Modifiers::NONE, Key::ArrowDown);
                enter = i.consume_key(Modifiers::NONE, Key::Enter);
            });
        }
        let hint = if self.from.is_some() { t("New branch name") } else { t("Filter, or enter a new branch name") };
        let edit = ui.add(
            egui::TextEdit::singleline(&mut self.filter)
                .desired_width(f32::INFINITY)
                .hint_text(RichText::new(hint.as_ref()).color(theme.text_dim)),
        );
        if !self.focused_once {
            edit.request_focus();
            self.focused_once = true;
        }
        if edit.changed() {
            self.selected = 0;
        }
        ui.add_space(6.0);

        let typed = self.filter.trim();
        let wanted = typed.to_lowercase();
        let exists = branches.iter().any(|b| !b.remote && b.name == typed);
        let create = (!typed.is_empty() && !exists).then(|| typed.to_owned());
        let shown: Vec<&Branch> = if self.from.is_some() {
            Vec::new()
        } else {
            let found = |remote: bool| {
                branches.iter().filter(move |b| b.remote == remote).filter(|b| b.name.to_lowercase().contains(&wanted))
            };
            found(false).chain(found(true)).collect()
        };
        // 作成の行は、絞り込みの結果があるときは後ろに置く(打ち間違いで作らないように)。
        let rows = shown.len() + usize::from(create.is_some());
        if rows > 0 {
            let step = if down { 1 } else if up { rows - 1 } else { 0 };
            self.selected = (self.selected.min(rows - 1) + step) % rows;
        }

        let mut picked = None;
        let choose = |i: usize| match shown.get(i) {
            Some(b) if b.current => None,
            Some(b) => Some(Picked::Switch { name: b.name.clone(), remote: b.remote }),
            None => create.clone().map(Picked::Create),
        };
        // 同じ名前のローカルブランチがあるリモートは、ローカルのほうに切り替える。
        let choose = |i: usize| match choose(i) {
            Some(Picked::Switch { name, remote: true }) => {
                let local = name.split_once('/').map_or("", |(_, rest)| rest);
                match branches.iter().find(|b| !b.remote && b.name == local) {
                    Some(b) if b.current => None,
                    Some(b) => Some(Picked::Switch { name: b.name.clone(), remote: false }),
                    None => Some(Picked::Switch { name, remote: true }),
                }
            }
            picked => picked,
        };
        if enter && rows > 0 {
            picked = choose(self.selected);
        }
        egui::ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            for i in 0..rows {
                let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::click());
                let hovered = ui.rect_contains_pointer(rect);
                if i == self.selected {
                    ui.painter().rect_filled(rect, 4.0, theme.selection);
                    if up || down {
                        response.scroll_to_me(None);
                    }
                } else if hovered {
                    ui.painter().rect_filled(rect, 4.0, theme.hover);
                }
                let y = rect.center().y;
                let at = pos2(rect.left() + 13.0, y);
                let mut job = LayoutJob::default();
                let mut deletable = None;
                match shown.get(i) {
                    Some(branch) => {
                        let icon = if branch.current { Icon::Check } else { Icon::Branch };
                        icons::paint(ui.painter(), icon, at, theme.accent);
                        job.append(&branch.name, 0.0, format(13.0, theme.text));
                        let note = if branch.current {
                            t("Current branch")
                        } else if branch.remote {
                            t("Remote")
                        } else {
                            deletable = Some(branch.name.clone());
                            Cow::Borrowed("")
                        };
                        job.append(&note, 10.0, format(11.0, theme.text_dim));
                    }
                    None => {
                        icons::paint(ui.painter(), Icon::Plus, at, theme.accent);
                        job.append(&t("Create new branch: "), 0.0, format(13.0, theme.text_dim));
                        job.append(typed, 0.0, format(13.0, theme.text));
                    }
                }
                let galley = ui.painter().layout_job(elided(job, rect.width() - 56.0));
                ui.painter().galley(pos2(rect.left() + 26.0, y - galley.size().y / 2.0), galley, theme.text);
                let mut delete = false;
                if let Some(name) = deletable
                    && hovered
                {
                    let center = pos2(rect.right() - BUTTON_SIZE / 2.0 - 4.0, y);
                    let id = response.id.with("delete");
                    delete = icons::button_at(ui, theme, Icon::Trash, center, id, &t("Delete Branch")).clicked();
                    if delete {
                        picked = Some(Picked::Delete(name));
                    }
                }
                if !delete && response.clicked() {
                    picked = choose(i);
                }
            }
            if rows == 0 {
                let note = if exists { t("A branch with that name already exists") } else { t("Enter a branch name") };
                ui.label(RichText::new(note.as_ref()).color(theme.text_dim));
            }
        });
        picked
    }
}

#[cfg(test)]
impl GitState {
    /// 表示中の確認の題名。
    pub(super) fn dialog_title(&self) -> Option<&'static str> {
        match &self.dialog {
            Some(Dialog::Confirm(confirm)) => Some(confirm.title),
            Some(Dialog::Branches(_)) => Some("Branches"),
            Some(Dialog::Identity { .. }) => Some("Author"),
            None => None,
        }
    }

    /// 確認ダイアログの実行ボタンを押したことにする。
    pub(super) fn accept(&mut self, ctx: &egui::Context) {
        let Some(Dialog::Confirm(confirm)) = self.dialog.take() else {
            panic!("no confirmation to accept");
        };
        let Confirm { accept: Some((_, op)), trust, .. } = *confirm else {
            panic!("no confirmation to accept");
        };
        self.start_checked(op, ctx, trust);
    }
}
