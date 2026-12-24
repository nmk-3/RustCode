//! レビューで見つけた不具合の再発を防ぐテスト(データの消失・フォーカスの横取り・パニック)。
use std::time::Duration;

use eframe::egui::{self, Event, Key, Modifiers, Pos2, pos2};

use super::tests::{CTRL, Harness, key_event};
use super::*;
use crate::editor::EditorRequest;
use crate::paths::TempDir;

/// 入力候補を出したまま、キャレットが候補の単語より前へ移っても落ちない。
#[test]
fn moving_the_caret_before_an_open_suggestion_does_not_panic() {
    let temp = TempDir::new("suggest");
    let file = temp.file("a.py", "value_one = 1\n\n");
    let mut h = Harness::new();
    assert!(h.app.open_file(&file));
    h.idle();
    h.app.request(EditorRequest::GotoPosition { line: 3, col: 1 });
    h.idle();
    for c in ["v", "a"] {
        h.text(c);
        h.idle();
    }
    // 「次の変更箇所へ」やプラグインは、一覧が出ていてもキャレットを動かす。
    h.app.request(EditorRequest::GotoPosition { line: 1, col: 1 });
    h.idle();
    h.press(Key::Enter, Modifiers::NONE);
    h.idle();
    assert_eq!(h.doc(1), "\nvalue_one = 1\n\nva");
}

#[test]
fn auto_save_does_not_resurrect_a_deleted_file() {
    let temp = TempDir::new("resurrect");
    let (by_tree, outside) = (temp.file("a.txt", "a"), temp.file("b.txt", "b"));
    let mut h = Harness::new();
    h.app.settings.auto_save = true;
    // エクスプローラーでの削除。
    assert!(h.app.open_file(&by_tree));
    h.idle();
    std::fs::remove_file(&by_tree).unwrap();
    h.app.file_deleted(&by_tree);
    // 外での削除(未保存の変更あり)。
    assert!(h.app.open_file(&outside));
    h.idle();
    h.text("x");
    std::fs::remove_file(&outside).unwrap();
    h.idle();
    std::thread::sleep(Duration::from_millis(1100));
    h.idle();
    assert!(!by_tree.exists() && !outside.exists());
    assert!(h.app.docs[1].is_dirty() && h.app.docs[2].is_dirty());
    assert!(h.app.toasts.iter().any(|t| t.0.message.contains("Did not auto save")), "{:?}", h.app.toasts);
}

#[test]
fn escaping_the_palette_returns_to_the_find_box_not_the_document() {
    let mut h = Harness::new();
    h.text("abc abc");
    h.idle();
    h.press(Key::F, CTRL);
    h.idle();
    h.text("abc");
    h.idle();
    h.press(Key::P, CTRL | Modifiers::SHIFT);
    h.idle();
    h.press(Key::Escape, Modifiers::NONE);
    h.idle();
    // 検索欄に打っているつもりの文字が、選択中の一致を置き換えてはいけない。
    h.text("z");
    h.idle();
    assert_eq!(h.doc(0), "abc abc");
}

#[cfg(windows)]
#[test]
fn a_file_is_opened_once_whatever_the_case_of_its_path() {
    let temp = TempDir::new("case");
    let file = temp.file("Readme.txt", "x");
    let mut h = Harness::new();
    assert!(h.app.open_file(&file));
    assert!(h.app.open_file(&temp.0.join("README.TXT")));
    assert_eq!(h.app.docs.len(), 2);
}

#[test]
fn accepting_a_suggestion_after_a_jump_does_not_delete_the_lines_between() {
    let temp = TempDir::new("jump-accept");
    let text = "\n\nvalue_one = 1\nlast\n";
    let file = temp.file("a.py", text);
    let mut h = Harness::new();
    assert!(h.app.open_file(&file));
    h.idle();
    h.app.request(EditorRequest::GotoPosition { line: 1, col: 1 });
    h.idle();
    for c in ["v", "a"] {
        h.text(c);
        h.idle();
    }
    // ジャンプと Enter が同じフレームに届く。
    h.app.request(EditorRequest::GotoPosition { line: 4, col: 5 });
    h.press(Key::Enter, Modifiers::NONE);
    h.idle();
    assert_eq!(h.doc(1), "va\n\nvalue_one = 1\nlast\n\n");
}

/// パレットの操作で元の欄がなくなったら、本文へ戻る。
#[test]
fn focus_falls_back_to_the_document_when_the_previous_field_is_gone() {
    let mut h = Harness::new();
    h.press(Key::F, CTRL | Modifiers::SHIFT);
    h.idle();
    h.press(Key::P, CTRL | Modifiers::SHIFT);
    h.idle();
    h.text("Toggle Sidebar");
    h.press(Key::Enter, Modifiers::NONE);
    h.idle();
    assert!(h.app.sidebar.is_none());
    h.text("a");
    assert_eq!(h.doc(0), "a");
}

