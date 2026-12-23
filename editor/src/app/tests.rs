//! 画面を出さずに、アプリ全体を 1 フレームずつ動かすテスト。
use std::time::Duration;

use eframe::egui::{self, Event, Key, Modifiers, Pos2, RawInput, Rect, ViewportEvent, ViewportId, vec2};

use super::plugins::CHANGE_DEBOUNCE;
use super::*;
use crate::commands::{BUILTIN_COMMANDS, EDITOR_KEY_COMMANDS, parse_shortcut};
use crate::editor::EditorRequest;
use crate::paths::TempDir;
use crate::plugin::PluginEffect;

/// 画面を出さずにアプリ全体を 1 フレームずつ動かす(設定は読み書きしない)。
pub(super) struct Harness {
    pub(super) ctx: egui::Context,
    pub(super) app: App,
    pub(super) time: f64,
    /// 直近の描画に出た文字とその中心。
    texts: Vec<(String, Pos2)>,
}

impl Harness {
    pub(super) fn new() -> Self {
        let app = App::with_settings(Settings::default());
        let mut harness = Self { ctx: egui::Context::default(), app, time: 0.0, texts: Vec::new() };
        harness.app.new_file();
        harness.idle();
        harness
    }

    pub(super) fn run(&mut self, events: Vec<Event>, close: bool, modal: bool) {
        self.time += 0.05;
        let mut input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0))),
            time: Some(self.time),
            focused: true,
            events,
            ..Default::default()
        };
        if close {
            input.viewports.entry(ViewportId::ROOT).or_default().events.push(ViewportEvent::Close);
        }
        let app = &mut self.app;
        let mut output = self.ctx.run_ui(input, |ui| {
            if modal {
                egui::Modal::new(egui::Id::unique("other-modal")).show(ui.ctx(), |ui| ui.label("?"));
            }
            #[cfg(target_os = "macos")]
            app.guard_dirty_window_close(ui.ctx());
            app.draw(ui);
        });
        output.textures_delta.clear();
        self.texts.clear();
        for shape in &output.shapes {
            collect_texts(&shape.shape, &mut self.texts);
        }
    }

    pub(super) fn frame(&mut self, events: Vec<Event>) {
        self.run(events, false, false);
    }

    pub(super) fn idle(&mut self) {
        for _ in 0..4 {
            self.frame(Vec::new());
        }
    }

    pub(super) fn text(&mut self, text: &str) {
        self.frame(vec![Event::Text(text.to_owned())]);
    }

    pub(super) fn press(&mut self, key: Key, modifiers: Modifiers) {
        self.frame(vec![key_event(key, modifiers)]);
    }

    /// 画面に出ている `text` の中心。後に描いたもの(手前)を優先する。
    pub(super) fn text_position(&self, text: &str) -> Option<Pos2> {
        self.texts.iter().rev().find(|(t, _)| t == text).map(|(_, p)| *p)
    }

    /// 画面に出ている文字のうち、`needle` を含むものの中心(長い文章の一部を探す)。
    pub(super) fn text_containing(&self, needle: &str) -> Option<Pos2> {
        self.texts.iter().rev().find(|(t, _)| t.contains(needle)).map(|(_, p)| *p)
    }

    pub(super) fn doc(&self, i: usize) -> &str {
        &self.app.docs[i].text
    }

    /// 各グループのタブが表示しているドキュメント。
    pub(super) fn tabs(&self) -> Vec<Vec<Option<u64>>> {
        self.app.groups.iter().map(|g| g.tabs.iter().map(|t| t.content.doc_id()).collect()).collect()
    }
}

fn collect_texts(shape: &egui::Shape, out: &mut Vec<(String, Pos2)>) {
    match shape {
        egui::Shape::Text(t) => out.push((t.galley.text().to_owned(), t.pos + t.galley.rect.center().to_vec2())),
        egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| collect_texts(s, out)),
        _ => {}
    }
}

pub(super) fn key_event(key: Key, modifiers: Modifiers) -> Event {
    Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }
}

