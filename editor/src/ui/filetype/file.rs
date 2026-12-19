//! 言語ではないファイルの絵(画像・書庫・設定・ロックなど)。
use std::f32::consts::PI;

use eframe::egui::Color32;

use super::canvas::{Canvas, ink_for};
use super::kind::Kind;

/// ファイルの絵を描く。描いたら true。
pub(super) fn paint(cv: &Canvas, kind: Kind) -> bool {
    let c = if kind.filled() { cv.fill(kind.brand()) } else { cv.tone(kind.brand()) };
    match kind {
        Kind::Lock => lock(cv, c),
        Kind::GitIgnore => git(cv, c),
        Kind::License => license(cv, c),
        Kind::Readme => book(cv, c),
        Kind::Image => image(cv, c),
        Kind::Archive => archive(cv, c),
        Kind::Font => font(cv, c),
        Kind::Audio => note(cv, c),
        Kind::Video => video(cv, c),
        Kind::Binary => binary(cv, c),
        Kind::Text => page(cv, c, Page::Lines),
        Kind::Log => page(cv, c, Page::Log),
        Kind::Csv => table(cv, c),
        Kind::Pdf => pdf(cv, c),
        Kind::Diff => diff(cv, c),
        Kind::Config => sliders(cv, c),
        Kind::Env => key(cv, c),
        Kind::Auto => sparkle(cv, c),
        Kind::Other => page(cv, c, Page::Blank),
        _ => return false,
    }
    true
}

pub(super) enum Page {
    Blank,
    Lines,
    Log,
}

/// 折り目のある紙。
pub(super) fn page(cv: &Canvas, c: Color32, kind: Page) {
    cv.closed(&[(-0.66, -0.92), (0.18, -0.92), (0.66, -0.44), (0.66, 0.92), (-0.66, 0.92)], 0.13, c);
    cv.line(&[(0.18, -0.92), (0.18, -0.44), (0.66, -0.44)], 0.13, c);
    match kind {
        Page::Blank => {}
        Page::Lines => {
            for (y, end) in [(-0.02, 0.34), (0.3, 0.34), (0.62, 0.0)] {
                cv.line(&[(-0.34, y), (end, y)], 0.12, c);
            }
        }
        Page::Log => {
            for y in [-0.02, 0.3, 0.62] {
                cv.circle(-0.34, y, 0.07, c);
                cv.line(&[(-0.14, y), (0.36, y)], 0.1, c);
            }
        }
    }
}

/// 南京錠(ロックファイル)。
fn lock(cv: &Canvas, c: Color32) {
    let shackle = cv.tone(0x9aa5b1);
    cv.line(&[(-0.38, 0.05), (-0.38, -0.25)], 0.17, shackle);
    cv.arc(0.0, -0.25, 0.38, PI, PI * 2.0, 0.17, shackle);
    cv.line(&[(0.38, -0.25), (0.38, 0.05)], 0.17, shackle);
    cv.rect(-0.7, -0.04, 0.7, 0.92, 0.16, c);
    let ink = ink_for(c);
    cv.circle(0.0, 0.34, 0.12, ink);
    cv.line(&[(0.0, 0.36), (0.0, 0.62)], 0.12, ink);
}

/// ひし形の中の枝分かれ(Git の設定)。
fn git(cv: &Canvas, c: Color32) {
    cv.poly(&[(0.0, -0.96), (0.96, 0.0), (0.0, 0.96), (-0.96, 0.0)], c);
    let ink = ink_for(c);
    cv.line(&[(-0.12, -0.42), (-0.12, 0.42)], 0.12, ink);
    cv.line(&[(-0.12, 0.1), (0.3, -0.12)], 0.12, ink);
    for (x, y) in [(-0.12, -0.42), (-0.12, 0.42), (0.3, -0.12)] {
        cv.circle(x, y, 0.15, ink);
    }
}

