//! 下端のステータスバー。どの区画も押すと関連する操作をする。
use eframe::egui::{
    self, Align, CursorIcon, FontId, Frame, Id, Layout, Panel, Popup, Rect, Response, RichText, Stroke, pos2,
    vec2,
};

use super::filetype::{self, Emblem};
use super::icons::{self, Icon};
use super::widgets;
use crate::app::App;
use crate::commands::AppAction;
use crate::document::Encoding;
use crate::i18n::{t, tf};
use crate::theme;

pub(crate) const HEIGHT: f32 = 26.0;
const PADDING: f32 = 8.0;

// Popup::show can paint on its closing pass as well. Track the actual draw pass
// instead of a persistent open flag, which could be stale when hiding the status bar.
fn notification_history_pass_id() -> Id { Id::unique("notification-history-pass") }

impl App {
    pub(super) fn notification_history_visible(&self, ctx: &egui::Context) -> bool {
        let pass = ctx.cumulative_pass_nr();
        let shown = ctx.data(|data| data.get_temp::<(u64, Option<usize>)>(notification_history_pass_id()));
        let Some((_, last)) = shown.filter(|(shown_pass, _)| *shown_pass == pass) else { return false };
        // Arc pointer identity is only a change marker, never dereferenced. It
        // detects arrivals after drawing the status bar even at the 50-item limit.
        if last != self.chrome.notification_history.back().map(|n| std::sync::Arc::as_ptr(n) as usize) {
            ctx.request_repaint();
        }
        true
    }
}

/// アイコン(任意)と文字の区画。
struct Segment<'a> {
    id: &'a str,
    icon: Option<Icon>,
    text: String,
    tip: std::borrow::Cow<'a, str>,
}

/// 双方の欄で、描画と同じフォント・余白を使って空きを計算する。
fn label_width(ui: &egui::Ui, text: &str) -> f32 {
    let galley = ui.painter().layout_no_wrap(text.to_owned(), FontId::proportional(12.0), egui::Color32::WHITE);
    PADDING * 2.0 + galley.size().x
}

const ICON_ONLY: f32 = PADDING * 2.0 + 17.0;

impl Segment<'_> {
    fn width(&self, ui: &egui::Ui) -> f32 {
        label_width(ui, &self.text) + if self.icon.is_some() { 19.0 } else { 0.0 }
    }

    fn show(self, ui: &mut egui::Ui, color: egui::Color32, hover: egui::Color32) -> Response {
        self.show_in(ui, color, hover, ui.available_width())
    }

    fn show_in(self, ui: &mut egui::Ui, color: egui::Color32, hover: egui::Color32, limit: f32) -> Response {
        let limit = limit.min(ui.available_width()).max(0.0);
        let icon_only = self.icon.is_some() && limit < ICON_ONLY + 16.0;
        let prefix = if self.icon.is_some() { 19.0 } else { 0.0 };
        let galley = widgets::fit(
            ui.painter(), &self.text, FontId::proportional(12.0), color, limit - PADDING * 2.0 - prefix,
        );
        let width = if icon_only { ICON_ONLY } else { PADDING * 2.0 + prefix + galley.size().x };
        let shortened = icon_only || galley.elided;
        let id = Id::unique(("status", self.id));
        let response = widgets::segment(ui, id, width.min(limit), hover, color, |painter, rect| {
            let painter = painter.with_clip_rect(rect);
            let x = rect.left() + PADDING;
            if let Some(icon) = self.icon {
                icons::paint(&painter, icon, pos2(x + 7.0, rect.center().y), color, 0.85);
            }
            if !icon_only {
                painter.galley(pos2(x + prefix, rect.center().y - galley.size().y / 2.0), galley, color);
            }
        });
        let response = response.on_hover_cursor(CursorIcon::PointingHand);
        if shortened {
            response.on_hover_text(format!("{}\n{}", self.text, self.tip))
        } else if self.tip.is_empty() {
            response
        } else {
            response.on_hover_text(self.tip.into_owned())
        }
    }
}