// Match winit's platform command event; physical Control is separate on macOS.
pub(super) const CTRL: Modifiers = Modifiers {
    ctrl: !cfg!(target_os = "macos"),
    mac_cmd: cfg!(target_os = "macos"),
    command: true,
    ..Modifiers::NONE
};

/// コマンド c (関数 run) を持つプラグインを読み込む。
fn load_plugin(h: &mut Harness, temp: &TempDir, script: &str) {
    let dir = temp.0.join("plugins").join("p");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("plugin.toml"),
        "id = \"p\"\nname = \"p\"\n[[commands]]\nid = \"c\"\ntitle = \"c\"\nfunction = \"run\"\n",
    )
    .unwrap();
    std::fs::write(dir.join("main.rhai"), format!("{script}\n")).unwrap();
    h.app.plugins.load(&temp.0.join("plugins"), &Default::default());
    assert_eq!(h.app.plugins.commands().len(), 1, "{:?}", h.app.plugins.log_lines());
}

#[test]
fn typing_under_a_dialog_does_not_change_the_document() {
    let mut h = Harness::new();
    h.text("a");
    assert_eq!(h.doc(0), "a");
    h.press(Key::W, CTRL);
    assert!(matches!(h.app.dialog, Some(Dialog::CloseDirty(_))));
    h.text("x");
    h.press(Key::Enter, Modifiers::NONE);
    h.idle();
    assert_eq!(h.doc(0), "a");

    // ウィンドウを閉じようとしたときの確認でも同じ。
    h.press(Key::Escape, Modifiers::NONE);
    assert!(h.app.dialog.is_none());
    h.app.request(EditorRequest::GotoPosition { line: 1, col: 2 });
    h.idle();
    h.run(vec![Event::Text("y".into())], true, false);
    h.text("z");
    assert_eq!(h.doc(0), "a");
}

#[test]
fn minimized_close_without_a_ui_pass_cancels_and_preserves_dirty_text() {
    let mut h = Harness::new();
    h.text("not saved");
    let mut input = RawInput::default();
    let root = input.viewports.entry(ViewportId::ROOT).or_default();
    root.minimized = Some(true);
    root.events.push(ViewportEvent::Close);
    let output = h.ctx.run_logic(&input, |ctx| h.app.guard_dirty_window_close(ctx));
    let commands = &output.viewport_commands[&ViewportId::ROOT];
    assert!(commands.contains(&egui::ViewportCommand::CancelClose));
    assert!(commands.contains(&egui::ViewportCommand::Minimized(false)));
    assert!(matches!(h.app.dialog, Some(Dialog::Quit)));
    assert_eq!(h.doc(0), "not saved");
}

#[cfg(target_os = "macos")]
#[test]
fn first_edit_in_native_close_frame_still_prompts() {
    let mut h = Harness::new();
    assert!(!h.app.changed_after_save(0));
    h.run(vec![Event::Text("last character".into())], true, false);
    assert_eq!(h.doc(0), "last character");
    assert!(matches!(h.app.dialog, Some(Dialog::Quit)));
}

#[test]
fn native_menu_quit_enters_the_window_close_flow_and_does_not_repeat_over_a_modal() {
    let mut h = Harness::new();
    h.text("unsaved");
    let close_requested = |h: &mut Harness| {
        let mut output = h.ctx.run_ui(RawInput::default(), |ui| h.app.request_native_menu_close(ui.ctx()));
        output.textures_delta.clear();
        output.viewport_output[&ViewportId::ROOT].commands.contains(&egui::ViewportCommand::Close)
    };
    assert!(close_requested(&mut h));
    h.run(Vec::new(), true, false);
    assert!(matches!(h.app.dialog, Some(Dialog::Quit)));
    assert!(!close_requested(&mut h));
    assert_eq!(h.doc(0), "unsaved");
}