#[test]
fn a_late_definition_does_not_steal_focus_from_another_field() {
    let temp = TempDir::new("definition");
    let file = temp.file("a.txt", "one\ntwo\n");
    let mut h = Harness::new();
    h.press(Key::F, CTRL | Modifiers::SHIFT);
    h.idle();
    let ctx = h.ctx.clone();
    h.app.show_definition(&ctx, &file, 2, 1);
    h.idle();
    h.text("z");
    h.idle();
    assert_eq!((h.app.docs.len(), h.doc(0)), (1, ""));
    assert_eq!(h.ctx.memory(|m| m.focused()), Some(crate::search::query_id()));

    // 本文にいれば、移動する。
    h.app.run_command("view.focusFirstGroup", Some(&ctx));
    h.idle();
    h.app.show_definition(&ctx, &file, 2, 1);
    h.idle();
    assert_eq!((h.app.docs.len(), h.app.group().cursor.line), (2, 2));
}

#[test]
fn a_conflicting_file_can_be_reloaded_and_the_edits_recovered() {
    let temp = TempDir::new("conflict");
    let file = temp.file("a.txt", "old");
    let mut h = Harness::new();
    assert!(h.app.open_file(&file));
    h.idle();
    h.text("mine ");
    h.idle();
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(&file, "theirs").unwrap();
    h.press(Key::S, CTRL);
    h.idle();
    assert!(matches!(h.app.dialog, Some(Dialog::Overwrite { .. })));
    h.app.dialog = None;
    h.app.docs[1].reload().unwrap();
    h.idle();
    assert_eq!((h.doc(1), h.app.docs[1].is_dirty()), ("theirs", false));
    h.press(Key::Z, CTRL);
    h.idle();
    assert_eq!(h.doc(1), "mine old");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "theirs");
}

#[test]
fn leaving_the_terminal_reloads_files_it_changed() {
    let temp = TempDir::new("terminal-reload");
    let file = temp.file("a.txt", "old");
    let mut h = Harness::new();
    assert!(h.app.open_file(&file));
    h.idle();
    h.ctx.memory_mut(|m| m.request_focus(crate::terminal::view_id()));
    h.frame(Vec::new());
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(&file, "formatted").unwrap();
    h.idle();
    assert_eq!(h.doc(1), "formatted");
}

#[test]
fn saving_over_an_open_file_does_not_leave_two_documents() {
    let temp = TempDir::new("replace");
    let file = temp.file("a.txt", "old");
    let mut h = Harness::new();
    assert!(h.app.open_file(&file));
    h.app.new_file();
    h.idle();
    h.text("new");
    h.idle();
    // 「名前を付けて保存」で、開いているファイルを選んだのと同じ状態。
    let i = h.app.active_text_doc().unwrap();
    h.app.docs[i].path = Some(file.clone());
    assert!(h.app.save(i, false, true));
    h.idle();
    let same: Vec<&str> =
        h.app.docs.iter().filter(|d| d.path.as_ref() == Some(&file)).map(|d| d.text.as_str()).collect();
    assert_eq!(same, ["new"]);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "new");
}

/// タイトルは変わったときだけ送る(毎フレーム送ると描き続けてしまう)。
#[test]
fn an_idle_window_stops_repainting() {
    let mut h = Harness::new();
    // カーソルの点滅は egui が時刻を指定して描き直すので、止めて調べる。
    h.ctx.all_styles_mut(|s| s.visuals.text_cursor.blink = false);
    for _ in 0..10 {
        h.frame(Vec::new());
    }
    assert!(!h.ctx.has_requested_repaint(), "{:?}", h.ctx.repaint_causes());
}

/// 打ったのと同じフレームの Ctrl+W でも、その文字は本文に入ってから確認される。
#[test]
fn closing_in_the_same_frame_as_typing_does_not_lose_the_text() {
    let mut h = Harness::new();
    h.frame(vec![Event::Text("abc".into()), key_event(Key::W, CTRL)]);
    h.idle();
    assert!(matches!(h.app.dialog, Some(Dialog::CloseDirty(_))), "確認なしに閉じました");
    assert_eq!(h.doc(0), "abc");
}

fn click(h: &mut Harness, pos: Pos2) {
    let button = |pressed| Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    h.frame(vec![Event::PointerMoved(pos)]);
    h.frame(vec![button(true)]);
    h.frame(vec![button(false)]);
    h.idle();
}