impl App {
    pub(crate) fn status_bar(&mut self, ui: &mut egui::Ui, actions: &mut Vec<AppAction>) {
        let color = self.theme.status_text;
        let background = self.theme.status_bar;
        let hover = theme::mix(background, color, 0.14);
        let mut command = None;
        Panel::bottom("status")
            .exact_size(HEIGHT)
            .show_separator_line(false)
            .frame(Frame::new().fill(background))
            .show(ui, |ui| {
                let bar = ui.max_rect();
                ui.painter().hline(bar.x_range(), bar.top() + 0.5, Stroke::new(1.0, self.theme.border_soft()));
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.horizontal(|ui| {
                    ui.set_height(HEIGHT);
                    let mut run = |id: &'static str| command = Some(id);
                    ui.add_space(4.0);
                    self.status_left(ui, color, hover, &mut run, actions);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(4.0);
                        self.status_right(ui, color, hover, &mut run);
                    });
                });
            });
        if let Some(id) = command {
            actions.push(AppAction::RunCommand(id.into()));
        }
    }

    fn status_left(
        &mut self,
        ui: &mut egui::Ui,
        color: egui::Color32,
        hover: egui::Color32,
        run: &mut dyn FnMut(&'static str),
        actions: &mut Vec<AppAction>,
    ) {
        // 右側にはカーソル位置とファイルの各操作が入る幅を残す。
        let room = ui.available_width();
        let reserve = if self.active_text_doc().is_some() { (room * 0.64).min(530.0) } else { (room * 0.4).min(260.0) };
        let mut extras = Vec::new();
        if let Some(status) = self.lsp.status() {
            extras.push((status.to_owned(), t("Restart Language Server").into_owned(), "lsp.restart".to_owned()));
        }
        for entry in self.plugins.status_entries() {
            let tip = match entry.item.tooltip.as_str() {
                "" => tf("{plugin} (click to show extensions)", &[("plugin", &entry.plugin)]),
                tip => format!("{tip}\n{}", entry.plugin),
            };
            let command = entry.item.command.unwrap_or_else(|| "view.extensions".to_owned());
            extras.push((entry.item.text.chars().take(60).collect(), tip, command));
        }

        // エラーと警告の件数は、長いブランチ名や拡張機能より優先する。
        let (errors, warnings) = self.problem_counts();
        let error = Segment {
            id: "errors",
            icon: Some(Icon::Error),
            text: errors.to_string(),
            tip: t("Show errors and warnings"),
        };
        let warning = Segment {
            id: "warnings",
            icon: Some(Icon::Warning),
            text: warnings.to_string(),
            tip: t("Show errors and warnings"),
        };
        let overflow = if extras.is_empty() { 0.0 } else { label_width(ui, "…") };
        let count_space = (error.width(ui) + warning.width(ui)).min(136.0);
        let reserved = reserve + overflow + count_space;
        let branch = self.git.branch().map(|name| Segment {
            id: "branch", icon: Some(Icon::Branch), text: name.to_owned(), tip: t("Switch or create branch"),
        });
        if self.explorer.root().is_some_and(|root| !self.trust.trusted(root)) {
            let segment = Segment {
                id: "restricted",
                icon: Some(Icon::Warning),
                text: t("Restricted Mode").into_owned(),
                tip: t("This folder is not trusted. Language servers and git hooks will not run until you confirm (click to trust)"),
            };
            let branch_space = branch.as_ref().map_or(0.0, |b| b.width(ui).min(84.0));
            let width = if room - reserved - branch_space >= segment.width(ui) { room - reserved } else { ICON_ONLY };
            if segment.show_in(ui, color, hover, width).clicked() {
                run("workspace.trust");
            }
        }
        if let Some(branch) = branch {
            let width = (ui.available_width() - reserved).max(ICON_ONLY);
            if branch.show_in(ui, color, hover, width).clicked() {
                run("git.checkout");
            }
        }
        let errors = error.show_in(ui, color, hover, 68.0);
        let warnings = warning.show_in(ui, color, hover, 68.0);
        if errors.clicked() || warnings.clicked() {
            run("view.problems");
        }

        // 入りきらない項目もメニューから実行できるようにする。
        for (i, (text, tip, command)) in extras.iter().enumerate() {
            let id = format!("extra-{i}");
            let segment = Segment { id: &id, icon: None, text: text.clone(), tip: tip.as_str().into() };
            let more = if i + 1 < extras.len() { overflow } else { 0.0 };
            if segment.width(ui) + more > ui.available_width() - reserve {
                let menu = Segment { id: "more", icon: None, text: "…".into(), tip: "".into() }.show(ui, color, hover);
                Popup::menu(&menu).show(|ui| {
                    egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                        for (text, tip, command) in &extras[i..] {
                            if ui.button(text).on_hover_text(tip).clicked() {
                                actions.push(AppAction::RunCommand(command.clone()));
                                ui.close();
                            }
                        }
                    });
                });
                break;
            }
            if segment.show(ui, color, hover).clicked() {
                actions.push(AppAction::RunCommand(command.clone()));
            }
        }
    }

    /// 右端から順に並べる。
    fn status_right(
        &mut self,
        ui: &mut egui::Ui,
        color: egui::Color32,
        hover: egui::Color32,
        run: &mut dyn FnMut(&'static str),
    ) {
        self.notification_button(ui, color, hover);
        let active = self.active_text_doc();
        let cursor = &self.group().cursor;
        let mut position = tf("Ln {line}, Col {col}", &[("line", &cursor.line.max(1)), ("col", &cursor.col.max(1))]);
        if !cursor.selection.is_empty() {
            position.push_str(&tf(" ({count} selected)", &[("count", &cursor.selection.len())]));
        }
        let indent = self.indent_label();
        let name = filetype::display_language(&cursor.language);
        let language = if name == "Plain Text" { t("Plain Text").into_owned() } else { name.to_owned() };
        let has_language = !cursor.language.is_empty();
        let file_width = active.map_or(0.0, |i| {
            let doc = &self.docs[i];
            label_width(ui, &position) + label_width(ui, &indent) + label_width(ui, doc.encoding.label())
                + label_width(ui, if doc.crlf { "CRLF" } else { "LF" })
                + if has_language { label_width(ui, &language) + 19.0 } else { 0.0 }
        });

        // 収まらないときはテーマ、自動保存、言語の順にアイコンだけにする。
        let mut theme = Segment { id: "theme", icon: None, text: self.settings.theme.clone(), tip: t("Change color theme") };
        let mut save = Segment { id: "autosave", icon: None, text: t("Auto Save").into_owned(), tip: t("Toggle auto save") };
        let save_width = if self.settings.auto_save { save.width(ui) } else { 0.0 };
        let mut width = theme.width(ui);
        if width + save_width + file_width > ui.available_width() {
            theme.icon = Some(Icon::Gear);
            width = ICON_ONLY;
        }
        if theme.show_in(ui, color, hover, width).clicked() {
            run("preferences.theme");
        }
        if self.settings.auto_save {
            let mut width = save_width;
            if width + file_width > ui.available_width() {
                save.icon = Some(Icon::Clock);
                width = ICON_ONLY;
            }
            if save.show_in(ui, color, hover, width).clicked() {
                run("preferences.toggleAutoSave");
            }
        }
        let Some(i) = active else { return };
        if has_language {
            let emblem = self.language_emblem(i, &cursor.language);
            let compact = file_width > ui.available_width();
            if language_segment(ui, emblem, language, color, hover, self.theme.status_bar, compact).clicked() {
                run("editor.changeLanguage");
            }
        }
        self.eol_segment(ui, i, color, hover);
        self.encoding_segment(ui, i, color, hover);
        self.indent_segment(ui, i, color, hover, run);
        if (Segment { id: "position", icon: None, text: position, tip: crate::shortcuts::tip(&self.settings.shortcut_overrides, "edit.gotoLine", t("Go to line (Ctrl+G)")) })
            .show(ui, color, hover)
            .clicked()
        {
            run("edit.gotoLine");
        }
    }

    fn eol_segment(&mut self, ui: &mut egui::Ui, i: usize, color: egui::Color32, hover: egui::Color32) {
        let crlf = self.docs[i].crlf;
        let name = |crlf: bool| if crlf { "CRLF" } else { "LF" };
        let text = name(crlf).to_owned();
        let response = Segment { id: "eol", icon: None, text, tip: t("End of line sequence") }.show(ui, color, hover);
        let mut chosen = None;
        Popup::menu(&response).show(|ui| {
            ui.set_min_width(200.0);
            ui.label(RichText::new(t("End of line sequence (applied on save)")).small().color(self.theme.text_dim));
            for value in [false, true] {
                if ui.selectable_label(value == crlf, name(value)).clicked() {
                    chosen = Some(value);
                    ui.close();
                }
            }
        });
        if let Some(value) = chosen {
            self.docs[i].set_crlf(value);
        }
    }

    fn encoding_segment(&mut self, ui: &mut egui::Ui, i: usize, color: egui::Color32, hover: egui::Color32) {
        let current = self.docs[i].encoding;
        let text = current.label().to_owned();
        let response = Segment { id: "encoding", icon: None, text, tip: t("Encoding") }.show(ui, color, hover);
        let mut chosen = None;
        Popup::menu(&response).show(|ui| {
            ui.set_min_width(200.0);
            ui.label(RichText::new(t("Encoding (applied on save)")).small().color(self.theme.text_dim));
            for value in [Encoding::Utf8, Encoding::Utf8Bom, Encoding::ShiftJis] {
                if ui.selectable_label(value == current, value.label()).clicked() {
                    chosen = Some(value);
                    ui.close();
                }
            }
        });
        if let Some(value) = chosen {
            self.docs[i].set_encoding(value);
        }
    }

    fn indentation(&self) -> (usize, bool) {
        let cursor = &self.group().cursor;
        // まだ一度も描いていなければ、設定の値を出す。
        match cursor.indent_size {
            0 => (self.settings.tab_size, self.settings.insert_spaces),
            size => (size, cursor.insert_spaces),
        }
    }

    fn indent_label(&self) -> String {
        let (size, spaces) = self.indentation();
        if spaces { tf("Spaces: {size}", &[("size", &size)]) } else { tf("Tab Size: {size}", &[("size", &size)]) }
    }

    /// このファイルの字下げ。選び直すと、このファイルだけに効く。
    fn indent_segment(
        &mut self,
        ui: &mut egui::Ui,
        i: usize,
        color: egui::Color32,
        hover: egui::Color32,
        run: &mut dyn FnMut(&'static str),
    ) {
        let (size, spaces) = self.indentation();
        let text = self.indent_label();
        let limit = (ui.available_width() - 78.0).max(32.0);
        let response = Segment { id: "indent", icon: None, text, tip: t("Indentation") }.show_in(ui, color, hover, limit);
        let chosen = self.docs[i].indent_override;
        let mut new = chosen;
        Popup::menu(&response).show(|ui| {
            ui.set_min_width(200.0);
            ui.label(RichText::new(t("Tab key in this file")).small().color(self.theme.text_dim));
            for (value, label) in [(true, t("Spaces")), (false, t("Tab character"))] {
                if ui.selectable_label(spaces == value, &*label).clicked() {
                    new = Some((value, size));
                    ui.close();
                }
            }
            ui.separator();
            ui.label(RichText::new(t("Tab width")).small().color(self.theme.text_dim));
            for value in [2, 4, 8] {
                if ui.selectable_label(size == value, value.to_string()).clicked() {
                    new = Some((spaces, value));
                    ui.close();
                }
            }
            ui.separator();
            if ui.selectable_label(chosen.is_none(), t("Detect from content")).clicked() {
                new = None;
                ui.close();
            }
            if ui.button(t("Open default settings")).clicked() {
                run("view.settings");
                ui.close();
            }
        });
        self.docs[i].indent_override = new;
    }

    /// 通知のベル。押すと最近の通知を一覧する。
    fn notification_button(&mut self, ui: &mut egui::Ui, color: egui::Color32, hover: egui::Color32) {
        let response = widgets::segment(ui, Id::unique("status-bell"), 28.0, hover, color, |painter, rect| {
            icons::paint(painter, Icon::Bell, rect.center(), color, 0.85);
        });
        if !self.toasts.is_empty() {
            let at = response.rect.center() + vec2(6.0, -6.0);
            ui.painter().circle_filled(at, 3.0, color);
        }
        let response = response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(t("Notification history"));
        let mut clear = false;
        Popup::menu(&response).show(|ui| {
            let width = (ui.ctx().content_rect().width() - 24.0).clamp(1.0, 377.0);
            ui.set_width(width);
            let history = &self.chrome.notification_history;
            let drawn = (ui.ctx().cumulative_pass_nr(), history.back().map(|n| std::sync::Arc::as_ptr(n) as usize));
            ui.ctx().data_mut(|data| data.insert_temp(notification_history_pass_id(), drawn));
            let empty = history.is_empty();
            ui.horizontal(|ui| {
                let title_width = if empty { ui.available_width() } else { ui.available_width() * 0.55 };
                ui.allocate_ui_with_layout(vec2(title_width, 24.0), Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(
                        RichText::new(t("Notifications")).size(14.0).strong().color(self.theme.text),
                    ).wrap());
                });
                if !empty {
                    ui.allocate_ui_with_layout(vec2(ui.available_width().max(0.0), 24.0), Layout::right_to_left(Align::Center), |ui| {
                        clear = widgets::compact_button_variant(
                            ui, &self.theme, &t("Clear all"), widgets::Variant::Ghost,
                        ).clicked();
                    });
                }
            });
            widgets::divider(ui, &self.theme);
            if empty {
                ui.vertical_centered(|ui| {
                    ui.add_space(9.0);
                    ui.add(egui::Label::new(
                        RichText::new(t("No new notifications")).color(self.theme.text_dim),
                    ).wrap());
                    ui.add_space(9.0);
                });
                return;
            }
            let height = (ui.ctx().content_rect().height() - 92.0).clamp(16.0, 300.0);
            egui::ScrollArea::vertical().max_height(height).auto_shrink([false, true]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 7.0;
                for notice in history.iter().rev() {
                    notification_card(ui, &self.theme, &notice.message, notice.kind);
                }
            });
        });
        if clear {
            self.chrome.notification_history.clear();
            // 表示中の通知も一覧に出ているので、あとで履歴へ戻らないように消す。
            self.toasts.clear();
        }
    }
}

