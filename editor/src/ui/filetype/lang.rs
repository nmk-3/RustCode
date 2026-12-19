//! プログラミング言語の絵。どれも自前の図形で、その言語を連想させる形と色にしている。
use std::f32::consts::{FRAC_PI_2, FRAC_PI_3, FRAC_PI_4, PI, TAU};

use eframe::egui::Color32;

use super::canvas::{Canvas, ink_for, regular};
use super::kind::Kind;

/// 言語の絵を描く。描いたら true。
pub(super) fn paint(cv: &Canvas, kind: Kind) -> bool {
    let c = if kind.filled() { cv.fill(kind.brand()) } else { cv.tone(kind.brand()) };
    match kind {
        Kind::Rust => rust(cv, c),
        Kind::Python => python(cv),
        Kind::JavaScript => letters_badge(cv, c, "JS", false),
        Kind::TypeScript => letters_badge(cv, c, "TS", true),
        Kind::Jsx => atom(cv, c, cv.tone(0xf0db4f)),
        Kind::Tsx => atom(cv, c, cv.tone(0x3178c6)),
        Kind::Json => braces(cv, c),
        Kind::Toml => toml(cv, c),
        Kind::Yaml => yaml(cv, c),
        Kind::Markdown => markdown(cv, c),
        Kind::Html => shield(cv, c, Shield::Tags),
        Kind::Css => shield(cv, c, Shield::Braces),
        Kind::Scss => sass(cv, c),
        Kind::C => hexagon(cv, c, Hex::C),
        Kind::Cpp => hexagon(cv, c, Hex::Cpp),
        Kind::CHeader => hexagon(cv, c, Hex::CHeader),
        Kind::CppHeader => hexagon(cv, c, Hex::CppHeader),
        Kind::CSharp => hexagon(cv, c, Hex::CSharp),
        Kind::Java => java(cv, c),
        Kind::Kotlin => kotlin(cv, c),
        Kind::Go => go(cv, c),
        Kind::Ruby => ruby(cv, c),
        Kind::Php => php(cv, c),
        Kind::Swift => swift(cv, c),
        Kind::Lua => lua(cv, c),
        Kind::Shell => terminal(cv, c, Terminal::Window),
        Kind::PowerShell => terminal(cv, c, Terminal::Slanted),
        Kind::Batch => terminal(cv, c, Terminal::Dos),
        Kind::Sql => database(cv, c),
        Kind::Xml => xml(cv, c),
        Kind::Svg => svg(cv, c),
        Kind::Dockerfile => docker(cv, c),
        Kind::Makefile => makefile(cv, c),
        Kind::CMake => cmake(cv, c),
        Kind::Rhai => rhai(cv, c),
        Kind::Zig => zig(cv, c),
        Kind::Dart => dart(cv, c),
        Kind::R => r_lang(cv, c),
        Kind::Haskell => haskell(cv, c),
        Kind::Elixir => elixir(cv, c),
        Kind::Vue => vue(cv, c),
        Kind::Svelte => svelte(cv, c),
        Kind::Scala => scala(cv, c),
        Kind::Perl => perl(cv, c),
        Kind::Lisp => lisp(cv, c),
        Kind::Asm => chip(cv, c),
        Kind::Tex => tex(cv, c),
        Kind::Erlang => erlang(cv, c),
        Kind::Proto => cube(cv, c),
        Kind::Groovy => star(cv, c),
        _ => return false,
    }
    true
}

/// 歯車(Rust)。刃が 8 つの歯車と、中の R。
fn rust(cv: &Canvas, c: Color32) {
    for i in 0..8 {
        let a = TAU * i as f32 / 8.0;
        let (s, co) = a.sin_cos();
        cv.bar(co * 0.72, s * 0.72, a, 0.22, 0.17, c);
    }
    cv.ring(0.0, 0.0, 0.55, 0.22, c);
    if !cv.tiny() {
        cv.text(0.0, 0.0, "R", 0.9, c);
    } else {
        cv.circle(0.0, 0.0, 0.22, c);
    }
}

