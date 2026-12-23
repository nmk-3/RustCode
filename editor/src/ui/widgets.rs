//! 画面の部品で共通に使う小さな描画。ホバーや選択の移り変わりはここで一括して 150ms でなめらかにする。
use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Id, Rect, Response, Sense, Shape, Stroke, StrokeKind,
    Vec2, emath::easing, pos2, vec2,
};

use super::icons::{self, Icon};
use crate::theme::{self, Layer, Scale, Theme, tokens};

/// `on` に応じて 0〜1 へ動く値。動いている間だけ再描画を求める。
pub(crate) fn ease(ctx: &egui::Context, id: Id, on: bool) -> f32 {
    ctx.animate_bool_with_time_and_easing(id, on, tokens::MOTION, easing::cubic_out)
}

/// 1 行に収まるように、はみ出す分を「…」で省いた文字(長いファイル名や日本語の名前用)。
pub(crate) fn fit(
    painter: &egui::Painter,
    text: &str,
    font: FontId,
    color: Color32,
    max_width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(max_width.max(1.0));
    painter.layout_job(job)
}

/// 任意の値(幅や位置)を目標へなめらかに近づける。
pub(crate) fn glide(ctx: &egui::Context, id: Id, target: f32) -> f32 {
    ctx.animate_value_with_time(id, target, tokens::MOTION)
}

/// 初めて描くときに 0 から 1 へ動く値(登場の動き)。2 回目以降は 1。
pub(crate) fn enter(ctx: &egui::Context, id: Id) -> f32 {
    let seen = id.with("entered");
    if ctx.data(|d| d.get_temp::<bool>(seen)).is_none() {
        ctx.data_mut(|d| d.insert_temp(seen, true));
        glide(ctx, id, 0.0);
    }
    glide(ctx, id, 1.0)
}

/// `a` から `b` へ `t` の割合で混ぜる(0〜1)。
pub(crate) fn blend(a: Color32, b: Color32, t: f32) -> Color32 {
    theme::mix(a, b, t)
}

/// キーボードで選んでいる部品の輪。
pub(crate) fn focus_ring(painter: &egui::Painter, theme: &Theme, rect: Rect, radius: f32) {
    painter.rect_stroke(rect.expand(2.0), radius + 2.0, theme.focus_ring(), StrokeKind::Outside);
}

/// アイコンだけのボタン。ホバーで背景がなめらかに付く。
pub(crate) fn icon_button(ui: &mut egui::Ui, theme: &Theme, icon: Icon, tip_text: &str) -> Response {
    sized_icon_button(ui, theme, icon, tip_text, vec2(26.0, 24.0), false)
}

/// `active` のときは押された状態で描く(表示の切り替えボタンなど)。
pub(crate) fn sized_icon_button(
    ui: &mut egui::Ui,
    theme: &Theme,
    icon: Icon,
    tip_text: &str,
    size: Vec2,
    active: bool,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let enabled = ui.is_enabled();
    let hover = ease(ui.ctx(), response.id.with("hover"), enabled && response.hovered());
    let pressed = enabled && response.is_pointer_button_down_on();
    let button = rect.shrink2(vec2(1.0, 1.0));
    if active {
        ui.painter().rect_filled(button, tokens::radius::SM, theme.accent_soft(theme.hover, 0.12));
    }
    if hover > 0.0 {
        let fill = if pressed { theme.raised(theme.hover, 0.16) } else { theme.raised(theme.hover, 0.08) };
        ui.painter().rect_filled(button, tokens::radius::SM, fill.gamma_multiply(hover));
    }
    let idle = theme::mix(theme.text, theme.text_dim, 0.55);
    let color = if !enabled {
        theme.text_dim.gamma_multiply(0.5)
    } else if active {
        theme.accent_text(theme.hover)
    } else {
        blend(idle, theme.text, hover)
    };
    icons::paint(ui.painter(), icon, rect.center(), color, 1.0);
    if response.has_focus() {
        focus_ring(ui.painter(), theme, button, tokens::radius::SM);
    }
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    if tip_text.is_empty() { response } else { tip(response, theme, tip_text) }
}