/// 独立した行にある絶対パスだけを表示上のパス枠にする。ファイルへのアクセスは行わない。
fn notification_path_line(line: &str) -> bool {
    let line = line.trim();
    let bytes = line.as_bytes();
    // Linux と Windows の形式を、実行環境にかかわらず扱う。
    line.starts_with('/') || line.starts_with("\\\\")
        || (bytes.len() >= 3 && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':' && matches!(bytes[2], b'\\' | b'/'))
}

/// Accept an absolute path on its own line or at a clear trailing boundary.
/// Quoted paths can contain spaces. Never split a URL or guess where a path
/// ends in the middle of prose. Slices borrow the message retained in history.
fn notification_path_parts(line: &str) -> Option<(&str, &str)> {
    let end = line.trim_end();
    if notification_path_line(end) {
        return Some(("", line));
    }
    if let Some(quote @ ('"' | '\'')) = end.chars().next_back() {
        let (prefix, path) = end.strip_suffix(quote)?.rsplit_once(quote)?;
        return ((prefix.is_empty() || prefix.ends_with(char::is_whitespace)) && notification_path_line(path))
            .then(|| (prefix.trim_end(), &line[prefix.len()..]));
    }
    let tail = end.split_whitespace().next_back()?;
    if tail.len() < 2 || !notification_path_line(tail) {
        return None;
    }
    let start = end.len() - tail.len();
    Some((line[..start].trim_end(), &line[start..]))
}