#[cfg(windows)]
#[test]
fn automatic_updates_can_be_switched_off_and_back_on_in_settings() {
    let mut h = Harness::new();
    h.app.run_command("view.settings", Some(&h.ctx.clone()));
    h.idle();
    let nav = h.text_position("Updates").expect("設定の更新カテゴリ");
    click(&mut h, nav);
    assert!(h.text_position("Automatic Updates").is_some());
    assert!(h.text_position("auto_update").is_some());
    assert!(h.app.settings.auto_update);
    for (label, enabled) in [("On", false), ("Off", true)] {
        let at = h.text_position(label).expect("更新スイッチのラベル");
        click(&mut h, pos2(at.x - 34.0, at.y));
        assert_eq!(h.app.settings.auto_update, enabled);
    }
}

#[test]
fn cancelling_quit_keeps_the_editor_and_unsaved_file_open() {
    let mut h = Harness::new();
    h.text("unsaved");
    h.run(Vec::new(), true, false);
    h.idle();
    assert!(matches!(h.app.dialog, Some(Dialog::Quit)));
    let at = h.text_position("Cancel").expect("未保存の変更を確認するダイアログ");
    click(&mut h, at);
    assert!(h.app.dialog.is_none() && !h.app.quit_confirmed);
    assert_eq!(h.doc(0), "unsaved");
    assert!(h.app.changed_after_save(0));
}

#[test]
fn clicking_the_title_bar_keeps_the_editor_focused() {
    let mut h = Harness::new();
    h.text("a");
    h.idle();
    // メニューと中央の箱の間の、何もない所。
    click(&mut h, pos2(880.0, 17.0));
    assert!(h.app.group().editor.has_focus(&h.ctx));
    h.text("b");
    assert_eq!(h.doc(0), "ab");
}

#[test]
fn clicking_the_title_bar_keeps_the_search_field_focused() {
    let mut h = Harness::new();
    h.press(Key::F, CTRL | Modifiers::SHIFT);
    h.idle();
    h.text("needle");
    h.idle();

    click(&mut h, pos2(880.0, 17.0));
    assert_eq!(h.ctx.memory(|m| m.focused()), Some(crate::search::query_id()));
    h.text("-after");
    h.idle();
    assert!(h.text_position("needle-after").is_some());
    assert_eq!(h.doc(0), "");
}

#[test]
fn a_saved_settings_file_takes_effect_and_is_not_overwritten_while_broken() {
    let temp = TempDir::new("settings-edit");
    let file = temp.file("settings.json", "{\"font_size\": 14}");
    let mut h = Harness::new();
    h.app.settings_file = file.clone();
    h.app.run_command("preferences.openSettingsJson", Some(&h.ctx.clone()));
    h.idle();
    let i = h.app.active_text_doc().unwrap();
    h.app.docs[i].text = "{\"font_size\": 22, \"minimap\": false, \"auto_update\": false}".into();
    h.press(Key::S, CTRL);
    h.idle();
    assert_eq!((h.app.settings.font_size, h.app.settings.minimap), (22.0, false));
    assert!(!h.app.settings.auto_update);

    h.app.docs[i].text = "{\"font_size\": 18,}".into();
    h.press(Key::S, CTRL);
    h.idle();
    assert!(h.app.settings_broken);
    assert_eq!(h.app.settings.font_size, 22.0);
    assert!(!h.app.settings.auto_update);
}

#[test]
fn overwriting_from_the_close_dialog_also_closes_the_tab() {
    let temp = TempDir::new("close-overwrite");
    let file = temp.file("a.txt", "old");
    let mut h = Harness::new();
    assert!(h.app.open_file(&file));
    h.idle();
    h.text("mine ");
    h.idle();
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(&file, "theirs").unwrap();
    h.press(Key::W, CTRL);
    h.idle();
    // 「保存」を押して、衝突の確認で「上書き保存」を押す。
    let press_button = |h: &mut Harness, label: &str| {
        h.idle();
        let at = h.text_position(label).unwrap_or_else(|| panic!("{label} not found"));
        click(h, at);
    };
    press_button(&mut h, "Save");
    assert!(matches!(h.app.dialog, Some(Dialog::Overwrite { close: true, .. })));
    press_button(&mut h, "Overwrite");
    assert!(h.app.dialog.is_none());
    assert_eq!(h.app.docs.len(), 1, "タブが閉じていません");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "mine old");
}

