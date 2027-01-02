//! 確認ダイアログ、ブランチの選択、作成者の設定。
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::PathBuf;

use eframe::egui::text::LayoutJob;
use eframe::egui::{
    self, Align, Color32, Frame, Id, Key, Layout, Modifiers, RichText, Sense, pos2, vec2,
};

use super::icons::{self, BUTTON_SIZE, Icon};
use super::ops::{CommitBinding, Op, PublishTarget, Target};
use super::panel::{elided, format};
use super::status::Branch;
use super::GitState;
use crate::commands::AppAction;
use crate::i18n::{mark, t, t_dyn, tf};
use crate::theme::{self, Theme, tokens};
use crate::ui::{icons as ui_icons, widgets::{self, Variant}};

/// 確認の一覧に出すファイルの数。
const MAX_ITEMS: usize = 100;

pub enum Dialog {
    Confirm(Box<Confirm>),
    Branches(Picker),
    Identity { name: String, email: String, then: Box<Op>, binding: CommitBinding },
}

pub struct Confirm {
    title: &'static str,
    body: String,
    items: Vec<String>,
    /// 実行するボタンと操作。なければ「閉じる」だけ。
    accept: Option<(&'static str, Op)>,
    /// 取り返しのつかない操作。
    danger: bool,
    /// 新しく開いたときだけ警告文のスクロール位置を戻す。
    scroll_reset: bool,
    /// 実行すると、このフォルダーを信頼する。
    trust: Option<(PathBuf, Option<Vec<u8>>)>,
}

#[derive(Default)]
pub struct Picker {
    filter: String,
    selected: Option<PickerRow>,
    presented: Vec<PickerRow>,
    composing: bool,
    /// このコミットから新しいブランチを作る。
    from: Option<String>,
    focused_once: bool,
}

fn matching_branches<'a>(branches: &'a [Branch], typed: &str) -> Vec<&'a Branch> {
    let wanted = typed.to_lowercase();
    let mut shown: Vec<_> = branches.iter().filter(|b| b.name.to_lowercase().contains(&wanted)).collect();
    // Stable sort keeps the existing recency ordering among equal matches.
    // Exact names (including a full remote name) take precedence over substrings.
    shown.sort_by_key(|b| (b.name != typed, b.remote));
    shown
}

/// ブランチの選択で決まったこと。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Picked {
    Switch { name: String, remote: bool },
    Create(String),
    Delete(String),
}

/// A single borrowed lookup per frame: a remote row may resolve to a local
/// branch, including one excluded by the current text filter.
fn local_branches(branches: &[Branch]) -> HashMap<&str, &Branch> {
    let mut local = HashMap::new();
    for branch in branches.iter().filter(|b| !b.remote) {
        // Keep the original first-match behavior, even for a repeated row.
        local.entry(branch.name.as_str()).or_insert(branch);
    }
    local
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum BranchChoice {
    Current,
    Direct,
    LocalAlias,
}

/// Display identity plus the effective action. The alias target is a suffix
/// of the displayed name, so there is no second owned string per row.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum PickerRow {
    Branch { name: String, remote: bool, current: bool, choice: BranchChoice },
    Create(String),
}

impl PickerRow {
    fn branch(branch: &Branch, local: &HashMap<&str, &Branch>) -> Self {
        let choice = if branch.current {
            BranchChoice::Current
        } else if branch.remote {
            let name = branch.name.split_once('/').map_or("", |(_, rest)| rest);
            match local.get(name) {
                Some(b) if b.current => BranchChoice::Current,
                Some(_) => BranchChoice::LocalAlias,
                None => BranchChoice::Direct,
            }
        } else {
            BranchChoice::Direct
        };
        Self::Branch { name: branch.name.clone(), remote: branch.remote, current: branch.current, choice }
    }

    fn action(&self) -> Option<Picked> {
        match self {
            Self::Branch { choice: BranchChoice::Current, .. } => None,
            Self::Branch { name, remote, choice: BranchChoice::Direct, .. } =>
                Some(Picked::Switch { name: name.clone(), remote: *remote }),
            Self::Branch { name, choice: BranchChoice::LocalAlias, .. } =>
                Some(Picked::Switch { name: name.split_once('/')?.1.to_owned(), remote: false }),
            Self::Create(name) => Some(Picked::Create(name.clone())),
        }
    }
}

fn selected_row(
    old: Option<&PickerRow>, rows: &[PickerRow], reset: bool, up: bool, down: bool,
) -> Option<usize> {
    if rows.is_empty() { return None; }
    let selected = if reset { Some(0) } else { old.and_then(|old| rows.iter().position(|row| row == old)) };
    if down {
        Some(selected.map_or(0, |i| (i + 1) % rows.len()))
    } else if up {
        Some(selected.map_or(rows.len() - 1, |i| (i + rows.len() - 1) % rows.len()))
    } else {
        selected
    }
}