fn notification_message(ui: &mut egui::Ui, theme: &theme::Theme, message: &str, card_fill: egui::Color32) {
    let body = |ui: &mut egui::Ui, text: &str| {
        ui.add(egui::Label::new(RichText::new(text).size(13.0).color(theme.text)).wrap().selectable(true));
    };
    if !message.lines().any(|line| notification_path_parts(line).is_some()) {
        body(ui, message);
        return;
    }
    let fill = theme.raised(card_fill, 0.065);
    let edge = theme::ensure_contrast(theme.border_strong(), fill, 1.65);
    let ink = theme::ensure_contrast(theme.text, fill, 4.5);
    for line in message.lines() {
        let Some((prefix, path)) = notification_path_parts(line) else {
            body(ui, line);
            continue;
        };
        if !prefix.is_empty() {
            body(ui, prefix);
        }
        Frame::new()
            .fill(fill)
            .stroke(Stroke::new(1.0, edge))
            .corner_radius(theme::tokens::radius::XS)
            .inner_margin(egui::Margin::symmetric(6, 3))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(RichText::new(path).monospace().size(12.0).color(ink))
                    .wrap().selectable(true));
            });
    }
}

/// 3B: 統一したカードの左端とアイコンで通知の種類を伝える。
fn notification_card(ui: &mut egui::Ui, theme: &theme::Theme, message: &str, kind: Icon) {
    let fill = theme.raised(theme.popup_bg, 0.035);
    let accent = theme::ensure_contrast(match kind {
        Icon::Error => theme.error,
        Icon::Warning => theme.warning,
        _ => theme.info,
    }, fill, 3.0);
    let response = Frame::new().fill(fill)
        .stroke(Stroke::new(1.0, theme.border_soft()))
        .corner_radius(theme::tokens::radius::XS)
        .inner_margin(egui::Margin { left: 39, right: 9, top: 9, bottom: 9 })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            notification_message(ui, theme, message, fill);
        }).response;
    let rect = response.rect;
    let painter = ui.painter().with_clip_rect(rect);
    let edge = Rect::from_min_max(rect.left_top() + vec2(1.0, 6.0), rect.left_bottom() + vec2(4.0, -6.0));
    painter.rect_filled(edge, 1.0, accent);
    let center = rect.left_top() + vec2(21.0, 18.0);
    if matches!(kind, Icon::Warning) {
        painter.add(egui::Shape::convex_polygon(
            vec![center + vec2(0.0, -7.0), center + vec2(8.0, 6.0), center + vec2(-8.0, 6.0)],
            accent, Stroke::NONE,
        ));
        let ink = theme::ensure_contrast(fill, accent, 4.5);
        painter.line_segment([center + vec2(0.0, -2.5), center + vec2(0.0, 1.0)], Stroke::new(1.6, ink));
        painter.circle_filled(center + vec2(0.0, 3.5), 0.9, ink);
    } else {
        icons::paint(&painter, kind, center, accent, 0.9);
    }
}

