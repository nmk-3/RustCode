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
        eframe::App::raw_input_hook(app, &self.ctx, &mut input);
        let mut frame = eframe::Frame::_new_kittest();
        let mut output = self.ctx.run_ui(input, |ui| {
            if modal {
                egui::Modal::new(egui::Id::unique("other-modal")).show(ui.ctx(), |ui| ui.label("?"));
            }
            eframe::App::logic(app, ui.ctx(), &mut frame);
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
    // Native macOS uses its separate close/park flow; other platforms defer Quit
    // until the final queued edit has reached the document.
    assert_eq!(h.doc(0), if cfg!(target_os = "macos") { "a" } else { "ay" });
}

fn run_native_logic(h: &mut Harness, input: &mut RawInput) -> egui::LogicOutput {
    eframe::App::raw_input_hook(&mut h.app, &h.ctx, input);
    let mut frame = eframe::Frame::_new_kittest();
    h.ctx.run_logic(input, |ctx| eframe::App::logic(&mut h.app, ctx, &mut frame))
}

#[test]
fn minimized_close_without_a_ui_pass_cancels_and_preserves_dirty_text() {
    let mut h = Harness::new();
    h.text("not saved");
    let mut input = RawInput::default();
    let root = input.viewports.entry(ViewportId::ROOT).or_default();
    root.minimized = Some(true);
    root.events.push(ViewportEvent::Close);
    let output = run_native_logic(&mut h, &mut input);
    let commands = &output.viewport_commands[&ViewportId::ROOT];
    assert!(commands.contains(&egui::ViewportCommand::CancelClose));
    assert!(commands.contains(&egui::ViewportCommand::Minimized(false)));
    assert!(matches!(h.app.dialog, Some(Dialog::Quit)));
    assert_eq!(h.doc(0), "not saved");
}

#[test]
fn first_edit_in_native_close_frame_still_prompts() {
    let mut h = Harness::new();
    assert!(!h.app.changed_after_save(0));
    h.run(vec![Event::Text("last character".into())], true, false);
    assert_eq!(h.doc(0), "last character");
    assert!(matches!(h.app.dialog, Some(Dialog::Quit)));
}

#[cfg(not(target_os = "macos"))]
#[test]
fn occluded_logic_only_close_keeps_existing_dialog_and_dirty_document() {
    let mut h = Harness::new();
    h.text("retained");
    h.app.dialog = Some(Dialog::CloseDirty(h.app.docs[0].id));
    let mut input = RawInput { focused: false, ..Default::default() };
    let root = input.viewports.entry(ViewportId::ROOT).or_default();
    root.minimized = Some(false); // occluded/another workspace, not minimized
    root.events.push(ViewportEvent::Close);
    let output = run_native_logic(&mut h, &mut input);
    let commands = &output.viewport_commands[&ViewportId::ROOT];
    assert!(commands.contains(&egui::ViewportCommand::CancelClose));
    assert!(commands.contains(&egui::ViewportCommand::Focus));
    assert!(matches!(h.app.dialog, Some(Dialog::CloseDirty(_))));
    assert_eq!(h.doc(0), "retained");
}

#[cfg(not(target_os = "macos"))]
#[test]
fn logic_only_close_does_not_discard_unconsumed_first_edit() {
    let mut h = Harness::new();
    assert!(!h.app.changed_after_save(0));
    let mut input = RawInput { focused: true, events: vec![Event::Text("last character".into())], ..Default::default() };
    let root = input.viewports.entry(ViewportId::ROOT).or_default();
    root.minimized = Some(true);
    root.events.push(ViewportEvent::Close);
    let output = run_native_logic(&mut h, &mut input);
    assert!(output.viewport_commands[&ViewportId::ROOT].contains(&egui::ViewportCommand::CancelClose));
    assert!(h.app.close_after_input && !h.app.quit_confirmed);
    assert_eq!(h.doc(0), ""); // eframe has not delivered the raw input to the UI yet
    // eframe replays the same unconsumed Close and the pending text on a visible pass.
    h.run(input.events, true, false);
    assert_eq!(h.doc(0), "last character");
    assert!(matches!(h.app.dialog, Some(Dialog::Quit)));
    assert!(!h.app.quit_confirmed && !h.app.close_after_input);
}

#[cfg(not(target_os = "macos"))]
#[test]
fn dirty_close_preserves_final_text_or_paste_in_visible_and_logic_only_passes() {
    for hidden in [false, true] {
        let mut h = Harness::new();
        h.text("before");
        let events = vec![Event::Text("!".into()), Event::Paste(" after".into())];
        if hidden {
            let mut input = RawInput { focused: true, events: events.clone(), ..Default::default() };
            let root = input.viewports.entry(ViewportId::ROOT).or_default();
            root.minimized = Some(true);
            root.events.push(ViewportEvent::Close);
            let output = run_native_logic(&mut h, &mut input);
            assert!(output.viewport_commands[&ViewportId::ROOT].contains(&egui::ViewportCommand::CancelClose));
            assert!(h.app.dialog.is_none() && h.app.close_after_input);
            // A subsequent logic-only pass may have no new events; do not consume
            // the queued native close until the actual visible editor pass.
            let mut again = RawInput::default();
            again.viewports.entry(ViewportId::ROOT).or_default().events.push(ViewportEvent::Close);
            let output = run_native_logic(&mut h, &mut again);
            assert!(output.viewport_commands[&ViewportId::ROOT].contains(&egui::ViewportCommand::CancelClose));
            assert!(h.app.dialog.is_none() && h.app.close_after_input);
            assert_eq!(h.doc(0), "before");
        }
        h.run(events, true, false);
        assert_eq!(h.doc(0), "before! after");
        assert!(matches!(h.app.dialog, Some(Dialog::Quit)));
        assert!(!h.app.close_after_input && !h.app.quit_confirmed);
        h.idle();
        assert_eq!(h.doc(0), "before! after");
    }
}

#[cfg(not(target_os = "macos"))]
#[test]
fn undo_in_close_frame_can_make_an_existing_document_clean() {
    let temp = TempDir::new("close-undo-clean");
    let file = temp.file("source.txt", "base");
    let mut h = Harness::new();
    assert!(h.app.open_file(&file));
    h.idle();
    let i = h.app.active_text_doc().unwrap();
    h.app.request(EditorRequest::GotoPosition { line: 1, col: 5 });
    h.idle();
    h.text("!");
    assert!(h.app.changed_after_save(i));
    h.run(vec![key_event(Key::Z, CTRL)], true, false);
    assert_eq!(h.doc(i), "base");
    assert!(!h.app.changed_after_save(i));
    assert!(h.app.dialog.is_none() && h.app.quit_confirmed && !h.app.close_after_input);
}

#[cfg(not(target_os = "macos"))]
#[test]
fn clean_logic_only_close_without_pending_input_needs_no_confirmation() {
    let mut h = Harness::new();
    let mut input = RawInput::default();
    input.viewports.entry(ViewportId::ROOT).or_default().events.push(ViewportEvent::Close);
    let output = run_native_logic(&mut h, &mut input);
    assert!(!output.viewport_commands.get(&ViewportId::ROOT).is_some_and(|commands| commands.contains(&egui::ViewportCommand::CancelClose)));
    assert!(h.app.dialog.is_none() && !h.app.close_after_input);
}

#[cfg(not(target_os = "macos"))]
#[test]
fn delayed_clean_close_finishes_if_pending_input_has_no_edit() {
    let mut h = Harness::new();
    let mut input = RawInput { events: vec![key_event(Key::F6, Modifiers::NONE)], ..Default::default() };
    input.viewports.entry(ViewportId::ROOT).or_default().events.push(ViewportEvent::Close);
    let output = run_native_logic(&mut h, &mut input);
    assert!(output.viewport_commands[&ViewportId::ROOT].contains(&egui::ViewportCommand::CancelClose));
    h.run(input.events, true, false);
    assert!(h.app.quit_confirmed && !h.app.close_after_input);
    assert!(h.app.dialog.is_none());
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
fn plugin_diagnostic_navigation_is_not_an_unrestricted_user_open() {
    let temp = TempDir::new("diagnostic-open");
    let workspace = temp.0.join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    let inside = workspace.join("candidate.rs");
    let outside = temp.0.join("outside.rs");
    std::fs::write(&inside, "fn main() {}").unwrap();
    std::fs::write(&outside, "private data").unwrap();
    let mut h = Harness::new();
    h.app.explorer.set_root(workspace);
    h.app.handle_action(crate::commands::AppAction::OpenPluginDiagnosticAt { path: outside.clone(), line: 1, col: 1 }, &h.ctx);
    assert!(!h.app.docs.iter().any(|doc| doc.path.as_ref() == Some(&outside)));
    h.app.handle_action(crate::commands::AppAction::OpenPluginDiagnosticAt { path: inside, line: 1, col: 1 }, &h.ctx);
    assert!(h.app.editor_context().plugin_opened);
    assert_eq!(h.app.editor_context().language, "Rust");
    // Explicitly opening through the normal UI is an ordinary user open.
    h.app.handle_action(crate::commands::AppAction::OpenFileAt { path: outside, line: 1, col: 1 }, &h.ctx);
    assert!(!h.app.editor_context().plugin_opened);
}

#[test]
fn a_change_handler_does_not_trigger_itself_on_the_following_frame() {
    let temp = TempDir::new("change-handler-once");
    let dir = temp.0.join("p");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("plugin.toml"), "id = 'p'\nname = 'p'\nmain = 'main.rhai'\n").unwrap();
    std::fs::write(dir.join("main.rhai"), r#"fn on_change() { insert("x"); }"#).unwrap();
    let mut h = Harness::new();
    h.app.plugins.load(&temp.0, &Default::default());
    h.text("a");
    std::thread::sleep(CHANGE_DEBOUNCE + Duration::from_millis(50));
    h.idle();
    h.idle();
    let after = h.doc(0).to_owned();
    assert!(after.contains('x'));
    std::thread::sleep(CHANGE_DEBOUNCE + Duration::from_millis(50));
    h.idle();
    h.idle();
    assert_eq!(h.doc(0), after);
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
    // A directory cannot be reviewed as an external document version.
    std::fs::remove_file(temp.0.join("a.txt")).unwrap();
    std::fs::create_dir(temp.0.join("a.txt")).unwrap();
    h.app.docs[1].mark_unsaved();
    assert!(!h.app.save_all());
    assert!(h.app.dialog.is_none());
    assert!(temp.0.join("a.txt").is_dir());
    assert_eq!(h.doc(1), "new");
    assert!(h.app.docs[1].is_dirty());
    assert_eq!(std::fs::read_to_string(temp.0.join("b.txt")).unwrap(), "new");
    assert!(!h.app.docs[2].is_dirty());
}

#[test]
fn save_all_retains_regular_external_change_confirmation() {
    let temp = TempDir::new("save-all-review");
    let first = temp.file("a.txt", "original");
    let second = temp.file("b.txt", "original");
    let mut h = Harness::new();
    for path in [&first, &second] {
        assert!(h.app.open_file(path));
        h.app.docs.last_mut().unwrap().text = "new".into();
    }
    std::fs::write(&first, "external").unwrap();
    assert!(!h.app.save_all());
    assert!(matches!(h.app.dialog, Some(Dialog::Overwrite { id, .. }) if id == h.app.docs[1].id));
    assert_eq!(std::fs::read_to_string(first).unwrap(), "external");
    assert_eq!(h.doc(1), "new");
    assert!(h.app.docs[1].is_dirty());
    assert_eq!(std::fs::read_to_string(second).unwrap(), "new");
    assert!(!h.app.docs[2].is_dirty());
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
fn tab_cycle_keeps_document_contents_and_dirty_state() {
    let mut h = Harness::new();
    h.text("alpha");
    h.app.new_file();
    h.idle();
    h.text("beta");
    h.app.new_file();
    h.idle();
    let snapshot = |h: &Harness| h.app.docs.iter().enumerate()
        .map(|(i, d)| (d.text.clone(), h.app.changed_after_save(i))).collect::<Vec<_>>();
    let before = snapshot(&h);
    let modifier = if cfg!(target_os = "macos") { Modifiers::CTRL } else { CTRL };
    assert_eq!(h.app.group().active, 2);
    for (mods, tab) in [(modifier, 0), (modifier, 1), (modifier | Modifiers::SHIFT, 0), (modifier | Modifiers::SHIFT, 2)] {
        h.press(Key::Tab, mods);
        h.idle();
        assert_eq!(h.app.group().active, tab);
        assert_eq!(snapshot(&h), before);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn mac_tab_cycle_respects_remaps_and_active_composition() {
    let mut h = Harness::new();
    h.text("alpha");
    h.app.new_file();
    h.idle();
    h.text("beta");
    crate::shortcuts::assign(&mut h.app.settings.shortcut_overrides, "view.nextTab", "Control+F10", &[]).unwrap();
    h.press(Key::Tab, Modifiers::CTRL);
    h.idle();
    assert_eq!(h.app.group().active, 1);
    assert_eq!(h.doc(1), "beta");
    h.press(Key::F10, Modifiers::CTRL);
    h.idle();
    assert_eq!(h.app.group().active, 0);
    h.frame(vec![Event::Ime(egui::ImeEvent::Preedit { text: "に".into(), active_range_chars: None }),
        key_event(Key::Tab, Modifiers::CTRL | Modifiers::SHIFT)]);
    assert_eq!(h.app.group().active, 0);
    let composing = h.doc(0).to_owned();
    h.press(Key::F10, Modifiers::CTRL);
    assert_eq!(h.app.group().active, 0);
    assert_eq!(h.doc(0), composing);
    h.frame(vec![Event::Ime(egui::ImeEvent::Commit("日".into()))]);
    h.idle();
    assert_eq!(h.doc(0), "alpha日");
    assert_eq!(h.doc(1), "beta");
    h.press(Key::Tab, Modifiers::CTRL | Modifiers::SHIFT);
    h.idle();
    assert_eq!(h.app.group().active, 1);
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

// Exercise the same pointer-driven title menu as the actual application. The clipboard
// write commands emitted by the headless Harness are not sent to the OS clipboard.
fn click_inline_label(h: &mut Harness, label: &str) {
    let label = crate::i18n::t_dyn(label);
    let pos = h.text_position(&label).unwrap_or_else(|| panic!("menu label not visible: {label}"));
    let button = |pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary,
        pressed, modifiers: Modifiers::NONE };
    h.frame(vec![Event::PointerMoved(pos), button(true)]);
    h.frame(vec![button(false)]);
}

fn choose_inline_edit(h: &mut Harness, menu: &str, item: &str) {
    click_inline_label(h, menu);
    h.idle();
    click_inline_label(h, item);
}

fn preedit(text: &str) -> Event {
    Event::Ime(egui::ImeEvent::Preedit { text: text.into(), active_range_chars: None })
}

#[test]
fn unconfirmed_ime_is_never_saved_and_commit_or_cancel_allows_saving() {
    let temp = TempDir::new("ime-save-fence");
    let file = temp.file("source.txt", "base");
    let mut h = Harness::new();
    assert!(h.app.open_file(&file));
    h.idle();
    let i = h.app.active_text_doc().unwrap();
    h.app.request(EditorRequest::GotoPosition { line: 1, col: 5 });
    h.idle();
    h.frame(vec![preedit("とちゅう")]);
    assert!(h.app.is_composing() && h.doc(i).contains("とちゅう"));
    let ctx = h.ctx.clone();
    h.app.run_command("file.save", Some(&ctx));
    h.app.run_command("file.saveAll", Some(&ctx));
    assert!(!h.app.save_at(i, file.clone(), true, false));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "base");
    assert!(h.app.is_composing());
    h.frame(vec![Event::Ime(egui::ImeEvent::Commit("途中".into()))]);
    h.idle();
    assert!(!h.app.is_composing());
    h.app.run_command("file.save", Some(&ctx));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "base途中");
    h.frame(vec![preedit("とりけし")]);
    assert!(h.app.is_composing());
    h.frame(vec![preedit("")]);
    h.idle();
    assert!(!h.app.is_composing());
    assert!(h.app.save_all());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "base途中");
}

#[test]
fn canceling_ime_over_selection_restores_the_original_text() {
    for cancel in [preedit(""), Event::Ime(egui::ImeEvent::Commit(String::new()))] {
        let temp = TempDir::new("ime-selected-cancel");
        let file = temp.file("source.txt", "original");
        let mut h = Harness::new();
        assert!(h.app.open_file(&file));
        h.idle();
        let i = h.app.active_text_doc().unwrap();
        h.press(Key::A, CTRL);
        h.frame(vec![preedit("仮")]);
        assert_eq!(h.doc(i), "仮");
        assert!(h.app.is_composing());
        h.frame(vec![cancel]);
        assert_eq!(h.doc(i), "original");
        assert!(!h.app.is_composing());
        assert!(h.app.save(i, false, false));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "original");
    }
}

#[test]
fn ime_batch_commit_or_plain_text_before_new_preedit_is_not_lost_on_cancel() {
    for prior_composition in [false, true] {
        let temp = TempDir::new("ime-batch-cancel");
        let file = temp.file("source.txt", "base");
        let mut h = Harness::new();
        assert!(h.app.open_file(&file));
        h.idle();
        let i = h.app.active_text_doc().unwrap();
        h.app.request(EditorRequest::GotoPosition { line: 1, col: 5 });
        h.idle();
        let committed = if prior_composition {
            h.frame(vec![preedit("かくてい")]);
            assert!(h.app.is_composing());
            Event::Ime(egui::ImeEvent::Commit("確定".into()))
        } else {
            Event::Text("確定".into())
        };
        h.frame(vec![committed, preedit("未確定")]);
        assert_eq!(h.doc(i), "base確定未確定");
        assert!(h.app.is_composing());
        assert!(!h.app.save(i, false, false));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "base");
        h.frame(vec![preedit("")]);
        assert_eq!(h.doc(i), "base確定");
        assert!(!h.app.is_composing());
        assert!(h.app.save(i, false, false));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "base確定");
    }
}

