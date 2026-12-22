//! ファイルと言語のアイコン。エクスプローラー、タブ、検索、ステータスバーなど、
//! ファイルや言語を見せる所はすべてここの絵を使う。
//!
//! - 選択された主要言語は共有 PNG、その他の種類は従来の egui 描画命令を使う。
//! - 従来の描画では色を暗い/明るい背景に合わせて調整する(`canvas::tone`)。
//! - プラグインが足した言語は、定義の `icon` / `color` を使う。なければ文字のバッジ。
mod canvas;
mod file;
mod folder;
mod kind;
mod lang;
mod logos;
mod registry;
#[cfg(test)]
mod tests;

use eframe::egui::{Color32, Painter, Pos2, Rect, vec2};

pub(crate) use folder::folder_kind;
pub(crate) use kind::{Kind, kind_of_file, kind_of_language};
pub(crate) use registry::{emblem_of_spec, parse_color, sync_plugin_languages};

pub(crate) use canvas::background;
use canvas::{Canvas, ink_for};

/// 一覧の行で使う、標準の大きさ。
pub(crate) const DEFAULT_SIZE: f32 = 16.0;

/// 描く絵。
#[derive(Clone, PartialEq, Debug)]
pub(crate) enum Emblem {
    Kind(Kind),
    /// プラグインの言語などの、文字のバッジ。
    Letters { text: String, color: Color32 },
}

/// いまのテーマが暗いか。
pub(crate) fn is_dark(painter: &Painter) -> bool {
    painter.ctx().global_style().visuals.dark_mode
}

/// ファイル名(場所を含まない)の絵を決める。プラグインの言語を先に見る。
pub(crate) fn emblem_of_file(name: &str) -> Emblem {
    registry::lookup_file(name).unwrap_or_else(|| Emblem::Kind(kind_of_file(name)))
}

/// 言語の名前(ステータスバーの表示と同じもの)の絵を決める。
pub(crate) fn emblem_of_language(name: &str) -> Emblem {
    match kind_of_language(name) {
        Kind::Other => letters_of(name),
        kind => Emblem::Kind(kind),
    }
}

/// 名前の頭文字のバッジ。色は名前から決める。
pub(crate) fn letters_of(name: &str) -> Emblem {
    let name = name.split(" (").next().unwrap_or("").trim();
    Emblem::Letters { text: registry::initials(name), color: registry::color_of(name) }
}

/// プラグインの言語の絵(定義に `icon` / `color` があるもの、文字のバッジ)。なければ None。
pub(crate) fn plugin_emblem_of_file(name: &str) -> Option<Emblem> {
    registry::lookup_file(name)
}

fn square(center: Pos2, size: f32) -> Rect {
    Rect::from_center_size(center, vec2(size, size))
}

/// `center` を中心に、一辺 `size` の正方形にファイルの絵を描く。
pub(crate) fn paint_file(painter: &Painter, center: Pos2, size: f32, name: &str) {
    paint_emblem(painter, square(center, size), &emblem_of_file(name), background(is_dark(painter)));
}

/// `paint_file` の、背景の色(行の選択やホバーで変わる)を指定する版。
pub(crate) fn paint_file_on(painter: &Painter, center: Pos2, size: f32, name: &str, bg: Color32) {
    paint_emblem(painter, square(center, size), &emblem_of_file(name), bg);
}

/// `paint_folder` の、背景の色を指定する版。
pub(crate) fn paint_folder_on(painter: &Painter, center: Pos2, size: f32, name: &str, open: bool, bg: Color32, colored: bool) {
    folder::paint(painter, square(center, size), folder_kind(name), open, bg, colored);
}

/// 言語の絵を描く。
pub(crate) fn paint_language(painter: &Painter, center: Pos2, size: f32, name: &str) {
    paint_emblem(painter, square(center, size), &emblem_of_language(name), background(is_dark(painter)));
}

/// フォルダーの絵を描く。`name` はフォルダーの名前。
pub(crate) fn paint_folder(painter: &Painter, center: Pos2, size: f32, name: &str, open: bool, colored: bool) {
    folder::paint(painter, square(center, size), folder_kind(name), open, background(is_dark(painter)), colored);
}

/// 決めた絵を `rect` に描く。`bg` は絵の背景の色(コントラストの計算に使う)。
pub(crate) fn paint_emblem(painter: &Painter, rect: Rect, emblem: &Emblem, bg: Color32) {
    match emblem {
        Emblem::Kind(kind) => paint_kind(painter, rect, *kind, bg),
        Emblem::Letters { text, color } => paint_letters(painter, rect, text, *color, bg),
    }
}

/// 種類の絵を描く。
pub(crate) fn paint_kind(painter: &Painter, rect: Rect, kind: Kind, bg: Color32) {
    if logos::paint(painter, rect, kind, bg) {
        return;
    }
    let cv = Canvas::on(painter, rect, bg);
    if !lang::paint(&cv, kind) && !file::paint(&cv, kind) {
        file::page(&cv, cv.tone(Kind::Other.brand()), file::Page::Blank);
    }
}

/// 角丸の四角に文字(1〜3 文字)を入れたバッジ。
pub(crate) fn paint_letters(painter: &Painter, rect: Rect, text: &str, color: Color32, bg: Color32) {
    let cv = Canvas::on(painter, rect, bg);
    let fill = cv.fill_of(color);
    cv.rect(-0.92, -0.92, 0.92, 0.92, 0.3, fill);
    let ink = ink_for(fill);
    let count = text.chars().count().clamp(1, 3);
    if cv.tiny() {
        // 小さいときは文字の代わりに印をひとつ。
        cv.circle(0.0, 0.0, 0.26, ink);
    } else {
        let size = [1.15, 0.9, 0.7][count - 1];
        cv.text(0.0, 0.0, text, size, ink);
    }
}

/// 画面に出す言語の名前。プラグインの言語の色分けに付く「 (a1b2c3d4)」の印は取る。
pub(crate) fn display_language(name: &str) -> &str {
    match name.rsplit_once(" (") {
        Some((head, tail))
            if tail.len() == 9 && tail.ends_with(')') && tail[..8].chars().all(|c| c.is_ascii_hexdigit()) =>
        {
            head
        }
        _ => name,
    }
}
