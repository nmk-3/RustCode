//! ファイルツリー用の描画アイコン(絵文字は使わない)。
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, vec2};

use crate::theme::Theme;
use crate::ui::filetype;

#[derive(Clone, Copy)]
pub enum HeaderIcon {
    NewFile,
    NewFolder,
    Refresh,
    CollapseAll,
}

pub fn header_button(ui: &mut egui::Ui, theme: &Theme, icon: HeaderIcon, tip: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 3.0, theme.hover);
    }
    let stroke = Stroke::new(1.2, theme.text);
    let painter = ui.painter();
    let c = rect.center();
    let at = |x: f32, y: f32| c + vec2(x, y);
    let outline = |r: Rect| {
        painter.rect_stroke(r, 1.0, stroke, StrokeKind::Middle);
    };
    let plus = |p: Pos2| {
        painter.line_segment([p + vec2(-3.0, 0.0), p + vec2(3.0, 0.0)], stroke);
        painter.line_segment([p + vec2(0.0, -3.0), p + vec2(0.0, 3.0)], stroke);
    };
    match icon {
        HeaderIcon::NewFile => {
            painter.add(Shape::line(
                vec![at(0.0, 7.0), at(-6.0, 7.0), at(-6.0, -7.0), at(2.0, -7.0), at(5.0, -4.0), at(5.0, 0.0)],
                stroke,
            ));
            plus(at(4.0, 4.0));
        }
        HeaderIcon::NewFolder => {
            painter.add(Shape::line(
                vec![at(0.0, 5.0), at(-7.0, 5.0), at(-7.0, -6.0), at(-2.0, -6.0), at(0.0, -4.0), at(7.0, -4.0), at(7.0, 0.0)],
                stroke,
            ));
            plus(at(4.0, 4.0));
        }
        HeaderIcon::Refresh => {
            let points: Vec<Pos2> = (0..=20)
                .map(|i| {
                    let a = -0.3 + i as f32 / 20.0 * 5.2;
                    at(6.0 * a.cos(), 6.0 * a.sin())
                })
                .collect();
            painter.add(Shape::line(points, stroke));
            painter.add(Shape::line(vec![at(6.5, -6.0), at(6.0, -1.5), at(1.8, -2.6)], stroke));
        }
        HeaderIcon::CollapseAll => {
            outline(Rect::from_min_size(at(-6.0, -3.0), vec2(9.0, 9.0)));
            painter.add(Shape::line(vec![at(-3.0, -3.0), at(-3.0, -6.0), at(6.0, -6.0), at(6.0, 3.0), at(3.0, 3.0)], stroke));
            painter.line_segment([at(-4.0, 1.5), at(1.0, 1.5)], stroke);
        }
    }
    resp.on_hover_text(tip)
}

pub fn chevron(painter: &egui::Painter, c: Pos2, open: bool, color: Color32) {
    let at = |x: f32, y: f32| c + vec2(x, y);
    let points = if open {
        vec![at(-4.0, -2.0), at(0.0, 2.0), at(4.0, -2.0)]
    } else {
        vec![at(-2.0, -4.0), at(2.0, 0.0), at(-2.0, 4.0)]
    };
    painter.add(Shape::line(points, Stroke::new(1.3, color)));
}

/// フォルダーのアイコン(`folder_named` の名前なし版)。
pub fn folder(painter: &egui::Painter, c: Pos2, open: bool) {
    folder_named(painter, c, open, "", false);
}

/// よく使うフォルダーは名前で色と印を変える。`c` を中心に約 16px。
pub fn folder_named(painter: &egui::Painter, c: Pos2, open: bool, name: &str, colored: bool) {
    filetype::paint_folder(painter, c, filetype::DEFAULT_SIZE, name, open, colored);
}

/// ファイル名から種類を選んでアイコンを描く。`c` を中心に約 16px。
pub fn file(painter: &egui::Painter, c: Pos2, name: &str) {
    filetype::paint_file(painter, c, filetype::DEFAULT_SIZE, name);
}

/// `file` の、行の背景(選択やホバーで色が変わる)に合わせる版。
pub fn file_on(painter: &egui::Painter, c: Pos2, name: &str, bg: Color32) {
    filetype::paint_file_on(painter, c, filetype::DEFAULT_SIZE, name, bg);
}

/// `folder_named` の、行の背景に合わせる版。
pub fn folder_named_on(painter: &egui::Painter, c: Pos2, open: bool, name: &str, bg: Color32, colored: bool) {
    filetype::paint_folder_on(painter, c, filetype::DEFAULT_SIZE, name, open, bg, colored);
}