/// 末尾の「(Ctrl+B)」を、名前とキーに分ける。キーに見えない括弧は名前の一部のまま。
pub(crate) fn split_tip(text: &str) -> (&str, &str) {
    if let Some(open) = text.rfind(" (")
        && let Some(inner) = text[open + 2..].strip_suffix(')')
    {
        let looks_like_keys = !inner.is_empty()
            && inner.len() <= 24
            && inner.split('+').all(|k| {
                let k = k.trim();
                !k.is_empty()
                    && (k.chars().count() == 1
                        || matches!(
                            k,
                            "Ctrl" | "Cmd" | "Control" | "Shift" | "Alt" | "Option" | "Tab" | "Enter" | "Esc" | "Space" | "Delete" | "Home" | "End"
                        )
                        || (k.starts_with('F') && k[1..].chars().all(|c| c.is_ascii_digit()) && k.len() > 1))
            })
            && (inner.contains('+') || inner.starts_with('F') || inner.chars().count() == 1);
        if looks_like_keys {
            return (&text[..open], inner);
        }
    }
    (text, "")
}

/// 名前とショートカットのキーを並べたツールチップを付ける。
pub(crate) fn tip(response: Response, theme: &Theme, text: &str) -> Response {
    let (title, keys) = split_tip(text);
    response.on_hover_ui(|ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            ui.label(egui::RichText::new(title).size(tokens::text_size::SMALL));
            if !keys.is_empty() {
                let width = keycaps_width(ui.painter(), keys);
                let (rect, _) = ui.allocate_exact_size(vec2(width, 18.0), Sense::hover());
                keycaps(ui.painter(), theme, rect.right_center(), keys);
            }
        });
    })
}

/// ダイアログなどのボタンの種類。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Variant {
    /// アクセント色の塗り。
    Primary,
    /// 枠付き。
    Secondary,
    /// 枠なし。ホバーで背景が付く。
    Ghost,
    /// 取り消せない操作。
    Danger,
}

/// ダイアログなどのボタン。`primary` はアクセント色で塗る。
pub(crate) fn button(ui: &mut egui::Ui, theme: &Theme, text: &str, primary: bool) -> Response {
    button_variant(ui, theme, text, if primary { Variant::Primary } else { Variant::Secondary })
}

/// ボタンの塗り・枠・文字の色。`hover` は 0〜1 の進み具合。
pub(crate) fn button_palette(theme: &Theme, variant: Variant, hover: f32, pressed: bool) -> (Color32, Stroke, Color32) {
    let danger = theme.error;
    let (fill, stroke) = match variant {
        Variant::Primary => {
            let rest = theme.button_bg;
            let top = if pressed { theme.accent_pressed() } else { theme.accent_hover() };
            (blend(rest, top, hover), Stroke::NONE)
        }
        Variant::Secondary => {
            let rest = theme.raised(theme.widget_bg, 0.05);
            let top = theme.raised(rest, if pressed { 0.16 } else { 0.09 });
            (blend(rest, top, hover), Stroke::new(1.0, blend(theme.widget_border, theme.border_strong(), hover)))
        }
        Variant::Ghost => (theme.raised(theme.hover, 0.06).gamma_multiply(hover), Stroke::NONE),
        Variant::Danger => {
            let rest = blend(theme.widget_bg, danger, 0.14);
            (blend(rest, danger, hover * 0.25), Stroke::new(1.0, danger.gamma_multiply(0.6)))
        }
    };
    let text = match variant {
        Variant::Primary => theme.button_fg,
        Variant::Danger => blend(theme.text, danger, 0.5),
        Variant::Secondary | Variant::Ghost => theme.text,
    };
    // どの状態でも、文字は塗りの上で読めるようにする。
    // 半透明の塗り(枠なしや、テーマの指定)は、下の地に重ねた色で調べる(そのままだと実際と違う色とみなされる)。
    let under = if variant == Variant::Ghost { theme.editor_bg } else { theme.popup_bg };
    let seen = under.blend(fill);
    (fill, stroke, theme::ensure_contrast(text, seen, 4.5))
}