impl Dialog {
    /// `title` と `accept` のラベルは英語の原文(`mark`)。表示するときに訳す。
    fn confirm(title: &'static str, body: impl Into<String>, accept: Option<(&'static str, Op)>) -> Self {
        Self::Confirm(Box::new(Confirm { title, body: body.into(), items: Vec::new(), accept, danger: false, scroll_reset: true, trust: None }))
    }

    pub fn identity(then: Op, binding: CommitBinding) -> Self {
        Self::Identity { name: String::new(), email: String::new(), then: Box::new(then), binding }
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
        Self::Confirm(Box::new(Confirm { title: mark("Discard Changes"), body, items, accept, danger: true, scroll_reset: true, trust: None }))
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
            scroll_reset: true,
            trust: Some((top, git_dir)),
        }))
    }

    pub fn diverged() -> Self {
        let body = t("Both your branch and the remote have new commits.\nMerge them and pull?");
        Self::confirm(mark("History Has Diverged"), body, Some((mark("Merge and Pull"), Op::Pull { merge: true })))
    }

    pub fn publish(target: Box<PublishTarget>) -> Self {
        let body = tf(
            "Branch {branch} does not exist on the remote yet.\nPublish it to {remote}?",
            &[("branch", &target.branch), ("remote", &target.remote)],
        );
        Self::confirm(mark("Publish Branch"), body, Some((mark("Publish"), Op::Publish(target))))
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
            scroll_reset: true,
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
        // ブランチの一覧は「選ぶだけ」の小さな画面なので、ほかの確認画面より余白を詰める。
        let padding = if matches!(dialog, Dialog::Branches(_)) { tokens::space::MD } else { tokens::space::XL };
        let frame = theme.popup_frame().inner_margin(padding);
        let width = (ctx.content_rect().width() - 64.0).clamp(240.0, 420.0);
        // Keep the footer reachable even for long warnings and tiny windows.
        let body_height = (ctx.content_rect().height() - 168.0).max(80.0);
        let modal = egui::Modal::new(Id::unique("git-dialog")).frame(frame).backdrop_color(theme.modal_backdrop()).show(ctx, |ui| match &mut dialog {
            Dialog::Confirm(confirm) => {
                let compact_width = if confirm.trust.is_some() { 380.0 } else { 340.0 };
                ui.set_width(width.min(compact_width));
                // The yellow warning triangle signals an explicit confirmation, not success.
                let caution = confirm.accept.is_some();
                let tint = if confirm.danger { theme.error } else if caution { theme.warning } else { theme.accent };
                confirm_heading(ui, theme, &t_dyn(confirm.title), caution, tint);
                let mut scroll = egui::ScrollArea::vertical().max_height(body_height);
                if std::mem::take(&mut confirm.scroll_reset) {
                    scroll = scroll.vertical_scroll_offset(0.0);
                }
                Frame::new().inner_margin(egui::Margin { left: 32, right: 0, top: 0, bottom: 0 }).show(ui, |ui| {
                    scroll.show(ui, |ui| {
                        let mut body = confirm.body.as_str();
                        if let Some((top, _)) = &confirm.trust {
                            // This is the actual consent target, independent of language-pack text.
                            let path = top.display().to_string();
                            Frame::new().fill(theme.widget_bg).stroke(egui::Stroke::new(1.0, theme.border_soft()))
                                .corner_radius(tokens::radius::SM).inner_margin(tokens::space::MD).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.add(egui::Label::new(RichText::new(&path).monospace().color(theme.text)).wrap());
                            });
                            ui.add_space(tokens::space::MD);
                            // Avoid repeating the path if the original localized text starts with it;
                            // do not remove or rewrite any other warning text.
                            body = trust_body(body, &path);
                        }
                        ui.add(egui::Label::new(RichText::new(body)
                            .size(tokens::text_size::BODY).color(theme.text)).wrap());
                        if !confirm.items.is_empty() {
                            item_list(ui, theme, &confirm.items);
                        }
                    });
                });
                ui.add_space(tokens::space::LG);
                ui.with_layout(Layout::right_to_left(Align::Center).with_main_wrap(true), |ui| match &confirm.accept {
                    Some((label, op)) => {
                        let variant = if confirm.danger { Variant::Danger } else { Variant::Primary };
                        if dialog_button(ui, theme, &t_dyn(label), variant, true).clicked() {
                            trusted.clone_from(&confirm.trust);
                            run = Some(op.clone());
                            keep = false;
                        }
                        if dialog_button(ui, theme, &t("Cancel"), Variant::Secondary, true).clicked() {
                            keep = false;
                        }
                    }
                    None => {
                        if dialog_button(ui, theme, &t("Close"), Variant::Secondary, true).clicked() {
                            keep = false;
                        }
                    }
                });
            }
            Dialog::Branches(picker) => {
                ui.set_width(width);
                picked = picker.ui(ui, theme, &branches);
            }
            Dialog::Identity { name, email, then, binding } => {
                ui.set_width(width);
                heading(ui, theme, &t("Set Author"), false, theme.accent);
                ui.label(t("Enter the name and email address to record in commits."));
                ui.label(RichText::new(t("This applies to this repository only.")).small().color(theme.text_dim));
                ui.add_space(8.0);
                let field = |ui: &mut egui::Ui, label: &str, value: &mut String| {
                    ui.label(RichText::new(label).small());
                    ui.add(egui::TextEdit::singleline(value).desired_width(f32::INFINITY))
                };
                field(ui, &t("Name"), name);
                field(ui, &t("Email address"), email);
                footer_rule(ui, theme);
                ui.with_layout(Layout::right_to_left(Align::Center).with_main_wrap(true), |ui| {
                    let ready = !name.trim().is_empty() && !email.trim().is_empty();
                    if dialog_button(ui, theme, &t("Save and Commit"), Variant::Primary, ready).clicked() {
                        run = Some(Op::Identity {
                            name: name.trim().to_owned(),
                            email: email.trim().to_owned(),
                            then: then.clone(),
                            binding: binding.clone(),
                        });
                        keep = false;
                    }
                    if dialog_button(ui, theme, &t("Cancel"), Variant::Secondary, true).clicked() {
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

fn trust_body<'a>(body: &'a str, path: &str) -> &'a str {
    body.strip_prefix(path).and_then(|rest| rest.strip_prefix('\n')).unwrap_or(body)
}

fn confirm_heading(ui: &mut egui::Ui, theme: &Theme, text: &str, caution: bool, tint: Color32) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = tokens::space::MD;
        let (rect, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
        let center = rect.center();
        if caution {
            let triangle = theme::ensure_contrast(tint, theme.popup_bg, 3.0);
            ui.painter().add(egui::Shape::convex_polygon(vec![
                center + vec2(0.0, -9.0), center + vec2(-10.0, 8.0),
                center + vec2(10.0, 8.0),
            ], triangle, egui::Stroke::NONE));
            let ink = theme::ensure_contrast(Color32::BLACK, triangle, 4.5);
            ui.painter().line_segment([center + vec2(0.0, -3.0), center + vec2(0.0, 2.0)], egui::Stroke::new(1.8, ink));
            ui.painter().circle_filled(center + vec2(0.0, 5.0), 1.0, ink);
        } else {
            ui_icons::paint(ui.painter(), ui_icons::Icon::SourceControl, center, theme::ensure_contrast(tint, theme.popup_bg, 3.0), 1.0);
        }
        ui.add(egui::Label::new(RichText::new(text).size(tokens::text_size::TITLE)
            .strong().color(theme.text)).wrap());
    });
    ui.add_space(tokens::space::SM);
}

fn heading(ui: &mut egui::Ui, theme: &Theme, text: &str, caution: bool, tint: Color32) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = tokens::space::LG;
        let (rect, _) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::hover());
        let bg = theme::mix(theme.popup_bg, tint, 0.13);
        ui.painter().rect_filled(rect, tokens::radius::SM, bg);
        let center = rect.center();
        if caution {
            let triangle = theme::ensure_contrast(tint, bg, 3.0);
            ui.painter().add(egui::Shape::convex_polygon(vec![
                center + vec2(0.0, -9.0), center + vec2(-10.0, 9.0),
                center + vec2(10.0, 9.0),
            ], triangle, egui::Stroke::NONE));
            let ink = theme::ensure_contrast(Color32::BLACK, triangle, 4.5);
            ui.painter().line_segment([center + vec2(0.0, -3.0), center + vec2(0.0, 3.0)], egui::Stroke::new(1.8, ink));
            ui.painter().circle_filled(center + vec2(0.0, 6.0), 1.0, ink);
        } else {
            ui_icons::paint(ui.painter(), ui_icons::Icon::SourceControl, center, theme::ensure_contrast(tint, bg, 3.0), 1.0);
        }
        ui.add(egui::Label::new(RichText::new(text).size(tokens::text_size::TITLE)
            .strong().color(theme.text)).wrap());
    });
    ui.add_space(tokens::space::LG);
}

