//! 見た目の総点検: 長い名前、日本語、狭い画面、高解像度、大量の行やタブ、再描画、押せるか、読めるか。
//! 描いた結果(図形)を調べるので、画面は出さない。道具は `visual_audit`。
use std::time::Duration;

use eframe::egui::{self, Pos2, Vec2, pos2, vec2};

use super::tests::Harness;
use super::visual_audit::{self as audit, NORMAL, SMALL, Shot, over};
use crate::theme::{Theme, contrast};
use crate::ui::widgets::{self, Variant};
pub(super) use crate::paths::TempDir as Workspace;

const LONG_ASCII: &str =
    "this_is_an_extremely_long_file_name_that_keeps_going_and_going_and_going_until_nothing_fits_anymore.rs";
const LONG_JAPANESE: &str = "非常に長い日本語のファイル名をつけたときの表示を確かめるためのテストファイルです.md";

/// 長い名前や日本語の名前、深い階層を持つフォルダー。
fn tricky_workspace(tag: &str) -> Workspace {
    let ws = Workspace::new(tag);
    ws.file("Cargo.toml", "[package]\nname = \"x\"\n");
    ws.file("README.md", "# title\n\nbody\n");
    ws.file(".gitignore", "target\n");
    ws.file("src/main.rs", "fn main() {}\n");
    ws.file(&format!("src/{LONG_ASCII}"), "fn long() {}\n");
    ws.file(&format!("docs/{LONG_JAPANESE}"), "# 見出し\n");
    ws.file("docs/日本語.txt", "こんにちは\n");
    ws.file("tests/a.py", "print(1)\n");
    ws.file("node_modules/x/index.js", "1\n");
    ws.file("a/b/c/d/e/f/g/h/i/j/deep_file_with_a_name_that_is_also_long_enough.ts", "export {}\n");
    ws
}

fn harness_with(ws: &Workspace) -> Harness {
    let mut h = Harness::new();
    // 実際の画面と同じ書体(Segoe UI Variable・游ゴシック UI など)で測る。
    crate::theme::install_fonts(&h.ctx);
    h.app.open_folder(ws.0.clone());
    // 一覧の読み込みは別スレッド。落ち着くまで待つ。
    for _ in 0..40 {
        h.idle();
        std::thread::sleep(Duration::from_millis(10));
    }
    h
}

fn open_long_names(h: &mut Harness, ws: &Workspace) {
    assert!(h.app.open_file(&ws.0.join(format!("src/{LONG_ASCII}"))));
    assert!(h.app.open_file(&ws.0.join(format!("docs/{LONG_JAPANESE}"))));
}

fn open_many(h: &mut Harness, ws: &Workspace, count: usize) {
    for i in 0..count {
        let path = ws.file(&format!("tabs/file_{i:03}.rs"), &format!("// {i}\n"));
        assert!(h.app.open_file(&path));
    }
}

const VIEWS: [&str; 7] = ["view.explorer", "view.search", "view.scm", "view.extensions", "view.settings", "view.welcome", "view.problems"];

/// サイドバーの各表示、ようこそ、設定、問題の画面を順に出して、それぞれを落ち着かせた 1 枚にする。
fn surfaces(h: &mut Harness, size: Vec2, ppp: f32) -> Vec<(&'static str, Shot)> {
    let ctx = h.ctx.clone();
    let mut out = Vec::new();
    for command in VIEWS {
        h.app.run_command(command, Some(&ctx));
        out.push((command, audit::settle(h, size, ppp)));
    }
    out
}

/// 未保存の変更を捨てる確認と、パレットを足した画面。
fn overlays(h: &mut Harness, size: Vec2, ppp: f32) -> Vec<(&'static str, Shot)> {
    let ctx = h.ctx.clone();
    let mut out = Vec::new();
    h.app.run_command("view.explorer", Some(&ctx));
    h.app.run_command("workbench.commandPalette", Some(&ctx));
    out.push(("palette", audit::settle(h, size, ppp)));
    h.app.palette.close();
    let id = h.app.docs[0].id;
    h.app.docs[0].text.push_str("changed");
    h.app.dialog = Some(super::Dialog::CloseDirty(id));
    out.push(("dialog", audit::settle(h, size, ppp)));
    h.app.dialog = None;
    h.app.docs[0].text.clear();
    h.app.notify("エラー: 保存できません");
    out.push(("toast", audit::settle(h, size, ppp)));
    h.app.toasts.clear();
    audit::settle(h, size, ppp);
    out
}

// ---- 読みやすさ -----------------------------------------------------------

/// 色を調べる文字か(飾りの小さな絵文字や、色分けされたコードの行は除く)。
fn judged(i: &audit::Item) -> bool {
    !i.fading
        && i.visible().is_positive()
        && i.rect.height() >= 11.0
        && !i.text.trim().is_empty()
        && !i.text.ends_with('\n')
}

