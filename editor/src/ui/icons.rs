//! 自前で描くアイコン(画面の部品用)。ファイルの種類のアイコンは `explorer::icons`。
use eframe::egui::{self, Color32, Pos2, Rect, Shape, Stroke, StrokeKind, pos2, vec2};

use super::View;

/// 小さなアイコン。`paint` が中心の周り約 16px に描く。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Icon {
    Explorer,
    Search,
    SourceControl,
    Extensions,
    Gear,
    Close,
    Minimize,
    Maximize,
    Restore,
    SidebarToggle,
    PanelToggle,
    Split,
    Preview,
    Plus,
    Trash,
    Play,
    Branch,
    Error,
    Warning,
    Info,
    Bell,
    ChevronUp,
    ChevronDown,
    ChevronRight,
    Menu,
    Folder,
    File,
    Puzzle,
    Star,
    Heart,
    List,
    Check,
    Clock,
    Bug,
    Database,
    Globe,
    Terminal,
    Bolt,
    Book,
    Tag,
    Pin,
    Grid,
    Chart,
    Refresh,
    Pencil,
    Chat,
    Eye,
    Flag,
    Bulb,
}

/// プラグインが指定できるアイコンの名前。
pub(crate) const NAMED: &[(&str, Icon)] = &[
    ("puzzle", Icon::Puzzle),
    ("star", Icon::Star),
    ("heart", Icon::Heart),
    ("list", Icon::List),
    ("check", Icon::Check),
    ("clock", Icon::Clock),
    ("bug", Icon::Bug),
    ("database", Icon::Database),
    ("globe", Icon::Globe),
    ("terminal", Icon::Terminal),
    ("bolt", Icon::Bolt),
    ("book", Icon::Book),
    ("tag", Icon::Tag),
    ("pin", Icon::Pin),
    ("grid", Icon::Grid),
    ("chart", Icon::Chart),
    ("refresh", Icon::Refresh),
    ("chat", Icon::Chat),
    ("eye", Icon::Eye),
    ("flag", Icon::Flag),
    ("bulb", Icon::Bulb),
    ("search", Icon::Search),
    ("branch", Icon::Branch),
    ("gear", Icon::Gear),
    ("plus", Icon::Plus),
    ("trash", Icon::Trash),
    ("play", Icon::Play),
    ("error", Icon::Error),
    ("warning", Icon::Warning),
    ("info", Icon::Info),
    ("bell", Icon::Bell),
    ("folder", Icon::Folder),
    ("file", Icon::File),
    ("preview", Icon::Preview),
];

impl Icon {
    pub(crate) fn of_view(view: View) -> Self {
        match view {
            View::Explorer => Self::Explorer,
            View::Search => Self::Search,
            View::Scm => Self::SourceControl,
            View::Extensions => Self::Extensions,
            View::Plugin(_) => Self::Puzzle,
        }
    }

    pub(crate) fn named(name: &str) -> Option<Self> {
        NAMED.iter().find(|n| n.0.eq_ignore_ascii_case(name)).map(|n| n.1)
    }
}

/// プラグインが指定したアイコンを描く。名前は `NAMED`、"file:main.rs" はファイルの種類の絵、
/// ほかの 2 文字以内は文字をそのまま出す。空や知らない名前は `fallback`。
pub(crate) fn paint_named(painter: &egui::Painter, name: &str, c: Pos2, color: Color32, scale: f32, fallback: Icon) {
    if let Some(icon) = Icon::named(name) {
        paint(painter, icon, c, color, scale);
    } else if let Some(file) = name.strip_prefix("file:") {
        crate::explorer::icons::file(painter, c, file);
    } else if !name.is_empty() && name.chars().count() <= 2 {
        let font = egui::FontId::proportional(12.5 * scale);
        painter.text(c, egui::Align2::CENTER_CENTER, name, font, color);
    } else {
        paint(painter, fallback, c, color, scale);
    }
}