#[test]
fn quit_dialog_closes_the_palette() {
    let mut h = Harness::new();
    h.text("a");
    h.press(Key::P, CTRL | Modifiers::SHIFT);
    assert!(h.app.palette.is_open());
    h.text("New File");
    h.run(Vec::new(), true, false);
    h.idle();
    // 確認の下に隠れたパレットで Enter が効いてはいけない。
    h.press(Key::Enter, Modifiers::NONE);
    h.idle();
    assert_eq!(h.app.docs.len(), 1);
    assert!(!h.app.palette.is_open());
}

#[test]
fn shortcuts_are_ignored_while_another_modal_is_open() {
    let mut h = Harness::new();
    h.run(Vec::new(), false, true);
    h.run(vec![key_event(Key::N, CTRL)], false, true);
    assert_eq!(h.app.docs.len(), 1);
}

#[test]
fn plugin_alt_shortcut_respects_platform_text_input() {
    let temp = TempDir::new("alt");
    let dir = temp.0.join("p");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("plugin.toml"),
        "id = \"p\"\nname = \"p\"\nmain = \"main.rhai\"\n\
         [[commands]]\nid = \"c\"\ntitle = \"c\"\nkeybinding = \"Alt+Q\"\nfunction = \"run\"\n",
    )
    .unwrap();
    std::fs::write(dir.join("main.rhai"), r#"fn run() { notify("alt shortcut ran"); }"#).unwrap();
    let mut h = Harness::new();
    h.app.plugins.load(&temp.0, &Default::default());
    assert_eq!(h.app.plugins.commands().len(), 1);
    let ran = |h: &Harness| h.app.toasts.iter().any(|t| t.0.message.contains("alt shortcut ran"));

    #[cfg(not(target_os = "macos"))]
    {
        // Preserve the existing shortcut case: Windows may also send its letter as Text.
        h.frame(vec![key_event(Key::Q, Modifiers::ALT), Event::Text("q".into())]);
        assert_eq!(h.doc(0), "");
        assert!(ran(&h), "{:?}", h.app.toasts);
    }
    #[cfg(target_os = "macos")]
    {
        // The return value of the input source matters, not the language or whether the text is ASCII.
        for text in ["q", "œ"] {
            h.frame(vec![key_event(Key::Q, Modifiers::ALT), Event::Text(text.into())]);
            assert!(!ran(&h));
        }
        assert_eq!(h.doc(0), "qœ");
    }
    let before = h.doc(0).to_owned();
    h.app.toasts.clear();
    h.press(Key::Q, Modifiers::ALT);
    h.idle();
    assert_eq!(h.doc(0), before);
    assert!(ran(&h), "{:?}", h.app.toasts);
}

#[test]
fn plugin_events_do_not_steal_focus() {
    let temp = TempDir::new("focus");
    let dir = temp.0.join("p");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("plugin.toml"), "id = \"p\"\nname = \"p\"\nmain = \"main.rhai\"\n").unwrap();
    std::fs::write(dir.join("main.rhai"), "fn on_change() { set_text(\"整形後\"); }").unwrap();
    let mut h = Harness::new();
    h.app.plugins.load(&temp.0, &Default::default());
    h.text("a");
    h.press(Key::F, CTRL | Modifiers::SHIFT);
    h.idle();
    std::thread::sleep(CHANGE_DEBOUNCE + Duration::from_millis(50));
    h.idle();
    assert_eq!(h.doc(0), "整形後");
    // 検索欄に入力している文字は、本文に入ってはいけない。
    h.text("z");
    h.idle();
    assert_eq!(h.doc(0), "整形後");
}

#[test]
fn queued_edits_stay_with_their_document() {
    let mut h = Harness::new();
    h.app.new_file();
    h.idle();
    h.app.apply_effects(vec![PluginEffect::ReplaceSelection("X".into())], true);
    let first = h.app.docs[0].id;
    h.app.activate_doc(first);
    h.idle();
    assert_eq!((h.doc(0), h.doc(1)), ("", ""));
}