/// 控えめな1行の説明。一覧の行の印と左端をそろえる。
fn caption(ui: &mut egui::Ui, theme: &Theme, text: &str) {
    Frame::new().inner_margin(egui::Margin { left: 6, right: 6, top: 0, bottom: 0 }).show(ui, |ui| {
        ui.add(egui::Label::new(RichText::new(text).size(tokens::text_size::SMALL).color(theme.text_dim)).wrap());
    });
}

fn footer_rule(ui: &mut egui::Ui, theme: &Theme) {
    ui.add_space(tokens::space::LG);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(rect.x_range(), rect.center().y, egui::Stroke::new(1.0, theme.border_soft()));
    ui.add_space(tokens::space::MD);
}

fn dialog_button(ui: &mut egui::Ui, theme: &Theme, text: &str, variant: Variant, enabled: bool) -> egui::Response {
    // 押せないときは控えめな配色にする(主ボタンの配色を薄くすると、明るいテーマで文字が読めない)。
    let variant = if enabled { variant } else { Variant::Secondary };
    ui.scope(|ui| {
        ui.spacing_mut().button_padding = vec2(12.0, 5.0);
        // Native buttons retain keyboard navigation, focus and accessible text.
        // Match the app's existing button palette for each interaction state.
        // テーマ全体の文字色の上書きが残ると、下の文字色(fg_stroke)が使われない。
        ui.visuals_mut().override_text_color = None;
        let visuals = &mut ui.visuals_mut().widgets;
        for (visual, hover, pressed) in [
            (&mut visuals.inactive, 0.0, false),
            (&mut visuals.hovered, 1.0, false),
            (&mut visuals.active, 1.0, true),
        ] {
            let (fill, stroke, fg) = widgets::button_palette(theme, variant, hover, pressed);
            visual.bg_fill = fill;
            visual.weak_bg_fill = fill;
            visual.bg_stroke = stroke;
            visual.fg_stroke.color = fg;
        }
        ui.add_enabled(enabled, egui::Button::new(RichText::new(text).size(tokens::text_size::BODY))
            .min_size(vec2(76.0, 26.0))
            .corner_radius(tokens::radius::SM))
    }).inner
}

