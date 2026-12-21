//! 絵を描く道具。座標は「中心が (0,0)、端が ±1」の単位で書き、実際の大きさに合わせて拡大する。
//! 線の太さも同じ単位。画素に満たない細さにはならない。
use std::f32::consts::{PI, TAU};

use eframe::egui::{Align2, Color32, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, pos2};

use crate::theme;

/// 暗い/明るいテーマの代表的な背景(コントラストの計算に使う)。
const DARK_BACKGROUND: Color32 = Color32::from_rgb(0x1e, 0x1e, 0x1e);
const LIGHT_BACKGROUND: Color32 = Color32::from_rgb(0xf3, 0xf3, 0xf3);
/// 図形が背景に対して最低限そろえるコントラスト(WCAG の非テキスト要素の基準)。
pub(crate) const MIN_CONTRAST: f32 = 3.0;
/// 大きく塗る図形(バッジや本体)に求めるコントラスト。細い線より低くてよい。
pub(crate) const MIN_FILL_CONTRAST: f32 = 1.7;

fn channel(value: u8) -> f32 {
    let v = f32::from(value) / 255.0;
    if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

/// 相対輝度(0〜1)。
pub(crate) fn luminance(c: Color32) -> f32 {
    0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
}

/// 2 色のコントラスト比(1〜21)。
pub(crate) fn contrast(a: Color32, b: Color32) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// 背景 `bg` に対して `MIN_CONTRAST` を満たすまで、色を明るく(暗い背景)・暗く(明るい背景)する。
pub(crate) fn tone_on(color: Color32, bg: Color32) -> Color32 {
    tone_min(color, bg, MIN_CONTRAST)
}

/// `min` のコントラストを満たすまで調整する。
pub(crate) fn tone_min(color: Color32, bg: Color32, min: f32) -> Color32 {
    let bg_lum = luminance(bg) + 0.05;
    let target = if 1.05 / bg_lum >= bg_lum / 0.05 { Color32::WHITE } else { Color32::BLACK };
    for step in 0..=20 {
        let candidate = theme::mix(color, target, step as f32 * 0.05);
        if contrast(candidate, bg) >= min {
            return candidate;
        }
    }
    target
}

/// 暗い/明るいテーマの代表的な背景。
pub(crate) fn background(dark: bool) -> Color32 {
    if dark { DARK_BACKGROUND } else { LIGHT_BACKGROUND }
}

/// 暗い/明るいテーマの代表的な背景に合わせる。
#[cfg(test)]
pub(crate) fn tone(color: Color32, dark: bool) -> Color32 {
    tone_on(color, if dark { DARK_BACKGROUND } else { LIGHT_BACKGROUND })
}

/// `fill` の上に置く文字や線の色(白か黒に近い色の、読みやすいほう)。
pub(crate) fn ink_for(fill: Color32) -> Color32 {
    let light = Color32::from_rgb(0xff, 0xff, 0xff);
    let darkest = Color32::from_rgb(0x12, 0x16, 0x1a);
    if contrast(fill, light) >= contrast(fill, darkest) { light } else { darkest }
}

pub(crate) const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// 正方形の中に絵を描く。
pub(crate) struct Canvas<'a> {
    painter: &'a Painter,
    center: Pos2,
    half: f32,
    bg: Color32,
}

impl<'a> Canvas<'a> {
    /// 背景の色 `bg` の上に描く。
    pub(crate) fn on(painter: &'a Painter, rect: Rect, bg: Color32) -> Self {
        Self { painter, center: rect.center(), half: rect.width().min(rect.height()) / 2.0, bg }
    }

    /// 画素での大きさ(一辺)。
    pub(crate) fn size(&self) -> f32 {
        self.half * 2.0
    }

    /// 細かい絵(文字や小さな飾り)を省くほど小さいか。
    pub(crate) fn tiny(&self) -> bool {
        self.size() < 14.0
    }

    pub(crate) fn p(&self, x: f32, y: f32) -> Pos2 {
        pos2(self.center.x + x * self.half, self.center.y + y * self.half)
    }

    fn width(&self, units: f32) -> f32 {
        (units * self.half).max(1.0)
    }

    /// 背景に合わせた色にする。
    pub(crate) fn tone(&self, hex: u32) -> Color32 {
        tone_on(rgb(hex), self.bg)
    }

    /// 大きく塗る図形の色。細い線の色(`tone`)より、背景との差を小さくしてよい。
    pub(crate) fn fill(&self, hex: u32) -> Color32 {
        tone_min(rgb(hex), self.bg, MIN_FILL_CONTRAST)
    }

    pub(crate) fn fill_of(&self, color: Color32) -> Color32 {
        tone_min(color, self.bg, MIN_FILL_CONTRAST)
    }

    fn points(&self, points: &[(f32, f32)]) -> Vec<Pos2> {
        points.iter().map(|&(x, y)| self.p(x, y)).collect()
    }

    /// 凸な多角形を塗る。
    pub(crate) fn poly(&self, points: &[(f32, f32)], fill: Color32) {
        self.painter.add(Shape::convex_polygon(self.points(points), fill, Stroke::NONE));
    }

    /// 中心 (x, y)、角度 `angle`(ラジアン)の向きに長い長方形を塗る。
    pub(crate) fn bar(&self, x: f32, y: f32, angle: f32, half_length: f32, half_width: f32, fill: Color32) {
        let (s, c) = angle.sin_cos();
        let along = (c * half_length, s * half_length);
        let across = (-s * half_width, c * half_width);
        self.poly(
            &[
                (x - along.0 - across.0, y - along.1 - across.1),
                (x + along.0 - across.0, y + along.1 - across.1),
                (x + along.0 + across.0, y + along.1 + across.1),
                (x - along.0 + across.0, y - along.1 + across.1),
            ],
            fill,
        );
    }