#[test]
fn closing_the_palette_or_a_dialog_returns_focus() {
    let mut h = Harness::new();
    h.press(Key::P, CTRL | Modifiers::SHIFT);
    h.idle();
    h.press(Key::Escape, Modifiers::NONE);
    h.idle();
    h.text("a");
    assert_eq!(h.doc(0), "a");

    h.press(Key::W, CTRL);
    h.idle();
    h.press(Key::Escape, Modifiers::NONE);
    h.idle();
    h.text("b");
    assert_eq!(h.doc(0), "ab");

    // パレットから実行した操作のあとも、続けて入力できる。
    h.press(Key::P, CTRL | Modifiers::SHIFT);
    h.text("New File");
    h.press(Key::Enter, Modifiers::NONE);
    h.idle();
    h.text("c");
    assert_eq!((h.doc(0), h.doc(1)), ("ab", "c"));

    // 検索欄から開いた場合は、検索欄に戻る。
    h.press(Key::F, CTRL | Modifiers::SHIFT);
    h.idle();
    h.press(Key::P, CTRL | Modifiers::SHIFT);
    h.idle();
    h.press(Key::Escape, Modifiers::NONE);
    h.idle();
    assert_eq!(h.ctx.memory(|m| m.focused()), Some(crate::search::query_id()));
}

#[test]
fn edits_made_on_open_can_be_undone() {
    let temp = TempDir::new("on-open");
    let file = temp.0.join("a.txt");
    std::fs::write(&file, "元の本文").unwrap();
    let mut h = Harness::new();
    load_plugin(&mut h, &temp, "fn run() {} fn on_open() { set_text(\"変更後\"); }");
    assert!(h.app.open_file(&file));
    h.idle();
    assert_eq!(h.doc(1), "変更後");
    h.press(Key::Z, CTRL);
    assert_eq!(h.doc(1), "元の本文");
}

#[test]
fn changes_made_on_save_are_noticed() {
    let temp = TempDir::new("on-save");
    let file = temp.0.join("a.txt");
    std::fs::write(&file, "").unwrap();
    for edit in ["set_text(\"x\")", "insert(\"x\")"] {
        let mut h = Harness::new();
        load_plugin(&mut h, &temp, &format!("fn run() {{}} fn on_save() {{ {edit}; }}"));
        assert!(h.app.open_file(&file));
        h.idle();
        assert!(h.app.save(1, false, false));
        // 置き換えは次の描画まで本文に反映されないが、閉じる前に分かる必要がある。
        assert!(h.app.changed_after_save(1), "{edit}");
    }
}

#[test]
fn save_all_saves_the_rest_after_a_failure() {
    let temp = TempDir::new("save-all");
    let mut h = Harness::new();
    for name in ["a.txt", "b.txt"] {
        std::fs::write(temp.0.join(name), "").unwrap();
        assert!(h.app.open_file(&temp.0.join(name)));
        h.app.docs.last_mut().unwrap().text = "new".into();
    }
    // 1 つ目は、フォルダーに置き換わっていて保存できない(上書き確認になる)。
    std::fs::remove_file(temp.0.join("a.txt")).unwrap();
    std::fs::create_dir(temp.0.join("a.txt")).unwrap();
    h.app.docs[1].mark_unsaved();
    assert!(!h.app.save_all());
    assert!(matches!(h.app.dialog, Some(Dialog::Overwrite { id, .. }) if id == h.app.docs[1].id));
    assert_eq!(std::fs::read_to_string(temp.0.join("b.txt")).unwrap(), "new");
}