/// `c` を中心に、`scale` 倍(1.0 で約 16px)で描く。
pub(crate) fn paint(painter: &egui::Painter, icon: Icon, c: Pos2, color: Color32, scale: f32) {
    let stroke = Stroke::new(if scale >= 1.3 { 1.6 } else { 1.2 }, color);
    let at = |x: f32, y: f32| c + vec2(x, y) * scale;
    let line = |points: &[(f32, f32)]| {
        painter.add(Shape::line(points.iter().map(|&(x, y)| at(x, y)).collect(), stroke));
    };
    let closed = |points: &[(f32, f32)]| {
        painter.add(Shape::closed_line(points.iter().map(|&(x, y)| at(x, y)).collect(), stroke));
    };
    let outline = |x: f32, y: f32, w: f32, h: f32, radius: f32| {
        let rect = Rect::from_min_size(at(x, y), vec2(w, h) * scale);
        painter.rect_stroke(rect, radius * scale, stroke, StrokeKind::Middle);
    };
    let filled = |x: f32, y: f32, w: f32, h: f32| {
        painter.rect_filled(Rect::from_min_size(at(x, y), vec2(w, h) * scale), 1.0, color);
    };
    let ring = |x: f32, y: f32, r: f32| {
        painter.circle_stroke(at(x, y), r * scale, stroke);
    };
    match icon {
        Icon::Explorer => {
            // 重なった 2 枚の書類。
            line(&[(-2.0, 4.0), (-2.0, -8.0), (4.0, -8.0), (7.0, -5.0), (7.0, 4.0), (-2.0, 4.0)]);
            line(&[(4.0, -8.0), (4.0, -5.0), (7.0, -5.0)]);
            line(&[(-2.0, -4.0), (-7.0, -4.0), (-7.0, 8.0), (2.0, 8.0), (2.0, 4.0)]);
        }
        Icon::Search => {
            ring(1.5, -1.5, 5.5);
            line(&[(-2.5, 2.5), (-7.5, 7.5)]);
        }
        Icon::SourceControl => {
            ring(-4.0, -5.5, 2.2);
            ring(-4.0, 5.5, 2.2);
            ring(5.0, -3.0, 2.2);
            line(&[(-4.0, -3.3), (-4.0, 3.3)]);
            line(&[(5.0, -0.8), (5.0, 0.5), (3.0, 2.5), (-4.0, 3.0)]);
        }
        Icon::Extensions => {
            outline(-7.5, -5.0, 6.0, 6.0, 0.5);
            outline(-7.5, 1.0, 6.0, 6.0, 0.5);
            outline(-1.5, 1.0, 6.0, 6.0, 0.5);
            outline(1.5, -8.0, 6.0, 6.0, 0.5);
        }
        Icon::Gear => {
            // 歯車: 8 枚の歯を持つ輪郭と中心の穴。
            let points: Vec<Pos2> = (0..32)
                .map(|i| {
                    let angle = (i as f32 + 0.5) / 32.0 * std::f32::consts::TAU;
                    let radius = if (i / 2) % 2 == 0 { 7.5 } else { 5.4 };
                    c + vec2(angle.cos(), angle.sin()) * radius * scale
                })
                .collect();
            painter.add(Shape::closed_line(points, stroke));
            ring(0.0, 0.0, 2.4);
        }
        Icon::Close => {
            line(&[(-4.0, -4.0), (4.0, 4.0)]);
            line(&[(4.0, -4.0), (-4.0, 4.0)]);
        }
        Icon::Minimize => line(&[(-5.0, 0.0), (5.0, 0.0)]),
        Icon::Maximize => outline(-4.5, -4.5, 9.0, 9.0, 1.0),
        Icon::Restore => {
            outline(-5.0, -2.5, 7.5, 7.5, 1.0);
            line(&[(-2.5, -2.5), (-2.5, -5.0), (5.0, -5.0), (5.0, 2.5), (2.5, 2.5)]);
        }
        Icon::SidebarToggle => {
            outline(-7.0, -6.0, 14.0, 12.0, 1.5);
            line(&[(-2.0, -6.0), (-2.0, 6.0)]);
        }
        Icon::PanelToggle => {
            outline(-7.0, -6.0, 14.0, 12.0, 1.5);
            line(&[(-7.0, 1.5), (7.0, 1.5)]);
        }
        Icon::Split => {
            outline(-7.0, -6.0, 14.0, 12.0, 1.5);
            line(&[(0.0, -6.0), (0.0, 6.0)]);
        }
        Icon::Preview => {
            outline(-7.0, -6.0, 9.0, 12.0, 1.0);
            line(&[(-5.0, -3.0), (0.0, -3.0)]);
            line(&[(-5.0, 0.0), (-1.0, 0.0)]);
            ring(3.0, 1.5, 3.2);
            line(&[(5.3, 3.8), (7.5, 6.0)]);
        }
        Icon::Plus => {
            line(&[(-5.0, 0.0), (5.0, 0.0)]);
            line(&[(0.0, -5.0), (0.0, 5.0)]);
        }
        Icon::Trash => {
            line(&[(-6.0, -4.0), (6.0, -4.0)]);
            line(&[(-2.0, -4.0), (-2.0, -6.5), (2.0, -6.5), (2.0, -4.0)]);
            line(&[(-4.5, -4.0), (-3.5, 7.0), (3.5, 7.0), (4.5, -4.0)]);
            line(&[(-1.3, -1.0), (-1.0, 4.0)]);
            line(&[(1.3, -1.0), (1.0, 4.0)]);
        }
        Icon::Play => {
            closed(&[(-3.5, -6.0), (6.0, 0.0), (-3.5, 6.0)]);
        }
        Icon::Branch => {
            ring(-3.5, -5.0, 1.8);
            ring(-3.5, 5.0, 1.8);
            ring(4.0, -3.0, 1.8);
            line(&[(-3.5, -3.2), (-3.5, 3.2)]);
            line(&[(4.0, -1.2), (3.0, 1.5), (-3.5, 3.0)]);
        }
        Icon::Error => {
            ring(0.0, 0.0, 6.5);
            line(&[(-2.5, -2.5), (2.5, 2.5)]);
            line(&[(2.5, -2.5), (-2.5, 2.5)]);
        }
        Icon::Warning => {
            closed(&[(0.0, -6.5), (7.0, 6.0), (-7.0, 6.0)]);
            line(&[(0.0, -2.0), (0.0, 2.0)]);
            painter.circle_filled(at(0.0, 4.0), 0.9 * scale, color);
        }
        Icon::Info => {
            ring(0.0, 0.0, 6.5);
            line(&[(0.0, -0.5), (0.0, 3.5)]);
            painter.circle_filled(at(0.0, -3.0), 1.0 * scale, color);
        }
        Icon::Bell => {
            line(&[
                (-6.0, 4.0),
                (-4.5, 2.0),
                (-4.5, -2.0),
                (-3.0, -5.0),
                (0.0, -6.0),
                (3.0, -5.0),
                (4.5, -2.0),
                (4.5, 2.0),
                (6.0, 4.0),
                (-6.0, 4.0),
            ]);
            line(&[(-1.5, 6.5), (1.5, 6.5)]);
        }
        Icon::ChevronUp => line(&[(-4.5, 2.0), (0.0, -2.5), (4.5, 2.0)]),
        Icon::ChevronDown => line(&[(-4.5, -2.0), (0.0, 2.5), (4.5, -2.0)]),
        Icon::ChevronRight => line(&[(-2.0, -4.5), (2.5, 0.0), (-2.0, 4.5)]),
        Icon::Menu => {
            for y in [-4.0, 0.0, 4.0] {
                line(&[(-6.0, y), (6.0, y)]);
            }
        }
        Icon::Folder => {
            line(&[(-7.0, 5.0), (-7.0, -5.5), (-2.0, -5.5), (0.0, -3.5), (7.0, -3.5), (7.0, 5.0), (-7.0, 5.0)]);
        }
        Icon::File => {
            line(&[(-5.0, -7.0), (1.5, -7.0), (5.0, -3.5), (5.0, 7.0), (-5.0, 7.0), (-5.0, -7.0)]);
            line(&[(1.5, -7.0), (1.5, -3.5), (5.0, -3.5)]);
            filled(-2.5, 0.0, 5.0, 1.0);
            filled(-2.5, 3.0, 5.0, 1.0);
        }
        Icon::Puzzle => {
            closed(&[
                (-7.0, -3.5),
                (-3.0, -3.5),
                (-3.0, -6.0),
                (-0.5, -7.0),
                (1.5, -5.5),
                (1.5, -3.5),
                (4.0, -3.5),
                (4.0, -0.5),
                (6.5, -0.5),
                (7.5, 1.5),
                (6.0, 3.5),
                (4.0, 3.5),
                (4.0, 7.0),
                (-7.0, 7.0),
                (-7.0, 3.5),
                (-5.0, 3.5),
                (-4.0, 1.5),
                (-5.0, -0.5),
                (-7.0, -0.5),
            ]);
        }
        Icon::Star => closed(&[
            (0.0, -7.0),
            (1.8, -2.4),
            (6.7, -2.2),
            (2.9, 0.9),
            (4.1, 5.7),
            (0.0, 3.0),
            (-4.1, 5.7),
            (-2.9, 0.9),
            (-6.7, -2.2),
            (-1.8, -2.4),
        ]),
        Icon::Heart => closed(&[
            (0.0, -3.0),
            (2.5, -5.5),
            (5.5, -5.0),
            (7.0, -2.0),
            (6.0, 1.0),
            (0.0, 6.5),
            (-6.0, 1.0),
            (-7.0, -2.0),
            (-5.5, -5.0),
            (-2.5, -5.5),
        ]),
        Icon::List => {
            for y in [-4.5, 0.0, 4.5] {
                line(&[(-3.0, y), (7.0, y)]);
                filled(-7.0, y - 1.0, 2.0, 2.0);
            }
        }
        Icon::Check => line(&[(-6.0, 0.0), (-2.0, 4.5), (6.5, -4.5)]),
        Icon::Pencil => line(&[(-6.0, 6.0), (-5.0, 2.0), (3.0, -6.0), (6.0, -3.0), (-2.0, 5.0), (-6.0, 6.0)]),
        Icon::Clock => {
            ring(0.0, 0.0, 6.5);
            line(&[(0.0, -3.5), (0.0, 0.0), (3.0, 2.0)]);
        }
        Icon::Bug => {
            outline(-3.5, -3.0, 7.0, 10.0, 3.5);
            line(&[(-2.0, -3.0), (-3.5, -6.5)]);
            line(&[(2.0, -3.0), (3.5, -6.5)]);
            for y in [-0.5, 2.5, 5.0] {
                line(&[(-3.5, y), (-7.0, y + 1.0)]);
                line(&[(3.5, y), (7.0, y + 1.0)]);
            }
        }
        Icon::Database => {
            for y in [-4.5, 0.0, 4.5] {
                line(&[(-5.5, y), (-3.0, y + 1.8), (3.0, y + 1.8), (5.5, y)]);
            }
            line(&[(-5.5, -4.5), (-3.0, -6.3), (3.0, -6.3), (5.5, -4.5)]);
            line(&[(-5.5, -4.5), (-5.5, 4.5)]);
            line(&[(5.5, -4.5), (5.5, 4.5)]);
        }
        Icon::Globe => {
            ring(0.0, 0.0, 6.5);
            line(&[(-6.5, 0.0), (6.5, 0.0)]);
            line(&[(0.0, -6.5), (-3.0, -3.0), (-3.0, 3.0), (0.0, 6.5), (3.0, 3.0), (3.0, -3.0), (0.0, -6.5)]);
        }
        Icon::Terminal => {
            outline(-7.0, -6.0, 14.0, 12.0, 1.5);
            line(&[(-4.0, -2.5), (-1.0, 0.0), (-4.0, 2.5)]);
            line(&[(0.5, 3.0), (4.0, 3.0)]);
        }
        Icon::Bolt => closed(&[(1.5, -7.5), (-5.0, 1.0), (-0.5, 1.0), (-1.5, 7.5), (5.0, -1.0), (0.5, -1.0)]),
        Icon::Book => {
            closed(&[(0.0, -4.0), (-7.0, -5.5), (-7.0, 5.0), (0.0, 6.5), (7.0, 5.0), (7.0, -5.5)]);
            line(&[(0.0, -4.0), (0.0, 6.5)]);
        }
        Icon::Tag => {
            closed(&[(-6.5, -6.5), (0.0, -6.5), (7.0, 0.5), (0.5, 7.0), (-6.5, 0.0)]);
            ring(-3.0, -3.0, 1.2);
        }
        Icon::Pin => {
            line(&[(-3.0, -7.0), (3.0, -7.0), (2.0, -2.0), (5.0, 1.5), (-5.0, 1.5), (-2.0, -2.0), (-3.0, -7.0)]);
            line(&[(0.0, 1.5), (0.0, 7.5)]);
        }
        Icon::Grid => {
            for (x, y) in [(-6.5, -6.5), (1.0, -6.5), (-6.5, 1.0), (1.0, 1.0)] {
                outline(x, y, 5.5, 5.5, 0.5);
            }
        }
        Icon::Chart => {
            line(&[(-7.0, -7.0), (-7.0, 6.5), (7.0, 6.5)]);
            filled(-4.5, 1.0, 2.5, 4.0);
            filled(-0.5, -3.0, 2.5, 8.0);
            filled(3.5, -6.0, 2.5, 11.0);
        }
        Icon::Refresh => {
            line(&[(5.5, -3.0), (2.5, -5.8), (-1.5, -6.0), (-4.8, -3.8), (-6.0, 0.0), (-4.8, 3.8), (-1.5, 6.0), (2.5, 5.8), (5.5, 3.0)]);
            line(&[(6.0, -6.5), (5.5, -2.8), (2.0, -2.5)]);
        }
        Icon::Chat => {
            closed(&[(-7.0, -6.0), (7.0, -6.0), (7.0, 3.0), (-1.0, 3.0), (-5.0, 7.0), (-4.5, 3.0), (-7.0, 3.0)]);
        }
        Icon::Eye => {
            closed(&[(-7.5, 0.0), (-4.0, -3.5), (0.0, -4.8), (4.0, -3.5), (7.5, 0.0), (4.0, 3.5), (0.0, 4.8), (-4.0, 3.5)]);
            ring(0.0, 0.0, 2.2);
        }
        Icon::Flag => {
            line(&[(-5.0, 7.5), (-5.0, -6.5)]);
            line(&[(-5.0, -6.0), (-1.0, -6.0), (1.0, -4.5), (6.0, -4.5), (6.0, 2.0), (1.0, 2.0), (-1.0, 0.5), (-5.0, 0.5)]);
        }
        Icon::Bulb => {
            ring(0.0, -2.0, 4.8);
            line(&[(-2.0, 5.0), (2.0, 5.0)]);
            line(&[(-1.5, 7.0), (1.5, 7.0)]);
            line(&[(-2.0, 2.4), (-2.0, 5.0)]);
            line(&[(2.0, 2.4), (2.0, 5.0)]);
        }
    }
}