/// からみあう 2 つの丸い図形(Python)。
fn python(cv: &Canvas) {
    let blue = cv.fill(0x3776ab);
    let yellow = cv.fill(0xffd43b);
    cv.rect(-0.9, -0.92, 0.22, 0.12, 0.38, blue);
    cv.rect(-0.22, -0.12, 0.9, 0.92, 0.38, yellow);
    // 互いのしっぽ。
    cv.rect(-0.2, -0.45, 0.9, -0.1, 0.17, blue);
    cv.rect(-0.9, 0.1, 0.2, 0.45, 0.17, yellow);
    cv.circle(-0.52, -0.58, 0.11, ink_for(blue));
    cv.circle(0.52, 0.58, 0.11, ink_for(yellow));
}

/// 文字入りの角丸の四角(JavaScript / TypeScript)。TypeScript は左上の角が直角。
fn letters_badge(cv: &Canvas, fill: Color32, letters: &str, square_corner: bool) {
    cv.rect(-0.92, -0.92, 0.92, 0.92, 0.26, fill);
    if square_corner {
        cv.rect(-0.92, -0.92, -0.35, -0.35, 0.0, fill);
    }
    let ink = ink_for(fill);
    if cv.tiny() {
        // 小さいときは文字の代わりに、右下に 2 本の線。
        cv.line(&[(0.05, 0.62), (0.75, 0.62)], 0.2, ink);
        cv.line(&[(0.05, 0.25), (0.75, 0.25)], 0.2, ink);
    } else {
        cv.text(0.22, 0.34, letters, 0.88, ink);
    }
}

/// 原子の絵(JSX / TSX)。
fn atom(cv: &Canvas, orbit: Color32, nucleus: Color32) {
    for i in 0..3 {
        cv.ellipse_ring(0.0, 0.0, 0.9, 0.36, FRAC_PI_3 * i as f32, 0.12, orbit);
    }
    cv.circle(0.0, 0.0, 0.21, nucleus);
}

/// 波かっこ。`dx` `dy` が中心、`s` が大きさ、`right` で向き。
fn brace(cv: &Canvas, dx: f32, dy: f32, s: f32, right: bool, w: f32, color: Color32) {
    let m = if right { -1.0 } else { 1.0 };
    let points = [
        (0.28, -0.88),
        (-0.16, -0.88),
        (-0.3, -0.7),
        (-0.3, -0.16),
        (-0.52, 0.0),
        (-0.3, 0.16),
        (-0.3, 0.7),
        (-0.16, 0.88),
        (0.28, 0.88),
    ];
    let mapped: Vec<(f32, f32)> = points.iter().map(|&(x, y)| (dx + m * x * s, dy + y * s)).collect();
    cv.line(&mapped, w, color);
}

/// { }(JSON)。
fn braces(cv: &Canvas, c: Color32) {
    brace(cv, -0.42, 0.0, 1.0, false, 0.16, c);
    brace(cv, 0.42, 0.0, 1.0, true, 0.16, c);
    cv.circle(0.0, 0.0, 0.1, c);
}

/// [ T ](TOML)。
fn toml(cv: &Canvas, c: Color32) {
    cv.line(&[(-0.45, -0.85), (-0.85, -0.85), (-0.85, 0.85), (-0.45, 0.85)], 0.14, c);
    cv.line(&[(0.45, -0.85), (0.85, -0.85), (0.85, 0.85), (0.45, 0.85)], 0.14, c);
    cv.line(&[(-0.38, -0.4), (0.38, -0.4)], 0.18, c);
    cv.line(&[(0.0, -0.4), (0.0, 0.52)], 0.18, c);
}