/// 印章とリボン(ライセンス)。
fn license(cv: &Canvas, c: Color32) {
    let ribbon = cv.fill(0xd9534f);
    cv.poly(&[(-0.42, 0.2), (-0.04, 0.3), (-0.2, 0.94), (-0.5, 0.74), (-0.78, 0.84)], ribbon);
    cv.poly(&[(0.42, 0.2), (0.04, 0.3), (0.2, 0.94), (0.5, 0.74), (0.78, 0.84)], ribbon);
    cv.circle(0.0, -0.2, 0.62, c);
    cv.ring(0.0, -0.2, 0.36, 0.1, ink_for(c));
}

/// 開いた本(README)。
fn book(cv: &Canvas, c: Color32) {
    cv.poly(&[(-0.96, -0.66), (-0.05, -0.46), (-0.05, 0.78), (-0.96, 0.58)], c);
    cv.poly(&[(0.96, -0.66), (0.05, -0.46), (0.05, 0.78), (0.96, 0.58)], c);
    let ink = ink_for(c).gamma_multiply(0.7);
    if !cv.tiny() {
        for y in [-0.12, 0.14, 0.4] {
            cv.line(&[(-0.78, y - 0.06), (-0.26, y + 0.04)], 0.08, ink);
            cv.line(&[(0.78, y - 0.06), (0.26, y + 0.04)], 0.08, ink);
        }
    }
}

/// 山と太陽の写真。
fn image(cv: &Canvas, c: Color32) {
    cv.rect_outline(-0.92, -0.78, 0.92, 0.78, 0.2, 0.13, c);
    cv.circle(0.42, -0.3, 0.16, c);
    cv.poly(&[(-0.7, 0.58), (-0.2, -0.1), (0.3, 0.58)], c);
    cv.poly(&[(0.0, 0.58), (0.4, 0.16), (0.74, 0.58)], c);
}

/// ファスナーのついた書庫。
fn archive(cv: &Canvas, c: Color32) {
    cv.rect(-0.66, -0.92, 0.66, 0.92, 0.16, c);
    let ink = ink_for(c);
    for i in 0..5 {
        let y = -0.76 + i as f32 * 0.22;
        let x = if i % 2 == 0 { -0.2 } else { 0.0 };
        cv.rect(x, y, x + 0.2, y + 0.13, 0.0, ink);
    }
    cv.ring(0.0, 0.55, 0.15, 0.1, ink);
}

/// Aa(フォント)。
fn font(cv: &Canvas, c: Color32) {
    if cv.tiny() {
        cv.line(&[(-0.8, 0.7), (-0.35, -0.7), (0.1, 0.7)], 0.2, c);
        cv.line(&[(-0.62, 0.2), (-0.08, 0.2)], 0.16, c);
        cv.line(&[(0.35, 0.7), (0.35, 0.1)], 0.16, c);
    } else {
        cv.text(-0.3, 0.02, "A", 1.4, c);
        cv.text(0.56, 0.22, "a", 0.95, c);
    }
}

/// 音符。
fn note(cv: &Canvas, c: Color32) {
    cv.circle(-0.46, 0.58, 0.28, c);
    cv.circle(0.42, 0.42, 0.28, c);
    cv.line(&[(-0.22, 0.58), (-0.22, -0.56)], 0.15, c);
    cv.line(&[(0.66, 0.42), (0.66, -0.72)], 0.15, c);
    cv.poly(&[(-0.22, -0.56), (0.66, -0.76), (0.66, -0.42), (-0.22, -0.22)], c);
}

/// 再生ボタンのついたフィルム。
fn video(cv: &Canvas, c: Color32) {
    cv.rect(-0.94, -0.7, 0.94, 0.7, 0.2, c);
    let ink = ink_for(c);
    cv.poly(&[(-0.2, -0.38), (0.44, 0.0), (-0.2, 0.38)], ink);
    if !cv.tiny() {
        for i in 0..4 {
            let x = -0.72 + i as f32 * 0.48;
            cv.rect(x, -0.62, x + 0.16, -0.5, 0.02, ink.gamma_multiply(0.6));
            cv.rect(x, 0.5, x + 0.16, 0.62, 0.02, ink.gamma_multiply(0.6));
        }
    }
}