#[test]
fn actual_file_menu_save_never_persists_preedit_after_pointer_focus_change() {
    let temp = TempDir::new("ime-menu-save");
    let file = temp.file("source.txt", "base");
    let mut h = Harness::new();
    assert!(h.app.open_file(&file));
    h.idle();
    let i = h.app.active_text_doc().unwrap();
    h.app.request(EditorRequest::GotoPosition { line: 1, col: 5 });
    h.idle();
    h.frame(vec![preedit("とちゅう")]);
    assert!(h.app.is_composing() && h.doc(i).contains("とちゅう"));
    choose_inline_edit(&mut h, "File", "Save");
    h.idle();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "base");
    // Focus can be retained (save was refused) or explicitly canceled.
    // Either way the editor can resume ordinary saving after cancellation.
    h.app.request(EditorRequest::GotoPosition { line: 1, col: 5 });
    h.idle();
    if h.app.is_composing() {
        h.frame(vec![preedit("")]);
        h.idle();
    }
    assert!(!h.app.is_composing());
    assert!(h.app.save(i, false, false));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "base");
}

#[test]
fn losing_ime_owner_or_disabling_cancels_only_provisional_text() {
    let temp = TempDir::new("ime-switch-save");
    let a = temp.file("a.txt", "base");
    let b = temp.file("b.txt", "other");
    let mut h = Harness::new();
    assert!(h.app.open_file(&a));
    h.idle();
    let i = h.app.active_text_doc().unwrap();
    h.app.request(EditorRequest::GotoPosition { line: 1, col: 5 });
    h.idle();
    h.text("!");
    h.frame(vec![preedit("未確定")]);
    assert!(h.app.is_composing() && h.doc(i).contains("未確定"));
    assert!(h.app.open_file(&b));
    h.idle();
    assert!(!h.app.is_composing());
    assert_eq!(h.doc(i), "base!");
    assert!(h.app.save_all());
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "base!");
    assert!(h.app.open_file(&a));
    h.idle();
    h.frame(vec![preedit("別の未確定")]);
    assert!(h.app.is_composing());
    #[allow(deprecated)]
    h.frame(vec![Event::Ime(egui::ImeEvent::Disabled)]);
    h.idle();
    assert!(!h.app.is_composing());
    assert_eq!(h.doc(i), "base!");
    assert!(h.app.save(i, false, false));
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "base!");
}

