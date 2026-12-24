//! 権限の承認: 状態の管理と、確認の画面の中身。
//!
//! 承認できるのは、この画面の「許可する」だけ。プラグインから呼べる経路はない。
use eframe::egui::{self, RichText};

use super::log::push_log;
use super::manifest::{RuntimeKind, visible_text};
use super::permission::{Approval, Permission};
use super::{EditorContext, Plugin, PluginEffect, PluginEvent, PluginHost};
use crate::commands::AppAction;
use crate::theme::{self, Theme};

/// 確認の画面に出す内容。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ReviewRequest {
    /// Host generation; a reload invalidates an already displayed review.
    pub instance: u64,
    pub id: String,
    pub name: String,
    pub author: String,
    pub permissions: Vec<Permission>,
    /// 外部プロセス型なら、起動するコマンド。
    pub command: Vec<String>,
    /// 以前の承認から内容が変わった。
    pub changed: bool,
    pub folder: std::path::PathBuf,
}

fn request_of(plugin: &Plugin) -> Option<ReviewRequest> {
    let manifest = plugin.manifest.as_ref()?;
    Some(ReviewRequest {
        instance: plugin.info.instance,
        id: plugin.id.clone(),
        name: plugin.name.clone(),
        author: plugin.author.clone(),
        permissions: manifest.permissions.iter().copied().collect(),
        command: match manifest.runtime {
            RuntimeKind::Process => manifest.command.clone(),
            RuntimeKind::Rhai => Vec::new(),
        },
        changed: plugin.approval == Approval::Changed,
        folder: plugin.dir.clone(),
    })
}

impl PluginHost {
    /// 承認の画面を順番待ちにする(インストール、有効化、利用者の「権限を確認」)。
    pub(crate) fn request_review(&mut self, id: &str) {
        if self.plugins.iter().any(|p| p.id == id && p.awaiting_approval()) {
            self.declined.remove(id);
            if !self.reviews.iter().any(|r| r == id) {
                self.reviews.push_back(id.to_owned());
            }
        }
    }

    /// 承認待ちのうち、まだ断られていないものをすべて順番待ちにする(再読み込みのコマンド)。
    pub(crate) fn review_all(&mut self) {
        let ids: Vec<String> = self.awaiting().into_iter().map(|(id, _)| id).collect();
        for id in ids {
            if !self.declined.contains(&id) {
                self.request_review(&id);
            }
        }
    }

    /// 承認を待っているプラグインの (ID, 名前)。
    pub(crate) fn awaiting(&self) -> Vec<(String, String)> {
        self.plugins.iter().filter(|p| p.awaiting_approval()).map(|p| (p.id.clone(), p.name.clone())).collect()
    }

    /// 次に出す確認の画面。
    pub(crate) fn pending_review(&self) -> Option<ReviewRequest> {
        self.reviews
            .iter()
            .find_map(|id| self.plugins.iter().find(|p| p.id == *id && p.awaiting_approval()))
            .and_then(request_of)
    }

    /// 利用者が許可した。`shown` は画面に出した内容で、定義が変わっていたら承認しない。
    pub(crate) fn approve(&mut self, shown: &ReviewRequest, ctx: &EditorContext) -> Vec<PluginEffect> {
        self.reviews.retain(|r| *r != shown.id);
        let Some(index) = self.plugins.iter().position(|p| p.id == shown.id && p.awaiting_approval()) else {
            return Vec::new();
        };
        let plugin = &self.plugins[index];
        let same = request_of(plugin).as_ref() == Some(shown);
        let Some(grant) = plugin.grant().filter(|_| same) else {
            return vec![PluginEffect::Notify(crate::tr!("The plugin has changed. Please review it again").into_owned())];
        };
        if let Err(e) = self.permissions.grant(&shown.id, grant) {
            push_log(&self.services.borrow().log, &e);
            self.drain_log();
            return vec![PluginEffect::Notify(e)];
        }
        self.plugins[index].approval = Approval::Granted;
        self.declined.remove(&shown.id);
        self.start(index);
        if self.plugins[index].error.is_some() {
            self.register_contributions();
        }
        self.register_translations();
        let effects = self.emit_to(&shown.id, PluginEvent::Startup, &serde_json::Value::Null, ctx);
        self.drain_log();
        effects
    }