#[test]
fn moving_a_tab_to_the_other_side_keeps_the_cursor() {
    let temp = TempDir::new("move-tab");
    let text: String = (0..200).map(|i| format!("line {i}\n")).collect();
    let file = temp.file("a.txt", &text);
    let mut h = Harness::new();
    assert!(h.app.open_file(&file));
    h.idle();
    h.app.request(EditorRequest::GotoPosition { line: 150, col: 3 });
    h.idle();

    // 分割した先は、同じ位置から始まる。
    h.app.split_editor();
    h.idle();
    assert_eq!((h.app.group().cursor.line, h.app.group().cursor.col), (150, 3));

    // 別のファイルのタブを、左から右へ移す。
    let other = temp.file("b.txt", &text);
    h.app.focus_group(0);
    assert!(h.app.open_file(&other));
    h.idle();
    h.app.request(EditorRequest::GotoPosition { line: 120, col: 2 });
    h.idle();
    let key = h.app.group().active_tab().unwrap().key;
    h.app.move_tab(key, 1, 0);
    h.idle();
    assert_eq!(h.app.focused, 1);
    assert_eq!((h.app.group().cursor.line, h.app.group().cursor.col), (120, 2));
}

#[test]
fn files_rewritten_by_other_programs_are_reloaded_unless_edited() {
    let temp = TempDir::new("live");
    let (clean, edited) = (temp.file("clean.txt", "old"), temp.file("edited.txt", "old"));
    let mut h = Harness::new();
    h.app.explorer.set_root(temp.0.clone());
    assert!(h.app.open_file(&edited));
    h.idle();
    h.text("mine ");
    h.idle();
    assert!(h.app.open_file(&clean));
    h.idle();
    std::thread::sleep(Duration::from_millis(50));
    std::fs::write(&clean, "new").unwrap();
    std::fs::write(&edited, "theirs").unwrap();
    for _ in 0..200 {
        h.frame(Vec::new());
        if h.doc(2) == "new" {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!((h.doc(2), h.doc(1)), ("new", "mine old"));
    h.app.explorer = Default::default();
}

#[test]
fn a_chosen_language_changes_the_comment_style() {
    let mut h = Harness::new();
    h.text("x = 1");
    h.idle();
    let ctx = h.ctx.clone();
    h.app.run_command("editor.changeLanguage", Some(&ctx));
    h.idle();
    h.text("Python");
    h.idle();
    h.press(Key::Enter, Modifiers::NONE);
    h.idle();
    assert_eq!(h.app.group().cursor.language, "Python");
    h.press(Key::Slash, CTRL);
    h.idle();
    assert_eq!(h.doc(0), "# x = 1");
}

/// 変換中にプラグインが本文を書き換えても、確定するまで待つ。
#[test]
fn plugin_edits_wait_for_the_ime_composition() {
    let mut h = Harness::new();
    h.text("a");
    h.idle();
    let preedit = |text: &str| Event::Ime(egui::ImeEvent::Preedit { text: text.into(), active_range_chars: None });
    h.frame(vec![preedit("にほん")]);
    h.frame(Vec::new());
    assert!(h.app.is_composing());
    h.app.apply_effects(vec![crate::plugin::PluginEffect::SetText("plugin".into())], false);
    // 長く変換していても、捨てられない。
    for _ in 0..3 {
        std::thread::sleep(Duration::from_millis(900));
        h.frame(Vec::new());
    }
    assert!(h.doc(0).contains("にほん"), "{:?}", h.doc(0));
    h.frame(vec![preedit(""), Event::Ime(egui::ImeEvent::Commit("日本".into()))]);
    h.idle();
    assert_eq!(h.doc(0), "plugin");
}

#[test]
fn trust_can_be_listed_and_revoked() {
    let temp = TempDir::new("trust-ui");
    let mut h = Harness::new();
    h.app.trust = crate::trust::Trust::load(Some(temp.0.join("trusted.json")));
    h.app.explorer.set_root(temp.0.clone());
    let ctx = h.ctx.clone();
    h.idle();
    assert!(h.text_position("Restricted Mode").is_some());

    h.app.run_command("workspace.trust", Some(&ctx));
    h.idle();
    let at = h.text_position("Trust").expect("確認の画面");
    click(&mut h, at);
    assert!(h.app.trust.trusted(&temp.0));
    assert!(h.text_position("Restricted Mode").is_none());

    h.app.run_command("workspace.manageTrust", Some(&ctx));
    h.idle();
    h.press(Key::Enter, Modifiers::NONE);
    h.idle();
    assert!(!h.app.trust.trusted(&temp.0), "{:?}", h.app.toasts);
    assert_eq!(std::fs::read_to_string(temp.0.join("trusted.json")).unwrap().trim(), "[]");
    h.app.explorer = Default::default();
}


#[test]
fn reassigned_save_as_old_key_does_not_save_the_current_file() {
    let temp = TempDir::new("retired-save-as");
    let file = temp.file("original.txt", "original");
    let mut h = Harness::new();
    assert!(h.app.open_file(&file));
    h.idle();
    h.text("edit");
    h.idle();
    let index = h.app.active_file_doc().unwrap();
    assert!(h.app.docs[index].is_dirty());
    let text = h.app.docs[index].text.clone();

    crate::shortcuts::assign(&mut h.app.settings.shortcut_overrides, "file.saveAs", "Ctrl+F10", &[]).unwrap();
    h.press(Key::S, CTRL | Modifiers::SHIFT);
    h.idle();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "original");
    assert!(h.app.docs[index].is_dirty());

    // Ordinary Save must still work.
    h.press(Key::S, CTRL);
    h.idle();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    assert!(!h.app.docs[index].is_dirty());
}

#[test]
fn reassigned_old_keys_do_not_delete_text_in_the_editor() {
    let mut h = Harness::new();
    h.text("alpha beta");
    h.idle();
    // egui の入力欄は Ctrl+W / H / K / U を「消す」操作にする。割り当てを移した元のキーは、何もしない。
    for (id, chord) in [("file.close", "Ctrl+F4"), ("edit.replace", "Ctrl+F6"),
        ("edit.deleteLine", "Ctrl+F7"), ("view.output", "Ctrl+F9"),
        ("view.toggleWordWrap", "Ctrl+F11"), ("editor.formatDocument", "Ctrl+F12")] {
        crate::shortcuts::assign(&mut h.app.settings.shortcut_overrides, id, chord, &[]).unwrap();
    }
    for (key, modifiers, before) in [
        (Key::W, CTRL, Key::End),
        (Key::H, CTRL, Key::End),
        (Key::K, CTRL | Modifiers::SHIFT, Key::Home),
        (Key::U, CTRL | Modifiers::SHIFT, Key::End),
        // Shift や Alt を足した押し方も、移す前は同じコマンドだった。
        (Key::H, CTRL | Modifiers::SHIFT, Key::End),
        (Key::W, CTRL | Modifiers::SHIFT, Key::End),
        (Key::W, CTRL | Modifiers::ALT, Key::End),
    ] {
        h.press(before, Modifiers::NONE);
        h.idle();
        h.press(key, modifiers);
        h.idle();
        assert_eq!(h.doc(0), "alpha beta", "{key:?} {modifiers:?}");
    }
    assert_eq!(h.app.docs.len(), 1, "the old close key no longer closes either");
    // Alt の組み合わせは文字も一緒に届く。移した元のキーなら、選んでいる本文を書き換えない
    // (macOS の Option は文字を打つキーなので、そのまま)。
    if !cfg!(target_os = "macos") {
        for (key, modifiers, text) in [(Key::Z, Modifiers::ALT, "z"), (Key::F, Modifiers::ALT | Modifiers::SHIFT, "F")] {
            h.press(Key::A, CTRL);
            h.idle();
            h.frame(vec![key_event(key, modifiers), Event::Text(text.into())]);
            h.idle();
            assert_eq!(h.doc(0), "alpha beta", "{key:?}");
        }
    }
}

#[test]
fn altgr_text_cannot_fall_through_to_default_save() {
    let temp = TempDir::new("altgr-default-save");
    let file = temp.file("original.txt", "original");
    let mut h = Harness::new();
    assert!(h.app.open_file(&file));
    h.idle();
    h.text("edit");
    h.idle();
    crate::shortcuts::assign(&mut h.app.settings.shortcut_overrides, "file.new", "Ctrl+Alt+S", &[]).unwrap();
    let count = h.app.docs.len();
    h.frame(vec![key_event(Key::S, CTRL | Modifiers::ALT), Event::Text("ś".into())]);
    h.idle();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "original");
    assert_eq!(h.app.docs.len(), count);
    let index = h.app.active_file_doc().unwrap();
    assert!(h.app.docs[index].text.contains('ś'));
    assert!(h.app.docs[index].is_dirty());
}

#[test]
fn asynchronous_file_manager_failure_becomes_a_notification() {
    let mut h = Harness::new();
    h.app.file_manager_errors_tx.try_send(std::io::Error::other("test opener failure")).unwrap();
    h.idle();
    assert!(h.app.toasts.iter().any(|(notice, _)| notice.message.contains("test opener failure")));
    assert!(h.app.file_manager_errors_rx.try_recv().is_err());
}