#[test]
fn chained_plugin_commands_and_opens_are_bounded() {
    let temp = TempDir::new("chain");
    for i in 0..12 {
        std::fs::write(temp.0.join(format!("{i}.txt")), "").unwrap();
    }
    let count = "let n = load_value(\"n\"); if n == () { n = 0; } n += 1; store_value(\"n\", n); set_status(`${n}`);";
    let mut h = Harness::new();
    load_plugin(&mut h, &temp, &format!("fn run() {{ {count} run_command(\"c\"); run_command(\"c\"); }}"));
    h.app.run_command("plugin.p.c", None);
    assert_eq!(h.app.plugins.status_items(), ["31"]);

    // on_open が次のファイルを開くのも、同じ上限で止まる。
    let mut h = Harness::new();
    h.app.explorer.set_root(temp.0.clone());
    load_plugin(&mut h, &temp, &format!("fn run() {{}} fn on_open() {{ {count} open_file(`${{n}}.txt`); }}"));
    assert!(h.app.open_file(&temp.0.join("0.txt")));
    assert_eq!(h.app.plugins.status_items(), ["5"]);
}

#[test]
fn split_editors_share_the_document_and_its_history() {
    let mut h = Harness::new();
    h.text("あ");
    h.press(Key::Backslash, CTRL);
    h.idle();
    let id = h.app.docs[0].id;
    assert_eq!(h.tabs(), [vec![Some(id)], vec![Some(id)]]);
    assert_eq!(h.app.focused, 1);
    h.press(Key::End, Modifiers::NONE);
    h.text("い");
    h.idle();
    assert_eq!(h.doc(0), "あい");
    // 左に戻って入力しても、右の入力と混ざらない。
    h.press(Key::Num1, CTRL);
    h.idle();
    assert_eq!(h.app.focused, 0);
    h.press(Key::End, Modifiers::NONE);
    h.text("う");
    h.idle();
    assert_eq!(h.doc(0), "あいう");
    // 右で取り消すと、左で入れた分から順に戻る。
    h.press(Key::Num2, CTRL);
    h.idle();
    h.press(Key::Z, CTRL);
    h.idle();
    assert_eq!(h.doc(0), "あい");
    h.press(Key::Z, CTRL);
    h.idle();
    assert_eq!(h.doc(0), "あ");

    // 片方を閉じても、もう片方にあるので確認せずに閉じて 1 つに戻る。
    h.press(Key::W, CTRL);
    h.idle();
    assert!(h.app.dialog.is_none());
    assert_eq!(h.tabs(), [vec![Some(id)]]);
    assert_eq!(h.app.focused, 0);
}

#[test]
fn close_all_asks_about_each_unsaved_document() {
    let mut h = Harness::new();
    h.text("a");
    h.app.new_file();
    h.app.new_file();
    h.idle();
    h.text("c");
    h.app.close_all();
    h.idle();
    // 1 つ目の確認。保存しない(閉じる)と、未編集の 2 つ目は黙って閉じ、3 つ目を確認する。
    let first = h.app.docs[0].id;
    assert!(matches!(h.app.dialog, Some(Dialog::CloseDirty(id)) if id == first));
    h.app.dialog = None;
    h.app.close_doc(first);
    h.idle();
    assert_eq!(h.app.docs.len(), 1);
    assert!(matches!(h.app.dialog, Some(Dialog::CloseDirty(id)) if id == h.app.docs[0].id));
    // キャンセルしたら残る。
    h.press(Key::Escape, Modifiers::NONE);
    h.idle();
    assert!(h.app.dialog.is_none());
    assert_eq!(h.app.docs.len(), 1);
}

#[test]
fn settings_and_preview_tabs_do_not_take_text_commands() {
    let temp = TempDir::new("tabs");
    let file = temp.0.join("a.md");
    std::fs::write(&file, "# 見出し").unwrap();
    let mut h = Harness::new();
    assert!(h.app.open_file(&file));
    h.idle();
    h.app.run_editor_command("markdown.preview");
    h.idle();
    assert_eq!(h.app.groups.len(), 2);
    assert_eq!(h.app.focused, 0);

    h.app.show_tab(TabContent::Settings(Default::default()));
    h.idle();
    assert!(h.app.active_text_doc().is_none());
    h.app.request(EditorRequest::ReplaceSelection("X".into()));
    h.idle();
    assert_eq!(h.doc(1), "# 見出し");

    // 本文のタブを閉じると、プレビューも一緒に閉じる。
    let doc = h.app.docs[1].id;
    h.app.activate_doc(doc);
    h.press(Key::W, CTRL);
    h.idle();
    assert_eq!(h.app.docs.len(), 1);
    assert_eq!(h.app.groups.len(), 1);
    // 閉じたファイルは開き直せる。
    h.press(Key::T, CTRL | Modifiers::SHIFT);
    h.idle();
    assert_eq!(h.app.docs.len(), 2);
}