    /// 「許可しない」。この起動中は、利用者が求めるまで出さない。
    pub(crate) fn decline(&mut self, id: &str) {
        self.reviews.retain(|r| r != id);
        self.declined.insert(id.to_owned());
    }

    /// 承認を取り消して、すぐに止める。
    pub(crate) fn revoke(&mut self, id: &str) -> Result<(), String> {
        let saved = self.permissions.revoke(id);
        if let Some(index) = self.plugins.iter().position(|p| p.id == id)
            && matches!(self.plugins[index].approval, Approval::Granted | Approval::RevokePending)
        {
            self.plugins[index].approval = if saved.is_ok() { Approval::Needed } else { Approval::RevokePending };
            self.declined.insert(id.to_owned());
            // 承認待ちの状態で作り直す(コードは実行しない)。
            self.start(index);
            self.register_translations();
        }
        saved
    }

    /// インストールや新規作成では、同じ ID の古い承認を引き継がない。
    pub(crate) fn forget_approval(&mut self, id: &str) -> std::io::Result<()> {
        self.revoke(id).map_err(std::io::Error::other)
    }

    // An inactive window must not keep an already revoked runtime forever.
    // The UI schedules a wake only while a persistent grant is in use. The
    // command/event paths share the same deadline: no disk IO on each action.
    pub(crate) fn check_active_permissions(&mut self) -> Option<std::time::Duration> {
        let due = self.permission_check_due?;
        let now = std::time::Instant::now();
        if now < due {
            return Some(due - now);
        }
        self.permission_check_due = None;
        if !self.plugins.iter().any(|p| p.enabled && p.approval == Approval::Granted) {
            return None;
        }
        self.permissions.refresh();
        let mut stopped = false;
        for index in 0..self.plugins.len() {
            let plugin = &self.plugins[index];
            if !plugin.enabled || plugin.approval != Approval::Granted { continue; }
            let Some(grant) = plugin.grant() else { continue };
            let current = self.permissions.approval(&plugin.id, &grant);
            if current == Approval::Granted {
                self.permission_check_due = Some(now + super::PERMISSION_CHECK_INTERVAL);
            } else {
                self.declined.insert(plugin.id.clone());
                self.plugins[index].approval = current;
                self.start(index); // cancels pending work and drops the runtime
                stopped = true;
            }
        }
        if stopped { self.register_translations(); }
        self.permission_check_due.map(|when| when.saturating_duration_since(std::time::Instant::now()))
    }
}

