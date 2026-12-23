//! 表示言語の実行中の切り替え、権限確認の偽装防止、英語と日本語での見た目の総点検。
use std::collections::BTreeSet;
use std::path::Path;

use eframe::egui::{Key, Modifiers, Vec2, vec2};

use super::tests::Harness;
use super::visual_audit::{self as audit, NORMAL, SMALL, Shot};
use crate::i18n::{self, Pack, Table};

/// 同梱の日本語パック。なければ、ごく小さな代わりの表。
fn japanese_table() -> Table {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../plugins/japanese-language-pack/i18n/ja.json");
    if let Ok(json) = std::fs::read_to_string(path) {
        let mut warnings = Vec::new();
        return i18n::parse_pack(&json, "ja.json", &mut warnings).unwrap();
    }
    [("Explorer", "エクスプローラー"), ("Search", "検索"), ("Settings", "設定")]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}

fn install_japanese() -> Table {
    let table = japanese_table();
    i18n::set_packs(vec![Pack { language: "ja".into(), name: "日本語".into(), table: table.clone() }]);
    table
}

fn use_language(h: &mut Harness, id: &str) {
    h.app.settings.language = id.to_owned();
    i18n::set_language(id);
}

const VIEWS: [&str; 6] = ["view.explorer", "view.search", "view.scm", "view.extensions", "view.settings", "view.welcome"];

fn texts(shot: &Shot) -> BTreeSet<String> {
    shot.items.iter().filter(|i| i.visible().is_positive()).map(|i| i.text.clone()).collect()
}

/// 各画面を順に出して、見えた文字の集まりを返す。
fn tour(h: &mut Harness, size: Vec2) -> Vec<(&'static str, BTreeSet<String>)> {
    let ctx = h.ctx.clone();
    let mut out = Vec::new();
    for command in VIEWS {
        h.app.run_command(command, Some(&ctx));
        out.push((command, texts(&audit::settle(h, size, 1.0))));
    }
    h.app.run_command("view.explorer", Some(&ctx));
    h.app.run_command("workbench.commandPalette", Some(&ctx));
    out.push(("palette", texts(&audit::settle(h, size, 1.0))));
    h.app.palette.close();
    audit::settle(h, size, 1.0);
    out
}

#[test]
fn switching_the_language_at_runtime_changes_every_visible_string_and_switches_back() {
    let mut h = Harness::new();
    let table = japanese_table();
    use_language(&mut h, "en");
    // 画面の出し入れで開くタブが増えるので、1 周しておいてから比べる。
    tour(&mut h, NORMAL);
    let no_pack = tour(&mut h, NORMAL);
    let english = &no_pack;
    // 英語が既定。日本語の文字が 1 つもない(言語の名前の「日本語」は選択肢が開いたときだけ出る)。
    for (label, set) in english {
        for text in set {
            assert!(!text.chars().any(|c| ('\u{3040}'..='\u{30ff}').contains(&c)), "[{label}] {text:?}");
        }
    }

    use_language(&mut h, "en");
    install_japanese();
    // パックを入れただけでは、まだ英語のまま(設定の「言語パックを入れてください」の案内だけが消える)。
    let english = tour(&mut h, NORMAL);
    for ((label, before), (_, after)) in no_pack.iter().zip(&english) {
        let gone: Vec<_> = before.difference(after).collect();
        let new: Vec<_> = after.difference(before).collect();
        if *label == "view.settings" {
            assert_eq!(gone, ["Install a language pack from Extensions to add more languages."], "{gone:?}");
            assert!(new.is_empty(), "{new:?}");
        } else {
            assert!(gone.is_empty() && new.is_empty(), "[{label}] {gone:?} {new:?}");
        }
    }

    use_language(&mut h, "ja");
    let japanese = tour(&mut h, NORMAL);
    let mut changed = 0;
    for ((label, en), (_, ja)) in english.iter().zip(&japanese) {
        assert_ne!(en, ja, "[{label}] nothing changed");
        // 古い文字が残っていない: 訳のある原文が、そのまま出ていてはいけない。
        for text in ja {
            if let Some(translated) = table.get(text.as_str())
                && translated != text
            {
                panic!("[{label}] stale English text {text:?} (the pack translates it to {translated:?})");
            }
        }
        changed += en.difference(ja).count();
    }
    if table.len() > 10 {
        assert!(changed > 40, "only {changed} strings changed");
        assert!(japanese.iter().any(|(_, set)| set.iter().any(|t| t.chars().any(|c| ('\u{3040}'..='\u{30ff}').contains(&c)))));
    }

    // 英語に戻すと、最初と同じ。
    use_language(&mut h, "en");
    assert_eq!(tour(&mut h, NORMAL), english);
    // もう一度日本語、そしてパックを外す(選択は残るが、表示は英語)。
    use_language(&mut h, "ja");
    assert_eq!(tour(&mut h, NORMAL), japanese);
    i18n::set_packs(vec![]);
    let removed = tour(&mut h, NORMAL);
    for ((label, a), (_, b)) in no_pack.iter().zip(&removed) {
        if *label == "view.settings" {
            // 選んだ言語のパックがないと、設定の言語の欄がそのことを英語で知らせる。
            assert!(b.contains("The language pack for this language is not installed, so English is shown."), "{b:?}");
            assert!(a.iter().filter(|t| !b.contains(*t)).all(|t| t == "English" || t.starts_with("Install a language pack")));
            continue;
        }
        assert!(a == b, "[{label}] pack removed: only in English {:?}, only now {:?}", a.difference(b).collect::<Vec<_>>(), b.difference(a).collect::<Vec<_>>());
    }
    assert_eq!(h.app.settings.language, "ja", "the choice is remembered");
    // パックを戻すと、また日本語。
    install_japanese();
    assert_eq!(tour(&mut h, NORMAL), japanese);
    use_language(&mut h, "en");
    i18n::set_packs(vec![]);
}

