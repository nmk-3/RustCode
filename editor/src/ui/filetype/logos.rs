//! 利用者が選んだファイル/言語アイコンの透過 PNG アトラス。
//! 画面ごとではなく egui の Context に 1 枚だけ所有させる。
//! 素材とライセンスは assets/language-icons/NOTICE.txt を参照。
use eframe::egui::{self, Color32, Painter, Rect, TextureHandle, TextureId, pos2, vec2};

use eframe::egui::util::id_type_map::{IdTypeMap, RawKey};

use super::{canvas, Kind};

const PNG: &[u8] = include_bytes!("../../../assets/language-icons/logos.png");
const TILE: usize = 36;
const COLS: usize = 6;
const ROWS: usize = 5;
const SIZE: [usize; 2] = [TILE * COLS, TILE * ROWS];

/// Atlas の行優先の番号。TOML と金色の絵には明るい背景用の濃い版がある。
fn tile(kind: Kind, bg: Color32) -> Option<usize> {
    Some(match kind {
        Kind::Rust => 0,
        Kind::Python => 1,
        Kind::JavaScript => if canvas::luminance(bg) > 0.45 { 26 } else { 2 },
        Kind::TypeScript => 3,
        Kind::Jsx | Kind::Tsx => 4,
        Kind::Html => 5,
        Kind::Css => 6,
        Kind::C => 7,
        Kind::Cpp => 8,
        Kind::CSharp => 9,
        Kind::Java => 10,
        Kind::Kotlin => 11,
        Kind::Go => 12,
        Kind::Ruby => 13,
        Kind::Php => 14,
        Kind::Swift => 15,
        Kind::PowerShell => 16,
        Kind::Markdown => 17,
        Kind::Json => 18,
        Kind::Toml => if canvas::luminance(bg) > 0.45 { 25 } else { 19 },
        Kind::Yaml => 20,
        Kind::Shell => 21,
        Kind::Sql => if canvas::luminance(bg) > 0.45 { 27 } else { 22 },
        Kind::Dockerfile => 23,
        Kind::Makefile => 24,
        Kind::GitIgnore => 28,
        _ => return None,
    })
}

fn uv(index: usize) -> Rect {
    let x = (index % COLS) * TILE;
    let y = (index / COLS) * TILE;
    Rect::from_min_max(
        pos2(x as f32 / SIZE[0] as f32, y as f32 / SIZE[1] as f32),
        pos2((x + TILE) as f32 / SIZE[0] as f32, (y + TILE) as f32 / SIZE[1] as f32),
    )
}

/// 未訪問(None)と読み込み失敗(Some(None))を分ける。
/// Context が保持するハンドルから ID だけを取り出し、描画ごとの retain/free をなくす。
fn cached_texture(data: &IdTypeMap, key: egui::Id) -> Option<Option<TextureId>> {
    data.get_temp_raw(RawKey::new::<Option<TextureHandle>>(key))
        .and_then(|raw| raw.downcast_ref::<Option<TextureHandle>>())
        .map(|cached| cached.as_ref().map(TextureHandle::id))
}

fn texture(ctx: &egui::Context) -> Option<TextureId> {
    let key = egui::Id::unique("rustcode-language-logo-atlas-v1");
    if let Some(cached) = ctx.data(|data| cached_texture(data, key)) {
        return cached;
    }
    // 内蔵 PNG を初回使用時に Context のデータロック外で展開する。
    // 失敗も記録し、以後は従来の描画に戻す。
    let mut loaded = eframe::icon_data::from_png_bytes(PNG).ok().and_then(|png| {
        if [png.width as usize, png.height as usize] != SIZE {
            return None;
        }
        let image = egui::ColorImage::from_rgba_unmultiplied(SIZE, &png.rgba);
        Some(ctx.load_texture("rustcode-language-logos", image, egui::TextureOptions::LINEAR))
    });
    ctx.data_mut(|data| {
        // 同じ Context の別の描画が先に所有者を登録した場合は置き換えない。
        // 先に描かれた ID の寿命を守り、使わなかったハンドルはロック外で捨てる。
        if let Some(cached) = cached_texture(data, key) {
            return cached;
        }
        let id = loaded.as_ref().map(TextureHandle::id);
        data.insert_temp(key, loaded.take());
        id
    })
}