#[test]
fn inline_menu_edit_search_uses_the_original_field_and_never_the_body() {
    let mut h = Harness::new();
    h.text("original contentCANARY");
    h.app.request(EditorRequest::Find);
    h.idle();
    h.text("query");
    h.time += 2.0;
    h.idle();
    h.text("x");
    h.time += 2.0;
    h.idle();
    let field = h.app.native_search_field(&h.ctx).expect("find focus");
    let dirty = h.app.changed_after_save(0);
    choose_inline_edit(&mut h, "Edit", "Undo");
    assert!(h.app.inline_search_edit.is_some(), "menu selected a search edit");
    h.idle();
    assert_eq!(h.app.search_menu_field_text(field), Some("query"));
    assert_eq!(h.doc(0), "original contentCANARY");
    choose_inline_edit(&mut h, "Edit", "Redo");
    h.idle();
    assert_eq!(h.app.search_menu_field_text(field), Some("queryx"));
    choose_inline_edit(&mut h, "Selection", "Select All");
    h.idle();
    assert!(crate::ui::search_menu_edit::Command::Cut.available(&h.ctx, field));
    choose_inline_edit(&mut h, "Edit", "Copy");
    h.idle();
    assert_eq!(h.app.search_menu_field_text(field), Some("queryx"));
    assert!(crate::ui::search_menu_edit::Command::Cut.available(&h.ctx, field));
    choose_inline_edit(&mut h, "Edit", "Cut");
    h.idle();
    assert_eq!(h.app.search_menu_field_text(field), Some(""));
    choose_inline_edit(&mut h, "Edit", "Paste");
    assert!(h.app.inline_search_edit.is_some());
    // Inject a deterministic clipboard result into the production delivery path, without
    // reading/replacing the real clipboard or relying on a graphical CI session.
    let ctx = h.ctx.clone();
    h.time += 0.05;
    let raw = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200., 800.))),
        time: Some(h.time), focused: true, ..Default::default() };
    let mut output = ctx.run_ui(raw, |ui| {
        let id = h.app.prepare_inline_search_edit_with(ui.ctx(), |cmd| cmd.event_with(|| Ok("paste-only".into())));
        assert_eq!(id, Some(field));
        h.app.draw(ui);
        crate::ui::search_menu_edit::clear(ui.ctx(), field);
    });
    output.textures_delta.clear();
    assert_eq!(h.app.search_menu_field_text(field), Some("paste-only"));
    assert_eq!(h.app.native_search_field(&ctx), Some(field));
    assert_eq!(h.doc(0), "original contentCANARY");
    assert_eq!(h.app.changed_after_save(0), dirty);
    assert!(h.app.chrome.pending_input.is_none());
}

