//! フォルダーの絵。名前から種類を決め、色と、手前の面の小さな印を変える。
use std::f32::consts::{FRAC_PI_2, PI, TAU};

use eframe::egui::{Color32, Painter, Rect};

use super::canvas::{Canvas, ink_for, luminance, regular};
use crate::theme;

macro_rules! folders {
    ($($variant:ident, $label:literal, $color:literal, [$($name:literal),*];)*) => {
        /// フォルダーの種類。
        #[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
        pub(crate) enum FolderKind {
            $($variant,)*
        }

        impl FolderKind {
            #[cfg(test)]
            pub(crate) const ALL: &'static [FolderKind] = &[$(FolderKind::$variant,)*];

            #[cfg(test)]
            pub(crate) fn label(self) -> &'static str {
                match self { $(FolderKind::$variant => $label,)* }
            }

            pub(super) fn base(self) -> u32 {
                match self { $(FolderKind::$variant => $color,)* }
            }

            /// この種類になる名前(小文字)。
            #[cfg(test)]
            pub(crate) fn names(self) -> &'static [&'static str] {
                match self { $(FolderKind::$variant => &[$($name),*],)* }
            }
        }

        /// フォルダーの名前から種類を決める。
        pub(crate) fn folder_kind(name: &str) -> FolderKind {
            let lower = name.trim().to_lowercase();
            match lower.as_str() {
                $($($name)|* => FolderKind::$variant,)*
                _ => FolderKind::Plain,
            }
        }
    };
}

folders! {
    Plain, "Folder", 0xc29e62, [""];
    Src, "Source", 0x4fae6a, ["src", "source", "sources", "app", "crates"];
    Lib, "Library", 0x3aa6a0, ["lib", "libs", "library", "packages", "modules", "pkg"];
    Test, "Tests", 0x36a9c9, ["tests", "test", "__tests__", "spec", "specs", "e2e", "testing", "bench", "benches"];
    Docs, "Documents", 0x4a8fd9, ["docs", "doc", "documentation", "wiki", "guides"];
    Plugins, "Plugins", 0x9d7cd8, ["plugins", "plugin", "extensions", "addons", "mods", "sdk"];
    Build, "Build Output", 0xd8605a, ["target", "build", "dist", "out", "bin", "obj", "release", "debug", "output"];
    Modules, "Dependencies", 0x7e9a6e, ["node_modules", "vendor", "bower_components", "third_party", "deps"];
    Git, "Git", 0xe5784a, [".git", ".gitlab", ".hg", ".svn"];
    Github, "GitHub", 0x8b7fd0, [".github"];
    Editor, "Editor Settings", 0x5a9bd8, [".vscode", ".idea", ".vs", ".fleet", ".zed"];
    Assets, "Images and Assets", 0xc96bb0, ["assets", "images", "img", "imgs", "icons", "pictures", "media", "static", "res", "resources"];
    Public, "Public", 0x3fa8c0, ["public", "www", "web", "wwwroot", "site", "html", "locales", "i18n", "l10n", "lang"];
    Scripts, "Scripts", 0x5cae4a, ["scripts", "script", "tools", "tasks", "hooks", ".husky"];
    Config, "Settings", 0x8d84d8, ["config", "configs", "conf", ".config", "settings", ".cargo", "cfg", "env"];
    Examples, "Examples", 0xd9a93a, ["examples", "example", "samples", "sample", "demo", "demos", "sample-workspace"];
    Components, "Components", 0x4f8fe0, ["components", "widgets", "ui", "views", "pages", "screens", "layouts"];
    Api, "API", 0xe08a3c, ["api", "apis", "routes", "controllers", "server", "backend", "services"];
    Data, "Data", 0xd4a23a, ["data", "db", "database", "migrations", "models", "schemas", "sql", "storage", "fixtures"];
    Styles, "Styles", 0xd0679a, ["styles", "css", "scss", "sass", "themes", "theme"];
    Docker, "Containers", 0x3b9ae5, ["docker", ".docker", "containers", "deploy", "k8s", "kubernetes", "helm"];
    Temp, "Temporary Files", 0x8f9ba8, ["tmp", "temp", "cache", ".cache", "logs", "log", ".tmp", "__pycache__", ".pytest_cache", ".next", ".turbo"];
    Venv, "Virtual Environment", 0x6cb04f, [".venv", "venv", "virtualenv", ".env", ".tox"];
    Utils, "Shared Code", 0x7f93a8, ["utils", "util", "helpers", "common", "shared", "core", "internal", "misc"];
}