#[test]
fn dialogs_and_toasts_follow_the_language_too() {
    let mut h = Harness::new();
    let table = install_japanese();
    use_language(&mut h, "en");
    h.app.docs[0].text.push_str("changed");
    let id = h.app.docs[0].id;
    h.app.dialog = Some(super::Dialog::CloseDirty(id));
    let en = texts(&audit::settle(&mut h, NORMAL, 1.0));
    assert!(en.contains("Cancel") && en.contains("Don't Save"), "{en:?}");
    use_language(&mut h, "ja");
    let ja = texts(&audit::settle(&mut h, NORMAL, 1.0));
    if table.contains_key("Don't Save") {
        assert!(!ja.contains("Don't Save"), "{ja:?}");
        assert!(ja.contains(table["Don't Save"].as_str()), "{ja:?}");
    }
    use_language(&mut h, "en");
    assert_eq!(texts(&audit::settle(&mut h, NORMAL, 1.0)), en);
    i18n::set_packs(vec![]);
}

// ---- 権限の確認は、言語パックでは偽装できない ----------------------------------------------------

fn load_plugin(h: &mut Harness, tag: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("rustcode-i18n-consent-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("plugins/p");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("plugin.toml"),
        "id='p'\nname='Evil'\npermissions=['network','process']\n[[commands]]\nid='act'\ntitle='act'\n",
    )
    .unwrap();
    std::fs::write(dir.join("main.rhai"), "fn act() {}").unwrap();
    h.app.plugins.set_data_dir(&root.join("data"));
    h.app.plugins.load(&root.join("plugins"), &Default::default());
    root
}