/// 入れ子の箇条書き(YAML)。
fn yaml(cv: &Canvas, c: Color32) {
    for (y, indent, end) in [(-0.6, 0.0, 0.88), (0.0, 0.34, 0.88), (0.6, 0.34, 0.6)] {
        cv.circle(-0.72 + indent, y, 0.12, c);
        cv.line(&[(-0.38 + indent, y), (end, y)], 0.15, c);
    }
}

/// M と下向きの矢印を入れた枠(Markdown)。
fn markdown(cv: &Canvas, c: Color32) {
    cv.rect_outline(-0.93, -0.66, 0.93, 0.66, 0.22, 0.13, c);
    cv.line(&[(-0.66, 0.3), (-0.66, -0.3), (-0.4, 0.04), (-0.14, -0.3), (-0.14, 0.3)], 0.13, c);
    cv.line(&[(0.46, -0.3), (0.46, 0.28)], 0.13, c);
    cv.line(&[(0.26, 0.06), (0.46, 0.3), (0.66, 0.06)], 0.13, c);
}

enum Shield {
    Tags,
    Braces,
}

/// 盾(HTML / CSS)。
fn shield(cv: &Canvas, c: Color32, mark: Shield) {
    cv.poly(&[(-0.82, -0.9), (0.82, -0.9), (0.7, 0.56), (0.0, 0.94), (-0.7, 0.56)], c);
    let ink = ink_for(c);
    match mark {
        Shield::Tags => {
            cv.line(&[(-0.1, -0.34), (-0.42, -0.02), (-0.1, 0.3)], 0.15, ink);
            cv.line(&[(0.1, -0.34), (0.42, -0.02), (0.1, 0.3)], 0.15, ink);
        }
        Shield::Braces => {
            brace(cv, -0.2, -0.02, 0.4, false, 0.14, ink);
            brace(cv, 0.2, -0.02, 0.4, true, 0.14, ink);
        }
    }
}

/// 丸い S(Sass)。
fn sass(cv: &Canvas, c: Color32) {
    cv.circle(0.0, 0.0, 0.93, c);
    let ink = ink_for(c);
    if cv.tiny() {
        cv.curve((0.4, -0.4), (-0.7, 0.0), (0.4, 0.4), 0.2, ink);
    } else {
        cv.text(0.0, 0.0, "S", 1.15, ink);
    }
}

enum Hex {
    C,
    Cpp,
    CHeader,
    CppHeader,
    CSharp,
}

fn plus(cv: &Canvas, x: f32, y: f32, r: f32, w: f32, color: Color32) {
    cv.line(&[(x - r, y), (x + r, y)], w, color);
    cv.line(&[(x, y - r), (x, y + r)], w, color);
}

/// 六角形の C 系(C / C++ / C# とヘッダー)。
fn hexagon(cv: &Canvas, c: Color32, which: Hex) {
    let outer = regular(6, 0.95);
    match which {
        Hex::CHeader | Hex::CppHeader => {
            cv.closed(&outer, 0.14, c);
            cv.line(&[(-0.26, -0.36), (-0.26, 0.36)], 0.15, c);
            cv.line(&[(0.26, -0.36), (0.26, 0.36)], 0.15, c);
            cv.line(&[(-0.26, 0.0), (0.26, 0.0)], 0.15, c);
            if matches!(which, Hex::CppHeader) {
                plus(cv, 0.55, 0.62, 0.14, 0.1, c);
            }
        }
        _ => {
            cv.poly(&outer, c);
            let ink = ink_for(c);
            let (cx, r) = match which {
                Hex::C => (0.0, 0.4),
                Hex::Cpp => (-0.2, 0.34),
                _ => (-0.14, 0.34),
            };
            cv.arc(cx, 0.0, r, 0.7, TAU - 0.7, 0.2, ink);
            match which {
                Hex::Cpp => {
                    plus(cv, 0.34, 0.0, 0.14, 0.1, ink);
                    plus(cv, 0.68, 0.0, 0.14, 0.1, ink);
                }
                Hex::CSharp => {
                    for x in [0.38, 0.62] {
                        cv.line(&[(x + 0.04, -0.3), (x - 0.04, 0.3)], 0.08, ink);
                    }
                    for y in [-0.1, 0.12] {
                        cv.line(&[(0.26, y), (0.74, y)], 0.08, ink);
                    }
                }
                _ => {}
            }
        }
    }
}