/// 0 と 1 の並んだチップ(バイナリ)。
fn binary(cv: &Canvas, c: Color32) {
    cv.rect(-0.62, -0.62, 0.62, 0.62, 0.14, c);
    for v in [-0.3, 0.3] {
        cv.line(&[(-0.92, v), (-0.62, v)], 0.11, c);
        cv.line(&[(0.62, v), (0.92, v)], 0.11, c);
    }
    let ink = ink_for(c);
    if cv.tiny() {
        cv.line(&[(-0.2, -0.28), (-0.2, 0.28)], 0.16, ink);
        cv.ring(0.22, 0.0, 0.14, 0.12, ink);
    } else {
        cv.text(0.0, -0.22, "01", 0.52, ink);
        cv.text(0.0, 0.26, "10", 0.52, ink);
    }
}

/// 表(CSV)。
fn table(cv: &Canvas, c: Color32) {
    cv.rect(-0.92, -0.76, 0.92, -0.26, 0.0, c.gamma_multiply(0.45));
    cv.rect_outline(-0.92, -0.76, 0.92, 0.76, 0.14, 0.13, c);
    for y in [-0.26, 0.25] {
        cv.line(&[(-0.92, y), (0.92, y)], 0.1, c);
    }
    for x in [-0.3, 0.3] {
        cv.line(&[(x, -0.76), (x, 0.76)], 0.1, c);
    }
}

/// 赤い紙に PDF。
fn pdf(cv: &Canvas, c: Color32) {
    cv.poly(&[(-0.7, -0.94), (0.24, -0.94), (0.7, -0.48), (0.7, 0.94), (-0.7, 0.94)], c);
    let ink = ink_for(c);
    cv.poly(&[(0.24, -0.94), (0.24, -0.48), (0.7, -0.48)], ink.gamma_multiply(0.5));
    if cv.tiny() {
        cv.line(&[(-0.4, 0.4), (0.4, 0.4)], 0.18, ink);
    } else {
        cv.text(0.0, 0.42, "PDF", 0.5, ink);
    }
}

/// + と −(差分)。
fn diff(cv: &Canvas, c: Color32) {
    let add = cv.tone(0x4caf50);
    let del = cv.tone(0xe5534b);
    cv.rect_outline(-0.9, -0.9, 0.9, 0.9, 0.22, 0.12, c);
    cv.line(&[(0.62, -0.62), (-0.62, 0.62)], 0.07, c);
    cv.line(&[(-0.58, -0.28), (-0.12, -0.28)], 0.14, add);
    cv.line(&[(-0.35, -0.5), (-0.35, -0.06)], 0.14, add);
    cv.line(&[(0.12, 0.32), (0.58, 0.32)], 0.14, del);
}

/// つまみのついたスライダー(設定ファイル)。
fn sliders(cv: &Canvas, c: Color32) {
    for (y, knob) in [(-0.55, 0.32), (0.0, -0.36), (0.55, 0.46)] {
        cv.line(&[(-0.9, y), (0.9, y)], 0.11, c);
        cv.circle(knob, y, 0.22, c);
    }
}

/// 鍵(環境変数)。
fn key(cv: &Canvas, c: Color32) {
    cv.ring(-0.4, -0.38, 0.34, 0.17, c);
    cv.line(&[(-0.16, -0.14), (0.78, 0.8)], 0.17, c);
    cv.line(&[(0.44, 0.46), (0.68, 0.22)], 0.15, c);
    cv.line(&[(0.62, 0.64), (0.84, 0.42)], 0.15, c);
}

/// きらめき(自動判定)。
fn sparkle(cv: &Canvas, c: Color32) {
    cv.poly(&[(0.0, -0.9), (0.26, 0.0), (0.0, 0.9), (-0.26, 0.0)], c);
    cv.poly(&[(-0.9, 0.0), (0.0, -0.26), (0.9, 0.0), (0.0, 0.26)], c);
    cv.circle(0.62, -0.62, 0.12, c);
}