/// 言語の絵と名前の区画。
fn language_segment(
    ui: &mut egui::Ui,
    emblem: Emblem,
    text: String,
    color: egui::Color32,
    hover: egui::Color32,
    background: egui::Color32,
    compact: bool,
) -> Response {
    let tip = if compact { format!("{text}\n{}", t("Change language")) } else { t("Change language").into_owned() };
    let icon = 14.0;
    let galley = (!compact).then(|| ui.painter().layout_no_wrap(text, FontId::proportional(12.0), color));
    let width = PADDING * 2.0 + icon + galley.as_ref().map_or(0.0, |g| 5.0 + g.size().x);
    let id = Id::unique(("status", "language"));
    let response = widgets::segment(ui, id, width, hover, color, |painter, rect| {
        let at = pos2(rect.left() + PADDING + icon / 2.0, rect.center().y);
        filetype::paint_emblem(painter, Rect::from_center_size(at, vec2(icon, icon)), &emblem, background);
        if let Some(galley) = galley {
            let x = rect.left() + PADDING + icon + 5.0;
            painter.galley(pos2(x, rect.center().y - galley.size().y / 2.0), galley, color);
        }
    });
    response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip)
}

impl App {
    /// 区画に出す言語の絵。選んだ言語、プラグインの言語、色分けの言語名の順に決める。
    fn language_emblem(&self, i: usize, shown: &str) -> Emblem {
        let doc = &self.docs[i];
        if let Some(chosen) = &doc.language {
            return filetype::emblem_of_language(chosen);
        }
        filetype::plugin_emblem_of_file(&doc.name()).unwrap_or_else(|| filetype::emblem_of_language(shown))
    }
}