/// コーヒーカップ(Java)。
fn java(cv: &Canvas, c: Color32) {
    let steam = cv.tone(0xe5533d);
    cv.poly(&[(-0.72, -0.12), (0.4, -0.12), (0.32, 0.56), (-0.64, 0.56)], c);
    cv.rect(-0.64, 0.4, 0.32, 0.66, 0.13, c);
    cv.arc(0.46, 0.2, 0.26, -FRAC_PI_2, FRAC_PI_2, 0.13, c);
    cv.line(&[(-0.88, 0.84), (0.66, 0.84)], 0.14, c);
    for x in [-0.4, 0.0] {
        cv.curve((x, -0.3), (x + 0.3, -0.52), (x, -0.78), 0.12, steam);
    }
}

/// 斜めに欠けた四角と K(Kotlin)。
fn kotlin(cv: &Canvas, c: Color32) {
    cv.poly(&[(-0.9, -0.9), (0.9, -0.9), (0.9, 0.18), (0.18, 0.9), (-0.9, 0.9)], c);
    let ink = ink_for(c);
    cv.line(&[(-0.4, -0.5), (-0.4, 0.5)], 0.18, ink);
    cv.line(&[(0.36, -0.5), (-0.4, 0.04), (0.36, 0.56)], 0.18, ink);
}

/// 疾走線と GO(Go)。
fn go(cv: &Canvas, c: Color32) {
    for (y, x0) in [(-0.3, -0.8), (0.0, -1.0), (0.3, -0.88)] {
        cv.line(&[(x0, y), (-0.62, y)], 0.13, c);
    }
    if cv.tiny() {
        cv.arc(0.3, 0.0, 0.42, 0.6, TAU - 0.6, 0.2, c);
    } else {
        cv.text(0.22, 0.0, "GO", 1.2, c);
    }
}

/// 宝石(Ruby)。
fn ruby(cv: &Canvas, c: Color32) {
    cv.poly(&[(-0.5, -0.72), (0.5, -0.72), (0.94, -0.2), (0.0, 0.92), (-0.94, -0.2)], c);
    let facet = ink_for(c).gamma_multiply(0.55);
    cv.line(&[(-0.94, -0.2), (0.94, -0.2)], 0.07, facet);
    cv.line(&[(-0.5, -0.72), (-0.3, -0.2), (0.0, 0.92)], 0.07, facet);
    cv.line(&[(0.5, -0.72), (0.3, -0.2), (0.0, 0.92)], 0.07, facet);
}

/// 横長の楕円と php(PHP)。
fn php(cv: &Canvas, c: Color32) {
    cv.ellipse(0.0, 0.0, 0.96, 0.6, 0.0, c);
    let ink = ink_for(c);
    if cv.tiny() {
        cv.line(&[(-0.5, 0.0), (0.5, 0.0)], 0.2, ink);
    } else {
        cv.text(0.0, 0.0, "php", 0.8, ink);
    }
}

/// 角丸の四角に翼のような曲線(Swift)。
fn swift(cv: &Canvas, c: Color32) {
    cv.rect(-0.92, -0.92, 0.92, 0.92, 0.38, c);
    let ink = ink_for(c);
    cv.curve((-0.52, -0.5), (0.1, 0.2), (0.56, 0.46), 0.2, ink);
    cv.curve((-0.5, 0.18), (-0.1, 0.5), (0.3, 0.52), 0.13, ink);
}