#[test]
fn auto_save_writes_after_typing_stops() {
    let temp = TempDir::new("auto-save");
    let file = temp.0.join("a.txt");
    std::fs::write(&file, "").unwrap();
    let mut h = Harness::new();
    h.app.settings.auto_save = true;
    assert!(h.app.open_file(&file));
    h.idle();
    h.text("保存");
    h.idle();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "");
    std::thread::sleep(Duration::from_millis(1100));
    h.idle();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "保存");
    assert!(!h.app.docs[1].is_dirty());
}

#[test]
fn every_builtin_shortcut_parses_and_is_unique() {
    let mut seen = Vec::new();
    let mut ids = std::collections::HashSet::new();
    for (id, _, key) in BUILTIN_COMMANDS {
        assert!(ids.insert(id), "ID が重複: {id}");
        let shortcut = parse_shortcut(key);
        assert_eq!(shortcut.is_some(), !key.is_empty(), "{id}: {key}");
        if let Some(shortcut) = shortcut {
            assert!(!seen.contains(&shortcut), "キーが重複: {id}: {key}");
            seen.push(shortcut);
        }
    }
    for id in EDITOR_KEY_COMMANDS {
        assert!(ids.contains(id), "{id}");
    }
    assert!(parse_shortcut("A").is_none(), "修飾なしの文字は割り当て不可");
    assert!(parse_shortcut("F5").is_some());
}

/// 言語サーバーが使えないファイルで整形しても、黙って無視せず、キーの文字も入らない。
#[test]
fn format_shortcut_explains_why_it_cannot_run() {
    let mut h = Harness::new();
    h.text("abc");
    let mods = Modifiers::ALT | Modifiers::SHIFT;
    let warned = |h: &Harness| h.app.toasts.iter().any(|t| t.0.message.contains("language server is"));
    #[cfg(not(target_os = "macos"))]
    {
        h.frame(vec![key_event(Key::F, mods), Event::Text("F".into())]);
        h.idle();
        assert_eq!(h.doc(0), "abc");
        assert!(warned(&h), "{:?}", h.app.toasts);
    }
    #[cfg(target_os = "macos")]
    {
        for text in ["F", "Ï"] {
            h.frame(vec![key_event(Key::F, mods), Event::Text(text.into())]);
            h.idle();
            assert!(!warned(&h));
        }
        assert_eq!(h.doc(0), "abcFÏ");
    }
    let before = h.doc(0).to_owned();
    h.app.toasts.clear();
    h.press(Key::F, mods);
    h.idle();
    assert_eq!(h.doc(0), before);
    assert!(warned(&h), "{:?}", h.app.toasts);
}

/// どの組み込みコマンドも、担当の処理につながっている。
#[test]
fn every_builtin_command_is_handled() {
    // ファイル選択などの OS のダイアログを出すものは実行しない。
    // 無題のドキュメントの保存も「名前を付けて保存」のダイアログになる。
    let skip = ["file.open", "file.openFolder", "file.save", "file.saveAs", "file.saveAll", "plugins.install"];
    // 実際のファイルを開くものは、後続の編集がそれに当たるので実行しない。
    let opens = ["help.plugins"];
    // 設定を書き換えるものは、ディスクに触れるので実行しない。
    let writes = |id: &str| {
        id.starts_with("view.toggle") || id.starts_with("view.zoom") || id.starts_with("preferences.toggle")
    };
    let mut h = Harness::new();
    for &(id, _, _) in BUILTIN_COMMANDS {
        if skip.contains(&id) || opens.contains(&id) || writes(id) || id == "file.closeFolder" || id.starts_with("plugins.") {
            continue;
        }
        h.app.toasts.clear();
        h.app.dialog = None;
        h.app.palette.close();
        let ctx = h.ctx.clone();
        h.app.run_command(id, Some(&ctx));
        assert!(!h.app.toasts.iter().any(|t| t.0.message.starts_with("Unknown command")), "{id}");
        h.idle();
    }
}