#[test]
fn shortcut_search_keeps_the_focus_when_the_window_gets_short() {
    let mut h = Harness::new();
    let ctx = h.ctx.clone();
    h.app.run_command("help.shortcuts", Some(&ctx));
    h.idle();
    let hint = h.text_position(&crate::i18n::t("Search keyboard shortcuts")).expect("search box");
    let button = |pressed| Event::PointerButton { pos: hint, button: egui::PointerButton::Primary,
        pressed, modifiers: Modifiers::NONE };
    h.frame(vec![Event::PointerMoved(hint), button(true)]);
    h.frame(vec![button(false)]);
    h.text("ab");
    h.idle();
    // 低くなると見出しを省くなど、配置が変わる。入力先は変わらない。
    for events in [vec![], vec![], vec![Event::Text("cd".into())], vec![], vec![]] {
        h.time += 0.05;
        let raw = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 420.0))),
            time: Some(h.time), focused: true, events, ..Default::default() };
        let app = &mut h.app;
        let mut output = h.ctx.run_ui(raw, |ui| app.draw(ui));
        output.textures_delta.clear();
    }
    h.idle();
    assert!(h.text_position("abcd").is_some(), "the text typed after shrinking reaches the search box");
}

#[test]
fn inline_menu_edit_also_works_from_a_touch_screen() {
    let mut h = Harness::new();
    h.text("body canary");
    h.app.request(EditorRequest::Find);
    h.idle();
    h.text("query");
    h.idle();
    // タッチでは、Touch と、マウス代わりのイベントが同じコマに届く。
    let tap = |h: &mut Harness, label: &str| {
        let pos = h.text_position(&crate::i18n::t_dyn(label)).unwrap_or_else(|| panic!("menu label not visible: {label}"));
        let touch = |phase| Event::Touch { device_id: egui::TouchDeviceId(0), id: egui::TouchId(1), phase, pos, force: None };
        let button = |pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary,
            pressed, modifiers: Modifiers::NONE };
        h.frame(vec![touch(egui::TouchPhase::Start), Event::PointerMoved(pos), button(true)]);
        h.frame(vec![touch(egui::TouchPhase::End), button(false), Event::PointerGone]);
    };
    tap(&mut h, "Edit");
    h.idle();
    tap(&mut h, "Paste");
    assert!(h.app.inline_search_edit.is_some(), "Paste was offered to the find field");
    assert_eq!(h.doc(0), "body canary");
    // 次のコマ(欄へ届けるコマ)でペンや指が浮いて動いていても、取り消さない。
    let ctx = h.ctx.clone();
    h.time += 0.05;
    let hover = Event::Touch { device_id: egui::TouchDeviceId(0), id: egui::TouchId(2),
        phase: egui::TouchPhase::Move, pos: Pos2::new(5.0, 5.0), force: None };
    let raw = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200., 800.))),
        time: Some(h.time), focused: true, events: vec![hover, Event::PointerMoved(Pos2::new(5.0, 5.0))],
        ..Default::default() };
    let mut field = None;
    let mut output = ctx.run_ui(raw, |ui| {
        field = h.app.prepare_inline_search_edit_with(ui.ctx(), |cmd| cmd.event_with(|| Ok("貼り付け".into())));
        h.app.draw(ui);
        if let Some(field) = field {
            crate::ui::search_menu_edit::clear(ui.ctx(), field);
        }
    });
    output.textures_delta.clear();
    let field = field.expect("the edit is delivered while a pen hovers");
    assert_eq!(h.app.search_menu_field_text(field), Some("query貼り付け"));
}

