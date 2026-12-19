//! 見た目の総点検に使う道具(テスト専用)。
//!
//! 画面を出さずに 1 フレームを描き、描かれた図形から次のことを調べる。
//! - 文字が画面の外へはみ出していないか(切り取りの外に出ている部分を数える)
//! - 文字と、その下に敷かれた塗りとのコントラスト
//! - 同じ ID を 2 か所で使ったときに egui が描く警告(🔥)が出ていないか
//! - 次の再描画をいつ求めているか(止まっているときに求め続けていないか)
use std::time::Duration;

use eframe::egui::{self, Color32, Event, Pos2, RawInput, Rect, Shape, Vec2, ViewportId, vec2};

use super::tests::Harness;
use crate::theme::contrast;

/// 描かれた文字 1 つ。
#[derive(Clone, Debug)]
pub(super) struct Item {
    pub text: String,
    /// 文字が実際に占める範囲。
    pub rect: Rect,
    /// その文字を切り取る範囲。
    pub clip: Rect,
    /// 文字色(塗りの上に重ねた後の色ではなく、指定された色)。
    pub colors: Vec<Color32>,
    /// `colors` と同じ順の、その部分に文字自身が持つ背景(ラベルの塗りなど)。
    pub own_backgrounds: Vec<Option<Color32>>,
    /// 文字の中心の下に敷かれていた塗りを重ねた色。何も敷かれていなければ None。
    pub background: Option<Color32>,
    /// 途中(フェード中)の文字か。
    pub fading: bool,
    /// 長すぎて「…」で省かれているか。
    pub elided: bool,
    /// 折り返した文字の、行ごとの範囲(1 行なら 1 つ)。
    pub rows: Vec<Rect>,
}

impl Item {
    /// 切り取られた後に、実際に見える範囲。
    pub fn visible(&self) -> Rect {
        self.rect.intersect(self.clip)
    }

    /// 切り取られた後に見える、行ごとの範囲。
    pub fn visible_rows(&self) -> Vec<Rect> {
        self.rows.iter().map(|r| r.intersect(self.clip)).filter(|r| r.is_positive()).collect()
    }

    /// 最も低いコントラスト(背景が分からないときは None)。
    pub fn worst_contrast(&self) -> Option<f32> {
        let base = self.background?;
        self.colors
            .iter()
            .zip(&self.own_backgrounds)
            .map(|(c, own)| {
                let bg = own.map_or(base, |own| over(base, own));
                contrast(over(bg, *c), bg)
            })
            .fold(None, |worst: Option<f32>, c| Some(worst.map_or(c, |w| w.min(c))))
    }
}

/// 1 フレームの結果。
pub(super) struct Shot {
    pub items: Vec<Item>,
    pub screen: Rect,
    pub repaint: Duration,
    pub shapes: usize,
    /// ウィンドウへの命令(移動、最大化、閉じる、など)。
    pub commands: Vec<eframe::egui::ViewportCommand>,
}

impl Shot {
    pub fn find(&self, text: &str) -> Option<&Item> {
        self.items.iter().rev().find(|i| i.text == text)
    }

    pub fn find_containing(&self, needle: &str) -> Option<&Item> {
        self.items.iter().rev().find(|i| i.text.contains(needle))
    }

    /// 重複した ID の警告が出ているか。
    pub fn id_clashes(&self) -> Vec<&str> {
        self.items.iter().filter(|i| i.text.contains('🔥')).map(|i| i.text.as_str()).collect()
    }

    /// 画面の外へはみ出して見える文字。
    pub fn off_screen(&self) -> Vec<&Item> {
        let screen = self.screen.expand(1.0);
        self.items
            .iter()
            .filter(|i| {
                let visible = i.visible();
                visible.is_positive() && !i.text.trim().is_empty() && !screen.contains_rect(visible)
            })
            .collect()
    }
}

/// 前景 `top` を背景 `bottom` に重ねた色(`Color32` は乗算済みなので足すだけ)。
pub(super) fn over(bottom: Color32, top: Color32) -> Color32 {
    let keep = 255 - u32::from(top.a());
    let mix = |t: u8, b: u8| (u32::from(t) + u32::from(b) * keep / 255).min(255) as u8;
    Color32::from_rgba_premultiplied(
        mix(top.r(), bottom.r()),
        mix(top.g(), bottom.g()),
        mix(top.b(), bottom.b()),
        mix(top.a(), bottom.a()),
    )
}

