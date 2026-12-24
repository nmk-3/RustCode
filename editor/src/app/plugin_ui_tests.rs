//! プラグインの画面(画面・ダイアログ・メニュー・ステータス・設定・飾り・問題)の、アプリ全体を動かすテスト。
use std::path::PathBuf;

use eframe::egui::{Event, Key, Modifiers, PointerButton, Pos2};
use serde_json::json;

use super::tests::Harness;
use super::*;
use crate::ui::{BottomTab, View};

struct Temp(PathBuf);

impl Temp {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("rustcode-pluginui-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("plugins/p")).unwrap();
        Self(dir)
    }

    /// コマンド act を持つプラグイン p(名前は「試験」)を読み込む。`extra` は plugin.toml の先頭に足す。
    fn load(&self, h: &mut Harness, extra: &str, script: &str) {
        let dir = self.0.join("plugins/p");
        let manifest = format!("id='p'\nname='試験'\n{extra}\n[[commands]]\nid='act'\ntitle='act'\n");
        std::fs::write(dir.join("plugin.toml"), manifest).unwrap();
        std::fs::write(dir.join("main.rhai"), script).unwrap();
        h.app.plugins.load(&self.0.join("plugins"), &Default::default());
    }

    fn file(&self, name: &str, text: &str) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, text).unwrap();
        path
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        crate::paths::remove_dir_retrying(&self.0);
    }
}

fn click(h: &mut Harness, pos: Pos2) {
    for pressed in [true, false] {
        h.frame(vec![
            Event::PointerMoved(pos),
            Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE },
        ]);
    }
    h.idle();
}

fn run(h: &mut Harness, command: &str) {
    let ctx = h.ctx.clone();
    h.app.run_command(command, Some(&ctx));
    h.idle();
}

fn toast(h: &Harness, text: &str) -> bool {
    h.app.toasts.iter().any(|t| t.0.message == text)
}

const VIEW: &str = "[[contributes.views]]\nid='v'\ntitle='画面'\nicon='bug'\n";

#[test]
fn a_sidebar_view_draws_its_widgets_and_buttons_run_commands() {
    let temp = Temp::new("view");
    let mut h = Harness::new();
    temp.load(
        &mut h,
        VIEW,
        r#"fn act() { notify("押された"); }
           fn on_ui(e) {
               if e.kind == "open" {
                   set_view("v", [
                       #{ type: "heading", text: "見出しです" },
                       #{ type: "button", text: "押す", command: "act", primary: true },
                       #{ type: "section", title: "詳細", children: [#{ type: "label", text: "中身です" }] },
                   ]);
               }
           }"#,
    );
    let key = h.app.plugins.views()[0].key;
    h.app.show_plugin_view(key);
    h.idle();
    assert!(h.app.sidebar == Some(View::Plugin(key)));
    assert!(h.text_position("見出しです").is_some());
    assert!(h.text_position("中身です").is_some(), "まとまりは開いた状態から始まる");

    let section = h.text_position("詳細").unwrap();
    click(&mut h, section);
    assert!(h.text_position("中身です").is_none(), "押すと折りたたむ");
    click(&mut h, section);
    assert!(h.text_position("中身です").is_some());

    let button = h.text_position("押す").unwrap();
    click(&mut h, button);
    assert!(toast(&h, "押された"), "{:?}", h.app.toasts);
}

#[test]
fn a_panel_view_gets_its_own_tab_and_a_waiting_plugin_is_explained() {
    let temp = Temp::new("panel");
    let mut h = Harness::new();
    temp.load(
        &mut h,
        "permissions=['network']\n[[contributes.views]]\nid='v'\ntitle='下の画面'\nlocation='panel'\n",
        "fn on_ui(e) { if e.kind == \"open\" { set_view(\"v\", [#{ type: \"label\", text: \"動いた\" }]); } }",
    );
    let key = h.app.plugins.views()[0].key;
    h.app.show_plugin_view(key);
    h.idle();
    assert!(h.app.bottom_tab == BottomTab::Plugin(key));
    assert!(h.text_position("下の画面").is_some(), "パネルのタブ");
    // 承認前はコードを動かさず、理由とボタンを出す。
    assert!(h.text_position("動いた").is_none());
    assert!(h.text_containing("permission approval").is_some());
    let review = h.text_position("Review Permissions").unwrap();
    click(&mut h, review);
    h.idle();
    assert!(matches!(h.app.dialog, Some(Dialog::Permission { .. })), "確認の画面が出る");
}