/// 確認の画面の本文(見出しとボタンを除く)。
pub(crate) fn review_body(ui: &mut egui::Ui, theme: &Theme, request: &ReviewRequest) {
    // The caller scrolls this along with the potentially long review heading.
    if request.changed {
        let text = crate::tr!("The permissions or the command to run have changed since you last approved this plugin.");
        ui.add(egui::Label::new(RichText::new(text).color(theme.warning)).wrap());
        ui.add_space(6.0);
    }
    // Use a distinct, restrained foreground for supporting text.
    // Keep even custom themes legible without changing the permission wording.
    let description = theme::ensure_contrast(theme::mix(theme.text_dim, theme.text, 0.5), theme.popup_bg, 4.5);
    for (index, &permission) in request.permissions.iter().enumerate() {
        let color = if permission.high_risk() { theme.warning } else { theme.text };
        let title = format!("{} ({})", crate::i18n::t_dyn(permission.title()), permission.name());
        let font = theme::semibold(ui.ctx(), 13.0);
        ui.add(egui::Label::new(RichText::new(title).font(font).color(color)).wrap());
        ui.add(egui::Label::new(RichText::new(crate::i18n::t_dyn(permission.description())).color(description)).wrap());
        if index + 1 < request.permissions.len() {
            ui.add_space(3.0);
            crate::ui::widgets::divider(ui, theme);
            ui.add_space(3.0);
        } else {
            ui.add_space(8.0);
        }
    }
    if !request.command.is_empty() {
        ui.label(crate::tr!("This will start the following program."));
        egui::Frame::new()
            .fill(theme.raised(theme.popup_bg, 0.045))
            .stroke(egui::Stroke::new(1.0, theme.border_soft()))
            .corner_radius(4.0)
            .inner_margin(6.0)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(RichText::new(command_line(&request.command)).monospace().color(theme.text)).wrap().selectable(true));
            });
        ui.add_space(6.0);
    }
    let folder = crate::tr!("Location: {path}", path = visible_text(&request.folder.display().to_string()));
    egui::Frame::new()
        .fill(theme.raised(theme.popup_bg, 0.045))
        .stroke(egui::Stroke::new(1.0, theme.border_soft()))
        .corner_radius(4.0)
        .inner_margin(6.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(egui::Label::new(RichText::new(folder).small().color(theme.text)).wrap().selectable(true));
        });
}

/// 拡張機能のカードに出す、権限と承認の状態。
pub(super) fn permission_section(ui: &mut egui::Ui, theme: &Theme, plugin: &Plugin, actions: &mut Vec<AppAction>) {
    let Some(manifest) = plugin.manifest.as_ref().filter(|m| !m.permissions.is_empty()) else { return };
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        for permission in &manifest.permissions {
            let color = if permission.high_risk() { theme.warning } else { theme.text_dim };
            ui.label(RichText::new(permission.name()).small().monospace().color(color))
                .on_hover_text(format!("{}\n{}", crate::i18n::t_dyn(permission.title()), crate::i18n::t_dyn(permission.description())));
        }
    });
    ui.horizontal_wrapped(|ui| {
        if plugin.approval == Approval::Granted {
            ui.label(RichText::new(crate::tr!("Permissions: approved")).small().color(theme.text_dim));
            if ui.link(RichText::new(crate::tr!("Revoke approval")).small()).clicked() {
                actions.push(AppAction::RevokePermissions(plugin.id.clone()));
            }
        } else {
            let text = if plugin.approval == Approval::Changed {
                crate::tr!("Permissions: changed (stopped)")
            } else {
                crate::tr!("Permissions: not approved (stopped)")
            };
            ui.label(RichText::new(text).small().color(theme.warning));
            if plugin.approval == Approval::RevokePending {
                if ui.link(RichText::new(crate::tr!("Revoke approval")).small()).clicked() {
                    actions.push(AppAction::RevokePermissions(plugin.id.clone()));
                }
            } else if plugin.enabled && ui.link(RichText::new(crate::tr!("Review Permissions")).small()).clicked() {
                actions.push(AppAction::ReviewPermissions(plugin.id.clone()));
            }
        }
    });
}

/// 起動するコマンドの表示。1 つずつ区切りが分かるように、空白を含むものは引用符で囲み、
/// 見えない文字や改行は `\u{...}` の形で見えるようにする(別の文章に見せかけられないように)。
pub(crate) fn command_line(command: &[String]) -> String {
    let quote = |arg: &String| {
        let shown = visible_text(arg);
        if shown.is_empty() || shown.contains(|c: char| c.is_whitespace() || c == '"') {
            format!("\"{}\"", shown.replace('"', "\\\""))
        } else {
            shown
        }
    };
    command.iter().map(quote).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_with_unusual_spaces_are_quoted() {
        assert_eq!(command_line(&["a\u{a0}b".into(), "c\u{3000}d".into()]), "\"a\u{a0}b\" \"c\u{3000}d\"");
        assert_eq!(command_line(&["a\u{200d}".into()]), r"a\u{200D}");
    }
}