#[test]
fn inline_menu_search_target_is_discarded_after_a_tab_switch_or_new_input() {
    let mut h = Harness::new();
    h.text("body canary");
    h.app.request(EditorRequest::Find);
    h.idle();
    h.text("first query");
    h.idle();
    click_inline_label(&mut h, "Edit");
    h.idle();
    h.app.new_file();
    h.idle();
    click_inline_label(&mut h, "Undo");
    h.idle();
    assert_eq!(h.doc(0), "body canary");
    assert_eq!(h.doc(1), "");
    assert!(h.app.chrome.pending_input.is_none());
    h.press(Key::Escape, Modifiers::NONE);
    h.idle();
    h.app.sidebar = Some(View::Search);
    h.app.search.focus();
    h.idle();
    h.text("workspace");
    h.idle();
    choose_inline_edit(&mut h, "Edit", "Paste");
    assert!(h.app.inline_search_edit.is_some());
    h.text("!");
    h.idle();
    assert_eq!(h.app.search.query_text(), "workspace!");
    assert_eq!(h.doc(1), "");
    assert!(h.app.inline_search_edit.is_none());
    assert!(h.app.chrome.pending_input.is_none());
}

#[test]
fn inline_menu_edit_body_undo_keeps_its_existing_behavior() {
    let mut h = Harness::new();
    h.text("original");
    h.time += 2.0;
    h.idle();
    h.text("-modified");
    h.time += 2.0;
    h.idle();
    choose_inline_edit(&mut h, "Edit", "Undo");
    h.idle();
    assert_eq!(h.doc(0), "original");
}