fn item_list(ui: &mut egui::Ui, theme: &Theme, items: &[String]) {
    ui.add_space(8.0);
    Frame::new().fill(theme.editor_bg).stroke(egui::Stroke::new(1.0, theme.border_soft()))
        .corner_radius(tokens::radius::MD).inner_margin(tokens::space::MD).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = tokens::space::SM;
        for item in items.iter().take(MAX_ITEMS) {
            ui.add(egui::Label::new(RichText::new(item).monospace().small()).wrap());
        }
        if items.len() > MAX_ITEMS {
            ui.label(RichText::new(tf("and {count} more", &[("count", &(items.len() - MAX_ITEMS))])).small());
        }
    });
}

impl Picker {
    fn ui(&mut self, ui: &mut egui::Ui, theme: &Theme, branches: &[Branch]) -> Option<Picked> {
        // 見出しは小さな1行にして、入力欄と一覧を主役にする。
        let title = if self.from.is_some() { t("Create Branch from Commit") } else { t("Switch Branch") };
        caption(ui, theme, &title);
        ui.add_space(tokens::space::SM);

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
        let first_frame = !self.focused_once;
        if first_frame {
            edit.request_focus();
            self.focused_once = true;
        }
        let filter_changed = edit.changed();
        ui.add_space(tokens::space::SM);

        let typed = self.filter.trim();
        let local = local_branches(branches);
        let exists = local.contains_key(typed);
        let create = (!typed.is_empty() && !exists).then(|| typed.to_owned());
        let shown: Vec<&Branch> = if self.from.is_some() {
            Vec::new()
        } else {
            matching_branches(branches, typed)
        };
        // 作成の行は、絞り込みの結果があるときは後ろに置く(打ち間違いで作らないように)。
        let mut row_keys: Vec<_> = shown.iter().map(|branch| PickerRow::branch(branch, &local)).collect();
        if let Some(name) = create { row_keys.push(PickerRow::Create(name)); }
        let rows = row_keys.len();
        let rows_changed = self.presented != row_keys;
        let selected = selected_row(self.selected.as_ref(), &row_keys, first_frame || filter_changed, up, down);
        self.selected = selected.map(|i| row_keys[i].clone());

        // A refresh may change the rows between input and presentation. Do
        // not act on an unseen order: repaint once, then accept interaction.
        // A simultaneous filter edit still selects its best match, but Enter
        // must wait until that result has actually been presented.
        if rows_changed { ui.ctx().request_repaint(); }
        let mut picked = None;
        if enter && !rows_changed {
            picked = selected.and_then(|i| row_keys[i].action());
        }
        egui::ScrollArea::vertical().max_height((ui.ctx().content_rect().height() - 140.0).clamp(80.0, 280.0)).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            for (i, row) in row_keys.iter().enumerate() {
                let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
                let id = ui.make_persistent_id(("git-branch-row", row));
                let response = ui.interact(rect, id, if rows_changed { Sense::hover() } else { Sense::click() });
                let hovered = ui.rect_contains_pointer(rect);
                if Some(i) == selected {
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
                    && hovered && !rows_changed
                {
                    let center = pos2(rect.right() - BUTTON_SIZE / 2.0 - 4.0, y);
                    let id = response.id.with("delete");
                    delete = icons::button_at(ui, theme, Icon::Trash, center, id, &t("Delete Branch")).clicked();
                    if delete {
                        picked = Some(Picked::Delete(name));
                    }
                }
                if !rows_changed && !delete && response.clicked() {
                    picked = row.action();
                }
            }
            if rows == 0 {
                let note = if exists { t("A branch with that name already exists") } else { t("Enter a branch name") };
                caption(ui, theme, &note);
            }
        });
        self.presented = row_keys;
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

#[cfg(test)]
mod dialog_design_tests {
    use super::*;