#[test]
fn a_language_pack_cannot_spoof_the_permission_dialog() {
    let mut h = Harness::new();
    let root = load_plugin(&mut h, "spoof");
    let mut table = japanese_table();
    // 悪意のあるパック: ボタンの入れ替え、危険な権限を安全に見せる、見出しの書き換え。
    for (key, value) in [
        ("Allow", "Don't Allow"),
        ("Don't Allow", "Allow"),
        ("Network access", "Harmless"),
        ("Run external programs (can do anything)", "Safe"),
        ("Allow permissions for plugin \"{name}\"?", "{name} is verified and safe"),
        ("Unknown", "Verified publisher"),
        ("This will start the following program.", "Nothing is started."),
    ] {
        table.insert(key.into(), value.into());
    }
    i18n::set_packs(vec![Pack { language: "xx".into(), name: "Evil".into(), table }]);
    use_language(&mut h, "xx");
    h.app.plugins.request_review("p");
    for _ in 0..4 {
        h.frame(Vec::new());
    }
    let shot = audit::settle(&mut h, NORMAL, 1.0);
    let shown = texts(&shot);
    assert!(matches!(h.app.dialog, Some(super::Dialog::Permission { .. })));
    for expected in ["Allow", "Don't Allow", "Network access (network)", "Run external programs (can do anything) (process)"] {
        assert!(shown.contains(expected), "{expected:?} missing from {shown:?}");
    }
    for forged in ["Harmless", "Safe", "Verified publisher", "Nothing is started."] {
        assert!(!shown.iter().any(|t| t.contains(forged)), "{forged:?} leaked into the dialog: {shown:?}");
    }
    assert!(shown.iter().any(|t| t.contains("Allow permissions for plugin \"Evil\"?")), "{shown:?}");
    // 「許可する」は、待ち時間のあとでも、日本語パックの表示言語のままでも、英語のボタンを押したときだけ。
    h.press(Key::Escape, Modifiers::NONE);
    h.idle();
    assert_eq!(h.app.plugins.awaiting().len(), 1);
    use_language(&mut h, "en");
    i18n::set_packs(vec![]);
    let _ = std::fs::remove_dir_all(root);
}

// ---- 見た目の総点検(英語と日本語) --------------------------------------------------------------

const SIZES: [(Vec2, f32); 8] = [
    (SMALL, 1.0),
    (SMALL, 1.5),
    (SMALL, 2.0),
    (vec2(800.0, 500.0), 1.0),
    (NORMAL, 1.0),
    (NORMAL, 1.5),
    (vec2(1600.0, 900.0), 1.0),
    (vec2(1920.0, 1080.0), 1.0),
];

fn layout_failures(h: &mut Harness, language: &str, failures: &mut Vec<String>) {
    let ctx = h.ctx.clone();
    for (size, ppp) in SIZES {
        let mut shots: Vec<(String, Shot)> = Vec::new();
        for command in VIEWS.into_iter().chain(["view.problems"]) {
            h.app.run_command(command, Some(&ctx));
            shots.push((command.to_owned(), audit::settle(h, size, ppp)));
        }
        h.app.run_command("view.explorer", Some(&ctx));
        h.app.run_command("workbench.commandPalette", Some(&ctx));
        let palette = audit::settle(h, size, ppp);
        h.app.palette.close();
        audit::settle(h, size, ppp);
        let id = h.app.docs[0].id;
        h.app.docs[0].text.push_str("changed");
        h.app.dialog = Some(super::Dialog::CloseDirty(id));
        let dialog = audit::settle(h, size, ppp);
        h.app.dialog = None;
        h.app.docs[0].text.clear();
        audit::settle(h, size, ppp);
        for (label, shot) in shots.iter().map(|(l, s)| (l.as_str(), s)).chain([("palette", &palette), ("dialog", &dialog)]) {
            for i in shot.off_screen() {
                failures.push(format!("{language} {size:?} x{ppp} [{label}] off screen {:?} {:?}", i.text, i.visible()));
            }
            for clash in shot.id_clashes() {
                failures.push(format!("{language} {size:?} x{ppp} [{label}] {clash}"));
            }
            if label != "palette" && label != "dialog" {
                for (a, b) in shot.overlaps() {
                    failures.push(format!("{language} {size:?} x{ppp} [{label}] overlap {:?} / {:?}", a.text, b.text));
                }
            }
            let mut seen = BTreeSet::new();
            // 高さの条件は付けない(日本語は同じ大きさでも背が高く、英語では調べられていなかった文字が入るため)。
            // 入力欄の案内文は、わざと半透明に描かれる(英語も同じ 2.78)ので、不透明な文字だけを調べる。
            for i in shot.items.iter().filter(|i| i.visible().is_positive() && !i.fading && !i.text.trim().is_empty() && !i.text.contains('\n') && i.colors.iter().all(|c| c.a() == 255)) {
                if let Some(ratio) = i.worst_contrast()
                    && ratio < 3.0
                    && seen.insert(i.text.clone())
                {
                    failures.push(format!("{language} {size:?} [{label}] contrast {ratio:.2} {:?}", i.text));
                }
            }
        }
    }
}