/// 月と衛星(Lua)。
fn lua(cv: &Canvas, c: Color32) {
    cv.circle(-0.1, 0.1, 0.74, c);
    cv.ring(-0.1, 0.1, 0.34, 0.14, ink_for(c));
    cv.circle(0.62, -0.62, 0.27, c);
}

enum Terminal {
    Window,
    Slanted,
    Dos,
}

/// 端末の絵(シェル / PowerShell / バッチ)。
fn terminal(cv: &Canvas, c: Color32, style: Terminal) {
    let ink = ink_for(c);
    match style {
        Terminal::Window => {
            cv.rect(-0.95, -0.76, 0.95, 0.76, 0.2, c);
        }
        Terminal::Slanted => {
            cv.poly(&[(-0.52, -0.8), (0.96, -0.8), (0.52, 0.8), (-0.96, 0.8)], c);
        }
        Terminal::Dos => {
            cv.rect_outline(-0.93, -0.76, 0.93, 0.76, 0.14, 0.14, c);
            cv.rect(-0.93, -0.76, 0.93, -0.3, 0.1, c);
        }
    }
    let (cx, cy) = match style {
        Terminal::Window => (0.0, 0.0),
        Terminal::Slanted => (0.0, 0.0),
        Terminal::Dos => (0.0, 0.2),
    };
    let ink = if matches!(style, Terminal::Dos) { c } else { ink };
    cv.line(&[(cx - 0.5, cy - 0.28), (cx - 0.16, cy), (cx - 0.5, cy + 0.28)], 0.15, ink);
    cv.line(&[(cx + 0.02, cy + 0.34), (cx + 0.5, cy + 0.34)], 0.15, ink);
}

/// 円柱(SQL)。
fn database(cv: &Canvas, c: Color32) {
    let top = crate::theme::mix(c, Color32::WHITE, 0.3);
    cv.ellipse(0.0, 0.58, 0.74, 0.3, 0.0, c);
    cv.rect(-0.74, -0.58, 0.74, 0.58, 0.0, c);
    cv.ellipse(0.0, -0.58, 0.74, 0.3, 0.0, top);
    let band = ink_for(c).gamma_multiply(0.6);
    for y in [-0.12, 0.3] {
        let points = super::canvas::arc_points(0.0, y, 0.74, 0.3, 0.0, 0.15, PI - 0.15);
        cv.line(&points, 0.08, band);
    }
}

/// </>(XML)。
fn xml(cv: &Canvas, c: Color32) {
    cv.line(&[(-0.36, -0.52), (-0.84, 0.0), (-0.36, 0.52)], 0.17, c);
    cv.line(&[(0.36, -0.52), (0.84, 0.0), (0.36, 0.52)], 0.17, c);
    cv.line(&[(0.16, -0.66), (-0.16, 0.66)], 0.15, c);
}

/// ベジェ曲線と制御点(SVG)。
fn svg(cv: &Canvas, c: Color32) {
    cv.curve((-0.62, 0.62), (-0.7, -0.7), (0.62, -0.62), 0.14, c);
    cv.rect(-0.9, 0.34, -0.34, 0.9, 0.08, c);
    cv.rect(0.34, -0.9, 0.9, -0.34, 0.08, c);
    cv.circle(0.2, 0.55, 0.2, c);
    cv.line(&[(-0.08, 0.55), (-0.3, 0.55)], 0.08, c);
}

/// コンテナを載せたクジラ(Docker)。
fn docker(cv: &Canvas, c: Color32) {
    cv.poly(&[(-0.95, -0.06), (0.95, -0.06), (0.82, 0.42), (0.3, 0.82), (-0.5, 0.78), (-0.86, 0.42)], c);
    for (row, y) in [-0.34, -0.64].into_iter().enumerate() {
        for i in 0..(4 - row) {
            let x = -0.68 + i as f32 * 0.3 + row as f32 * 0.3;
            cv.rect(x, y, x + 0.24, y + 0.24, 0.03, c);
        }
    }
    cv.circle(0.5, 0.18, 0.08, ink_for(c));
}