/// フォルダーを `rect` の正方形に描く。
pub(super) fn paint(painter: &Painter, rect: Rect, kind: FolderKind, open: bool, bg: Color32, colored: bool) {
    let cv = Canvas::on(painter, rect, bg);
    let dark = luminance(bg) < 0.4;
    let front = cv.fill(if colored { kind.base() } else { FolderKind::Plain.base() });
    let front = if open { theme::mix(front, if dark { Color32::WHITE } else { Color32::BLACK }, 0.06) } else { front };
    let back = theme::mix(front, Color32::BLACK, if dark { 0.34 } else { 0.22 });
    // 奥の面とつまみ。
    cv.rect(-0.96, -0.8, -0.06, -0.3, 0.14, back);
    cv.rect(-0.96, -0.58, 0.96, 0.8, 0.17, back);
    // 手前の面。
    if open {
        cv.poly(&[(-0.66, -0.24), (1.0, -0.24), (0.8, 0.8), (-0.96, 0.8)], front);
        // 角を丸く見せる。
        cv.rect(-0.96, 0.5, -0.5, 0.8, 0.14, front);
    } else {
        cv.rect(-0.96, -0.36, 0.96, 0.8, 0.17, front);
        // 上のふち。
        cv.line(&[(-0.82, -0.36), (0.82, -0.36)], 0.06, theme::mix(front, Color32::WHITE, 0.3));
    }
    if cv.tiny() || kind == FolderKind::Plain {
        return;
    }
    let ink = theme::mix(ink_for(front), front, 0.1);
    let (x, y) = if open { (0.08, 0.34) } else { (0.0, 0.26) };
    glyph(&cv, kind, x, y, 0.34, ink);
}