#[test]
fn quick_pick_filters_by_typing_and_never_types_into_the_document() {
    let temp = Temp::new("pick");
    let mut h = Harness::new();
    temp.load(
        &mut h,
        "",
        r#"fn act() { quick_pick("果物", ["apple", "banana", #{ label: "cherry", description: "赤い" }], "picked"); }
           fn picked(r) { notify(`選択 ${r.value}`); }"#,
    );
    run(&mut h, "plugin.p.act");
    assert!(h.text_position("banana").is_some());
    assert!(h.text_containing("試験").is_some(), "出したプラグインの名前を出す");
    assert!(h.text_position("赤い").is_some());

    h.text("ban");
    h.idle();
    assert!(h.text_position("apple").is_none() && h.text_position("banana").is_some(), "絞り込む");
    assert_eq!(h.doc(0), "", "入力は本文に届かない");
    h.press(Key::Enter, Modifiers::NONE);
    h.idle();
    assert!(toast(&h, "選択 banana"), "{:?}", h.app.toasts);
    assert!(!h.app.plugins.has_dialog());
    assert_eq!(h.doc(0), "");
    // ダイアログが閉じたら、本文に打てる。
    h.text("z");
    assert_eq!(h.doc(0), "z");
}

#[test]
fn quick_pick_moves_with_arrows_clicks_and_cancels_with_escape() {
    let temp = Temp::new("pick2");
    let mut h = Harness::new();
    temp.load(
        &mut h,
        "",
        r#"fn act() { quick_pick(["one", "two", "three"], "picked"); }
           fn picked(r) { notify(`値[${r.value}]`); }"#,
    );
    run(&mut h, "plugin.p.act");
    h.press(Key::ArrowDown, Modifiers::NONE);
    h.press(Key::ArrowDown, Modifiers::NONE);
    h.press(Key::Enter, Modifiers::NONE);
    h.idle();
    assert!(toast(&h, "値[three]"), "{:?}", h.app.toasts);

    run(&mut h, "plugin.p.act");
    let two = h.text_position("two").unwrap();
    click(&mut h, two);
    assert!(toast(&h, "値[two]"), "{:?}", h.app.toasts);

    run(&mut h, "plugin.p.act");
    h.press(Key::Escape, Modifiers::NONE);
    h.idle();
    assert!(toast(&h, "値[]"), "取り消しは値なし: {:?}", h.app.toasts);
    assert!(!h.app.plugins.has_dialog());
}