pub(crate) fn button_variant(ui: &mut egui::Ui, theme: &Theme, text: &str, variant: Variant) -> Response {
    button_variant_impl(ui, theme, text, variant, false)
}

pub(crate) fn compact_button_variant(ui: &mut egui::Ui, theme: &Theme, text: &str, variant: Variant) -> Response {
    button_variant_impl(ui, theme, text, variant, true)
}

fn button_variant_impl(ui: &mut egui::Ui, theme: &Theme, text: &str, variant: Variant, compact: bool) -> Response {
    // 選択中の言語の文字幅だけを測る。通常の英語ボタンの余白は維持し、
    // 長い翻訳は親の幅に応じて折り返す。追加の言語別キャッシュは持たない。
    let (padding, min_width, min_height) = if compact { (16.0, 60.0, 24.0) } else { (28.0, 80.0, 28.0) };
    let available = ui.max_rect().width().max(1.0);
    let mut job = egui::text::LayoutJob::simple(
        text.to_owned(), Scale::Body.font(ui.ctx()), theme.text, (available - padding).max(1.0),
    );
    // 長大な外部パックの文字列でもダイアログ全体を押し出さない。
    job.wrap.max_rows = 2;
    let galley = ui.painter().layout_job(job);
    let elided = galley.elided;
    let size = vec2((galley.size().x + padding).max(min_width).min(available), (galley.size().y + 4.0).max(min_height));
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), text));
    let hover = ease(ui.ctx(), response.id.with("hover"), response.hovered());
    let pressed = response.is_pointer_button_down_on();
    let (fill, stroke, text_color) = button_palette(theme, variant, hover, pressed);
    ui.painter().rect(rect, tokens::radius::SM, fill, stroke, StrokeKind::Inside);
    if response.has_focus() {
        focus_ring(ui.painter(), theme, rect, tokens::radius::SM);
    }
    ui.painter().galley_with_override_text_color(rect.center() - galley.size() / 2.0, galley, text_color);
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    if elided { response.on_hover_text(text) } else { response }
}