// ---- アプリのマーク -------------------------------------------------------

/// マークの線分(0〜1 の座標)。「<」「/」「>」。
const MARK: [[(f32, f32); 2]; 5] = [
    [(0.33, 0.33), (0.18, 0.50)],
    [(0.18, 0.50), (0.33, 0.67)],
    [(0.67, 0.33), (0.82, 0.50)],
    [(0.82, 0.50), (0.67, 0.67)],
    [(0.56, 0.27), (0.44, 0.73)],
];
const MARK_WIDTH: f32 = 0.085;
const MARK_TOP: [f32; 3] = [242.0, 146.0, 78.0];
const MARK_BOTTOM: [f32; 3] = [181.0, 62.0, 30.0];
const MARK_RADIUS: f32 = 0.22;

/// アプリのマークを `rect` に描く。
pub(crate) fn app_logo(painter: &egui::Painter, rect: Rect) {
    let size = rect.width().min(rect.height());
    let rect = Rect::from_center_size(rect.center(), vec2(size, size));
    let [r, g, b] = MARK_TOP;
    let [r2, g2, b2] = MARK_BOTTOM;
    let fill = Color32::from_rgb(((r + r2) / 2.0) as u8, ((g + g2) / 2.0) as u8, ((b + b2) / 2.0) as u8);
    painter.rect_filled(rect, size * MARK_RADIUS, fill);
    let point = |(x, y): (f32, f32)| pos2(rect.left() + x * size, rect.top() + y * size);
    let stroke = Stroke::new(size * MARK_WIDTH, Color32::WHITE);
    for [from, to] in MARK {
        painter.line_segment([point(from), point(to)], stroke);
        for end in [from, to] {
            painter.circle_filled(point(end), stroke.width / 2.0, Color32::WHITE);
        }
    }
}