/// かなづち(Makefile)。
fn makefile(cv: &Canvas, c: Color32) {
    cv.bar(-0.2, 0.2, -FRAC_PI_4, 0.78, 0.14, c);
    cv.bar(0.38, -0.38, FRAC_PI_4, 0.5, 0.26, c);
}

/// 三角形に折れ線(CMake)。
fn cmake(cv: &Canvas, c: Color32) {
    cv.poly(&[(0.0, -0.92), (0.92, 0.78), (-0.92, 0.78)], c);
    let ink = ink_for(c);
    cv.line(&[(-0.34, 0.5), (0.0, -0.2), (0.34, 0.5)], 0.13, ink);
    cv.line(&[(-0.2, 0.2), (0.2, 0.2)], 0.1, ink);
}

/// 葉(Rhai)。
fn rhai(cv: &Canvas, c: Color32) {
    cv.ellipse(0.12, -0.12, 0.92, 0.5, -FRAC_PI_4, c);
    let ink = ink_for(c);
    cv.line(&[(-0.5, 0.5), (0.62, -0.62)], 0.1, ink);
    cv.line(&[(-0.9, 0.9), (-0.5, 0.5)], 0.12, c);
}

/// 太い Z(Zig)。
fn zig(cv: &Canvas, c: Color32) {
    cv.line(&[(-0.62, -0.58), (0.7, -0.58), (-0.7, 0.58), (0.62, 0.58)], 0.26, c);
}

/// 紙飛行機のようなダーツ(Dart)。
fn dart(cv: &Canvas, c: Color32) {
    cv.poly(&[(-0.88, 0.1), (0.84, -0.84), (-0.06, 0.88)], c);
    let light = crate::theme::mix(c, Color32::WHITE, 0.4);
    cv.poly(&[(-0.06, 0.88), (0.84, -0.84), (0.28, 0.0)], light);
}

/// 楕円の輪に R(R)。
fn r_lang(cv: &Canvas, c: Color32) {
    cv.ellipse_ring(0.0, 0.0, 0.94, 0.7, 0.0, 0.13, c);
    if cv.tiny() {
        cv.line(&[(-0.22, 0.3), (-0.22, -0.3), (0.2, -0.3), (0.2, 0.0), (-0.22, 0.0)], 0.14, c);
    } else {
        cv.text(0.0, 0.0, "R", 0.95, c);
    }
}

/// 山かっことラムダ(Haskell)。
fn haskell(cv: &Canvas, c: Color32) {
    cv.line(&[(-0.9, -0.62), (-0.3, 0.0), (-0.9, 0.62)], 0.17, c);
    cv.line(&[(-0.04, -0.7), (0.76, 0.7)], 0.17, c);
    cv.line(&[(0.34, 0.0), (-0.06, 0.7)], 0.17, c);
}

/// しずく(Elixir)。
fn elixir(cv: &Canvas, c: Color32) {
    cv.circle(0.0, 0.3, 0.58, c);
    cv.poly(&[(-0.54, 0.14), (0.0, -0.96), (0.54, 0.14)], c);
    cv.arc(0.0, 0.3, 0.34, FRAC_PI_2 + 0.3, PI + 0.5, 0.1, ink_for(c).gamma_multiply(0.6));
}

/// 重なった V(Vue)。
fn vue(cv: &Canvas, c: Color32) {
    cv.poly(&[(-0.96, -0.8), (0.96, -0.8), (0.0, 0.92)], c);
    cv.poly(&[(-0.58, -0.8), (0.58, -0.8), (0.0, 0.2)], Color32::from_rgb(0x2b, 0x3f, 0x54));
}