/// 選んだ種類だけ PNG を描画する。対象外や読み込み失敗は従来の描画に任せる。
pub(super) fn paint(painter: &Painter, rect: Rect, kind: Kind, bg: Color32) -> bool {
    let Some(index) = tile(kind, bg) else { return false };
    if !painter.is_visible() || !painter.clip_rect().intersects(rect) {
        return true;
    }
    let Some(id) = texture(painter.ctx()) else { return false };
    let size = rect.width().min(rect.height());
    let square = Rect::from_center_size(rect.center(), vec2(size, size));
    painter.image(id, square, uv(index), Color32::WHITE);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atlas_tiles_are_transparent_and_have_the_expected_mapping() {
        let icon = eframe::icon_data::from_png_bytes(PNG).unwrap();
        assert_eq!([icon.width as usize, icon.height as usize], SIZE);
        for index in 0..29 {
            let x = (index % COLS) * TILE;
            let y = (index / COLS) * TILE;
            let alpha = |px, py| icon.rgba[((y + py) * SIZE[0] + x + px) * 4 + 3];
            // 透明な余白を挟み、拡大縮小しても隣のロゴをサンプリングしない。
            assert!((0..TILE).all(|i| alpha(i, 0) == 0 && alpha(i, TILE - 1) == 0 && alpha(0, i) == 0 && alpha(TILE - 1, i) == 0));
            assert!((1..TILE - 1).any(|py| (1..TILE - 1).any(|px| alpha(px, py) > 0)), "empty tile {index}");
        }
        assert_eq!(tile(Kind::Toml, Color32::BLACK), Some(19));
        assert_eq!(tile(Kind::Toml, Color32::WHITE), Some(25));
        assert_eq!(tile(Kind::JavaScript, Color32::WHITE), Some(26));
        assert_eq!(tile(Kind::JavaScript, Color32::BLACK), Some(2));
        assert_eq!(tile(Kind::Sql, Color32::WHITE), Some(27));
        assert_eq!(tile(Kind::Sql, Color32::BLACK), Some(22));
        assert_eq!(tile(Kind::Go, Color32::BLACK), Some(12));
        assert_eq!(tile(Kind::Markdown, Color32::WHITE), Some(17));
        assert_eq!(tile(Kind::GitIgnore, Color32::BLACK), Some(28));
        assert_eq!(tile(Kind::GitIgnore, Color32::WHITE), Some(28));
        assert_eq!(tile(Kind::Jsx, Color32::WHITE), tile(Kind::Tsx, Color32::WHITE));
        assert!(tile(Kind::Rhai, Color32::WHITE).is_none());
        assert!(tile(Kind::Other, Color32::WHITE).is_none());
        assert_eq!(Kind::ALL.iter().filter(|&&kind| tile(kind, Color32::BLACK).is_some()).count(), 27);
    }

    #[test]
    fn lighter_background_gold_preserves_alpha_and_improves_actual_png_contrast() {
        let icon = eframe::icon_data::from_png_bytes(PNG).unwrap();
        let pixel = |index: usize, x: usize, y: usize| {
            let at = (((index / COLS) * TILE + y) * SIZE[0] + (index % COLS) * TILE + x) * 4;
            &icon.rgba[at..at + 4]
        };
        let bg = canvas::background(false);
        for (original, darker) in [(2, 26), (22, 27)] {
            let mut opaque = 0;
            for y in 0..TILE {
                for x in 0..TILE {
                    let p = pixel(original, x, y);
                    let q = pixel(darker, x, y);
                    assert_eq!(p[3], q[3], "alpha must be preserved");
                    if p[3] == 255 {
                        opaque += 1;
                        let before = Color32::from_rgb(p[0], p[1], p[2]);
                        let after = Color32::from_rgb(q[0], q[1], q[2]);
                        assert!(canvas::contrast(after, bg) > canvas::contrast(before, bg));
                        assert!(canvas::contrast(after, bg) >= canvas::MIN_CONTRAST);
                        assert!(0.50 / (canvas::luminance(after) + 0.05) >= canvas::MIN_FILL_CONTRAST);
                    }
                }
            }
            assert!(opaque > 0);
        }
    }

    #[test]
    fn atlas_is_loaded_once_per_context_and_only_for_supported_icons() {
        let ctx = egui::Context::default();
        let mut id = None;
        for frame in 0..3 {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                let rect = Rect::from_min_size(ui.min_rect().min, vec2(16.0, 16.0));
                assert!(!paint(ui.painter(), rect, Kind::Rhai, Color32::BLACK));
                if id.is_none() {
                    let key = egui::Id::unique("rustcode-language-logo-atlas-v1");
                    assert!(ctx.data(|data| cached_texture(data, key)).is_none());
                }
                assert!(paint(ui.painter(), rect, Kind::Rust, Color32::BLACK));
                let current = texture(&ctx).unwrap();
                assert!(paint(ui.painter(), rect, Kind::Python, Color32::BLACK));
                assert_eq!(texture(&ctx).unwrap(), current);
                if let Some(previous) = id { assert_eq!(current, previous); }
                id = Some(current);
            });
            assert!(output.textures_delta.free.iter().all(|&free| Some(free) != id));
            assert_eq!(output.textures_delta.set.iter().filter(|(texture, _)| Some(*texture) == id.as_ref()).count(), usize::from(frame == 0));
            output.textures_delta.clear();
        }
    }
}