#[test]
fn inline_menu_pending_edit_is_dropped_for_modal_or_ime_input() {
    let mut h = Harness::new();
    h.text("body canary");
    h.app.request(EditorRequest::Find);
    h.idle();
    h.text("query");
    h.idle();
    choose_inline_edit(&mut h, "Edit", "Paste");
    assert!(h.app.inline_search_edit.is_some());
    h.app.dialog = Some(Dialog::NewPlugin(Default::default()));
    h.idle();
    assert!(h.app.inline_search_edit.is_none());
    h.press(Key::Escape, Modifiers::NONE);
    h.idle();
    h.app.request(EditorRequest::Find);
    h.idle();
    choose_inline_edit(&mut h, "Edit", "Paste");
    assert!(h.app.inline_search_edit.is_some());
    h.frame(vec![Event::Ime(egui::ImeEvent::Preedit { text: "に".into(), active_range_chars: None })]);
    h.idle();
    assert!(h.app.inline_search_edit.is_none());
    assert!(h.app.chrome.pending_input.is_none());
    assert_eq!(h.doc(0), "body canary");
}

#[test]
fn inline_menu_edit_keeps_workspace_and_replacement_fields_separate() {
    let mut h = Harness::new();
    h.text("body remains");
    h.app.request(EditorRequest::Replace);
    h.idle();
    h.text("query");
    h.idle();
    click_inline_label(&mut h, "Replace");
    h.text("replacement");
    h.idle();
    let replacement = h.app.native_search_field(&h.ctx).expect("replace focus");
    assert_eq!(h.app.search_menu_field_text(replacement), Some("replacement"));
    choose_inline_edit(&mut h, "Selection", "Select All");
    h.idle();
    choose_inline_edit(&mut h, "Edit", "Cut");
    h.idle();
    assert_eq!(h.app.search_menu_field_text(replacement), Some(""));
    assert!(h.text_position("query").is_some());
    h.app.sidebar = Some(View::Search);
    h.app.search.focus();
    h.idle();
    h.text("workspace query");
    h.idle();
    choose_inline_edit(&mut h, "Selection", "Select All");
    h.idle();
    choose_inline_edit(&mut h, "Edit", "Cut");
    h.idle();
    assert_eq!(h.app.search.query_text(), "");
    assert_eq!(h.doc(0), "body remains");
    assert!(h.text_position("query").is_some());
}

#[cfg(target_os = "macos")]
#[test]
fn native_menu_search_edits_do_not_touch_the_document_and_keep_focus() {
    use crate::ui::search_menu_edit::Command;
    let mut h = Harness::new();
    h.text("document remains");
    h.app.request(EditorRequest::Find);
    h.idle();
    h.text("needle field");
    h.time += 2.0;
    h.idle();
    let ctx = h.ctx.clone();
    let id = h.app.native_search_field(&ctx).expect("find input focused");
    assert!(h.text_position("needle field").is_some());
    let command = |h: &mut Harness, command| {
        h.app.queue_native_search_edit(&ctx, command);
        h.idle();
        assert_eq!(h.app.native_search_field(&ctx), Some(id));
        assert_eq!(h.doc(0), "document remains");
    };
    command(&mut h, Command::SelectAll);
    assert!(Command::Cut.available(&ctx, id));
    command(&mut h, Command::Copy);
    assert!(h.text_position("needle field").is_some());
    command(&mut h, Command::Cut);
    assert!(h.text_position("needle field").is_none());
    assert!(!Command::Cut.available(&ctx, id));
    command(&mut h, Command::Undo);
    assert!(h.text_position("needle field").is_some());
    command(&mut h, Command::Redo);
    assert!(h.text_position("needle field").is_none());
}