    pub(crate) fn rect(&self, x0: f32, y0: f32, x1: f32, y1: f32, radius: f32, fill: Color32) {
        let rect = Rect::from_min_max(self.p(x0, y0), self.p(x1, y1));
        self.painter.rect_filled(rect, (radius * self.half).min(rect.width().min(rect.height()) / 2.0), fill);
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn rect_outline(&self, x0: f32, y0: f32, x1: f32, y1: f32, radius: f32, w: f32, color: Color32) {
        let rect = Rect::from_min_max(self.p(x0, y0), self.p(x1, y1));
        let stroke = Stroke::new(self.width(w), color);
        self.painter.rect_stroke(rect, radius * self.half, stroke, StrokeKind::Inside);
    }

    pub(crate) fn circle(&self, x: f32, y: f32, r: f32, fill: Color32) {
        self.painter.circle_filled(self.p(x, y), r * self.half, fill);
    }

    /// 円周の太さ `w` の輪。`r` は線の中心の半径。
    pub(crate) fn ring(&self, x: f32, y: f32, r: f32, w: f32, color: Color32) {
        self.painter.circle_stroke(self.p(x, y), r * self.half, Stroke::new(self.width(w), color));
    }

    /// 端と折れ目を丸くした折れ線。
    pub(crate) fn line(&self, points: &[(f32, f32)], w: f32, color: Color32) {
        let width = self.width(w);
        let points = self.points(points);
        if width >= 1.8 {
            for &at in &points {
                self.painter.circle_filled(at, width / 2.0, color);
            }
        }
        self.painter.add(Shape::line(points, Stroke::new(width, color)));
    }

    /// 閉じた輪郭(塗らない)。
    pub(crate) fn closed(&self, points: &[(f32, f32)], w: f32, color: Color32) {
        let width = self.width(w);
        let points = self.points(points);
        if width >= 1.8 {
            for &at in &points {
                self.painter.circle_filled(at, width / 2.0, color);
            }
        }
        self.painter.add(Shape::closed_line(points, Stroke::new(width, color)));
    }

    /// 円弧。角度はラジアンで、0 が右、正の向きが下回り(画面の座標)。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn arc(&self, x: f32, y: f32, r: f32, from: f32, to: f32, w: f32, color: Color32) {
        self.line(&arc_points(x, y, r, r, 0.0, from, to), w, color);
    }

    /// 楕円(塗り)。凸なので多角形で近似する。
    pub(crate) fn ellipse(&self, x: f32, y: f32, rx: f32, ry: f32, rotation: f32, fill: Color32) {
        self.poly(&arc_points(x, y, rx, ry, rotation, 0.0, TAU)[..ELLIPSE_STEPS], fill);
    }

    /// 楕円の輪郭。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn ellipse_ring(&self, x: f32, y: f32, rx: f32, ry: f32, rotation: f32, w: f32, color: Color32) {
        self.closed(&arc_points(x, y, rx, ry, rotation, 0.0, TAU)[..ELLIPSE_STEPS], w, color);
    }

    /// 曲線(2 次ベジェ)。
    pub(crate) fn curve(&self, p0: (f32, f32), p1: (f32, f32), p2: (f32, f32), w: f32, color: Color32) {
        let points: Vec<(f32, f32)> = (0..=16)
            .map(|i| {
                let t = i as f32 / 16.0;
                let u = 1.0 - t;
                (
                    u * u * p0.0 + 2.0 * u * t * p1.0 + t * t * p2.0,
                    u * u * p0.1 + 2.0 * u * t * p1.1 + t * t * p2.1,
                )
            })
            .collect();
        self.line(&points, w, color);
    }

    /// 中心に文字を置く。`size` は文字の高さの目安(単位)。小さすぎる大きさでは描かない。
    pub(crate) fn text(&self, x: f32, y: f32, text: &str, size: f32, color: Color32) {
        let px = size * self.half;
        if px < 5.0 {
            return;
        }
        let font = theme::semibold(self.painter.ctx(), px);
        // 日本語以外の書体は、中央ぞろえだと少し上に寄って見える。
        self.painter.text(self.p(x, y + size * 0.05), Align2::CENTER_CENTER, text, font, color);
    }
}

const ELLIPSE_STEPS: usize = 28;

/// 楕円弧の点列(単位の座標)。
pub(crate) fn arc_points(x: f32, y: f32, rx: f32, ry: f32, rotation: f32, from: f32, to: f32) -> Vec<(f32, f32)> {
    let steps = ELLIPSE_STEPS;
    let (rs, rc) = rotation.sin_cos();
    (0..=steps)
        .map(|i| {
            let a = from + (to - from) * i as f32 / steps as f32;
            let (ex, ey) = (rx * a.cos(), ry * a.sin());
            (x + ex * rc - ey * rs, y + ex * rs + ey * rc)
        })
        .collect()
}

/// 正多角形の頂点(最初の頂点は真上)。
pub(crate) fn regular(sides: usize, radius: f32) -> Vec<(f32, f32)> {
    (0..sides)
        .map(|i| {
            let a = -PI / 2.0 + TAU * i as f32 / sides as f32;
            (radius * a.cos(), radius * a.sin())
        })
        .collect()
}