#[test]
fn multiple_pick_returns_every_checked_item() {
    let temp = Temp::new("multi");
    let mut h = Harness::new();
    temp.load(
        &mut h,
        "",
        r#"fn act() { quick_pick(#{ items: ["a", "b", "c"], multiple: true }, "picked"); }
           fn picked(r) { notify(`選択 ${r.value}`); }"#,
    );
    run(&mut h, "plugin.p.act");
    let a = h.text_position("a").unwrap();
    click(&mut h, a);
    let c = h.text_position("c").unwrap();
    click(&mut h, c);
    assert!(h.app.plugins.has_dialog(), "複数選択は押しただけでは決まらない");
    h.press(Key::Enter, Modifiers::NONE);
    h.idle();
    assert!(toast(&h, r#"選択 ["a", "c"]"#), "{:?}", h.app.toasts);
}

#[test]
fn input_box_replaces_the_initial_value_and_returns_on_enter() {
    let temp = Temp::new("input");
    let mut h = Harness::new();
    temp.load(
        &mut h,
        "",
        r#"fn act() { input_box("名前を入力", "既定", "named"); }
           fn named(r) { notify(`名前=${r.value}`); }"#,
    );
    run(&mut h, "plugin.p.act");
    assert!(h.text_position("名前を入力").is_some());
    h.text("新");
    h.press(Key::Enter, Modifiers::NONE);
    h.idle();
    assert!(toast(&h, "名前=新"), "最初の値は選ばれている: {:?}", h.app.toasts);
    assert_eq!(h.doc(0), "");

    // 空のまま決めたときは空の文字、キャンセルは値なし。
    run(&mut h, "plugin.p.act");
    let cancel = h.text_position("Cancel").unwrap();
    click(&mut h, cancel);
    assert!(toast(&h, "名前="), "{:?}", h.app.toasts);
}

#[test]
fn a_password_box_tells_who_receives_the_text() {
    let temp = Temp::new("password");
    let mut h = Harness::new();
    temp.load(&mut h, "", r#"fn act() { input_box(#{ prompt: "鍵", password: true }, "named"); } fn named(r) {}"#);
    run(&mut h, "plugin.p.act");
    assert!(h.text_containing("What you type is passed to the plugin 試験.").is_some());
}

#[test]
fn confirm_ignores_an_early_enter_and_answers_with_the_primary_button() {
    let temp = Temp::new("confirm");
    let mut h = Harness::new();
    temp.load(
        &mut h,
        "",
        r#"fn act() { confirm("削除しますか", ["削除", "やめる"], "answered"); }
           fn answered(r) { notify(`答え ${r.value}`); }"#,
    );
    run(&mut h, "plugin.p.act");
    assert!(h.text_position("削除しますか").is_some());
    // 出た直後の Enter や、ボタンのクリックでは決まらない。
    h.press(Key::Enter, Modifiers::NONE);
    assert!(h.app.plugins.has_dialog());
    for _ in 0..16 {
        h.frame(Vec::new());
    }
    h.press(Key::Enter, Modifiers::NONE);
    h.idle();
    assert!(toast(&h, "答え 削除"), "{:?}", h.app.toasts);

    run(&mut h, "plugin.p.act");
    for _ in 0..16 {
        h.frame(Vec::new());
    }
    let no = h.text_position("やめる").unwrap();
    click(&mut h, no);
    assert!(toast(&h, "答え やめる"), "{:?}", h.app.toasts);
}

#[test]
fn a_plugin_that_keeps_reopening_a_dialog_can_be_stopped() {
    let temp = Temp::new("loop");
    let mut h = Harness::new();
    temp.load(
        &mut h,
        "",
        r#"fn act() { input_box("また出る", "", "again"); }
           fn again(r) { input_box("また出る", "", "again"); }"#,
    );
    run(&mut h, "plugin.p.act");
    let stop = "Disable this plugin";
    assert!(h.text_containing(stop).is_none());
    for _ in 0..3 {
        h.press(Key::Escape, Modifiers::NONE);
        h.idle();
    }
    let link = h.text_containing(stop).expect("繰り返すと止める手段が出る");
    click(&mut h, link);
    assert!(h.app.settings.disabled_plugins.contains("p"));
    assert!(!h.app.plugins.has_dialog(), "ダイアログも消える");
    assert!(h.app.toasts.iter().any(|t| t.0.message.contains("Plugin disabled")));
}

#[test]
fn plugin_diagnostics_are_counted_and_listed_in_the_problems_panel() {
    let temp = Temp::new("problems");
    let mut h = Harness::new();
    temp.load(
        &mut h,
        "",
        r#"fn act() {
               set_diagnostics("C:\\work\\a.rs", [
                   #{ line: 3, col: 1, severity: "error", message: "プラグインの指摘です" },
                   #{ line: 5, severity: "warning", message: "気になる点" },
               ]);
           }"#,
    );
    assert_eq!(h.app.problem_counts(), (0, 0));
    run(&mut h, "plugin.p.act");
    assert_eq!(h.app.problem_counts(), (1, 1));
    run(&mut h, "view.problems");
    assert!(h.text_containing("プラグインの指摘です").is_some());
    assert!(h.text_containing("試験").is_some(), "出どころはプラグイン名");
    // 絞り込みの文字がなければ、両方の指摘が並ぶ。
    assert!(h.text_containing("気になる点").is_some());
}

#[test]
fn editor_title_buttons_follow_the_file_and_run_with_its_path() {
    let temp = Temp::new("title");
    let md = temp.file("a.md", "# あ\n");
    let txt = temp.file("b.txt", "い\n");
    let mut h = Harness::new();
    temp.load(
        &mut h,
        "[[contributes.menus]]\nlocation='editor/title'\ncommand='act'\ntitle='整形する'\nextensions=['md']\n",
        r#"fn act() { notify(`渡った ${command_arg().path}`); }"#,
    );
    assert!(h.app.open_file(&md));
    h.idle();
    let button = h.text_position("整形する").expect("拡張子が合うファイルでは出る");
    click(&mut h, button);
    let expected = format!("渡った {}", md.display());
    assert!(toast(&h, &expected), "{:?}", h.app.toasts);

    assert!(h.app.open_file(&txt));
    h.idle();
    assert!(h.text_position("整形する").is_none(), "拡張子が合わないファイルでは出ない");
}

#[test]
fn a_status_entry_names_its_command_and_runs_it_when_pressed() {
    let temp = Temp::new("status");
    let mut h = Harness::new();
    temp.load(
        &mut h,
        "[[commands]]\nid='other'\ntitle='other'\n",
        r#"fn act() { set_status(#{ id: "a", text: "状態ABC", command: "other" }); }
           fn other() { notify("状態を押した"); }"#,
    );
    run(&mut h, "plugin.p.act");
    let status = h.text_position("状態ABC").expect("ステータスバーに出る");
    click(&mut h, status);
    assert!(toast(&h, "状態を押した"), "{:?}", h.app.toasts);
}

#[test]
fn narrow_menus_keep_long_plugin_status_and_panel_commands_reachable() {
    use super::visual_audit::{self as audit, SMALL};
    let temp = Temp::new("narrow-menus");
    let mut h = Harness::new();
    temp.load(
        &mut h,
        "[[commands]]\nid='other'\ntitle='other'\n[[contributes.views]]\nid='v'\ntitle='A long panel title for a plugin'\nlocation='panel'\n",
        r#"fn act() { set_status(#{ id: "a", text: "A long status entry for a plugin", command: "other" }); }
           fn other() { notify("status clicked"); }"#,
    );
    run(&mut h, "plugin.p.act");
    let shot = audit::settle(&mut h, SMALL, 1.0);
    let more = shot.find("…").expect("ステータスバーの続き");
    audit::click(&mut h, SMALL, 1.0, more.rect.center());
    let menu = audit::settle(&mut h, SMALL, 1.0);
    let command = menu.find("A long status entry for a plugin").unwrap();
    audit::click(&mut h, SMALL, 1.0, command.visible().center());
    assert!(toast(&h, "status clicked"));

    let key = h.app.plugins.views()[0].key;
    h.app.show_plugin_view(key);
    let shot = audit::settle(&mut h, SMALL, 1.0);
    let selected = shot.find("A long panel title for a plugin").expect("選択中のパネル");
    audit::click(&mut h, SMALL, 1.0, selected.visible().center());
    let menu = audit::settle(&mut h, SMALL, 1.0);
    let output = menu.find("Output").expect("出力タブを選択できる");
    audit::click(&mut h, SMALL, 1.0, output.visible().center());
    assert!(h.app.bottom_tab == BottomTab::Output);
}

#[test]
fn plugin_settings_apply_switches_at_once_and_typed_values_after_a_pause() {
    let temp = Temp::new("settings");
    let mut h = Harness::new();
    temp.load(
        &mut h,
        "[[settings]]\nkey='on'\ntype='boolean'\ntitle='有効'\n[[settings]]\nkey='n'\ntype='number'\ntitle='数'\ndefault=1\n",
        "fn act() {} fn on_config(c) { notify(`${c.key}=${c.value}`); }",
    );
    h.app.plugin_setting_changed("p", "on", json!(true));
    assert!(toast(&h, "on=true"), "{:?}", h.app.toasts);

    h.app.plugin_setting_changed("p", "n", json!(3));
    h.app.plugin_setting_changed("p", "n", json!(4));
    h.idle();
    assert!(!h.app.toasts.iter().any(|t| t.0.message.starts_with("n=")), "入力の途中は渡さない");
    let shown = h.app.plugin_settings_sections();
    assert_eq!(shown[0].settings[1].1, json!(4), "画面には入力中の値を出す");
    std::thread::sleep(std::time::Duration::from_millis(700));
    h.idle();
    assert!(toast(&h, "n=4"), "{:?}", h.app.toasts);
    assert!(!h.app.toasts.iter().any(|t| t.0.message == "n=3"), "途中の値は捨てる");

    // 範囲外は保存せず、利用者に知らせる。
    h.app.plugin_setting_changed("p", "missing", json!(1));
    h.idle();
    assert!(h.app.toasts.iter().any(|t| t.0.message.contains("p.missing")), "{:?}", h.app.toasts);
}

#[test]
fn the_extension_card_opens_the_settings_of_that_plugin() {
    let temp = Temp::new("card");
    let mut h = Harness::new();
    temp.load(
        &mut h,
        "[[settings]]\nkey='n'\ntype='number'\ntitle='試験の数値'\ndefault=1\n",
        "fn act() {}",
    );
    h.app.sidebar = Some(View::Extensions);
    h.idle();
    assert!(h.text_position("Settings").is_none(), "collapsed cards hide detail links");
    let title = h.text_position("試験").expect("plugin title");
    click(&mut h, title);
    h.idle();
    let link = h.text_position("Settings").expect("設定のあるプラグインのカードに出る");
    click(&mut h, link);
    h.idle();
    assert!(h.text_containing("試験の数値").is_some(), "設定のタブが、そのプラグインの項目で開く");
}

#[test]
fn settings_navigation_restarts_at_the_top_without_locking_the_scrollbar() {
    use super::visual_audit::{self as audit, NORMAL};
    use eframe::egui::{self, pos2, vec2};
    let mut h = Harness::new();
    run(&mut h, "view.settings");
    let visible = |s: &audit::Shot, label: &str| s.find(label).is_some_and(|i| i.visible().is_positive());
    assert!(visible(&audit::settle(&mut h, NORMAL, 1.0), "Display Language"));
    let scroll_down = |h: &mut Harness| {
        let at = pos2(900.0, 580.0);
        audit::pointer(h, NORMAL, 1.0, at);
        audit::shoot(h, NORMAL, 1.0, vec![Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point, delta: vec2(0.0, -3000.0),
            phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel, modifiers: Modifiers::NONE,
        }], 0.05);
        audit::settle(h, NORMAL, 1.0)
    };
    let bottom = scroll_down(&mut h);
    assert!(!visible(&bottom, "Display Language"));
    let shortcuts = bottom.find("Keyboard Shortcuts").unwrap().visible().center();
    audit::click(&mut h, NORMAL, 1.0, shortcuts);
    assert!(visible(&audit::settle(&mut h, NORMAL, 1.0), "All Commands"));
    let bottom = scroll_down(&mut h);
    assert!(!visible(&bottom, "All Commands"), "normal scrolling still works");
    let appearance = bottom.find("Appearance").unwrap().visible().center();
    audit::click(&mut h, NORMAL, 1.0, appearance);
    assert!(visible(&audit::settle(&mut h, NORMAL, 1.0), "Display Language"));
}

#[test]
fn extension_management_links_survive_collapsing_and_search_has_an_empty_state() {
    let temp = Temp::new("filter-footer");
    let mut h = Harness::new();
    temp.load(&mut h, "", "fn act() {}");
    h.app.sidebar = Some(View::Extensions);
    h.idle();
    let search = h.text_position("Search plugins").unwrap();
    click(&mut h, search);
    h.text("definitely-not-a-plugin");
    h.idle();
    assert!(h.text_position("No results").is_some());
    assert!(h.text_position("No plugins.").is_none());
    let header = h.text_position("Installed").unwrap();
    click(&mut h, header);
    assert!(h.text_position("No results").is_none());
    for link in ["Reload", "How to Write Plugins", "Open Plugins Folder"] {
        assert!(h.text_position(link).is_some(), "collapsed list must keep {link}");
    }
}

#[test]
fn a_plugin_settings_link_targets_id_not_display_name() {
    let temp = Temp::new("same-name");
    let other = temp.0.join("plugins/q");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("plugin.toml"),
        "id='q'\nname='試験'\n[[settings]]\nkey='n'\ntype='number'\ntitle='Only Q'\ndefault=1\n").unwrap();
    std::fs::write(other.join("main.rhai"), "fn act() {}").unwrap();
    let mut h = Harness::new();
    temp.load(&mut h, "[[settings]]\nkey='n'\ntype='number'\ntitle='Only P'\ndefault=1", "fn act() {}");
    assert_eq!(h.app.plugins.settings_sections().len(), 2);
    for (id, want, other) in [("p", "Only P", "Only Q"), ("q", "Only Q", "Only P")] {
        h.app.open_plugin_settings(id);
        h.idle();
        assert!(h.text_position(want).is_some());
        assert!(h.text_position(other).is_none());
    }
    let appearance = h.text_position("Appearance").unwrap();
    click(&mut h, appearance);
    assert!(h.text_position("Display Language").is_some(), "no stale plugin query");
    assert!(h.text_position("Only Q").is_none());
}