/// オン/オフの切り替えスイッチ。
pub(crate) fn toggle(ui: &mut egui::Ui, theme: &Theme, on: &mut bool, label: &str) -> Response {
    let (rect, mut response) = ui.allocate_exact_size(vec2(36.0, 20.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), *on, label));
    let t = ease(ui.ctx(), response.id, *on);
    let hover = ease(ui.ctx(), response.id.with("hover"), response.hovered());
    let off = theme.raised(theme.widget_bg, 0.1);
    let mut track = blend(off, theme.accent, t);
    track = blend(track, if *on { theme.accent_hover() } else { theme.raised(off, 0.08) }, hover);
    ui.painter().rect_filled(rect, 10.0, track);
    if !*on {
        ui.painter().rect_stroke(rect, 10.0, Stroke::new(1.0, theme.widget_border), StrokeKind::Inside);
    }
    if !ui.is_enabled() {
        ui.painter().rect_filled(rect, 10.0, theme.editor_bg.gamma_multiply(0.5));
    }
    let radius = 7.0 + hover * 0.5;
    let knob = pos2(egui::lerp(rect.left() + 10.0..=rect.right() - 10.0, t), rect.center().y);
    let color = blend(theme::mix(theme.text, theme.text_dim, 0.4), theme.button_fg, t);
    ui.painter().circle_filled(knob + vec2(0.0, 0.5), radius + 1.0, Color32::from_black_alpha(if theme.dark { 60 } else { 28 }));
    ui.painter().circle_filled(knob, radius, color);
    if response.has_focus() {
        focus_ring(ui.painter(), theme, rect, 10.0);
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// 横に並んだ選択肢から 1 つ選ぶ(セグメント コントロール)。押した番号を返す。
pub(crate) fn segmented(
    ui: &mut egui::Ui,
    theme: &Theme,
    id: impl std::hash::Hash + std::fmt::Debug,
    labels: &[String],
    selected: usize,
) -> Option<usize> {
    let id = ui.make_persistent_id(id);
    let font = FontId::proportional(tokens::text_size::SMALL + 0.5);
    let widths: Vec<f32> = labels
        .iter()
        .map(|l| (ui.painter().layout_no_wrap(l.clone(), font.clone(), theme.text).size().x + 24.0).max(40.0))
        .collect();
    let total: f32 = widths.iter().sum::<f32>() + 6.0;
    let (rect, _) = ui.allocate_exact_size(vec2(total, 28.0), Sense::hover());
    let track = theme.layer(Layer::Raised);
    ui.painter().rect(
        rect,
        tokens::radius::SM + 2.0,
        theme.raised(track, 0.02),
        Stroke::new(1.0, theme.border_soft()),
        StrokeKind::Inside,
    );
    let mut x = rect.left() + 3.0;
    let mut rects = Vec::new();
    for width in &widths {
        rects.push(Rect::from_min_size(pos2(x, rect.top() + 3.0), vec2(*width, 22.0)));
        x += width;
    }
    let mut chosen = None;
    // 選択中の枠は、前の位置から滑って動く。
    if let Some(target) = rects.get(selected) {
        let left = glide(ui.ctx(), id.with("left"), target.left());
        let right = glide(ui.ctx(), id.with("right"), target.right());
        let pill = Rect::from_min_max(pos2(left, target.top()), pos2(right, target.bottom()));
        ui.painter().rect(
            pill,
            tokens::radius::SM,
            theme.raised(theme.popup_bg, 0.04),
            Stroke::new(1.0, theme.border_strong()),
            StrokeKind::Inside,
        );
    }
    for (index, (item, label)) in rects.iter().zip(labels).enumerate() {
        let response = ui.interact(*item, id.with(("segment", index)), Sense::click());
        let active = index == selected;
        response.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, ui.is_enabled(), active, label));
        if response.has_focus() {
            focus_ring(ui.painter(), theme, item.shrink(1.0), tokens::radius::SM);
        }
        let hover = ease(ui.ctx(), id.with(("hover", index)), response.hovered() && !active);
        let color = blend(if active { theme.text } else { theme.text_dim }, theme.text, hover);
        ui.painter().text(item.center(), Align2::CENTER_CENTER, label, font.clone(), color);
        if response.on_hover_cursor(CursorIcon::PointingHand).clicked() && !active {
            chosen = Some(index);
        }
    }
    chosen
}

/// ショートカットのキーの並びの幅。
pub(crate) fn keycaps_width(painter: &egui::Painter, shortcut: &str) -> f32 {
    let mut width = 0.0;
    for key in shortcut.split('+').filter(|k| !k.is_empty()) {
        let galley = painter.layout_no_wrap(key.to_owned(), FontId::proportional(11.0), Color32::WHITE);
        width += (galley.size().x + 10.0).max(18.0) + 3.0;
    }
    (width - 3.0).max(0.0)
}

/// ショートカットのキーを小さな枠で描く。右端を `right` に合わせ、描いた幅を返す。
pub(crate) fn keycaps(painter: &egui::Painter, theme: &Theme, right: egui::Pos2, shortcut: &str) -> f32 {
    if shortcut.is_empty() {
        return 0.0;
    }
    let mut x = right.x;
    for key in shortcut.split('+').rev() {
        // "Ctrl++" のような空の区切りは読み飛ばす。
        if key.is_empty() {
            continue;
        }
        let fill = theme.raised(theme.popup_bg, 0.05);
        let ink = theme::ensure_contrast(theme.text_dim, fill, 4.5);
        let galley = painter.layout_no_wrap(key.to_owned(), FontId::proportional(11.0), ink);
        let width = (galley.size().x + 10.0).max(18.0);
        let rect = Rect::from_min_max(pos2(x - width, right.y - 9.0), pos2(x, right.y + 9.0));
        painter.rect(
            rect,
            tokens::radius::XS + 1.0,
            fill,
            Stroke::new(1.0, theme.raised(theme.popup_bg, 0.14)),
            StrokeKind::Inside,
        );
        // キーの下の縁(立体感)。
        painter.hline(
            rect.shrink2(vec2(3.0, 0.0)).x_range(),
            rect.bottom() - 1.5,
            Stroke::new(1.0, theme.raised(theme.popup_bg, 0.08)),
        );
        painter.galley(rect.center() - galley.size() / 2.0, galley, ink);
        x -= width + 3.0;
    }
    right.x - x
}