/// 炎のような S(Svelte)。
fn svelte(cv: &Canvas, c: Color32) {
    cv.line(
        &[(0.5, -0.66), (0.0, -0.8), (-0.52, -0.42), (-0.2, -0.04), (0.28, 0.12), (0.56, 0.46), (0.1, 0.82), (-0.5, 0.64)],
        0.26,
        c,
    );
}

/// 重なった 3 本の帯(Scala)。
fn scala(cv: &Canvas, c: Color32) {
    for y in [-0.88, -0.3, 0.28] {
        cv.poly(&[(-0.88, y), (0.88, y + 0.2), (0.88, y + 0.5), (-0.88, y + 0.3)], c);
    }
}

/// 真珠(Perl)。
fn perl(cv: &Canvas, c: Color32) {
    cv.circle(0.0, 0.0, 0.86, c);
    let ink = ink_for(c);
    cv.arc(0.0, 0.0, 0.58, PI + 0.3, PI * 1.5 + 0.2, 0.14, ink.gamma_multiply(0.8));
    cv.circle(-0.34, -0.38, 0.1, ink);
}

/// かっこの対(Lisp)。
fn lisp(cv: &Canvas, c: Color32) {
    cv.arc(0.2, 0.0, 0.98, PI - 0.8, PI + 0.8, 0.15, c);
    cv.arc(-0.2, 0.0, 0.98, -0.8, 0.8, 0.15, c);
    cv.circle(0.0, 0.0, 0.12, c);
}

/// ピンの出たチップ(アセンブリ)。
fn chip(cv: &Canvas, c: Color32) {
    cv.rect_outline(-0.55, -0.55, 0.55, 0.55, 0.12, 0.14, c);
    cv.rect(-0.22, -0.22, 0.22, 0.22, 0.04, c);
    for v in [-0.3, 0.0, 0.3] {
        cv.line(&[(-0.92, v), (-0.55, v)], 0.1, c);
        cv.line(&[(0.55, v), (0.92, v)], 0.1, c);
        cv.line(&[(v, -0.92), (v, -0.55)], 0.1, c);
        cv.line(&[(v, 0.55), (v, 0.92)], 0.1, c);
    }
}

/// TeX。
fn tex(cv: &Canvas, c: Color32) {
    if cv.tiny() {
        cv.line(&[(-0.8, -0.4), (0.8, -0.4)], 0.2, c);
        cv.line(&[(0.0, -0.4), (0.0, 0.6)], 0.2, c);
    } else {
        cv.text(-0.5, -0.05, "T", 1.0, c);
        cv.text(0.0, 0.18, "E", 1.0, c);
        cv.text(0.55, -0.05, "X", 1.0, c);
    }
}

/// 半円(Erlang)。
fn erlang(cv: &Canvas, c: Color32) {
    let points = super::canvas::arc_points(0.2, 0.0, 1.0, 0.92, 0.0, FRAC_PI_2, PI * 1.5);
    cv.poly(&points, c);
    let ink = ink_for(c);
    for y in [-0.22, 0.22] {
        cv.line(&[(-0.4, y), (0.35, y)], 0.12, ink);
    }
}

/// 立方体(Protocol Buffers)。
fn cube(cv: &Canvas, c: Color32) {
    cv.closed(&regular(6, 0.94), 0.13, c);
    let hex = regular(6, 0.94);
    for &(x, y) in &[hex[5], hex[1], hex[3]] {
        cv.line(&[(0.0, 0.0), (x, y)], 0.12, c);
    }
}

/// 星(Groovy)。
fn star(cv: &Canvas, c: Color32) {
    let points: Vec<(f32, f32)> = (0..10)
        .map(|i| {
            let r = if i % 2 == 0 { 0.96 } else { 0.42 };
            let a = -FRAC_PI_2 + TAU * i as f32 / 10.0;
            (r * a.cos(), r * a.sin() + 0.04)
        })
        .collect();
    cv.closed(&points, 0.13, c);
}