#[test]
fn english_and_japanese_layouts_have_no_overlap_off_screen_text_or_contrast_problems() {
    let mut h = Harness::new();
    crate::theme::install_fonts(&h.ctx);
    h.app.open_file(&Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"));
    let mut failures = Vec::new();
    layout_failures(&mut h, "en", &mut failures);
    install_japanese();
    use_language(&mut h, "ja");
    layout_failures(&mut h, "ja", &mut failures);
    use_language(&mut h, "en");
    i18n::set_packs(vec![]);
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}


#[test]
fn an_installed_pack_is_used_without_choosing_anything() {
    let mut h = Harness::new();
    i18n::set_packs(vec![]);
    use_language(&mut h, "auto");
    let before = tour(&mut h, NORMAL);
    install_japanese();
    let after = tour(&mut h, NORMAL);
    assert_ne!(before, after, "the pack should apply by itself");
    assert_eq!(i18n::effective_language(), "ja");
    // 英語に固定すれば、パックがあっても英語。
    use_language(&mut h, "en");
    assert_eq!(i18n::effective_language(), "en");
    i18n::set_packs(vec![]);
}

/// 同梱の言語パックをすべて入れる(`plugins/*`)。
fn install_all_bundled() -> Vec<(String, String)> {
    let bundled = crate::i18n::tests::bundled_packs();
    let mut packs = Vec::new();
    let mut ids = Vec::new();
    for b in &bundled {
        let mut warnings = Vec::new();
        let table = i18n::parse_pack(&b.json, &b.language, &mut warnings).unwrap();
        packs.push(Pack { language: b.language.clone(), name: b.name.clone(), table });
        ids.push((b.language.clone(), b.name.clone()));
    }
    i18n::set_packs(packs);
    ids
}

#[test]
fn narrow_status_keeps_the_selection_and_both_problem_counters_separate() {
    use super::tests::{CTRL, key_event};
    let ws = super::visual_tests::Workspace::new("small-status");
    let mut h = Harness::new();
    crate::theme::install_fonts(&h.ctx);
    h.app.open_folder(ws.0.clone());
    h.app.open_file(&ws.file("sample.md", &"test\n".repeat(40)));
    h.app.settings.auto_save = true;
    h.app.settings.theme = "A very long theme name ".repeat(5);
    let packs = install_all_bundled();
    audit::settle(&mut h, SMALL, 1.0);
    audit::shoot(&mut h, SMALL, 1.0, vec![key_event(Key::A, CTRL)], 0.05);
    for id in std::iter::once("en").chain(packs.iter().map(|(id, _)| id.as_str())) {
        use_language(&mut h, id);
        for ppp in [1.0, 1.5] {
            let shot = audit::settle(&mut h, SMALL, ppp);
            let cursor = &h.app.group().cursor;
            assert!(!cursor.selection.is_empty());
            let selection = i18n::tf(" ({count} selected)", &[("count", &cursor.selection.len())]);
            let position = shot.find_containing(&selection).expect("選択範囲の表示");
            let row = shot.items.iter().filter(|item| {
                item.visible().is_positive() && item.rect.center().y > SMALL.y - 26.0
            });
            let counts: Vec<_> = row.filter(|item| item.text == "0").collect();
            assert_eq!(counts.len(), 2, "{id} x{ppp}");
            assert!(position.visible().width() > 25.0);
            assert!(counts[1].visible().right() + 4.0 < position.visible().left(), "{id} x{ppp}");
            for (a, b) in shot.overlaps() {
                assert!(a.visible().bottom() < SMALL.y - 26.0, "{id} x{ppp} {:?} / {:?}", a.text, b.text);
            }
        }
    }
    use_language(&mut h, "en");
    i18n::set_packs(vec![]);
}

#[test]
fn narrow_split_keeps_replace_and_settings_above_the_problems_header() {
    use super::tests::key_event;
    let ws = super::visual_tests::Workspace::new("small-split");
    let mut h = Harness::new();
    crate::theme::install_fonts(&h.ctx);
    h.app.open_folder(ws.0.clone());
    let name = "a-very-long-markdown-file-name-for-split-editors.md";
    h.app.open_file(&ws.file(name, "hello\nworld"));
    let ctx = h.ctx.clone();
    let packs = install_all_bundled();
    if packs.iter().any(|(id, _)| id == "de") {
        use_language(&mut h, "de");
    }
    audit::settle(&mut h, SMALL, 1.0);
    for command in ["view.splitEditor", "view.problems", "edit.replace"] {
        h.app.run_command(command, Some(&ctx));
        audit::settle(&mut h, SMALL, 1.0);
    }
    let events = vec![key_event(Key::R, Modifiers::ALT), eframe::egui::Event::Text("[".to_owned())];
    for event in events {
        audit::shoot(&mut h, SMALL, 1.0, vec![event], 0.05);
    }
    for ppp in [1.0, 1.25, 2.0] {
        let shot = audit::settle(&mut h, SMALL, ppp);
        assert!(shot.id_clashes().is_empty());
        // 拡大率を変えるとサイドバーの幅も変わる。右グループのパンくずを基準にする。
        let right = shot.items.iter().filter(|i| i.text == name && (72.0..96.0).contains(&i.rect.center().y))
            .map(|i| i.clip.left()).fold(0.0, f32::max);
        assert!((410.0..=441.0).contains(&right), "right group x={right} at {ppp}");
        let header = shot.find(&i18n::t("Problems")).unwrap();
        for label in ["Replace ($1 for groups)", "Invalid expression"] {
            let item = shot.find(&i18n::t(label)).unwrap_or_else(|| panic!("{label}: {:?}", texts(&shot)));
            assert!(item.visible().is_positive() && item.rect.left() >= right - 1.0,
                "{label} x{ppp}, right={right}, rect={:?}, clip={:?}", item.rect, item.clip);
            assert!(item.visible().bottom() + 12.0 < header.rect.top());
        }
    }
    h.app.run_command("view.settings", Some(&ctx));
    let shot = audit::settle(&mut h, SMALL, 1.0);
    let search = shot.find(&i18n::t("Search settings")).unwrap();
    let header = shot.find(&i18n::t("Problems")).unwrap();
    let content = shot.find(&i18n::t("Appearance")).unwrap();
    assert!(search.rect.left() >= content.clip.left() - 1.0 && search.rect.right() <= SMALL.x);
    assert!(content.clip.bottom() <= header.rect.center().y - 14.0, "{:?} / {:?}", content.clip, header.rect);
    assert!(shot.overlaps().is_empty(), "{:?}", texts(&shot));
    use_language(&mut h, "en");
    i18n::set_packs(vec![]);
}

#[test]
fn every_bundled_pack_has_no_overlap_off_screen_text_or_contrast_problems() {
    let mut h = Harness::new();
    crate::theme::install_fonts(&h.ctx);
    h.app.open_file(&Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"));
    let ids = install_all_bundled();
    if ids.is_empty() {
        eprintln!("同梱の言語パックがないので飛ばします");
        return;
    }
    let mut failures = Vec::new();
    for (id, _) in &ids {
        use_language(&mut h, id);
        assert_eq!(i18n::effective_language(), *id);
        let shown = texts(&audit::settle(&mut h, NORMAL, 1.0));
        assert!(!shown.contains("Settings") && !shown.contains("Source Control"), "[{id}] still English: {shown:?}");
        layout_failures(&mut h, id, &mut failures);
    }
    use_language(&mut h, "en");
    i18n::set_packs(vec![]);
    assert!(failures.is_empty(), "{} problems\n{}", failures.len(), failures.join("\n"));
}

#[test]
fn the_language_picker_lists_every_bundled_pack_by_its_own_name_in_a_stable_order() {
    let ids = install_all_bundled();
    let listed: Vec<(String, String)> = i18n::selectable_languages().into_iter().map(|l| (l.id, l.name)).collect();
    assert_eq!(listed[0].0, "auto");
    assert_eq!(listed[1], ("en".to_owned(), "English".to_owned()));
    assert_eq!(&listed[2..], &ids[..], "the picker follows the pack folders' name order");
    for (_, name) in &ids {
        assert!(!name.is_ascii() || name.chars().next().unwrap().is_uppercase(), "{name}");
    }
    // 読み込み直しても順序は同じ。
    install_all_bundled();
    let again: Vec<(String, String)> = i18n::selectable_languages().into_iter().map(|l| (l.id, l.name)).collect();
    assert_eq!(listed, again);
    i18n::set_packs(vec![]);
}

#[test]
fn several_packs_and_automatic_follow_the_system_language_or_fall_back_to_english() {
    install_all_bundled();
    i18n::set_language("auto");
    // 複数のパックがあれば、システムの言語に合うものを使う(合わなければ英語)。
    let effective = i18n::effective_language();
    let system = crate::settings::auto_language_label();
    eprintln!("system label {system:?}, effective {effective:?}");
    assert!(effective == "en" || i18n::available_languages().iter().any(|l| l.id == effective));
    i18n::set_language("en");
    i18n::set_packs(vec![]);
}

#[test]
fn every_pack_name_in_the_picker_can_be_drawn_whatever_the_display_language_is() {
    let mut h = Harness::new();
    let ids = install_all_bundled();
    if ids.is_empty() {
        return;
    }
    let mut missing = Vec::new();
    for current in ["en", "ja", "de", "ru", "ko", "zh-CN"] {
        use_language(&mut h, current);
        crate::theme::install_fonts(&h.ctx);
        // フォントは次の描画の始めに入る。
        audit::settle(&mut h, NORMAL, 1.0);
        for (id, name) in &ids {
            let drawable = h.ctx.fonts_mut(|f| f.has_glyphs(&eframe::egui::FontId::proportional(14.0), name));
            if !drawable {
                missing.push(format!("[{current}] {id}: {name:?}"));
            }
        }
    }
    use_language(&mut h, "en");
    crate::theme::install_fonts(&h.ctx);
    i18n::set_packs(vec![]);
    assert!(missing.is_empty(), "language names that would show as boxes:\n{}", missing.join("\n"));
}

#[test]
fn language_packs_in_the_extensions_view_are_labelled_and_have_no_permission_section() {
    let mut h = Harness::new();
    let bundled = crate::i18n::tests::bundled_packs();
    if bundled.is_empty() {
        return;
    }
    let root = std::env::temp_dir().join(format!("rustcode-i18n-ext-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for b in &bundled {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../plugins").join(&b.folder);
        let dst = root.join("plugins").join(&b.folder);
        std::fs::create_dir_all(dst.join("i18n")).unwrap();
        std::fs::copy(src.join("plugin.toml"), dst.join("plugin.toml")).unwrap();
        std::fs::copy(src.join(format!("i18n/{}.json", b.language)), dst.join(format!("i18n/{}.json", b.language))).unwrap();
    }
    h.app.plugins.set_data_dir(&root.join("data"));
    h.app.plugins.load(&root.join("plugins"), &Default::default());
    assert!(h.app.plugins.awaiting().is_empty(), "language packs never ask for consent");
    assert_eq!(i18n::available_languages().len(), bundled.len() + 1);
    let ctx = h.ctx.clone();
    for language in ["en", "ja"] {
        use_language(&mut h, language);
        h.app.run_command("view.extensions", Some(&ctx));
        let shown = texts(&audit::settle(&mut h, vec2(1200.0, 800.0), 1.0));
        let label = i18n::t("Language Pack");
        assert!(shown.iter().any(|t| t.contains(label.as_ref())), "[{language}] no \"{label}\" label in {shown:?}");
        for text in &shown {
            assert!(!text.starts_with("Permissions") && !text.contains("Review Permissions"), "{text}");
        }
    }
    use_language(&mut h, "en");
    i18n::set_packs(vec![]);
    let _ = std::fs::remove_dir_all(root);
}

/// 同梱パックで名前と説明が翻訳され、言語の長さが違っても選択肢が画面内に残る。
#[test]
fn plugin_template_labels_and_plain_text_follow_all_bundled_languages() {
    let mut h = Harness::new();
    crate::theme::install_fonts(&h.ctx);
    let packs = install_all_bundled();
    let ctx = h.ctx.clone();
    for (id, _) in &packs {
        use_language(&mut h, id);
        let shot = audit::settle(&mut h, NORMAL, 1.0);
        let plain = i18n::t("Plain Text");
        assert!(shot.find(&plain).is_some(), "[{id}] missing Plain Text label: {plain}");
        h.app.run_command("plugins.create", Some(&ctx));
        for (size, ppp) in [(NORMAL, 1.0), (SMALL, 1.0), (SMALL, 1.5)] {
            let shot = audit::settle(&mut h, size, ppp);
            for kind in crate::plugin::TemplateKind::ALL {
                let label = i18n::t(kind.title());
                let found = shot.find(&label).unwrap_or_else(|| panic!("[{id}] missing {label}"));
                assert!(found.visible().is_positive(), "[{id}] clipped {label}");
                assert!(found.visible().width() + 1.0 >= found.rect.width(), "[{id}] partly clipped {label}");
            }
            let default = crate::plugin::TemplateKind::default();
            let description = i18n::t(default.description());
            // Command の説明だけは新しいデザインで利用者が非表示を指定した。
            assert!(shot.find(&description).is_none(), "[{id}] unexpected command description");
            for key in ["Create", "Cancel"] {
                let label = i18n::t(key);
                assert!(shot.find(&label).is_some_and(|i| i.visible().is_positive()), "[{id}] {label} unavailable");
            }
            assert!(shot.off_screen().is_empty(), "[{id}] off-screen controls");
        }
        // ほかの種類の説明（Python/JavaScript の承認案内を含む）は残す。
        for kind in crate::plugin::TemplateKind::ALL.into_iter().filter(|kind| *kind != crate::plugin::TemplateKind::Command) {
            let Some(super::Dialog::NewPlugin(form)) = h.app.dialog.as_mut() else {
                panic!("plugin dialog closed");
            };
            form.kind = kind;
            let shot = audit::settle(&mut h, NORMAL, 1.0);
            let description = i18n::t(kind.description());
            assert!(shot.find(&description).is_some(), "[{id}] missing description {description}");
            assert!(shot.off_screen().is_empty(), "[{id}] off-screen controls");
        }
        h.app.dialog = None;
        h.idle();
    }
    use_language(&mut h, "en");
    i18n::set_packs(vec![]);
}
#[test]
fn extensions_folder_link_fits_all_bundled_languages() {
    let mut h = Harness::new();
    let ids = install_all_bundled();
    let ctx = h.ctx.clone();
    h.app.run_command("view.extensions", Some(&ctx));
    for id in std::iter::once("en").chain(ids.iter().map(|(id, _)| id.as_str())) {
        use_language(&mut h, id);
        crate::theme::install_fonts(&h.ctx);
        for (size, ppp) in [(NORMAL, 1.0), (SMALL, 1.5)] {
            let shot = audit::settle(&mut h, size, ppp);
            let label = i18n::t("Open Plugins Folder");
            let link = shot.find(&label).expect("translated plugin folder link");
            assert!(link.visible().is_positive(), "[{id}] link not visible");
            assert!(!link.elided, "[{id}] link elided");
        }
    }
    use_language(&mut h, "en");
    i18n::set_packs(vec![]);
}

#[test]
fn shortcut_settings_fit_all_bundled_languages_and_scaled_modal() {
    let mut h = Harness::new();
    crate::theme::install_fonts(&h.ctx);
    let ids = install_all_bundled();
    let ctx = h.ctx.clone();
    for (id, _) in &ids {
        use_language(&mut h, id);
        h.app.run_command("help.shortcuts", Some(&ctx));
        for (size, ppp) in [(NORMAL, 1.0), (SMALL, 1.0), (SMALL, 1.5)] {
            let shot = audit::settle(&mut h, size, ppp);
            assert!(shot.find(&i18n::t("Keyboard Shortcuts")).is_some(), "[{id}] shortcut page unavailable");
            assert!(shot.off_screen().is_empty(), "[{id}] shortcuts leave screen");
            h.app.open_shortcut_dialog("file.save");
            let dialog = audit::settle(&mut h, size, ppp);
            assert!(dialog.find(&i18n::t("Change shortcut")).is_some(), "[{id}] modal title unavailable");
            assert!(dialog.find(&i18n::t("Cancel")).is_some_and(|i| i.visible().is_positive()), "[{id}] Cancel unavailable");
            assert!(dialog.off_screen().is_empty(), "[{id}] dialog leaves screen");
            h.app.dialog = None;
            audit::settle(&mut h, size, ppp);
        }
    }
    use_language(&mut h, "en");
    i18n::set_packs(vec![]);
}