/// ウィンドウとタスクバー用のアイコン(マークと同じ図形を画素ごとに塗る)。
pub(crate) fn app_icon_data(size: u32) -> egui::IconData {
    let size = size.clamp(16, 256) / 4 * 4;
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    let pixel = 1.0 / size as f32;
    for y in 0..size {
        for x in 0..size {
            let p = ((x as f32 + 0.5) * pixel, (y as f32 + 0.5) * pixel);
            // 角丸の四角の外側までの距離。
            let inner = 0.5 - MARK_RADIUS - 0.02;
            let dx = ((p.0 - 0.5).abs() - inner).max(0.0);
            let dy = ((p.1 - 0.5).abs() - inner).max(0.0);
            let outside = (dx * dx + dy * dy).sqrt() - MARK_RADIUS;
            let alpha = (0.5 - outside / pixel).clamp(0.0, 1.0);
            let mut color: [f32; 3] = std::array::from_fn(|i| MARK_TOP[i] + (MARK_BOTTOM[i] - MARK_TOP[i]) * p.1);
            let distance = MARK.iter().map(|&[a, b]| segment_distance(p, a, b)).fold(f32::MAX, f32::min);
            let ink = (0.5 - (distance - MARK_WIDTH / 2.0) / pixel).clamp(0.0, 1.0);
            color = color.map(|c| c + (255.0 - c) * ink);
            rgba.extend(color.map(|c| c.round() as u8));
            rgba.push((alpha * 255.0).round() as u8);
        }
    }
    egui::IconData { rgba, width: size, height: size }
}