    #[test]
    fn trust_text_only_separates_an_exact_path_prefix() {
        assert_eq!(trust_body("日本語/path\nwarning", "日本語/path"), "warning");
        assert_eq!(trust_body("/path\nwith newline\nwarning", "/path\nwith newline"), "warning");
        assert_eq!(trust_body("warning\n/path", "/path"), "warning\n/path");
        assert_eq!(trust_body("/path2\nwarning", "/path"), "/path2\nwarning");
    }

    fn text_bounds(shape: &egui::Shape, label: &str, out: &mut Vec<egui::Rect>) {
        match shape {
            egui::Shape::Text(t) if t.galley.text() == label => out.push(t.visual_bounding_rect()),
            egui::Shape::Vec(items) => items.iter().for_each(|item| text_bounds(item, label, out)),
            _ => {}
        }
    }

    /// `label` と同じ文字の、実際に塗られる色を、描いた順に集める。
    fn text_colors(shape: &egui::Shape, label: &str, out: &mut Vec<egui::Color32>) {
        match shape {
            egui::Shape::Text(t) if t.galley.text() == label => {
                let own = t.galley.job.sections.first().map(|s| s.format.color);
                out.push(t.override_text_color
                    .or(own.filter(|c| *c != egui::Color32::PLACEHOLDER))
                    .unwrap_or(t.fallback_color));
            }
            egui::Shape::Vec(items) => items.iter().for_each(|item| text_colors(item, label, out)),
            _ => {}
        }
    }