#[test]
fn extension_command_hints_use_registered_keys_instead_of_the_declared_conflict() {
    let temp = Temp::new("effective-hint");
    let mut h = Harness::new();
    temp.load(&mut h, "[[commands]]\nid='hot'\ntitle='Test action'\nkeybinding='Ctrl+S'\n\
        [[contributes.keybindings]]\ncommand='hot'\nkey='Ctrl+Alt+9'",
        "fn act() {} fn hot() {}");
    h.app.sidebar = Some(View::Extensions);
    h.idle();
    let at = h.text_position("Test action").unwrap();
    h.frame(vec![Event::PointerMoved(at)]);
    for _ in 0..12 { h.idle(); }
    assert!(h.text_position(&format!("Test action ({})", crate::shortcuts::native_label("Ctrl+Alt+9"))).is_some(), "show the working alias");
    h.app.plugins.reserve_user_shortcuts(vec![crate::commands::parse_shortcut("Ctrl+Alt+9").unwrap()]);
    h.idle();
    assert!(h.text_containing("Test action (").is_none(), "neither rejected shortcut is advertised");
}

#[test]
fn decorations_are_drawn_for_the_file_they_belong_to() {
    let temp = Temp::new("decor");
    let file = temp.file("a.txt", "alpha beta\nsecond line\nthird\n");
    let mut h = Harness::new();
    temp.load(
        &mut h,
        "",
        r##"fn act() {
               set_decorations(file_path(), [
                   #{ line: 1, col: 1, end_col: 6, kind: "highlight", color: "warning", hover: "強調" },
                   #{ line: 1, col: 7, end_col: 11, kind: "underline", color: "#ff0000" },
                   #{ line: 2, kind: "line", color: "info" },
                   #{ line: 3, kind: "gutter", color: "error" },
                   #{ line: 1, kind: "after", text: "←メモです", color: "dim" },
                   #{ line: 99, kind: "after", text: "範囲外" },
               ]);
           }"##,
    );
    assert!(h.app.open_file(&file));
    h.idle();
    run(&mut h, "plugin.p.act");
    h.idle();
    assert!(h.text_position("←メモです").is_some(), "行末の文字");
    assert!(h.text_position("範囲外").is_none(), "本文の外の行は描かない");
    let doc = h.app.docs.iter().find(|d| d.path.is_some()).unwrap();
    assert_eq!(doc.text, "alpha beta\nsecond line\nthird\n", "飾りは本文を変えない");
}