#[test]
fn file_drop_is_ignored_while_a_modal_is_open_but_works_after_close() {
    #[derive(Debug)]
    struct Dropped(PathBuf);
    impl egui::DroppedFile for Dropped {
        fn path(&self) -> &std::path::Path { &self.0 }
        fn bytes(&self) -> Result<Vec<u8>, String> { std::fs::read(&self.0).map_err(|e| e.to_string()) }
    }
    let temp = TempDir::new("modal-native-drop");
    let file = temp.0.join("dropped.txt");
    std::fs::write(&file, "safe fixture").unwrap();
    let mut h = Harness::new();
    let drop_file = |h: &mut Harness| {
        let input = RawInput { dropped_files: vec![std::sync::Arc::new(Dropped(file.clone()))],
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0))), ..Default::default() };
        // Headless renderer: acknowledge texture updates, just like Harness::run.
        h.ctx.run_ui(input, |ui| h.app.draw(ui)).textures_delta.clear();
    };
    h.app.dialog = Some(Dialog::NewPlugin(Default::default()));
    h.idle();
    drop_file(&mut h);
    assert!(h.app.dialog.is_some());
    h.press(Key::Escape, Modifiers::NONE);
    h.idle();
    assert!(h.app.dialog.is_none(), "Escape must first close the actual modal");
    assert!(!h.app.docs.iter().any(|d| d.path.as_ref() == Some(&file)));
    drop_file(&mut h);
    assert!(h.app.docs.iter().any(|d| d.path.as_ref() == Some(&file)));
}

#[test]
fn native_menu_queued_click_is_invalidated_when_destination_changes() {
    use crate::ui::menus::NativeMenuContext;
    let mut h = Harness::new();
    let mut context = NativeMenuContext::default();
    let a = std::path::Path::new("workspace-a");
    let b = std::path::Path::new("workspace-b");
    let first = h.app.menu_input_destination(&h.ctx);
    assert!(context.refresh(first, Some(1), Some(a)));
    assert!(!context.refresh(first, Some(1), Some(a)));
    h.app.new_file();
    h.idle();
    let next = h.app.menu_input_destination(&h.ctx);
    assert!(context.refresh(next, Some(1), Some(a)));
    assert!(context.refresh(next, Some(2), Some(a)));
    assert!(context.refresh(next, Some(2), Some(b)));
    assert!(context.refresh(next, Some(2), None));
    assert!(!context.refresh(next, Some(2), None));
}

#[test]
fn delayed_menu_input_destination_distinguishes_tabs() {
    let mut h = Harness::new();
    let first = h.app.menu_input_destination(&h.ctx);
    h.app.new_file();
    h.idle();
    let second = h.app.menu_input_destination(&h.ctx);
    assert_ne!(first, second);
    assert_ne!(first.document, second.document);
    assert_ne!(first.tab, second.tab);
}