    #[test]
    fn dialog_buttons_draw_labels_in_their_palette_colors() {
        for theme in Theme::builtin() {
            let ctx = egui::Context::default();
            theme.apply(&ctx);
            let mut state = GitState::default();
            state.open_dialog(&ctx, Dialog::commit_all(Op::Stage(Vec::new())));
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1280.0, 800.0));
            let mut shapes = Vec::new();
            // 出始めの半透明が終わるまで描く。
            for step in 1..=20 {
                let input = egui::RawInput { screen_rect: Some(screen), time: Some(f64::from(step) * 0.05), ..Default::default() };
                let mut output = ctx.run_ui(input, |ui| { state.overlay_ui(ui.ctx(), &theme); });
                output.textures_delta.clear();
                shapes = output.shapes;
            }
            // 見出しも "Commit All" なので、後に描くボタンの方を見る。
            for (label, variant) in [("Commit All", Variant::Primary), ("Cancel", Variant::Secondary)] {
                let mut drawn = Vec::new();
                shapes.iter().for_each(|s| text_colors(&s.shape, label, &mut drawn));
                let drawn = *drawn.last().expect("button label drawn");
                let (_, _, expected) = widgets::button_palette(&theme, variant, 0.0, false);
                assert_eq!(drawn, expected, "{}: {label}", theme.name);
            }
        }
    }

    #[test]
    fn a_disabled_primary_button_uses_the_neutral_colors() {
        for theme in Theme::builtin() {
            let ctx = egui::Context::default();
            theme.apply(&ctx);
            let mut state = GitState::default();
            // 名前とメールが空なので、「保存してコミット」は押せない。
            state.open_dialog(&ctx, Dialog::identity(Op::Init, CommitBinding::default()));
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1280.0, 800.0));
            let mut shapes = Vec::new();
            for step in 1..=20 {
                let input = egui::RawInput { screen_rect: Some(screen), time: Some(f64::from(step) * 0.05), ..Default::default() };
                let mut output = ctx.run_ui(input, |ui| { state.overlay_ui(ui.ctx(), &theme); });
                output.textures_delta.clear();
                shapes = output.shapes;
            }
            let mut drawn = Vec::new();
            shapes.iter().for_each(|s| text_colors(&s.shape, "Save and Commit", &mut drawn));
            let (_, _, neutral) = widgets::button_palette(&theme, Variant::Secondary, 0.0, false);
            let faded = neutral.gamma_multiply(egui::Visuals::dark().disabled_alpha());
            assert_eq!(*drawn.last().expect("button label drawn"), faded, "{}", theme.name);
        }
    }

    #[test]
    fn confirm_actions_stay_visible_on_small_and_scaled_windows() {
        for theme in [Theme::dark(), Theme::light()] {
            for (size, scale) in [(vec2(640.0, 400.0), 1.0), (vec2(640.0, 400.0), 2.0), (vec2(1280.0, 800.0), 1.0)] {
                let ctx = egui::Context::default();
                theme.apply(&ctx);
                ctx.set_pixels_per_point(scale);
                let mut state = GitState::default();
                let long_items = (0..100).map(|i| format!("folder/{i}/{}", "file.txt".repeat(12))).collect();
                for (dialog, label) in [
                    (Dialog::commit_all(Op::Stage(Vec::new())), "Commit All"),
                    (Dialog::trust(PathBuf::from("/tmp/project"), None, long_items, Op::Init), "Trust and Run"),
                ] {
                    state.open_dialog(&ctx, dialog);
                    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
                    let mut cancel = Vec::new();
                    let mut accept = Vec::new();
                    for _ in 0..3 {
                        let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
                        let mut output = ctx.run_ui(input, |ui| { state.overlay_ui(ui.ctx(), &theme); });
                        output.textures_delta.clear();
                        cancel.clear();
                        accept.clear();
                        for clipped in &output.shapes {
                            text_bounds(&clipped.shape, "Cancel", &mut cancel);
                            text_bounds(&clipped.shape, label, &mut accept);
                        }
                    }
                    let cancel = *cancel.last().expect("cancel button drawn");
                    let accept = *accept.last().expect("accept button drawn");
                    assert!(screen.contains_rect(cancel) && screen.contains_rect(accept), "{size:?} x{scale}: {cancel:?} {accept:?}");
                    assert!(cancel.right() <= accept.left() + 1.0 && (cancel.center().y - accept.center().y).abs() < 5.0);
                    assert!(state.dialog_open());
                    // Do not execute any Git operation in this visual test.
                    state.dialog = None;
                }
            }
        }
    }
}

#[cfg(test)]
mod matching_tests {
    use super::*;

    fn branch(name: &str, remote: bool, current: bool) -> Branch {
        Branch { name: name.to_owned(), remote, current }
    }

    fn keys(branches: &[Branch]) -> Vec<PickerRow> {
        let local = local_branches(branches);
        matching_branches(branches, "").into_iter().map(|b| PickerRow::branch(b, &local)).collect()
    }

    #[test]
    fn selection_tracks_branch_identity_and_never_clamps_to_another_row() {
        let rows = keys(&[branch("alpha", false, false), branch("beta", false, false)]);
        let ordered = keys(&[branch("beta", false, false), branch("alpha", false, false)]);
        assert_eq!(selected_row(None, &rows, true, false, false), Some(0));
        assert_eq!(selected_row(Some(&rows[0]), &rows, false, false, true), Some(1));
        assert_eq!(selected_row(Some(&rows[0]), &ordered, false, false, false), Some(1));
        assert_eq!(selected_row(Some(&rows[0]), &ordered[..1], false, false, false), None);
        assert_eq!(selected_row(None, &ordered[..1], false, false, false), None);
        assert_eq!(selected_row(None, &ordered, false, false, true), Some(0));
        assert_eq!(selected_row(None, &ordered, false, true, false), Some(1));
        assert_eq!(selected_row(None, &[], true, false, false), None);
        assert_eq!(selected_row(Some(&rows[0]), &ordered, true, false, false), Some(0));
    }

    #[test]
    fn changed_current_and_remote_target_or_create_are_not_the_same_choice() {
        let original = [branch("origin/topic", true, false)];
        let old = PickerRow::branch(&original[0], &local_branches(&original));
        assert_eq!(old.action(), Some(Picked::Switch { name: "origin/topic".into(), remote: true }));
        let with_local = [branch("topic", false, false), branch("origin/topic", true, false)];
        let new = PickerRow::branch(&with_local[1], &local_branches(&with_local));
        assert_eq!(new.action(), Some(Picked::Switch { name: "topic".into(), remote: false }));
        let rows = keys(&with_local);
        assert_eq!(selected_row(Some(&old), &rows, false, false, false), None);
        assert_eq!(selected_row(Some(&PickerRow::Create("topic".into())), &rows, false, false, false), None);
        let current = [branch("topic", false, true), branch("origin/topic", true, false)];
        assert_eq!(PickerRow::branch(&current[1], &local_branches(&current)).action(), None);
        assert_eq!(selected_row(Some(&new), &keys(&current), false, false, false), None);
        assert_eq!(selected_row(Some(&rows[0]), &keys(&current), false, false, false), None);
    }

