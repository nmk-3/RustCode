//! 端末の色番号を画面の色に変換する。
use eframe::egui::Color32;

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// VS Code のターミナルに近い 16 色。
const DARK: [Color32; 16] = [
    rgb(0x000000), rgb(0xcd3131), rgb(0x0dbc79), rgb(0xe5e510),
    rgb(0x2472c8), rgb(0xbc3fbc), rgb(0x11a8cd), rgb(0xe5e5e5),
    rgb(0x666666), rgb(0xf14c4c), rgb(0x23d18b), rgb(0xf5f543),
    rgb(0x3b8eea), rgb(0xd670d6), rgb(0x29b8db), rgb(0xffffff),
];

/// 明るい背景でも読める 16 色。
const LIGHT: [Color32; 16] = [
    rgb(0x000000), rgb(0xcd3131), rgb(0x00803c), rgb(0x7a5c00),
    rgb(0x0451a5), rgb(0xbc05bc), rgb(0x0374a0), rgb(0x555555),
    rgb(0x666666), rgb(0xcd3131), rgb(0x0f8a4c), rgb(0x8a6d00),
    rgb(0x0451a5), rgb(0xbc05bc), rgb(0x0374a0), rgb(0x767676),
];

pub fn indexed(index: u8, dark: bool) -> Color32 {
    match index {
        0..16 => (if dark { DARK } else { LIGHT })[usize::from(index)],
        16..232 => {
            let level = |v: u8| if v == 0 { 0 } else { 55 + 40 * v };
            let i = index - 16;
            Color32::from_rgb(level(i / 36), level(i / 6 % 6), level(i % 6))
        }
        _ => Color32::from_gray(8 + 10 * (index - 232)),
    }
}

/// 太字のときは、基本の 8 色を明るい色にする。
pub fn resolve(color: vt100::Color, bold: bool, default: Color32, dark: bool) -> Color32 {
    match color {
        vt100::Color::Default => default,
        vt100::Color::Idx(i) => indexed(if bold && i < 8 { i + 8 } else { i }, dark),
        vt100::Color::Rgb(r, g, b) => Color32::from_rgb(r, g, b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_cube_and_gray_ramp() {
        assert_eq!(indexed(16, true), Color32::from_rgb(0, 0, 0));
        assert_eq!(indexed(196, true), Color32::from_rgb(255, 0, 0));
        assert_eq!(indexed(231, true), Color32::from_rgb(255, 255, 255));
        assert_eq!(indexed(232, true), Color32::from_gray(8));
        assert_eq!(indexed(255, true), Color32::from_gray(238));
        assert_eq!(resolve(vt100::Color::Idx(1), true, Color32::WHITE, true), indexed(9, true));
        assert_eq!(resolve(vt100::Color::Rgb(1, 2, 3), false, Color32::WHITE, true), Color32::from_rgb(1, 2, 3));
    }
}