/// 手前の面に置く印。`(x, y)` が中心、`s` が半分の大きさ。
fn glyph(cv: &Canvas, kind: FolderKind, x: f32, y: f32, s: f32, ink: Color32) {
    let p = |dx: f32, dy: f32| (x + dx * s, y + dy * s);
    let w = 0.085;
    let pts = |list: &[(f32, f32)]| -> Vec<(f32, f32)> { list.iter().map(|&(dx, dy)| p(dx, dy)).collect() };
    match kind {
        FolderKind::Plain => {}
        FolderKind::Src => {
            cv.line(&pts(&[(-0.3, -0.9), (-1.0, 0.0), (-0.3, 0.9)]), w, ink);
            cv.line(&pts(&[(0.3, -0.9), (1.0, 0.0), (0.3, 0.9)]), w, ink);
        }
        FolderKind::Lib => {
            for dx in [-0.8, -0.1, 0.6] {
                cv.line(&pts(&[(dx, 0.9), (dx, -0.9)]), w * 1.5, ink);
            }
            cv.line(&pts(&[(-0.9, 0.9), (1.0, 0.9)]), w, ink);
        }
        FolderKind::Test => {
            cv.line(&pts(&[(-0.35, -0.95), (-0.35, -0.2), (-0.95, 0.85), (0.95, 0.85), (0.35, -0.2), (0.35, -0.95)]), w, ink);
            cv.line(&pts(&[(-0.6, -0.95), (0.6, -0.95)]), w, ink);
        }
        FolderKind::Docs => {
            cv.line(&pts(&[(-0.7, -0.95), (-0.7, 0.95), (0.7, 0.95), (0.7, -0.4), (0.25, -0.95), (-0.7, -0.95)]), w, ink);
            cv.line(&pts(&[(-0.3, 0.0), (0.3, 0.0)]), w, ink);
            cv.line(&pts(&[(-0.3, 0.5), (0.3, 0.5)]), w, ink);
        }
        FolderKind::Plugins => {
            cv.rect_outline(x - 0.8 * s, y - 0.5 * s, x + 0.8 * s, y + 0.95 * s, 0.03, w, ink);
            cv.circle(x, y - 0.75 * s, 0.38 * s, ink);
        }
        FolderKind::Build => {
            cv.line(&pts(&[(0.0, -0.95), (0.0, 0.3)]), w, ink);
            cv.line(&pts(&[(-0.55, -0.2), (0.0, 0.4), (0.55, -0.2)]), w, ink);
            cv.line(&pts(&[(-0.9, 0.95), (0.9, 0.95)]), w, ink);
        }
        FolderKind::Modules => {
            let hex: Vec<(f32, f32)> = regular(6, 1.0).into_iter().map(|(dx, dy)| p(dx, dy)).collect();
            cv.closed(&hex, w, ink);
        }
        FolderKind::Git | FolderKind::Github => {
            cv.line(&pts(&[(-0.5, -0.8), (-0.5, 0.8)]), w, ink);
            cv.line(&pts(&[(-0.5, 0.2), (0.6, -0.5)]), w, ink);
            for (dx, dy) in [(-0.5, -0.8), (-0.5, 0.8), (0.6, -0.5)] {
                let (cx, cy) = p(dx, dy);
                cv.circle(cx, cy, 0.3 * s, ink);
            }
        }
        FolderKind::Editor => {
            cv.line(&pts(&[(0.9, -0.9), (0.9, 0.9), (-0.9, 0.9), (-0.9, -0.2)]), w, ink);
            cv.line(&pts(&[(-0.5, 0.0), (0.6, -0.9)]), w, ink);
        }
        FolderKind::Assets => {
            cv.line(&pts(&[(-1.0, 0.85), (-0.35, -0.2), (0.15, 0.5), (0.5, 0.0), (1.0, 0.85)]), w, ink);
            let (cx, cy) = p(0.55, -0.6);
            cv.circle(cx, cy, 0.25 * s, ink);
        }
        FolderKind::Public => {
            let (cx, cy) = p(0.0, 0.0);
            cv.ring(cx, cy, s, w, ink);
            cv.ellipse_ring(cx, cy, 0.42 * s, s, 0.0, w * 0.8, ink);
            cv.line(&pts(&[(-1.0, 0.0), (1.0, 0.0)]), w * 0.8, ink);
        }
        FolderKind::Scripts => {
            cv.line(&pts(&[(-0.9, -0.6), (-0.1, 0.0), (-0.9, 0.6)]), w, ink);
            cv.line(&pts(&[(0.15, 0.7), (0.95, 0.7)]), w, ink);
        }
        FolderKind::Config => {
            for (dy, k) in [(-0.7, 0.4), (0.0, -0.4), (0.7, 0.5)] {
                cv.line(&pts(&[(-0.95, dy), (0.95, dy)]), w * 0.8, ink);
                let (cx, cy) = p(k, dy);
                cv.circle(cx, cy, 0.24 * s, ink);
            }
        }
        FolderKind::Examples => {
            let star: Vec<(f32, f32)> = (0..10)
                .map(|i| {
                    let r = if i % 2 == 0 { 1.0 } else { 0.45 };
                    let a = -FRAC_PI_2 + TAU * i as f32 / 10.0;
                    p(r * a.cos(), r * a.sin() + 0.05)
                })
                .collect();
            cv.closed(&star, w, ink);
        }
        FolderKind::Components => {
            for (dx, dy) in [(-0.5, -0.5), (0.5, -0.5), (-0.5, 0.5), (0.5, 0.5)] {
                let (cx, cy) = p(dx, dy);
                cv.rect(cx - 0.36 * s, cy - 0.36 * s, cx + 0.36 * s, cy + 0.36 * s, 0.02, ink);
            }
        }
        FolderKind::Api => {
            cv.line(&pts(&[(0.3, -1.0), (-0.5, 0.15), (0.45, 0.15), (-0.3, 1.0)]), w * 1.2, ink);
        }
        FolderKind::Data => {
            let (cx, cy) = p(0.0, -0.55);
            cv.ellipse_ring(cx, cy, 0.85 * s, 0.32 * s, 0.0, w, ink);
            cv.line(&pts(&[(-0.85, -0.55), (-0.85, 0.6)]), w, ink);
            cv.line(&pts(&[(0.85, -0.55), (0.85, 0.6)]), w, ink);
            cv.line(&super::canvas::arc_points(x, y + 0.6 * s, 0.85 * s, 0.32 * s, 0.0, 0.0, PI), w, ink);
        }
        FolderKind::Styles => {
            for dy in [-0.4, 0.4] {
                cv.line(&pts(&[(-0.95, dy), (0.95, dy)]), w, ink);
            }
            for dx in [-0.35, 0.35] {
                cv.line(&pts(&[(dx + 0.15, -0.95), (dx - 0.15, 0.95)]), w, ink);
            }
        }
        FolderKind::Docker => {
            for row in 0..2 {
                for col in 0..(3 - row) {
                    let cx = -0.6 + col as f32 * 0.6 + row as f32 * 0.3;
                    let cy = -0.45 + row as f32 * 0.55;
                    let (px, py) = p(cx, cy);
                    cv.rect(px - 0.24 * s, py - 0.24 * s, px + 0.24 * s, py + 0.24 * s, 0.01, ink);
                }
            }
            cv.line(&pts(&[(-0.95, 0.4), (0.95, 0.4), (0.6, 0.95), (-0.4, 0.95), (-0.95, 0.4)]), w * 0.8, ink);
        }
        FolderKind::Temp => {
            let (cx, cy) = p(0.0, 0.0);
            cv.ring(cx, cy, s, w, ink);
            cv.line(&pts(&[(0.0, -0.55), (0.0, 0.0), (0.45, 0.25)]), w, ink);
        }
        FolderKind::Venv => {
            let (cx, cy) = p(0.05, 0.0);
            cv.ellipse(cx, cy, 0.95 * s, 0.5 * s, -0.8, ink);
        }
        FolderKind::Utils => {
            let (cx, cy) = p(0.0, 0.0);
            cv.ring(cx, cy, 0.62 * s, w * 1.4, ink);
            for i in 0..6 {
                let a = TAU * i as f32 / 6.0;
                let (sn, cs) = a.sin_cos();
                let (bx, by) = p(cs * 0.85, sn * 0.85);
                cv.bar(bx, by, a, 0.2 * s, 0.14 * s, ink);
            }
        }
    }
}