fn segment_distance(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (abx, aby) = (b.0 - a.0, b.1 - a.1);
    let length = abx * abx + aby * aby;
    let t = if length > 0.0 { (((p.0 - a.0) * abx + (p.1 - a.1) * aby) / length).clamp(0.0, 1.0) } else { 0.0 };
    let (dx, dy) = (p.0 - a.0 - abx * t, p.1 - a.1 - aby * t);
    (dx * dx + dy * dy).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_icon_names_are_unique_and_drawable() {
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            for (name, icon) in NAMED {
                assert_eq!(Icon::named(&name.to_uppercase()), Some(*icon));
                assert_eq!(NAMED.iter().filter(|n| n.0 == *name).count(), 1, "{name}");
                paint_named(ui.painter(), name, pos2(20.0, 20.0), Color32::WHITE, 1.0, Icon::Puzzle);
            }
            for other in ["", "★", "file:main.rs", "unknown-name"] {
                assert_eq!(Icon::named(other), None);
                paint_named(ui.painter(), other, pos2(20.0, 20.0), Color32::WHITE, 1.0, Icon::Puzzle);
            }
        });
        output.textures_delta.clear();
    }

    #[test]
    fn window_icon_is_a_square_rgba_image_with_transparent_corners() {
        let icon = app_icon_data(64);
        assert_eq!((icon.width, icon.height, icon.rgba.len()), (64, 64, 64 * 64 * 4));
        assert_eq!(icon.rgba[3], 0, "角は透明");
        let center = (32 * 64 + 32) * 4;
        assert_eq!(icon.rgba[center + 3], 255);
        assert_eq!(&icon.rgba[center..center + 3], [255, 255, 255], "中央は「/」の白");
    }
}