/// 丸い件数の表示。`center` を中心に描く。
pub(crate) fn badge(painter: &egui::Painter, center: egui::Pos2, count: usize, fill: Color32, text: Color32) {
    let label = if count > 99 { "99+".to_owned() } else { count.to_string() };
    let width = (label.len() as f32 * 6.0 + 8.0).max(16.0);
    let rect = Rect::from_center_size(center, vec2(width, 16.0));
    painter.rect_filled(rect, 8.0, fill);
    painter.text(center, Align2::CENTER_CENTER, label, FontId::proportional(10.0), text);
}

/// ツールバーやステータスバーの、押せる区画。中身は `paint` で描く。
/// ホバーすると、上下に余白のある角丸の背景がなめらかに現れる。
pub(crate) fn segment(
    ui: &mut egui::Ui,
    id: Id,
    width: f32,
    hover: Color32,
    foreground: Color32,
    paint: impl FnOnce(&egui::Painter, Rect),
) -> Response {
    let height = ui.available_height();
    let (_, rect) = ui.allocate_space(vec2(width, height));
    let response = ui.interact(rect, id, Sense::click());
    let t = ease(ui.ctx(), id.with("hover"), response.hovered());
    if t > 0.0 {
        ui.painter().rect_filled(rect.shrink2(vec2(1.0, 3.0)), tokens::radius::SM, hover.gamma_multiply(t));
    }
    paint(ui.painter(), rect);
    if response.has_focus() {
        ui.painter().rect_stroke(rect.shrink(2.0), tokens::radius::SM, Stroke::new(1.5, foreground), StrokeKind::Inside);
    }
    response
}

/// 見出しの下の区切り線。
pub(crate) fn divider(ui: &mut egui::Ui, theme: &Theme) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, theme.border_soft());
}

/// 折りたためる区画の見出し。件数(任意)を右に出し、押すと `open` を切り替える。
pub(crate) fn section_header(
    ui: &mut egui::Ui,
    theme: &Theme,
    id: impl std::hash::Hash + std::fmt::Debug,
    title: &str,
    count: Option<usize>,
    open: &mut bool,
) -> Response {
    let id = ui.make_persistent_id(id);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::click());
    if response.clicked() {
        *open = !*open;
    }
    let hover = ease(ui.ctx(), id.with("hover"), response.hovered());
    let t = ease(ui.ctx(), id.with("open"), *open);
    let painter = ui.painter();
    painter.rect_filled(rect, 0.0, theme.hover.gamma_multiply(hover * 0.8));
    // 開閉の矢印。閉じているときは右向き、開くと下向きへ回る。
    let center = pos2(rect.left() + 14.0, rect.center().y);
    let angle = (1.0 - t) * -std::f32::consts::FRAC_PI_2;
    let rotate = |x: f32, y: f32| {
        let (s, c) = angle.sin_cos();
        center + vec2(x * c - y * s, x * s + y * c)
    };
    let color = blend(theme.text_dim, theme.text, hover);
    painter.add(Shape::line(vec![rotate(-3.5, -2.0), rotate(0.0, 2.0), rotate(3.5, -2.0)], Stroke::new(1.4, color)));
    let font = theme::semibold(ui.ctx(), tokens::text_size::SMALL);
    // 長い名前は「…」で省く(件数の丸い表示の分は残す)。
    let pill = count.map(|count| {
        let label = count.to_string();
        let width = (label.len() as f32 * 6.0 + 10.0).max(18.0);
        (label, width)
    });
    let room = rect.width() - 26.0 - 8.0 - pill.as_ref().map_or(0.0, |(_, width)| width + 16.0);
    let galley = fit(painter, title, font, theme.side_bar_heading, room);
    let text_pos = pos2(rect.left() + 26.0, rect.center().y - galley.size().y / 2.0);
    let text_width = galley.size().x;
    painter.galley(text_pos, galley, theme.side_bar_heading);
    if let Some((label, width)) = pill {
        let center = pos2(text_pos.x + text_width + 5.0 + tokens::space::XS + width / 2.0, rect.center().y);
        let pill = Rect::from_center_size(center, vec2(width, 15.0));
        painter.rect_filled(pill, 7.5, theme.accent_soft(theme.hover, 0.2));
        painter.text(
            pill.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(tokens::text_size::CAPTION - 0.5),
            theme.text,
        );
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_are_split_from_tooltip_titles() {
        assert_eq!(split_tip("Toggle Sidebar (Ctrl+B)"), ("Toggle Sidebar", "Ctrl+B"));
        assert_eq!(split_tip("Run This File (F5)"), ("Run This File", "F5"));
        assert_eq!(split_tip("Split Editor (Ctrl+\\)"), ("Split Editor", "Ctrl+\\"));
        // キーではない括弧は名前のまま。
        assert_eq!(split_tip("Files (multiple)"), ("Files (multiple)", ""));
        assert_eq!(split_tip("Close"), ("Close", ""));
    }

}