#[test]
fn explorer_context_menu_items_are_filtered_for_the_clicked_entry() {
    use crate::plugin::contrib::{MenuContext, MenuLocation};
    let temp = Temp::new("explorer");
    let mut h = Harness::new();
    temp.load(
        &mut h,
        "[[contributes.menus]]\nlocation='explorer/context'\ncommand='act'\ntitle='フォルダーで実行'\nresource='folder'\n\
         [[contributes.menus]]\nlocation='explorer/context'\ncommand='act'\nresource='file'\nextensions=['rs']\n",
        "fn act() {}",
    );
    let menus = h.app.plugins.menus();
    let folder = MenuContext { path: Some(std::path::Path::new("C:\\w\\src")), is_dir: true, has_selection: false };
    let file = MenuContext { path: Some(std::path::Path::new("C:\\w\\main.rs")), ..Default::default() };
    let titles = |c: &MenuContext| {
        menus.items(MenuLocation::ExplorerContext, c).into_iter().map(|i| i.title).collect::<Vec<_>>()
    };
    assert_eq!(titles(&folder), ["フォルダーで実行"]);
    assert_eq!(titles(&file), ["act"], "title を省くとコマンドの title");
}

#[test]
fn the_editor_context_menu_has_the_standard_items_and_the_plugin_items() {
    let temp = Temp::new("editor-menu");
    let mut h = Harness::new();
    temp.load(
        &mut h,
        "[[contributes.menus]]\nlocation='editor/context'\ncommand='act'\ntitle='選択を変換'\nselection=true\n",
        r#"fn act() { notify(`変換 ${command_arg().isDir}`); }"#,
    );
    h.text("hello world");
    let right_click = |h: &mut Harness, pos: Pos2| {
        for pressed in [true, false] {
            h.frame(vec![
                Event::PointerMoved(pos),
                Event::PointerButton { pos, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE },
            ]);
        }
        h.idle();
    };
    let at = Pos2::new(700.0, 300.0);
    right_click(&mut h, at);
    for item in ["Cut", "Copy", "Paste", "Select All"] {
        assert!(h.text_position(item).is_some(), "{item}");
    }
    assert!(h.text_position("選択を変換").is_none(), "選択がなければ、選択が必要な項目は出さない");
    // 閉じて、選択してからもう一度開く。
    h.press(Key::Escape, Modifiers::NONE);
    h.idle();
    h.press(Key::A, super::tests::CTRL);
    h.idle();
    assert!(!h.app.groups[0].cursor.selection.is_empty(), "すべて選択");
    let inside = h.text_containing("hello").expect("本文");
    right_click(&mut h, inside);
    let item = h.text_position("選択を変換").expect("選択があれば出る");
    click(&mut h, item);
    assert!(toast(&h, "変換 false"), "{:?}", h.app.toasts);
}