#[test]
fn text_is_readable_in_every_theme_and_surface() {
    let ws = tricky_workspace("readable");
    let mut h = harness_with(&ws);
    let ctx = h.ctx.clone();
    h.app.open_file(&ws.0.join("src/main.rs"));
    let names: Vec<String> = Theme::builtin().into_iter().map(|t| t.name).collect();
    let mut failures = Vec::new();
    for name in names {
        h.app.settings.theme = name.clone();
        h.app.apply_theme(&ctx);
        let mut shots = surfaces(&mut h, NORMAL, 1.0);
        shots.extend(overlays(&mut h, NORMAL, 1.0));
        for (label, shot) in shots {
            let mut seen = std::collections::BTreeSet::new();
            for i in shot.items.iter().filter(|i| judged(i)) {
                if let Some(ratio) = i.worst_contrast()
                    && ratio < 3.0
                    && seen.insert(i.text.clone())
                {
                    failures.push(format!("{name} [{label}] {ratio:.2} {:?} fg {:?} bg {:?}", i.text, i.colors, i.background));
                }
            }
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

#[test]
fn hovered_cards_rows_and_tabs_stay_readable() {
    let ws = tricky_workspace("hovered");
    let mut h = harness_with(&ws);
    let ctx = h.ctx.clone();
    h.app.open_file(&ws.0.join("src/main.rs"));
    h.app.open_file(&ws.0.join("README.md"));
    // 暗いテーマ・明るいテーマ・低コントラストで知られるテーマ。
    let mut failures = Vec::new();
    for name in ["Dark Modern", "One Dark", "Tokyo Night", "Light Modern", "Paper", "Solarized Light"] {
        h.app.settings.theme = name.to_owned();
        h.app.apply_theme(&ctx);
        for command in ["view.explorer", "view.welcome", "view.extensions"] {
            h.app.run_command(command, Some(&ctx));
            audit::settle(&mut h, NORMAL, 1.0);
            let mut seen = std::collections::BTreeSet::new();
            for gy in 0..10 {
                for gx in 0..12 {
                    let at = pos2(20.0 + gx as f32 * 100.0, 20.0 + gy as f32 * 80.0);
                    audit::shoot(&mut h, NORMAL, 1.0, vec![egui::Event::PointerMoved(at)], 0.2);
                    let shot = audit::shoot(&mut h, NORMAL, 1.0, Vec::new(), 0.2);
                    for i in shot.items.iter().filter(|i| judged(i)) {
                        if let Some(ratio) = i.worst_contrast()
                            && ratio < 3.0
                            && seen.insert(i.text.clone())
                        {
                            failures.push(format!("{name} [{command}] hover {at:?}: {ratio:.2} {:?}", i.text));
                        }
                    }
                }
            }
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

#[test]
fn buttons_toggles_and_focus_rings_are_visible_in_every_theme() {
    let mut failures = Vec::new();
    for t in Theme::builtin() {
        for variant in [Variant::Primary, Variant::Secondary, Variant::Danger] {
            for hover in [0.0, 0.5, 1.0] {
                for pressed in [false, true] {
                    let (fill, _, text) = widgets::button_palette(&t, variant, hover, pressed);
                    let ratio = contrast(text, fill);
                    if ratio < 4.5 {
                        failures.push(format!("{}: button text {ratio:.2} (hover {hover}, pressed {pressed})", t.name));
                    }
                }
            }
        }
        // キーボードで選んだ部品の輪は、どの地の上でも見える。
        let ring = t.focus_ring().color;
        for (name, bg) in [("editor", t.editor_bg), ("side bar", t.side_bar), ("popup", t.popup_bg), ("card", t.layer(crate::theme::Layer::Raised))] {
            let ratio = contrast(over(bg, ring), bg);
            if ratio < 3.0 {
                failures.push(format!("{}: focus ring on {name} {ratio:.2}", t.name));
            }
        }
        // スイッチのつまみは、オンでもオフでも溝の上で見える。
        let off = t.raised(t.widget_bg, 0.1);
        let knob_off = crate::theme::mix(t.text, t.text_dim, 0.4);
        if contrast(knob_off, off) < 3.0 {
            failures.push(format!("{}: toggle knob (off) {:.2}", t.name, contrast(knob_off, off)));
        }
        if contrast(t.button_fg, t.accent) < 3.0 {
            failures.push(format!("{}: toggle knob (on) {:.2}", t.name, contrast(t.button_fg, t.accent)));
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

// ---- 配置 -----------------------------------------------------------------

#[test]
fn nothing_leaves_the_screen_or_collides_at_the_smallest_window_and_on_hidpi() {
    let ws = tricky_workspace("layout");
    let mut h = harness_with(&ws);
    let ctx = h.ctx.clone();
    open_long_names(&mut h, &ws);
    h.app.open_file(&ws.0.join("README.md"));
    let mut failures = Vec::new();
    // 最小のウィンドウ(640x400)から 4K 相当まで、拡大率 1.0 / 1.5 / 2.0。
    for (size, ppp) in [(SMALL, 1.0), (SMALL, 2.0), (vec2(800.0, 500.0), 1.5), (NORMAL, 1.0), (NORMAL, 2.0), (vec2(1920.0, 1080.0), 2.0)] {
        h.app.run_command("view.toggleTerminal", Some(&ctx));
        h.app.run_command("view.toggleTerminal", Some(&ctx));
        let mut shots = surfaces(&mut h, size, ppp);
        // パレットの下には他の画面が重なって見えるので、重なりは調べない(はみ出しは調べる)。
        let mut with_overlays = overlays(&mut h, size, ppp);
        let palette = with_overlays.remove(0);
        shots.extend(with_overlays);
        for (label, shot) in shots.iter().chain(std::iter::once(&palette)) {
            for i in shot.off_screen() {
                failures.push(format!("{size:?} x{ppp} [{label}] off screen {:?} {:?}", i.text, i.visible()));
            }
            for clash in shot.id_clashes() {
                failures.push(format!("{size:?} x{ppp} [{label}] {clash}"));
            }
        }
        for (label, shot) in &shots {
            // ダイアログと通知は、下の画面の上に重なる。
            if matches!(*label, "dialog" | "toast") {
                continue;
            }
            for (a, b) in shot.overlaps() {
                failures.push(format!("{size:?} x{ppp} [{label}] overlap {:?} {:?} / {:?} {:?}", a.text, a.visible(), b.text, b.visible()));
            }
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

#[test]
fn tiny_and_odd_window_sizes_never_panic_or_reuse_ids() {
    let ws = tricky_workspace("sizes");
    let mut h = harness_with(&ws);
    let ctx = h.ctx.clone();
    h.app.open_file(&ws.0.join("src/main.rs"));
    h.app.open_file(&ws.0.join("README.md"));
    h.app.run_command("view.splitEditor", Some(&ctx));
    h.app.run_command("view.toggleTerminal", Some(&ctx));
    for ppp in [1.0, 2.0] {
        for w in [120.0, 200.0, 320.0, 480.0, 640.0, 900.0] {
            for height in [100.0, 180.0, 300.0, 500.0] {
                let size = vec2(w, height);
                for command in VIEWS.into_iter().chain(["workbench.commandPalette"]) {
                    h.app.run_command(command, Some(&ctx));
                    for _ in 0..3 {
                        let shot = audit::shoot(&mut h, size, ppp, Vec::new(), 0.1);
                        let clashes = shot.id_clashes();
                        assert!(clashes.is_empty(), "{command} {size:?} x{ppp}: {clashes:?}");
                    }
                    h.app.palette.close();
                }
            }
        }
    }
}

#[test]
fn long_and_japanese_names_are_shortened_with_an_ellipsis_not_cut() {
    let ws = tricky_workspace("names");
    let mut h = harness_with(&ws);
    open_long_names(&mut h, &ws);
    h.app.explorer.reveal(&ws.0.join(format!("src/{LONG_ASCII}")));
    h.app.explorer.reveal(&ws.0.join(format!("docs/{LONG_JAPANESE}")));
    h.app.explorer.reveal(&ws.0.join("a/b/c/d/e/f/g/h/i/j/deep_file_with_a_name_that_is_also_long_enough.ts"));
    let ctx = h.ctx.clone();
    h.app.run_command("view.explorer", Some(&ctx));
    // Independent directory loads can finish in any order. Wait for all
    // expected rows, not just the deepest one, under a bounded deadline.
    let mut shot = audit::settle(&mut h, NORMAL, 1.0);
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while std::time::Instant::now() < deadline {
        let names_visible = [LONG_ASCII, LONG_JAPANESE].iter().all(|name|
            shot.items.iter().filter(|i| i.text == *name
                && (i.rect.right() < 330.0 || (40.0..66.0).contains(&i.rect.center().y))).count() >= 2);
        if names_visible && shot.find("deep_file_with_a_name_that_is_also_long_enough.ts").is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
        shot = audit::settle(&mut h, NORMAL, 1.0);
    }
    for name in [LONG_ASCII, LONG_JAPANESE] {
        // エクスプローラーの行(左のサイドバー)とタブ(上の列)の 2 か所に出る。パンくずは広いので省かない。
        let found: Vec<_> = shot
            .items
            .iter()
            .filter(|i| i.text == name && (i.rect.right() < 330.0 || (40.0..66.0).contains(&i.rect.center().y)))
            .collect();
        assert!(found.len() >= 2, "{name}: {}", found.len());
        for item in found {
            assert!(item.elided, "{name} が「…」で省かれていない: {:?}", item.rect);
        }
    }
    let deep = shot.find("deep_file_with_a_name_that_is_also_long_enough.ts").expect("deep file row");
    assert!(deep.elided, "深い階層の長い名前も省く");
    // 短い名前は省かない。
    let short = shot.find("README.md");
    assert!(short.is_none_or(|i| !i.elided));
    // 省いた文字は、枠の中に収まっている(切り取られていない)。
    for i in shot.items.iter().filter(|i| i.elided && i.visible().is_positive()) {
        assert!(i.rect.width() <= i.visible().width() + 3.0 || i.rect.left() < 330.0, "{:?} が切れている: {:?} / {:?}", i.text, i.rect, i.clip);
    }
}

// ---- 押せるか -------------------------------------------------------------

fn center_of(shot: &Shot, text: &str) -> Pos2 {
    shot.find(text).unwrap_or_else(|| panic!("{text:?} が画面にない")).rect.center()
}

fn tab_strip_item<'a>(shot: &'a Shot, text: &str) -> &'a audit::Item {
    shot.items
        .iter()
        .find(|i| i.text == text && (40.0..66.0).contains(&i.rect.center().y) && i.visible().is_positive())
        .unwrap_or_else(|| panic!("タブ {text:?} が見えない"))
}

#[test]
fn titlebar_controls_fit_the_platform_at_every_size_and_scale() {
    let ws = Workspace::new("caption");
    let mut h = harness_with(&ws);
    for (size, ppp) in [(SMALL, 1.0), (SMALL, 2.0), (NORMAL, 1.0), (NORMAL, 2.0), (vec2(1920.0, 1080.0), 1.5)] {
        audit::settle(&mut h, size, ppp);
        let w = size.x;
        if cfg!(target_os = "macos") {
            // The OS frame is outside this capture. At any scale the rightmost content
            // button is Split Editor (not Close), and Zen still offers a visible exit.
            let previous_group = h.app.focused;
            let split = audit::click(&mut h, size, ppp, pos2(w - 20.0, 17.0));
            assert_ne!(h.app.focused, previous_group, "{size:?} x{ppp}: split editor");
            assert!(!split.commands.iter().any(|c| matches!(c, egui::ViewportCommand::Close)));
            h.app.chrome.zen = true;
            let zen = audit::settle(&mut h, size, ppp);
            audit::click(&mut h, size, ppp, center_of(&zen, "Exit Zen Mode"));
            assert!(!h.app.chrome.zen, "{size:?} x{ppp}: exit Zen");
            continue;
        }
        let close = audit::click(&mut h, size, ppp, pos2(w - 23.0, 17.0)).commands;
        assert!(close.contains(&egui::ViewportCommand::Close), "{size:?} x{ppp}: 閉じる");
        let maximize = audit::click(&mut h, size, ppp, pos2(w - 69.0, 17.0)).commands;
        assert!(maximize.iter().any(|c| matches!(c, egui::ViewportCommand::Maximized(_))), "{size:?} x{ppp}: 最大化");
        let minimize = audit::click(&mut h, size, ppp, pos2(w - 115.0, 17.0)).commands;
        assert!(minimize.contains(&egui::ViewportCommand::Minimized(true)), "{size:?} x{ppp}: 最小化");
    }
}

#[test]
fn tabs_activate_close_and_scroll_even_with_a_hundred_open() {
    let ws = Workspace::new("tabs");
    let mut h = harness_with(&ws);
    open_many(&mut h, &ws, 100);
    let shot = audit::settle(&mut h, NORMAL, 1.0);
    // 開いたばかりの(いちばん右の)タブは見えている。
    let last = tab_strip_item(&shot, "file_099.rs");
    assert!(last.visible().width() >= last.rect.width() - 1.0, "選択中のタブが欠けている: {:?}", last.visible());
    let tabs = h.app.groups[0].tabs.len();
    assert_eq!(tabs, 101);

    // 左の送りボタン(端のタブの上)を押すと、前のタブが現れる。
    let first_visible = |shot: &Shot| {
        shot.items
            .iter()
            .filter(|i| i.text.starts_with("file_") && i.text.len() == 11 && (40.0..66.0).contains(&i.rect.center().y) && i.visible().is_positive())
            .map(|i| i.text.clone())
            .min()
            .unwrap()
    };
    let before = first_visible(&shot);
    audit::pointer(&mut h, NORMAL, 1.0, pos2(340.0, 50.0));
    audit::click(&mut h, NORMAL, 1.0, pos2(340.0, 50.0));
    let after = first_visible(&audit::settle(&mut h, NORMAL, 1.0));
    assert!(after < before, "{before} -> {after}");

    // 見えているタブを押すと、そのタブが選ばれる。
    let shot = audit::settle(&mut h, NORMAL, 1.0);
    let target = tab_strip_item(&shot, "file_097.rs");
    let at = target.rect.center();
    audit::click(&mut h, NORMAL, 1.0, at);
    assert_eq!(h.app.docs[h.app.active_file_doc().unwrap()].name(), "file_097.rs");

    // × を押すと閉じる(選んでいないタブでも)。
    let shot = audit::settle(&mut h, NORMAL, 1.0);
    let mut visible: Vec<_> = shot
        .items
        .iter()
        .filter(|i| i.text.starts_with("file_") && i.text.len() == 11 && (40.0..66.0).contains(&i.rect.center().y) && i.visible().is_positive())
        .collect();
    visible.sort_by(|a, b| a.rect.left().total_cmp(&b.rect.left()));
    let victim = visible[visible.len() / 2];
    let name = victim.text.clone();
    let target = victim.rect;
    audit::pointer(&mut h, NORMAL, 1.0, target.center());
    audit::settle(&mut h, NORMAL, 1.0);
    audit::click(&mut h, NORMAL, 1.0, pos2(target.right() + 18.0, target.center().y));
    assert_eq!(h.app.groups[0].tabs.len(), tabs - 1, "× で閉じる");
    assert!(h.app.docs.iter().all(|d| d.name() != name), "{name} が閉じた");
}

#[test]
fn explorer_rows_and_header_buttons_respond() {
    let ws = tricky_workspace("explorer");
    let mut h = harness_with(&ws);
    let ctx = h.ctx.clone();
    h.app.run_command("view.explorer", Some(&ctx));
    let shot = audit::settle(&mut h, NORMAL, 1.0);
    // ファイルの行を押すと開く。
    let docs = h.app.docs.len();
    audit::click(&mut h, NORMAL, 1.0, center_of(&shot, "README.md"));
    assert_eq!(h.app.docs.len(), docs + 1);
    // フォルダーの行を押すと開き、中が見える。
    let shot = audit::settle(&mut h, NORMAL, 1.0);
    audit::click(&mut h, NORMAL, 1.0, center_of(&shot, "docs"));
    for _ in 0..30 {
        h.idle();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(audit::settle(&mut h, NORMAL, 1.0).find("日本語.txt").is_some(), "フォルダーが開く");

    // 見出しにポインターを置くと出る「新しいファイル」のボタンを押す。
    let title = ws.0.file_name().unwrap().to_string_lossy().to_uppercase();
    let shot = audit::settle(&mut h, NORMAL, 1.0);
    let header = shot.items.iter().find(|i| i.text == title).expect("見出し").rect;
    assert!(!h.app.explorer.is_naming());
    audit::pointer(&mut h, NORMAL, 1.0, pos2(header.left() + 8.0, header.center().y));
    audit::settle(&mut h, NORMAL, 1.0);
    audit::pointer(&mut h, NORMAL, 1.0, pos2(header.left() + 8.0, header.center().y));
    // ボタンは右から 折りたたむ・更新・新しいフォルダー・新しいファイル の順(見出しの右端 - 4px)。
    let sidebar_right = 48.0 + 270.0;
    audit::click(&mut h, NORMAL, 1.0, pos2(sidebar_right - 4.0 - 10.0 - 3.0 * 22.0, header.center().y));
    assert!(h.app.explorer.is_naming(), "新しいファイルの入力欄が開く");
}

#[test]
fn overlays_do_not_let_clicks_through_and_dialog_buttons_work_on_hidpi() {
    let ws = tricky_workspace("through");
    let mut h = harness_with(&ws);
    let ctx = h.ctx.clone();
    open_many(&mut h, &ws, 4);
    for ppp in [1.0, 2.0] {
        // パレットの入力欄(下にタブの列がある位置)を押しても、タブは動かず、パレットも閉じない。
        let (tabs, active) = (h.app.groups[0].tabs.len(), h.app.groups[0].active);
        h.app.run_command("workbench.commandPalette", Some(&ctx));
        let shot = audit::settle(&mut h, NORMAL, ppp);
        let input = shot.find_containing("Type a command name to run").expect("入力欄").rect.center();
        audit::click(&mut h, NORMAL, ppp, input);
        assert_eq!((h.app.groups[0].tabs.len(), h.app.groups[0].active), (tabs, active));
        assert!(h.app.palette.is_open());
        // パレットの外を押すと閉じる。
        audit::click(&mut h, NORMAL, ppp, pos2(1150.0, 700.0));
        audit::settle(&mut h, NORMAL, ppp);
        assert!(!h.app.palette.is_open(), "x{ppp}");

        // 通知を押しても、その下のステータスバー(言語の選択など)は反応しない。
        h.app.notify("通知のテストです");
        let shot = audit::settle(&mut h, NORMAL, ppp);
        audit::click(&mut h, NORMAL, ppp, center_of(&shot, "通知のテストです"));
        assert!(!h.app.palette.is_open(), "通知の押下がステータスバーへ抜けた");
        h.app.toasts.clear();

        // 確認のダイアログ: 外側を押しても下のタブは動かず、ボタンは押せる。
        let id = h.app.docs[0].id;
        h.app.docs[0].text.push_str("変更");
        h.app.dialog = Some(super::Dialog::CloseDirty(id));
        let shot = audit::settle(&mut h, NORMAL, ppp);
        let tab = tab_strip_item(&shot, "file_000.rs").rect.center();
        let active = h.app.groups[0].active;
        audit::click(&mut h, NORMAL, ppp, tab);
        assert_eq!(h.app.groups[0].active, active, "ダイアログの下のタブは押せない");
        // 外側を押すとダイアログは(キャンセルとして)閉じるので、開き直す。
        h.app.dialog = Some(super::Dialog::CloseDirty(id));
        let shot = audit::settle(&mut h, NORMAL, ppp);
        audit::click(&mut h, NORMAL, ppp, center_of(&shot, "Cancel"));
        audit::settle(&mut h, NORMAL, ppp);
        assert!(h.app.dialog.is_none(), "キャンセルが押せる (x{ppp})");
        assert!(h.app.docs.iter().any(|d| d.id == id), "キャンセルでは閉じない");
        h.app.docs[0].text.clear();
    }
}

// ---- 動きと負荷 -----------------------------------------------------------

/// 落ち着いたあとの最短の再描画間隔と、点滅以外で再描画を求めた最初の箇所。
fn idle_repaint(h: &mut Harness, size: Vec2) -> (Duration, Option<egui::RepaintCause>) {
    for _ in 0..8 {
        audit::shoot(h, size, 1.0, Vec::new(), 0.1);
    }
    // 検索欄は、入力のあと 250ms(実時間)待ってから検索する。その間だけは再描画を求めるので、待ってから調べる。
    std::thread::sleep(Duration::from_millis(280));
    audit::shoot(h, size, 1.0, Vec::new(), 0.5);
    let mut shortest = Duration::MAX;
    let mut cause = None;
    for _ in 0..3 {
        let shot = audit::shoot(h, size, 1.0, Vec::new(), 0.5);
        shortest = shortest.min(shot.repaint);
        // 入力欄の点滅(egui の text_selection)だけは、止まっている間も一定の間隔で求めてよい。
        if cause.is_none() {
            cause = h.ctx.repaint_causes().into_iter().find(|c| !c.file.contains("text_selection"));
        }
    }
    (shortest, cause)
}

#[test]
fn motion_settles_and_idle_screens_do_not_repaint() {
    let ws = tricky_workspace("settle");
    let mut h = harness_with(&ws);
    let ctx = h.ctx.clone();
    open_many(&mut h, &ws, 12);
    // ファイルを作った直後は、フォルダーの監視から知らせが届く。それが済んでから調べる。
    std::thread::sleep(Duration::from_millis(600));
    for _ in 0..10 {
        h.idle();
    }
    let half_second = Duration::from_millis(500);
    let mut failures = Vec::new();
    let mut check = |h: &mut Harness, label: &str| {
        let (delay, cause) = idle_repaint(h, NORMAL);
        // 点滅の分(0.3〜0.5 秒ごと)を除けば、止まっている画面は再描画を求めない。
        if delay < half_second && let Some(cause) = cause {
            // 依存クレートの絶対パスは CI のログに載せない。
            let file = cause.file.rsplit(['/', '\\']).next().unwrap_or(cause.file);
            failures.push(format!("{label}: {delay:?} ({file}:{})", cause.line));
        }
    };
    for command in VIEWS {
        h.app.run_command(command, Some(&ctx));
        check(&mut h, command);
    }
    // シェルの起動出力が、端末やその後の画面の再描画に紛れないようにする。
    h.app.terminal = crate::terminal::TerminalPanel::idle_for_test();
    h.app.run_command("view.toggleTerminal", Some(&ctx));
    check(&mut h, "terminal");
    assert!(h.app.terminal.has_focus(), "フォーカスのある端末を検査する");
    h.app.run_command("view.toggleTerminal", Some(&ctx));
    h.app.notify("通知です");
    check(&mut h, "toast");
    h.app.toasts.clear();
    // ポインターを置いたまま(行、アクティビティバー、タブ、ステータスバー、メニュー)。
    for (label, at) in [
        ("hover row", pos2(120.0, 120.0)),
        ("hover activity bar", pos2(24.0, 80.0)),
        ("hover tab", pos2(400.0, 50.0)),
        ("hover status bar", pos2(60.0, 790.0)),
        ("hover menu", pos2(80.0, 17.0)),
    ] {
        h.app.run_command("view.explorer", Some(&ctx));
        audit::pointer(&mut h, NORMAL, 1.0, at);
        check(&mut h, label);
    }
    audit::pointer(&mut h, NORMAL, 1.0, pos2(600.0, 400.0));
    // キーボードで部品を順に選んでも(輪が動いても)、落ち着く。
    for command in ["view.welcome", "view.settings"] {
        h.app.run_command(command, Some(&ctx));
        for _ in 0..12 {
            let tab = egui::Event::Key { key: egui::Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
            let shot = audit::shoot(&mut h, NORMAL, 1.0, vec![tab], 0.1);
            assert!(shot.id_clashes().is_empty());
        }
        check(&mut h, &format!("{command} keyboard focus"));
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

/// 1 フレームあたりの平均(ミリ秒)。毎フレームポインターを動かし、ホバーの動きも描かせる。
fn frame_cost(h: &mut Harness, frames: usize, from: Pos2, step: Vec2, scroll: f32) -> (f64, usize) {
    let settled = audit::settle(h, NORMAL, 1.0);
    let started = std::time::Instant::now();
    for i in 0..frames {
        let at = from + step * i as f32;
        let mut events = vec![egui::Event::PointerMoved(at)];
        if scroll != 0.0 {
            events.push(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, scroll),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers: egui::Modifiers::NONE,
            });
        }
        audit::shoot(h, NORMAL, 1.0, events, 0.016);
    }
    (started.elapsed().as_secs_f64() * 1000.0 / frames as f64, settled.shapes)
}

#[test]
fn a_big_explorer_and_many_tabs_stay_cheap_to_draw() {
    let ws = tricky_workspace("perf");
    for i in 0..5000 {
        ws.file(&format!("many/file_{i:05}.txt"), "");
    }
    let mut h = harness_with(&ws);
    let (base, base_shapes) = frame_cost(&mut h, 30, pos2(100.0, 200.0), vec2(3.0, 5.0), 0.0);

    h.app.explorer.reveal(&ws.0.join("many/file_04999.txt"));
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        let shot = audit::settle(&mut h, NORMAL, 1.0);
        if shot.find("file_04999.txt").is_some_and(|item| item.visible().is_positive()) { break; }
        assert!(std::time::Instant::now() < deadline, "Explorer did not reveal the last file");
        std::thread::sleep(Duration::from_millis(20));
    }
    let (explorer, explorer_shapes) = frame_cost(&mut h, 30, pos2(100.0, 150.0), vec2(0.0, 12.0), -40.0);
    let shot = audit::settle(&mut h, NORMAL, 1.0);
    assert!(shot.items.iter().any(|i| i.text.starts_with("file_049")), "5000 行の末尾まで届いた");

    open_many(&mut h, &ws, 100);
    let (tabs, tab_shapes) = frame_cost(&mut h, 30, pos2(330.0, 50.0), vec2(30.0, 0.0), 0.0);
    eprintln!("frame cost: baseline {base:.2} ms ({base_shapes} shapes), explorer 5000 rows {explorer:.2} ms ({explorer_shapes} shapes), 100 tabs {tabs:.2} ms ({tab_shapes} shapes)");
    // 描く図形の数は、見えている分だけ(行や枚数に比例しない)。
    assert!(explorer_shapes < base_shapes * 2 + 300, "{explorer_shapes} vs {base_shapes}");
    assert!(tab_shapes < base_shapes * 2 + 300, "100 枚のタブでも見える分だけ描く: {tab_shapes} vs {base_shapes}");
    // 時間: デバッグビルドは遅いので余裕を見る(リリースでは 1 桁 ms)。
    let budget = if cfg!(debug_assertions) { 60.0 } else { 8.0 };
    assert!(explorer < budget && tabs < budget, "{explorer:.2} / {tabs:.2} ms (上限 {budget})");
}


#[test]
fn extension_cards_with_many_languages_and_long_text_fit_the_sidebar() {
    let ws = tricky_workspace("cards");
    let plugins = ws.0.join("plugin-home");
    let mut manifest = String::from(
        "id = \"stress\"\nname = \"とても長い名前のプラグイン It Keeps Going And Going Forever And Ever\"\nversion = \"10.20.30\"\n\
         author = \"とても長い名前の作者 Someone With A Very Long Name\"\n\
         description = \"これはとても長い説明文です。サイドバーの幅に収まらない場合は折り返されます。日本語と English Mixed Words That Keep Going.\"\n\
         [[commands]]\nid = \"c\"\ntitle = \"分類: とても長い名前のコマンドのボタン\"\nfunction = \"run\"\n",
    );
    for i in 0..12 {
        manifest.push_str(&format!(
            "[[contributes.languages]]\nid = \"lang{i}\"\nname = \"Language Number {i} 日本語\"\nextensions = [\"l{i}\"]\ncolor = \"#{:02x}8a63\"\n",
            0x20 + i * 16
        ));
    }
    let dir = plugins.join("stress");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("plugin.toml"), manifest).unwrap();
    std::fs::write(dir.join("main.rhai"), "fn run() {}\n").unwrap();
    let mut h = harness_with(&ws);
    h.app.plugins.load(&plugins, &Default::default());
    assert_eq!(h.app.plugins.commands().len(), 1, "{:?}", h.app.plugins.log_lines());
    let ctx = h.ctx.clone();
    let mut failures = Vec::new();
    for name in ["Dark Modern", "One Dark", "Light Modern", "Solarized Light", "Paper"] {
        h.app.settings.theme = name.to_owned();
        h.app.apply_theme(&ctx);
        h.app.run_command("view.extensions", Some(&ctx));
        for (size, ppp) in [(SMALL, 1.0), (NORMAL, 1.0), (NORMAL, 2.0)] {
            let shot = audit::settle(&mut h, size, ppp);
            assert!(shot.find_containing("Language Number 0").is_some(), "{name}: 言語の名前が出ている");
            for i in shot.off_screen() {
                failures.push(format!("{name} {size:?} off screen {:?}", i.text));
            }
            for (a, b) in shot.overlaps() {
                failures.push(format!("{name} {size:?} overlap {:?} / {:?}", a.text, b.text));
            }
            for clash in shot.id_clashes() {
                failures.push(format!("{name} {size:?} {clash}"));
            }
            for i in shot.items.iter().filter(|i| judged(i)) {
                if let Some(ratio) = i.worst_contrast()
                    && ratio < 3.0
                {
                    failures.push(format!("{name} {size:?} contrast {ratio:.2} {:?}", i.text));
                }
            }
        }
    }
    failures.dedup();
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

/// 変更のある git のフォルダー。git が使えない環境では None。
fn git_workspace(tag: &str) -> Option<Workspace> {
    let ws = tricky_workspace(tag);
    let run = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(&ws.0)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .output()
            .ok()
            .filter(|o| o.status.success())
    };
    run(&["init", "-q"])?;
    run(&["add", "."])?;
    run(&["-c", "commit.gpgsign=false", "commit", "-q", "-m", "first"])?;
    // 変更(長い名前のファイルを含む)と、新しいファイル。
    ws.file(&format!("src/{LONG_ASCII}"), "fn changed() {}\n");
    ws.file(&format!("docs/{LONG_JAPANESE}"), "# 変更後\n");
    ws.file("src/new_file.rs", "fn n() {}\n");
    std::fs::remove_file(ws.0.join("tests/a.py")).ok();
    Some(ws)
}

#[test]
fn source_control_lists_long_names_without_overlap_and_stays_readable() {
    let Some(ws) = git_workspace("scm") else {
        eprintln!("git が使えないので飛ばします");
        return;
    };
    let mut h = harness_with(&ws);
    let ctx = h.ctx.clone();
    h.app.run_command("view.scm", Some(&ctx));
    for _ in 0..60 {
        h.idle();
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut failures = Vec::new();
    let mut listed = false;
    for name in ["Dark Modern", "Light Modern", "Solarized Light"] {
        h.app.settings.theme = name.to_owned();
        h.app.apply_theme(&ctx);
        for (size, ppp) in [(SMALL, 1.0), (NORMAL, 1.0), (NORMAL, 2.0)] {
            let shot = audit::settle(&mut h, size, ppp);
            listed |= shot.find_containing("new_file.rs").is_some();
            for i in shot.off_screen() {
                failures.push(format!("{name} {size:?} off screen {:?}", i.text));
            }
            for (a, b) in shot.overlaps() {
                failures.push(format!("{name} {size:?} overlap {:?} / {:?}", a.text, b.text));
            }
            for clash in shot.id_clashes() {
                failures.push(format!("{name} {size:?} {clash}"));
            }
            for i in shot.items.iter().filter(|i| judged(i)) {
                if let Some(ratio) = i.worst_contrast()
                    && ratio < 3.0
                {
                    failures.push(format!("{name} {size:?} contrast {ratio:.2} {:?}", i.text));
                }
            }
        }
    }
    assert!(listed, "変更の一覧に new_file.rs が出る");
    failures.dedup();
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}



#[test]
fn menus_open_inside_the_window_and_are_readable() {
    let ws = tricky_workspace("menus");
    let mut h = harness_with(&ws);
    let ctx = h.ctx.clone();
    let mut failures = Vec::new();
    for name in ["Dark Modern", "Light Modern", "Midnight"] {
        h.app.settings.theme = name.to_owned();
        h.app.apply_theme(&ctx);
        for (size, ppp, opener) in [(NORMAL, 1.0, "File"), (NORMAL, 2.0, "View"), (SMALL, 1.0, "≡"), (SMALL, 2.0, "≡")] {
            let shot = audit::settle(&mut h, size, ppp);
            let at = center_of(&shot, opener);
            audit::click(&mut h, size, ppp, at);
            let open = audit::settle(&mut h, size, ppp);
            // 開いたメニューに、項目と、ショートカットの欄が出ている。
            assert!(open.items.len() > shot.items.len() + 3, "{name} {size:?}: {opener} のメニューが開く");
            for i in open.off_screen() {
                failures.push(format!("{name} {size:?} x{ppp} [{opener}] off screen {:?} {:?}", i.text, i.visible()));
            }
            for clash in open.id_clashes() {
                failures.push(format!("{name} {size:?} {clash}"));
            }
            for i in open.items.iter().filter(|i| judged(i)) {
                if let Some(ratio) = i.worst_contrast()
                    && ratio < 3.0
                {
                    failures.push(format!("{name} {size:?} [{opener}] contrast {ratio:.2} {:?}", i.text));
                }
            }
            // メニューの外を押して閉じる。
            audit::click(&mut h, size, ppp, pos2(size.x - 20.0, size.y - 60.0));
            audit::settle(&mut h, size, ppp);
        }
    }
    failures.dedup();
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

#[test]
fn about_close_is_centered_and_dismisses_the_original_dialog() {
    let mut h = Harness::new();
    let ctx = h.ctx.clone();
    for theme in ["Dark Modern", "Nord", "Light Modern"] {
        h.app.settings.theme = theme.to_owned();
        h.app.apply_theme(&ctx);
        for (size, ppp) in [(SMALL, 1.0), (SMALL, 2.0), (NORMAL, 1.0)] {
            h.app.run_command("help.about", Some(&ctx));
            let shot = audit::settle(&mut h, size, ppp);
            let title = center_of(&shot, "RustCode");
            let version = center_of(&shot, &format!("Version {}", env!("CARGO_PKG_VERSION")));
            let close = center_of(&shot, "Close");
            assert!((close.x - title.x).abs() <= 2.0, "{theme} {size:?} x{ppp}: close {close:?}, title {title:?}");
            assert!(close.y > version.y);
            assert!(shot.find("A code editor built with Rust and egui.").is_some());
            assert!(shot.find("Plugins can be written as Rhai scripts or in other languages.").is_some());
            audit::click(&mut h, size, ppp, close);
            audit::settle(&mut h, size, ppp);
            assert!(h.app.dialog.is_none(), "{theme} x{ppp}: Close must dismiss");
        }
    }
}

#[test]
fn the_new_plugin_and_other_dialogs_fit_and_are_readable() {
    let ws = tricky_workspace("dialogs");
    let mut h = harness_with(&ws);
    let ctx = h.ctx.clone();
    let mut failures = Vec::new();
    for name in ["Dark Modern", "Paper"] {
        h.app.settings.theme = name.to_owned();
        h.app.apply_theme(&ctx);
        for command in ["plugins.create", "help.shortcuts", "help.about", "file.openRecent", "preferences.theme"] {
            for (size, ppp) in [(SMALL, 1.0), (SMALL, 2.0), (NORMAL, 1.0)] {
                h.app.run_command(command, Some(&ctx));
                let shot = audit::settle(&mut h, size, ppp);
                if command == "plugins.create" {
                    assert!(shot.find("Cancel").is_some(), "プラグインの作成の画面が出る");
                } else if command == "preferences.theme" {
                    assert!(h.app.palette.choosing_theme(), "the theme picker must be open");
                }
                for i in shot.off_screen() {
                    failures.push(format!("{name} {size:?} x{ppp} [{command}] off screen {:?} {:?}", i.text, i.visible()));
                }
                for clash in shot.id_clashes() {
                    failures.push(format!("{name} {command} {clash}"));
                }
                for i in shot.items.iter().filter(|i| judged(i)) {
                    if let Some(ratio) = i.worst_contrast()
                        && ratio < 3.0
                    {
                        failures.push(format!("{name} {size:?} [{command}] contrast {ratio:.2} {:?}", i.text));
                    }
                }
                h.press(egui::Key::Escape, egui::Modifiers::NONE);
                h.app.dialog = None;
                h.app.palette.close();
                audit::settle(&mut h, size, ppp);
            }
        }
    }
    failures.dedup();
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

#[test]
fn watermark_shortcut_ink_is_readable_on_its_badge() {
    let ws = Workspace::new("watermark-shortcut");
    let mut h = harness_with(&ws);
    h.app.close_all();
    let builtin = Theme::builtin().into_iter().find(|theme| theme.name == "Light Modern").unwrap();
    let key = crate::shortcuts::shown(&h.app.settings.shortcut_overrides, "workbench.commandPalette").into_owned();
    for theme in [Theme::dark_modern(), builtin] {
        h.app.settings.theme.clone_from(&theme.name);
        h.app.apply_theme(&h.ctx);
        let shot = audit::settle(&mut h, NORMAL, 1.0);
        let item = shot.find(&key).expect("workspace shortcut badge");
        let ratio = item.worst_contrast().expect("painted badge background");
        assert!(ratio >= 4.49, "{}: {ratio}", theme.name);
    }
}

#[test]
fn recent_folder_names_and_paths_have_ellipsis_on_the_welcome_page() {
    let ws = Workspace::new("recent-ellipsis");
    let mut h = harness_with(&ws);
    let parent = ws.0.join("long-parent-directory-used-to-test-the-welcome-page-ellipsis-instead-of-clipping");
    let name = "long-project-name-for-welcome-page-ellipsis-with-enough-text-to-overflow-even-without-language-icons-日本語-文字列-追加テスト";
    let folder = parent.join(name);
    std::fs::create_dir_all(&folder).unwrap();
    let short = parent.join("compact-project");
    std::fs::create_dir_all(&short).unwrap();
    for marker in ["Cargo.toml", "package.json", "pyproject.toml"] {
        // These files must not reserve language icon space in the recent row.
        std::fs::write(short.join(marker), "").unwrap();
    }
    h.app.settings.recent_folders = vec![folder, short];
    let ctx = h.ctx.clone();
    h.app.run_command("view.welcome", Some(&ctx));
    // Keep the narrow page tall enough to actually show the recent rows below the cards.
    for size in [NORMAL, vec2(640.0, 1000.0)] {
        let shot = audit::settle(&mut h, size, 1.0);
        for label in [name, parent.to_str().unwrap()] {
            assert!(shot.items.iter().any(|i| i.text == label && i.elided && i.visible().is_positive()),
                "{size:?}: {label} should be elided");
        }
        assert!(shot.items.iter().any(|i| i.text == "compact-project" && !i.elided && i.visible().is_positive()),
            "{size:?}: the short project name should fit");
    }
}