fn walk(shape: &Shape, clip: Rect, fills: &mut Vec<(Rect, Color32)>, items: &mut Vec<Item>, count: &mut usize) {
    *count += 1;
    match shape {
        Shape::Vec(shapes) => {
            *count -= 1;
            shapes.iter().for_each(|s| walk(s, clip, fills, items, count));
        }
        Shape::Rect(r) if r.fill.a() > 0 => fills.push((r.rect.intersect(clip), r.fill)),
        // 小さな絵(丸や多角形)の塗りは、外接する四角で近似する。
        Shape::Circle(c) if c.fill.a() > 0 => {
            fills.push((Rect::from_center_size(c.center, Vec2::splat(c.radius * 1.2)).intersect(clip), c.fill));
        }
        Shape::Path(p) if p.fill.a() > 0 && p.points.len() > 2 => {
            fills.push((Rect::from_points(&p.points).shrink(1.0).intersect(clip), p.fill));
        }
        Shape::Text(t) => {
            let rect = t.visual_bounding_rect();
            // 背景は、実際に見えている部分の中心で決める(切り取られた文字の中心は、別の面の上にあることがある)。
            let shown = rect.intersect(clip);
            let center = if shown.is_positive() { shown.center() } else { rect.center() };
            let mut background = None;
            for (area, fill) in fills.iter() {
                if area.contains(center) {
                    background = Some(background.map_or_else(|| over(Color32::BLACK, *fill), |b| over(b, *fill)));
                }
            }
            let sections = t.galley.job.sections.iter().filter(|s| !s.byte_range.is_empty());
            let mut pairs: Vec<(Color32, Option<Color32>)> = sections
                .map(|s| {
                    let color = match t.override_text_color {
                        Some(c) => c,
                        None if s.format.color == Color32::PLACEHOLDER => t.fallback_color,
                        None => s.format.color,
                    };
                    let own = (s.format.background.a() > 0).then_some(s.format.background);
                    (color, own)
                })
                .collect();
            pairs.dedup();
            let (colors, own_backgrounds): (Vec<_>, Vec<_>) = pairs.into_iter().unzip();
            items.push(Item {
                text: t.galley.text().to_owned(),
                rect,
                clip,
                colors,
                own_backgrounds,
                background,
                fading: t.opacity_factor < 0.99,
                elided: t.galley.elided,
                rows: t
                    .galley
                    .rows
                    .iter()
                    .map(|r| r.rect_without_leading_space().translate(t.pos.to_vec2()))
                    .filter(|r| r.is_positive())
                    .collect(),
            });
        }
        _ => {}
    }
}

/// 画面の大きさと拡大率を決めて、1 フレーム描く。
pub(super) fn shoot(h: &mut Harness, size: Vec2, ppp: f32, events: Vec<Event>, dt: f64) -> Shot {
    h.ctx.set_pixels_per_point(ppp);
    h.time += dt;
    let screen = Rect::from_min_size(Pos2::ZERO, size);
    let input = RawInput { screen_rect: Some(screen), time: Some(h.time), focused: true, events, ..Default::default() };
    let app = &mut h.app;
    let mut output = h.ctx.run_ui(input, |ui| app.draw(ui));
    output.textures_delta.clear();
    let mut items = Vec::new();
    let mut fills = Vec::new();
    let mut count = 0;
    for clipped in &output.shapes {
        walk(&clipped.shape, clipped.clip_rect, &mut fills, &mut items, &mut count);
    }
    let root = output.viewport_output.get(&ViewportId::ROOT);
    let repaint = root.map_or(Duration::MAX, |v| v.repaint_delay);
    let commands = root.map(|v| v.commands.clone()).unwrap_or_default();
    Shot { items, screen, repaint, shapes: count, commands }
}

/// 動きが落ち着くまで何フレームか描いて、最後の 1 枚を返す。
pub(super) fn settle(h: &mut Harness, size: Vec2, ppp: f32) -> Shot {
    for _ in 0..6 {
        shoot(h, size, ppp, Vec::new(), 0.1);
    }
    shoot(h, size, ppp, Vec::new(), 0.5)
}

pub(super) fn pointer(h: &mut Harness, size: Vec2, ppp: f32, at: Pos2) -> Shot {
    shoot(h, size, ppp, vec![Event::PointerMoved(at)], 0.05)
}

/// `at` を押して離す。途中の 1 枚ごとの結果は捨てて、最後の 1 枚を返す。
pub(super) fn click(h: &mut Harness, size: Vec2, ppp: f32, at: Pos2) -> Shot {
    let button = |pressed| Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let mut commands = Vec::new();
    let mut last = None;
    for events in [vec![Event::PointerMoved(at)], vec![button(true)], vec![button(false)], Vec::new()] {
        let mut shot = shoot(h, size, ppp, events, 0.05);
        commands.append(&mut shot.commands);
        last = Some(shot);
    }
    let mut shot = last.unwrap();
    shot.commands = commands;
    shot
}

pub(super) const SMALL: Vec2 = vec2(640.0, 400.0);
pub(super) const NORMAL: Vec2 = vec2(1200.0, 800.0);

impl Shot {
    /// 見えている範囲が重なっている文字の組(重なると読めなくなる)。
    pub fn overlaps(&self) -> Vec<(&Item, &Item)> {
        let mut found = Vec::new();
        let visible: Vec<(&Item, Vec<Rect>)> = self
            .items
            .iter()
            .filter(|i| !i.text.trim().is_empty())
            .map(|i| (i, i.visible_rows()))
            .filter(|(_, rows)| !rows.is_empty())
            .collect();
        for (a, (item_a, rows_a)) in visible.iter().enumerate() {
            for (item_b, rows_b) in &visible[a + 1..] {
                let hit = rows_a.iter().any(|ra| {
                    rows_b.iter().any(|rb| {
                        let both = ra.intersect(*rb);
                        both.width() > 3.0 && both.height() > 5.0
                    })
                });
                if hit {
                    found.push((*item_a, *item_b));
                }
            }
        }
        found
    }
}
