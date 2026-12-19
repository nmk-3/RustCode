//! ソース管理と差分表示で使うアイコン(自前の線画)。
use eframe::egui::{self, Color32, Pos2, Response, Sense, Shape, Stroke, pos2, vec2};

use crate::theme::Theme;

#[derive(Clone, Copy)]
pub enum Icon {
    Refresh,
    Plus,
    Minus,
    Discard,
    OpenFile,
    Check,
    Branch,
    More,
    Up,
    Down,
    SideBySide,
    Inline,
    Trash,
    Chevron,
}

/// `c` を中心に、約 14px で描く。
pub fn paint(painter: &egui::Painter, icon: Icon, c: Pos2, color: Color32) {
    let at = |x: f32, y: f32| c + vec2(x, y);
    let stroke = Stroke::new(1.3, color);
    let line = |points: &[(f32, f32)]| {
        painter.add(Shape::line(points.iter().map(|&(x, y)| at(x, y)).collect(), stroke));
    };
    let outline = |x0: f32, y0: f32, x1: f32, y1: f32| {
        line(&[(x0, y0), (x1, y0), (x1, y1), (x0, y1), (x0, y0)]);
    };
    match icon {
        Icon::Refresh => {
            // 右上が開いた円と、その端の矢じり。
            let arc: Vec<Pos2> = (0..=20)
                .map(|i| {
                    let angle = -0.5 + i as f32 / 20.0 * 5.2;
                    at(5.0 * angle.cos(), 5.0 * angle.sin())
                })
                .collect();
            painter.add(Shape::line(arc, stroke));
            line(&[(5.6, -5.4), (4.6, -2.0), (1.2, -3.0)]);
        }
        Icon::Plus => {
            line(&[(-5.0, 0.0), (5.0, 0.0)]);
            line(&[(0.0, -5.0), (0.0, 5.0)]);
        }
        Icon::Minus => line(&[(-5.0, 0.0), (5.0, 0.0)]),
        Icon::Discard => {
            line(&[(-2.0, -5.5), (-5.5, -2.0), (-2.0, 1.5)]);
            line(&[(-5.5, -2.0), (2.0, -2.0), (4.5, -0.5), (5.0, 2.0), (4.0, 4.5), (1.0, 5.5)]);
        }
        Icon::OpenFile => {
            line(&[(-1.0, -6.0), (-5.0, -6.0), (-5.0, 6.0), (4.0, 6.0), (4.0, 2.0)]);
            line(&[(-1.0, 1.0), (5.0, -5.0)]);
            line(&[(0.5, -5.5), (5.5, -5.5), (5.5, -0.5)]);
        }
        Icon::Check => line(&[(-5.0, 0.0), (-1.5, 3.5), (5.5, -4.0)]),
        Icon::Branch => {
            for (x, y) in [(-3.5, -4.5), (-3.5, 4.5), (4.0, -2.5)] {
                painter.circle_stroke(at(x, y), 1.8, stroke);
            }
            line(&[(-3.5, -2.7), (-3.5, 2.7)]);
            line(&[(4.0, -0.7), (3.5, 1.0), (1.5, 2.2), (-3.5, 2.7)]);
        }
        Icon::More => {
            for x in [-5.0, 0.0, 5.0] {
                painter.circle_filled(at(x, 0.0), 1.4, color);
            }
        }
        Icon::Up => {
            line(&[(0.0, 5.5), (0.0, -5.0)]);
            line(&[(-4.0, -1.0), (0.0, -5.0), (4.0, -1.0)]);
        }
        Icon::Down => {
            line(&[(0.0, -5.5), (0.0, 5.0)]);
            line(&[(-4.0, 1.0), (0.0, 5.0), (4.0, 1.0)]);
        }
        Icon::SideBySide => {
            outline(-6.0, -5.0, 6.0, 5.0);
            line(&[(0.0, -5.0), (0.0, 5.0)]);
        }
        Icon::Inline => {
            outline(-6.0, -5.0, 6.0, 5.0);
            line(&[(-6.0, 0.0), (6.0, 0.0)]);
        }
        Icon::Trash => {
            line(&[(-5.0, -3.5), (5.0, -3.5)]);
            line(&[(-2.0, -3.5), (-2.0, -5.5), (2.0, -5.5), (2.0, -3.5)]);
            line(&[(-3.8, -3.5), (-3.0, 5.5), (3.0, 5.5), (3.8, -3.5)]);
        }
        Icon::Chevron => line(&[(-3.5, -1.5), (0.0, 2.0), (3.5, -1.5)]),
    }
}

pub const BUTTON_SIZE: f32 = 22.0;

/// `center` にアイコンのボタンを置く。
pub fn button_at(ui: &egui::Ui, theme: &Theme, icon: Icon, center: Pos2, id: egui::Id, tip: &str) -> Response {
    let rect = egui::Rect::from_center_size(center, vec2(BUTTON_SIZE, BUTTON_SIZE));
    let response = ui.interact(rect, id, Sense::click());
    draw(ui, theme, icon, &response);
    response.on_hover_text(tip)
}

/// レイアウトの流れに置くアイコンのボタン。
pub fn button(ui: &mut egui::Ui, theme: &Theme, icon: Icon, tip: &str) -> Response {
    let (_, response) = ui.allocate_exact_size(vec2(BUTTON_SIZE, BUTTON_SIZE), Sense::click());
    draw(ui, theme, icon, &response);
    response.on_hover_text(tip)
}

fn draw(ui: &egui::Ui, theme: &Theme, icon: Icon, response: &Response) {
    let painter = ui.painter();
    if response.hovered() || response.has_focus() {
        let fill = if theme.dark { Color32::from_white_alpha(22) } else { Color32::from_black_alpha(20) };
        painter.rect_filled(response.rect, 4.0, fill);
    }
    let color = if ui.is_enabled() { theme.text } else { theme.text_dim };
    paint(painter, icon, pos2(response.rect.center().x, response.rect.center().y), color);
}