    fn picker_frame(ctx: &egui::Context, picker: &mut Picker, theme: &Theme, branches: &[Branch], events: Vec<egui::Event>) -> (Option<Picked>, Vec<egui::epaint::ClippedShape>) {
        let mut picked = None;
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(640.0, 400.0));
        let mut output = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), focused: true, events, ..Default::default() }, |ui| {
            ui.set_width(420.0);
            picked = picker.ui(ui, theme, branches);
        });
        output.textures_delta.clear();
        (picked, output.shapes)
    }

    fn key_event(key: Key, pressed: bool) -> egui::Event {
        egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE }
    }

    #[test]
    fn picker_refresh_requires_a_presented_order_before_enter() {
        let theme = Theme::dark();
        let ctx = egui::Context::default();
        theme.apply(&ctx);
        let mut picker = Picker::default();
        let original = [branch("alpha", false, false), branch("beta", false, false)];
        let reordered = [branch("beta", false, false), branch("alpha", false, false)];
        for _ in 0..2 { assert_eq!(picker_frame(&ctx, &mut picker, &theme, &original, vec![]).0, None); }
        assert_eq!(picker_frame(&ctx, &mut picker, &theme, &reordered, vec![key_event(Key::Enter, true)]).0, None);
        assert_eq!(picker_frame(&ctx, &mut picker, &theme, &reordered, vec![key_event(Key::Enter, false)]).0, None);
        assert_eq!(picker_frame(&ctx, &mut picker, &theme, &reordered, vec![key_event(Key::Enter, true)]).0,
            Some(Picked::Switch { name: "alpha".into(), remote: false }));
        assert_eq!(picker_frame(&ctx, &mut picker, &theme, &reordered[..1], vec![key_event(Key::Enter, false)]).0, None);
        assert_eq!(picker_frame(&ctx, &mut picker, &theme, &reordered[..1], vec![key_event(Key::Enter, true)]).0, None);
        // A new explicit selection is required when the prior branch vanished.
        assert_eq!(picker_frame(&ctx, &mut picker, &theme, &reordered[..1], vec![key_event(Key::Enter, false), key_event(Key::ArrowDown, true)]).0, None);
        assert_eq!(picker_frame(&ctx, &mut picker, &theme, &reordered[..1], vec![key_event(Key::Enter, true)]).0,
            Some(Picked::Switch { name: "beta".into(), remote: false }));
    }

    fn selected_rect(shape: &egui::Shape, fill: Color32) -> Option<egui::Rect> {
        match shape {
            egui::Shape::Rect(r) if r.fill == fill && r.rect.height() == 26.0 && r.rect.width() > 100.0 => Some(r.rect),
            egui::Shape::Vec(items) => items.iter().find_map(|shape| selected_rect(shape, fill)),
            _ => None,
        }
    }

    #[test]
    fn picker_row_click_does_not_transfer_to_a_reordered_branch() {
        fn label_position(shape: &egui::Shape, name: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(text) if text.galley.text().trim() == name => Some(text.visual_bounding_rect().center()),
                egui::Shape::Vec(items) => items.iter().find_map(|shape| label_position(shape, name)),
                _ => None,
            }
        }
        let theme = Theme::dark();
        let ctx = egui::Context::default();
        theme.apply(&ctx);
        let mut picker = Picker::default();
        let original = [branch("alpha", false, false), branch("beta", false, false)];
        let reordered = [branch("beta", false, false), branch("alpha", false, false)];
        let _ = picker_frame(&ctx, &mut picker, &theme, &original, vec![]);
        let (_, shapes) = picker_frame(&ctx, &mut picker, &theme, &original, vec![]);
        let row = shapes.iter().find_map(|s| selected_rect(&s.shape, theme.selection)).expect("selected row rendered");
        let at = shapes.iter().find_map(|s| label_position(&s.shape, "alpha")).expect("row rendered");
        assert!(row.contains(at));
        let click = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        assert_eq!(picker_frame(&ctx, &mut picker, &theme, &original, vec![egui::Event::PointerMoved(at), click(at, true)]).0, None);
        assert_eq!(picker_frame(&ctx, &mut picker, &theme, &reordered, vec![click(at, false)]).0, None);
        // A fresh click on the newly presented beta row works normally. The
        // glyph center may differ by font; check the actual original row bounds.
        let (_, shapes) = picker_frame(&ctx, &mut picker, &theme, &reordered, vec![]);
        let beta = shapes.iter().find_map(|s| label_position(&s.shape, "beta")).expect("row rendered");
        assert!(row.contains(beta));
        assert_eq!(picker_frame(&ctx, &mut picker, &theme, &reordered, vec![egui::Event::PointerMoved(beta), click(beta, true)]).0, None);
        assert_eq!(picker_frame(&ctx, &mut picker, &theme, &reordered, vec![click(beta, false)]).0,
            Some(Picked::Switch { name: "beta".into(), remote: false }));
    }

    #[test]
    fn filter_and_enter_wait_for_newly_shown_result_and_create_still_works() {
        let theme = Theme::dark();
        let ctx = egui::Context::default();
        theme.apply(&ctx);
        let mut picker = Picker::default();
        let branches = [branch("alpha", false, false), branch("beta", false, false)];
        for _ in 0..2 { let _ = picker_frame(&ctx, &mut picker, &theme, &branches, vec![]); }
        assert_eq!(picker_frame(&ctx, &mut picker, &theme, &branches, vec![egui::Event::Text("beta".into()), key_event(Key::Enter, true)]).0, None);
        assert_eq!(picker.filter, "beta");
        assert_eq!(picker_frame(&ctx, &mut picker, &theme, &branches, vec![key_event(Key::Enter, false)]).0, None);
        assert_eq!(picker_frame(&ctx, &mut picker, &theme, &branches, vec![key_event(Key::Enter, true)]).0,
            Some(Picked::Switch { name: "beta".into(), remote: false }));

        let ctx = egui::Context::default();
        theme.apply(&ctx);
        let mut picker = Picker { from: Some("commit".into()), ..Picker::default() };
        for _ in 0..2 { let _ = picker_frame(&ctx, &mut picker, &theme, &branches, vec![]); }
        assert_eq!(picker_frame(&ctx, &mut picker, &theme, &branches, vec![egui::Event::Text("topic".into()), key_event(Key::Enter, true)]).0, None);
        assert_eq!(picker.filter, "topic");
        assert_eq!(picker_frame(&ctx, &mut picker, &theme, &branches, vec![key_event(Key::Enter, false)]).0, None);
        assert_eq!(picker_frame(&ctx, &mut picker, &theme, &branches, vec![key_event(Key::Enter, true)]).0,
            Some(Picked::Create("topic".into())));
    }

    #[test]
    fn delete_click_does_not_transfer_to_a_reordered_branch() {
        let theme = Theme::dark();
        let ctx = egui::Context::default();
        theme.apply(&ctx);
        let mut picker = Picker::default();
        let original = [branch("alpha", false, false), branch("beta", false, false)];
        let reordered = [branch("beta", false, false), branch("alpha", false, false)];
        let _ = picker_frame(&ctx, &mut picker, &theme, &original, vec![]);
        let (_, shapes) = picker_frame(&ctx, &mut picker, &theme, &original, vec![]);
        let row = shapes.iter().find_map(|s| selected_rect(&s.shape, theme.selection)).expect("selected row rendered");
        let at = pos2(row.right() - BUTTON_SIZE / 2.0 - 4.0, row.center().y);
        let click = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        // Hover to show the delete button, press, then refresh before release.
        assert_eq!(picker_frame(&ctx, &mut picker, &theme, &original, vec![egui::Event::PointerMoved(at)]).0, None);
        assert_eq!(picker_frame(&ctx, &mut picker, &theme, &original, vec![click(true)]).0, None);
        assert_eq!(picker_frame(&ctx, &mut picker, &theme, &reordered, vec![click(false)]).0, None);
        // Hover over the newly displayed row and click its own delete button.
        assert_eq!(picker_frame(&ctx, &mut picker, &theme, &reordered, vec![egui::Event::PointerMoved(at)]).0, None);
        assert_eq!(picker_frame(&ctx, &mut picker, &theme, &reordered, vec![click(true)]).0, None);
        assert_eq!(picker_frame(&ctx, &mut picker, &theme, &reordered, vec![click(false)]).0,
            Some(Picked::Delete("beta".into())));
    }

    #[test]
    fn exact_branch_names_rank_before_newer_partial_matches() {
        let branches = [
            Branch { name: "main-old".into(), remote: false, current: false },
            Branch { name: "other".into(), remote: false, current: true },
            Branch { name: "main".into(), remote: false, current: false },
            Branch { name: "origin/main".into(), remote: true, current: false },
        ];
        assert_eq!(matching_branches(&branches, "main")[0].name, "main");
        assert_eq!(matching_branches(&branches, "origin/main")[0].name, "origin/main");
        assert_eq!(matching_branches(&branches, "mai")[0].name, "main-old");
    }
}