#[cfg(test)]
mod ghost_tests {
    use super::*;

    /// 枠なしのボタンは、静止時もホバーの途中も、下の地の上で読める。
    #[test]
    fn ghost_button_text_is_readable_on_the_editor_background() {
        for theme in Theme::builtin() {
            for hover in [0.0, 0.25, 0.5, 0.75, 1.0] {
                let (fill, _, text) = button_palette(&theme, Variant::Ghost, hover, false);
                let ratio = theme::contrast(text, theme.editor_bg.blend(fill));
                assert!(ratio >= 4.5, "{}: {ratio:.2} at hover {hover}", theme.name);
            }
        }
    }

    /// テーマが半透明の塗りを指定しても、重ねて見える色の上で読める。
    #[test]
    fn translucent_primary_fill_keeps_the_label_readable() {
        let mut theme = Theme::dark();
        theme.button_bg = Color32::from_rgba_unmultiplied(255, 255, 255, 0x20);
        let (fill, _, text) = button_palette(&theme, Variant::Primary, 0.0, false);
        let ratio = theme::contrast(text, theme.popup_bg.blend(fill));
        assert!(ratio >= 4.5, "{ratio:.2}");
    }
}

#[cfg(test)]
mod adaptive_label_tests {
    use super::*;

    #[test]
    fn translated_button_labels_wrap_inside_the_available_row() {
        for compact in [false, true] {
            let ctx = egui::Context::default();
            let theme = Theme::dark();
            theme.apply(&ctx);
            let label = "Änderungen speichern und mit den ausgewählten Einstellungen fortfahren";
            let mut rects = Vec::new();
            let mut output = ctx.run_ui(egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 300.0))),
                ..Default::default()
            }, |ui| {
                ui.allocate_ui_with_layout(vec2(220.0, 28.0), egui::Layout::right_to_left(egui::Align::Center).with_main_wrap(true), |ui| {
                    ui.set_width(220.0);
                    for text in ["Abbrechen", label] {
                        rects.push(button_variant_impl(ui, &theme, text, Variant::Secondary, compact).rect);
                    }
                });
            });
            output.textures_delta.clear();
            assert_eq!(rects.len(), 2);
            assert!(rects.iter().all(|r| r.width() <= 220.0 + 1.0));
            assert!(!rects[0].intersects(rects[1]), "{rects:?}");
            assert!(rects[1].height() > 28.0, "{rects:?}");
        }
    }
}