#[cfg(target_os = "macos")]
#[test]
fn native_menu_search_edit_is_not_replayed_after_focus_or_modal_changes() {
    use crate::ui::search_menu_edit::Command;
    let mut h = Harness::new();
    h.text("document stays");
    h.app.request(EditorRequest::Find);
    h.idle();
    h.text("canary query");
    h.idle();
    let ctx = h.ctx.clone();
    assert!(h.app.native_search_field(&ctx).is_some());
    h.app.queue_native_search_edit(&ctx, Command::SelectAll);
    h.press(Key::Escape, Modifiers::NONE);
    h.idle();
    assert!(h.app.native_search_edit.is_none());
    assert_eq!(h.doc(0), "document stays");
    h.app.request(EditorRequest::Find);
    h.idle();
    h.app.queue_native_search_edit(&ctx, Command::Cut);
    h.app.dialog = Some(Dialog::NewPlugin(Default::default()));
    h.idle();
    assert!(h.app.native_search_edit.is_none());
    h.press(Key::Escape, Modifiers::NONE);
    h.idle();
    assert_eq!(h.doc(0), "document stays");
    assert!(h.app.native_search_edit.is_none());
}

#[cfg(target_os = "macos")]
#[test]
fn native_menu_cannot_move_a_pending_find_cut_into_workspace_search() {
    use crate::ui::search_menu_edit::Command;
    let mut h = Harness::new();
    h.text("keep document");
    h.app.request(EditorRequest::Find);
    h.idle();
    h.text("find needle");
    h.idle();
    let ctx = h.ctx.clone();
    let find = h.app.native_search_field(&ctx).expect("find field focused");
    h.app.queue_native_search_edit(&ctx, Command::SelectAll);
    h.idle();
    h.app.queue_native_search_edit(&ctx, Command::Cut);
    h.app.sidebar = Some(crate::ui::View::Search);
    h.app.search.focus();
    h.idle();
    assert_eq!(h.app.native_search_field(&ctx), Some(crate::search::query_id()));
    assert!(h.text_position("find needle").is_some());
    assert_ne!(find, crate::search::query_id());
    h.text("workspace needle");
    h.idle();
    h.app.queue_native_search_edit(&ctx, Command::SelectAll);
    h.idle();
    h.app.queue_native_search_edit(&ctx, Command::Cut);
    h.idle();
    assert!(h.text_position("workspace needle").is_none());
    assert!(h.text_position("find needle").is_some());
    assert_eq!(h.doc(0), "keep document");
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

#[test]
fn review_plugin_a2_1_diagnostic_open_normalizes_only_safe_physical_spelling() {
    let temp = TempDir::new("diagnostic-alias");
    let real = temp.0.join("real");
    std::fs::create_dir(&real).unwrap();
    let file = real.join("candidate.rs");
    std::fs::write(&file, "fn main() {}").unwrap();
    #[cfg(unix)]
    let opened = {
        let alias = temp.0.join("alias");
        std::os::unix::fs::symlink(&real, &alias).unwrap();
        alias
    };
    #[cfg(windows)]
    let opened = real;
    let path = opened.join("candidate.rs");
    let mut h = Harness::new();
    h.app.explorer.set_root(opened.clone());
    h.app.handle_action(crate::commands::AppAction::OpenPluginDiagnosticAt { path: path.clone(), line: 1, col: 1 }, &h.ctx);
    assert!(h.app.editor_context().plugin_opened);
    #[cfg(windows)]
    {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        use std::path::{Component, PathBuf, Prefix};

        // Temporary directories may have a DOS short-name ancestor on CI.
        // Require the ordinary spelling of the physical file, not the input alias.
        let physical = file.canonicalize().unwrap();
        assert!(matches!(physical.components().next(),
            Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::VerbatimDisk(_))));
        let wide: Vec<u16> = physical.as_os_str().encode_wide().collect();
        let ordinary = wide.strip_prefix(&[92, 92, 63, 92]).expect("verbatim DOS prefix");
        let expected = PathBuf::from(std::ffi::OsString::from_wide(ordinary));
        assert!(matches!(expected.components().next(),
            Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_))));
        assert_eq!(expected.canonicalize().unwrap(), physical);
        assert_eq!(h.app.editor_context().file_path, Some(expected));
    }
    #[cfg(unix)]
    {
        // Alias display is a separate issue; don't allow the opened tab to
        // acquire another write/read target if its workspace alias changes.
        assert_eq!(h.app.editor_context().file_path, Some(file.canonicalize().unwrap()));
        let elsewhere = temp.0.join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        let unrelated = elsewhere.join("candidate.rs");
        std::fs::write(&unrelated, "do not change").unwrap();
        std::fs::remove_file(&opened).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &opened).unwrap();
        let physical = h.app.editor_context().file_path.unwrap();
        assert_ne!(physical.canonicalize().unwrap(), unrelated.canonicalize().unwrap());
    }
}