#[cfg(target_os = "macos")]
#[test]
fn delayed_menu_undo_is_not_redirected_after_switching_documents() {
    let mut h = Harness::new();
    h.text("first");
    h.app.new_file();
    h.idle();
    h.text("second");
    h.app.groups[0].active = 0;
    h.idle();
    let ctx = h.ctx.clone();
    h.app.run_command("edit.undo", Some(&ctx));
    assert!(h.app.chrome.pending_input.is_some());
    h.app.groups[0].active = 1;
    h.idle();
    assert_eq!(h.doc(0), "first");
    assert_eq!(h.doc(1), "second");
    assert!(h.app.chrome.pending_input.is_none());
    assert!(h.app.menu_input_target.is_none());
}
#[cfg(target_os = "macos")]
#[test]
fn menu_cut_keeps_the_selected_document_and_does_not_queue_a_viewport_cut() {
    let mut h = Harness::new();
    h.text("selected text");
    h.press(Key::A, CTRL);
    let ctx = h.ctx.clone();
    h.app.run_command("edit.cut", Some(&ctx));
    h.idle();
    assert_eq!(h.doc(0), "");
    assert!(h.app.chrome.pending_input.is_none());
    assert!(h.app.menu_input_target.is_none());
}
#[test]
fn window_title_updates_on_actual_visible_changes_only() {
    let mut doc = Document::untitled(1, 5);
    assert_eq!(changed_window_title("", None).as_deref(), Some("RustCode"));
    assert_eq!(changed_window_title("RustCode", None), None);
    assert_eq!(changed_window_title("", Some(&doc)).as_deref(), Some("Untitled-5 - RustCode"));
    assert_eq!(changed_window_title("Untitled-5 - RustCode", Some(&doc)), None);
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        doc.path = Some(std::ffi::OsStr::from_bytes(b"bad-\xff").into());
        assert_eq!(changed_window_title("bad-� - RustCode", Some(&doc)), None);
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        doc.path = Some(std::ffi::OsString::from_wide(&[0xd800]).into());
        assert_eq!(changed_window_title("� - RustCode", Some(&doc)), None);
    }
    doc.path = Some(PathBuf::from("日本語 - RustCode"));
    let clean = changed_window_title("Untitled-5 - RustCode", Some(&doc)).unwrap();
    assert_eq!(clean, "日本語 - RustCode - RustCode");
    assert_eq!(changed_window_title(&clean, Some(&doc)), None);
    doc.mark_unsaved();
    let dirty = changed_window_title(&clean, Some(&doc)).unwrap();
    assert_eq!(dirty, "● 日本語 - RustCode - RustCode");
    assert_eq!(changed_window_title(&dirty, Some(&doc)), None);
    assert_eq!(changed_window_title(&dirty, None).as_deref(), Some("RustCode"));
}

#[test]
fn tracking_the_same_active_file_preserves_mru_order_and_moves_a_reopened_file_to_front() {
    let mut h = Harness::new();
    h.app.recent_files = (0..50).map(|i| format!("file{i}")).collect();
    h.app.docs[0].path = Some(PathBuf::from("file17"));
    h.app.track_recent_file();
    assert_eq!(&h.app.recent_files[..3], ["file17", "file0", "file1"]);
    assert_eq!(h.app.recent_files.len(), 50);
    let original = h.app.recent_files[0].as_ptr();
    h.app.track_recent_file();
    assert_eq!(h.app.recent_files[0].as_ptr(), original);
    h.app.docs[0].path = Some(PathBuf::from("新規"));
    h.app.track_recent_file();
    assert_eq!(&h.app.recent_files[..2], ["新規", "file17"]);
    assert_eq!(h.app.recent_files.len(), 50);
    assert!(!h.app.recent_files.iter().any(|p| p == "file49"));
}

#[cfg(target_os = "macos")]
#[test]
fn delayed_menu_cut_is_discarded_when_the_window_loses_focus() {
    let mut h = Harness::new();
    h.text("keep selection");
    h.press(Key::A, CTRL);
    let ctx = h.ctx.clone();
    for regained_focus in [false, true] {
        h.app.run_command("edit.cut", Some(&ctx));
        assert!(h.app.chrome.pending_input.is_some());
        let mut events = vec![Event::WindowFocused(false)];
        if regained_focus { events.push(Event::WindowFocused(true)); }
        let input = RawInput { focused: regained_focus, events, ..Default::default() };
        let _ = ctx.run_ui(input, |ui| h.app.send_pending_input(ui.ctx()));
        assert!(h.app.chrome.pending_input.is_none() && h.app.menu_input_target.is_none());
        h.idle();
        assert_eq!(h.doc(0), "keep selection");
    }
}