#[test]
fn the_bundled_rhai_views_draw_in_the_real_app() {
    if !crate::plugin::bundled_present(&["file-stats", "git-log", "http-client"]) {
        return;
    }
    let temp = std::env::temp_dir().join(format!("rustcode-bundled-ui-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&temp);
    std::fs::create_dir_all(temp.join("plugins")).unwrap();
    std::fs::create_dir_all(temp.join("data")).unwrap();
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../plugins");
    for id in ["file-stats", "git-log", "http-client"] {
        crate::plugin::install_from_folder(&temp.join("plugins"), &source.join(id)).unwrap();
    }
    let mut h = Harness::new();
    h.app.plugins.set_data_dir(&temp.join("data"));
    h.app.plugins.load(&temp.join("plugins"), &Default::default());
    // 承認前は、動かない理由と「権限を確認」が出る。
    let keys: Vec<(u64, String)> = h.app.plugins.views().iter().map(|v| (v.key, v.plugin.clone())).collect();
    assert_eq!(keys.len(), 3);
    h.app.show_plugin_view(keys.iter().find(|k| k.1 == "file-stats").unwrap().0);
    h.idle();
    assert!(h.text_containing("permission approval").is_some());
    // 許可すると、画面の部品が描かれる。
    for (key, plugin) in &keys {
        h.app.plugins.request_review(plugin);
        let shown = h.app.plugins.pending_review().unwrap();
        h.app.plugins.approve(&shown, &Default::default());
        h.app.show_plugin_view(*key);
        h.idle();
        let expected = match plugin.as_str() {
            "file-stats" => "集計する",
            "git-log" => "更新",
            _ => "送信",
        };
        assert!(h.text_position(expected).is_some(), "{plugin}: {expected} が描かれていません");
    }
    drop(h);
    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn focused_cancel_wins_over_enter_in_plugin_input_and_multiple_pick() {
    for (tag, request) in [
        ("input-cancel-key", r#"input_box("Name", "keep-private", "answered");"#),
        ("multi-cancel-key", r#"quick_pick(#{ items: ["a", "b"], multiple: true }, "answered");"#),
    ] {
        let temp = Temp::new(tag);
        let mut h = Harness::new();
        let script = format!(r#"fn act() {{ {request} }} fn answered(r) {{ if r.value == () {{ notify("cancelled"); }} else {{ notify("submitted"); }} }}"#);
        temp.load(&mut h, "", &script);
        run(&mut h, "plugin.p.act");
        let cancel = h.text_position("Cancel").unwrap();
        let focused_cancel = |h: &Harness| h.ctx.memory(|m| m.focused())
            .and_then(|id| h.ctx.read_response(id)).is_some_and(|r| r.rect.contains(cancel));
        for _ in 0..12 {
            if focused_cancel(&h) { break; }
            h.press(Key::Tab, Modifiers::NONE);
            h.idle();
        }
        assert!(focused_cancel(&h), "Tab should reach Cancel");
        h.press(Key::Enter, Modifiers::NONE);
        h.idle();
        assert!(!h.app.plugins.has_dialog());
        assert!(toast(&h, "cancelled"), "{:?}", h.app.toasts);
        assert!(!toast(&h, "submitted"));
    }
}
