//! ホバー(型と説明、診断)と、引数のヒントの吹き出し。
use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{self, Area, FontId, Order, Rect, pos2};

use super::completion::popup_frame;
use super::markdown;
use crate::lsp::{Diagnostic, Pos, SignatureHelp, severity_icon};
use crate::theme::Theme;

/// ホバーの吹き出し。
pub(super) struct HoverPopup {
    /// 対象の文字範囲。
    pub range: (usize, usize),
    /// 問い合わせた位置。
    pub at: Pos,
    pub contents: String,
    pub diagnostics: Vec<Diagnostic>,
    /// Shift+F1 で出した(マウスを動かしても閉じない)。
    pub keyboard: bool,
    pub waiting: bool,
    pub rect: Option<Rect>,
}

impl HoverPopup {
    pub fn empty(&self) -> bool {
        self.contents.trim().is_empty() && self.diagnostics.is_empty()
    }
}

/// 引数のヒント。
pub(super) struct Signature {
    pub line: usize,
    pub help: Option<SignatureHelp>,
    pub waiting: bool,
    /// 返事を待つ間に本文が変わった。
    pub stale: bool,
    pub rect: Option<Rect>,
}

/// 吹き出しの中身の高さの上限。`anchor` の上下の広いほうに収める。
fn room(ui: &egui::Ui, anchor: Rect) -> f32 {
    let screen = ui.ctx().content_rect();
    ((anchor.top() - screen.top()).max(screen.bottom() - anchor.bottom()) - 24.0).clamp(40.0, 300.0)
}

/// `anchor` の上(入らなければ下)に出す吹き出し。描いた範囲を返す。
fn bubble(
    ui: &mut egui::Ui,
    id: egui::Id,
    theme: &Theme,
    anchor: Rect,
    previous: Option<Rect>,
    width: f32,
    add: impl FnOnce(&mut egui::Ui),
) -> Rect {
    let screen = ui.ctx().content_rect();
    // 高さは前の回の大きさで見積もる。
    let height = previous.map_or(120.0, |r| r.height());
    let width = width.min(screen.width() - 16.0);
    let above = anchor.top() - height - 1.0;
    let y = if above >= screen.top() { above } else { anchor.bottom() + 1.0 };
    let x = anchor.left().min(screen.right() - previous.map_or(width, |r| r.width()) - 4.0);
    let shadow = ui.visuals().popup_shadow;
    let shown = Area::new(id)
        .order(Order::Foreground)
        .fixed_pos(pos2(x.max(screen.left() + 4.0), y))
        .show(ui.ctx(), |ui| {
            popup_frame(theme, shadow).inner_margin(8).show(ui, |ui| {
                ui.set_max_width(width);
                add(ui);
            });
        });
    // 大きさが分かった次の回で、位置を合わせ直す。
    if previous.is_none_or(|r| (r.height() - shown.response.rect.height()).abs() > 1.0) {
        ui.ctx().request_repaint();
    }
    shown.response.rect
}

pub(super) fn show_hover(
    ui: &mut egui::Ui,
    id: egui::Id,
    theme: &Theme,
    popup: &mut HoverPopup,
    anchor: Rect,
    font_size: f32,
) {
    let height = room(ui, anchor);
    let rect = bubble(ui, id, theme, anchor, popup.rect, 560.0, |ui| {
        egui::ScrollArea::vertical().max_height(height).show(ui, |ui| {
            for diagnostic in &popup.diagnostics {
                ui.horizontal_top(|ui| {
                    let (icon, _) =
                        ui.allocate_exact_size(egui::vec2(16.0, font_size + 4.0), egui::Sense::hover());
                    severity_icon(ui.painter(), icon.center(), diagnostic.severity, theme);
                    let mut job = LayoutJob::default();
                    let format = |color, font| TextFormat { font_id: font, color, ..Default::default() };
                    job.append(
                        &diagnostic.message,
                        0.0,
                        format(theme.text, FontId::monospace(font_size - 1.0)),
                    );
                    let origin = match (diagnostic.source.as_str(), diagnostic.code.as_str()) {
                        (source, "") => source.to_owned(),
                        (source, code) => format!("{source}({code})"),
                    };
                    job.append(
                        &origin,
                        10.0,
                        format(theme.text_dim, FontId::proportional(font_size - 2.0)),
                    );
                    ui.add(egui::Label::new(job).wrap());
                });
            }
            if !popup.contents.trim().is_empty() {
                if !popup.diagnostics.is_empty() {
                    ui.separator();
                }
                markdown::show(ui, theme, &popup.contents, font_size - 1.0);
            }
        });
    });
    popup.rect = Some(rect);
}

pub(super) fn show_signature(
    ui: &mut egui::Ui,
    id: egui::Id,
    theme: &Theme,
    signature: &mut Signature,
    anchor: Rect,
    font_size: f32,
) {
    let Some(help) = &signature.help else { return };
    let height = room(ui, anchor);
    let rect = bubble(ui, id, theme, anchor, signature.rect, 620.0, |ui| {
        egui::ScrollArea::vertical().max_height(height).show(ui, |ui| {
        let font = FontId::monospace(font_size - 1.0);
        let mut job = LayoutJob::default();
        let (start, end) = help.active.unwrap_or((0, 0));
        let mut buffer = [0; 4];
        for (i, c) in help.label.chars().enumerate() {
            let mut format =
                TextFormat { font_id: font.clone(), color: theme.text, ..Default::default() };
            // 今入力している引数を目立たせる。
            if (start..end).contains(&i) {
                format.color = theme.info;
                format.background = theme.selection.gamma_multiply(0.6);
                format.underline = egui::Stroke::new(1.0, theme.info);
            }
            job.append(c.encode_utf8(&mut buffer), 0.0, format);
        }
        ui.horizontal_top(|ui| {
            if help.count > 1 {
                let count = format!("{}/{}", help.index + 1, help.count);
                ui.label(egui::RichText::new(count).color(theme.text_dim).size(font_size - 2.0));
            }
            ui.add(egui::Label::new(job).wrap());
        });
        // 説明は最初の段落だけ。
        let first = help.documentation.split("\n\n").next().unwrap_or("").trim();
        if !first.is_empty() && !first.starts_with("```") {
            ui.separator();
            markdown::show(ui, theme, first, font_size - 2.0);
        }
        });
    });
    signature.rect = Some(rect);
}