#[cfg(test)]
mod notification_tests {
    use super::*;

    #[test]
    fn notification_cards_wrap_long_paths_within_the_available_width() {
        egui::__run_test_ui(|ui| {
            for theme in [theme::Theme::dark_modern(), theme::Theme::light()] {
                let message = format!("Cannot save: Access is denied.\nC:\\work\\{}.rs", "long".repeat(100));
                let response = ui.allocate_ui_with_layout(vec2(180.0, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(180.0);
                    notification_card(ui, &theme, &message, Icon::Error);
                }).response;
                assert!(response.rect.width() <= 181.0, "{:?}", response.rect);
            }
        });
    }

    #[test]
    fn notification_box_splits_only_a_trailing_absolute_path() {
        let win = r"D:\projects\長いフォルダー\src\config_loader.rs";
        let message = format!("エラー: 保存できません。 (os error 5) {win}");
        assert_eq!(notification_path_parts(&message), Some(("エラー: 保存できません。 (os error 5)", win)));
        assert_eq!(notification_path_parts("Not found: /home/user/file.rs"), Some(("Not found:", "/home/user/file.rs")));
        assert_eq!(notification_path_parts(r#"Missing "C:\My Folder\file.rs""#), Some(("Missing", r#""C:\My Folder\file.rs""#)));
        assert_eq!(notification_path_parts("/Users/Name/My File.rs"), Some(("", "/Users/Name/My File.rs")));
        assert_eq!(notification_path_parts(r"Cannot save C:\work\file.rs right now."), None);
        assert_eq!(notification_path_parts("See https://example.com/file.rs"), None);
        assert_eq!(notification_path_parts("打开项目"), None);
    }

    #[test]
    fn notification_path_lines_recognize_native_paths_but_not_inline_text() {
        for path in ["/home/user/file.rs", "C:\\work\\file.rs", "D:/work/app.rs", "\\\\server\\share\\file.rs"] {
            assert!(notification_path_line(path), "{path}");
        }
        for text in ["Cannot save: C:\\work\\file.rs", "https://example.com", "C:relative.rs", "File saved.", ""] {
            assert!(!notification_path_line(text), "{text}");
        }
    }
}