/// exe に埋め込むアイコン(`assets/rustcode.ico`)を、画面のロゴと同じ図形から作る。
/// ロゴを変えたら `RUSTCODE_DUMP_ICON=1 cargo test dump_exe_icon` で作り直す。
#[cfg(test)]
mod exe_icon {
    use super::app_icon_data;

    const SIZES: [u32; 9] = [16, 20, 24, 32, 40, 48, 64, 128, 256];

    /// 32bit の BMP 形式の項目を並べた ICO。
    fn ico() -> Vec<u8> {
        let images: Vec<Vec<u8>> = SIZES.iter().map(|&size| bitmap(size)).collect();
        let mut out = Vec::new();
        out.extend([0u16, 1, SIZES.len() as u16].iter().flat_map(|v| v.to_le_bytes()));
        let mut offset = 6 + 16 * SIZES.len();
        for (size, image) in SIZES.iter().zip(&images) {
            // 256 は 0 と書く。
            out.extend([*size as u8, *size as u8, 0, 0]);
            out.extend([1u16, 32].iter().flat_map(|v| v.to_le_bytes()));
            out.extend((image.len() as u32).to_le_bytes());
            out.extend((offset as u32).to_le_bytes());
            offset += image.len();
        }
        out.extend(images.concat());
        out
    }

    fn bitmap(size: u32) -> Vec<u8> {
        let rgba = app_icon_data(size).rgba;
        let mut out = Vec::new();
        // BITMAPINFOHEADER。高さは、色と透過マスクの 2 枚ぶん。
        out.extend([40u32, size, size * 2].iter().flat_map(|v| v.to_le_bytes()));
        out.extend([1u16, 32].iter().flat_map(|v| v.to_le_bytes()));
        out.extend([0u8; 24]);
        for row in rgba.chunks(size as usize * 4).rev() {
            for p in row.chunks(4) {
                out.extend([p[2], p[1], p[0], p[3]]);
            }
        }
        // 透過は色の α で決まるので、マスクはすべて 0(行は 4 バイト境界)。
        out.resize(out.len() + (size.div_ceil(32) * 4 * size) as usize, 0);
        out
    }

    #[test]
    fn dump_exe_icon_and_check_it_is_up_to_date() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/rustcode.ico");
        let expected = ico();
        if std::env::var_os("RUSTCODE_DUMP_ICON").is_some() {
            std::fs::write(path, &expected).unwrap();
        }
        let saved = std::fs::read(path).expect("assets/rustcode.ico");
        assert!(saved == expected, "icon bytes differ: run with RUSTCODE_DUMP_ICON=1");
    }
}