#[test]
fn workspace_replace_selected_buffers_are_unsaved_and_undoable() {
    use crate::commands::AppAction;
    let fixtures = TempDir::new("batch-replace");
    let a = fixtures.file("a.txt", "foo\r\nfoo\r\n");
    let b = fixtures.file("b.txt", "foo");
    let c = fixtures.file("c.txt", "foo");
    let mut h = Harness::new();
    h.app.explorer.set_root(fixtures.0.clone());
    h.app.open_file(&a);
    h.idle();
    let mut plan = crate::search::replace::fixture_plan(fixtures.0.clone(), vec![a.clone(), b.clone(), c.clone()]);
    plan.files[2].selected = false;
    h.app.handle_action(AppAction::ApplyWorkspaceReplace(Box::new(plan)), &h.ctx);
    h.idle();
    let find = |h: &Harness, path: &std::path::Path| h.app.docs.iter().position(|d| d.path.as_deref() == Some(path));
    let i = find(&h, &a).unwrap();
    let j = find(&h, &b).unwrap();
    assert_eq!(h.doc(i), "bar\nbar\n");
    assert_eq!(h.doc(j), "bar");
    assert!(find(&h, &c).is_none());
    assert!(h.app.docs[i].is_dirty() && h.app.docs[j].is_dirty());
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "foo\r\nfoo\r\n");
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "foo");
    // The explicitly reviewed external edit must not become a disk write
    // just because Auto Save is enabled after applying the preview.
    h.app.settings.auto_save = true;
    std::thread::sleep(Duration::from_millis(1100));
    h.idle();
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "foo\r\nfoo\r\n");
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "foo");
    h.app.settings.auto_save = false;
    assert!(h.app.save_all());
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "bar\r\nbar\r\n");
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "bar");
    assert_eq!(std::fs::read_to_string(&c).unwrap(), "foo");
    let id = h.app.docs[i].id;
    h.app.activate_doc(id);
    h.idle();
    h.press(Key::Z, CTRL);
    h.idle();
    assert_eq!(h.doc(i), "foo\nfoo\n");
}

#[test]
fn workspace_replace_refuses_entire_selection_on_stale_disk_dirty_buffer_or_autosave() {
    use crate::commands::AppAction;
    for scenario in ["disk", "dirty", "autosave", "trust"] {
        let fixtures = TempDir::new("batch-replace-safety");
        let a = fixtures.file("a.txt", "foo");
        let b = fixtures.file("b.txt", "foo");
        let mut h = Harness::new();
        h.app.explorer.set_root(fixtures.0.clone());
        h.app.open_file(&b);
        h.idle();
        let plan = crate::search::replace::fixture_plan(fixtures.0.clone(), vec![a.clone(), b.clone()]);
        match scenario {
            "disk" => std::fs::write(&b, "new").unwrap(),
            "dirty" => h.app.docs[1].text = "unsaved".to_owned(),
            "autosave" => h.app.settings.auto_save = true,
            "trust" => h.app.trust = crate::trust::Trust::load(None),
            _ => unreachable!(),
        }
        h.app.handle_action(AppAction::ApplyWorkspaceReplace(Box::new(plan)), &h.ctx);
        assert_eq!(h.app.docs.len(), 2, "{scenario}");
        assert_eq!(h.doc(1), if scenario == "dirty" { "unsaved" } else { "foo" }, "{scenario}");
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "foo", "{scenario}");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), if scenario == "disk" { "new" } else { "foo" }, "{scenario}");
    }
}

#[test]
fn workspace_replace_one_hit_applies_only_the_reviewed_occurrence() {
    use crate::commands::AppAction;
    use crate::search::replace::Scope;
    let dir = TempDir::new("workspace-replace-one-hit");
    let a = dir.file("a.txt", "foo foo\nfoo");
    let b = dir.file("b.txt", "foo");
    let mut h = Harness::new();
    h.app.explorer.set_root(dir.0.clone());
    h.app.open_file(&a);
    h.idle();
    let plan = crate::search::replace::fixture_plan(dir.0.clone(), vec![a.clone(), b.clone()]);
    let chosen = plan.prepare_scope(Scope::Match(0, 1)).unwrap();
    h.app.handle_action(AppAction::ApplyWorkspaceReplace(Box::new(chosen)), &h.ctx);
    h.idle();
    assert_eq!(h.doc(1), "foo bar\nfoo");
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "foo foo\nfoo");
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "foo");
    assert!(h.app.save_all());
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "foo bar\nfoo");
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "foo");
}

#[test]
fn raster_open_is_read_only_and_tab_can_split_close_reopen() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("fixture.png");
    image::RgbaImage::from_pixel(24, 12, image::Rgba([20, 80, 120, 100])).save(&path).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    let mut h = Harness::new();
    let docs = h.app.docs.len();
    assert!(h.app.open_file(&path));
    assert_eq!(h.app.active_path(), Some(path.as_path()));
    assert!(h.app.active_file_doc().is_none());
    assert_eq!(h.app.docs.len(), docs);
    let (group, tab) = (h.app.focused, h.app.group().active);
    let key = h.app.group().active_tab().unwrap().key;
    assert!(h.app.open_file(&path));
    assert_eq!(h.app.group().active_tab().unwrap().key, key);
    h.app.run_command("file.save", Some(&h.ctx));
    h.app.run_command("file.saveAs", Some(&h.ctx));
    h.text("must not edit image");
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    assert!(h.app.dialog.is_none());
    h.app.split_editor();
    assert_eq!(h.app.active_path(), Some(path.as_path()));
    assert_eq!(h.app.groups.len(), 2);
    h.app.request_close_tab(h.app.focused, h.app.group().active);
    assert_eq!(h.app.groups.len(), 1);
    h.app.request_close_tab(group, tab);
    assert!(h.app.active_path().is_none());
    h.app.reopen_closed();
    assert_eq!(h.app.active_path(), Some(path.as_path()));
    assert!(matches!(&h.app.group().active_tab().unwrap().content, TabContent::Image(p) if p == &path));
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
}
