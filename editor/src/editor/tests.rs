//! 画面を出さずに egui を回して、エディター全体の挙動を確かめる。
use eframe::egui::{Context, Event, ImeEvent, Key, Modifiers, Pos2, RawInput, Rect, vec2};

use eframe::egui::epaint::text::{ByteIndex, LayoutSection, TextFormat};

use super::*;

struct Harness {
    ctx: Context,
    view: EditorView,
    doc: Document,
    theme: Theme,
    time: f64,
    word_wrap: bool,
    tab_size: usize,
    screen: egui::Vec2,
    pane: Option<Rect>,
    other: Option<(EditorView, Document)>,
    contributions: crate::plugin::contrib::EditorContributions,
}

impl Harness {
    fn new(name: &str, text: &str) -> Self {
        let mut doc = Document::untitled(1, 1);
        doc.path = Some(name.into());
        doc.text = text.to_owned();
        let mut harness = Self {
            ctx: Context::default(),
            view: EditorView::default(),
            doc,
            theme: Theme::dark(),
            time: 0.0,
            word_wrap: false,
            tab_size: 4,
            screen: vec2(900.0, 600.0),
            pane: None,
            other: None,
            contributions: Default::default(),
        };
        harness.frame(Vec::new());
        harness.frame(Vec::new());
        harness
    }

    fn frame(&mut self, events: Vec<Event>) -> CursorInfo {
        // 連続入力がまとまりすぎないよう、フレームごとに時間を進める。
        self.time += 0.05;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.screen)),
            time: Some(self.time),
            focused: true,
            events,
            ..Default::default()
        };
        let mut info = CursorInfo::default();
        let options = EditorOptions {
            theme: &self.theme,
            font_size: 14.0,
            word_wrap: self.word_wrap,
            minimap: true,
            tab_size: self.tab_size,
            insert_spaces: true,
            render_whitespace: false,
            indent_guides: true,
            line_markers: &[],
            diagnostics: &[],
            lsp: false,
            hover_generation: None,
            focus_allowed: true,
            contributions: &self.contributions,
            decorations: &[],
            menus: &Default::default(),
        };
        let (view, doc) = (&mut self.view, &mut self.doc);
        let pane_rect = self.pane;
        let other = &mut self.other;
        let mut output = self.ctx.run_ui(input, |ui| {
            eframe::egui::CentralPanel::default().show(ui, |ui| {
                if let Some(rect) = pane_rect {
                    let mut pane = ui.new_child(UiBuilder::new().max_rect(rect));
                    pane.set_clip_rect(rect.intersect(ui.clip_rect()));
                    info = view.ui(&mut pane, doc, &options).cursor;
                    if let Some((other_view, other_doc)) = other {
                        let rect = Rect::from_min_max(pos2(rect.right(), rect.top()), pos2(ui.max_rect().right(), rect.bottom()));
                        let mut pane = ui.new_child(UiBuilder::new().max_rect(rect));
                        pane.set_clip_rect(rect.intersect(ui.clip_rect()));
                        let other_options = EditorOptions { focus_allowed: false, ..options };
                        other_view.ui(&mut pane, other_doc, &other_options);
                    }
                } else {
                    info = view.ui(ui, doc, &options).cursor;
                }
            });
        });
        output.textures_delta.clear();
        info
    }

    fn typed(&mut self, text: &str) -> CursorInfo {
        for c in text.chars() {
            self.frame(vec![Event::Text(c.to_string())]);
        }
        self.frame(Vec::new())
    }

    fn key_with(&mut self, key: Key, modifiers: Modifiers) -> CursorInfo {
        let event = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers };
        self.frame(vec![event(true)]);
        self.frame(vec![event(false)])
    }

    fn key(&mut self, key: Key) -> CursorInfo {
        self.key_with(key, Modifiers::NONE)
    }

    fn undo(&mut self) {
        self.key_with(Key::Z, Modifiers { ctrl: true, command: true, ..Modifiers::NONE });
    }

    fn request(&mut self, request: EditorRequest) -> CursorInfo {
        self.view.request(self.doc.id, request);
        self.frame(Vec::new());
        self.frame(Vec::new())
    }
}

#[test]
fn scroll_tail_counts_empty_space_already_inside_the_editor() {
    // Set the same pending scroll position used by the minimap, then let egui
    // clamp it to the layout's actual scroll extent. No cursor or text changes.
    for (text, max, min) in [
        (String::new(), 20.0, 0.0),
        ("line\n".repeat(8), 220.0, 80.0),
        ("line\n".repeat(100), 2040.0, 1840.0),
    ] {
        let mut h = Harness::new("scroll.txt", &text);
        let initial = h.view.position_of(h.doc.id).unwrap().sel;
        h.view.docs.get_mut(&h.doc.id).unwrap().pending_scroll = Some(100_000.0);
        for _ in 0..3 { h.frame(Vec::new()); }
        let pos = h.view.position_of(h.doc.id).unwrap();
        assert!(pos.offset >= min && pos.offset <= max, "lines {}: {}", text.lines().count(), pos.offset);
        assert_eq!(pos.sel, initial);
        assert_eq!(h.doc.text, text);
    }
}

#[test]
fn typing_pairs_indents_and_undoes() {
    let mut h = Harness::new("a.rs", "");
    h.typed("fn f() ");
    assert_eq!(h.doc.text, "fn f() ");
    h.typed("{");
    assert_eq!(h.doc.text, "fn f() {}");
    let info = h.key(Key::Enter);
    assert_eq!(h.doc.text, "fn f() {\n    \n}");
    assert_eq!((info.line, info.col, info.language.as_str()), (2, 5, "Rust"));
    let info = h.typed("日本");
    assert_eq!(h.doc.text, "fn f() {\n    日本\n}");
    assert_eq!((info.col, info.selection.clone()), (7, 15..15));
    h.undo();
    assert_eq!(h.doc.text, "fn f() {\n    \n}");
    h.undo();
    assert_eq!(h.doc.text, "fn f() {}");
    for _ in 0..10 {
        h.undo();
    }
    assert_eq!(h.doc.text, "");
    h.key_with(Key::Y, Modifiers { ctrl: true, command: true, ..Modifiers::NONE });
    assert!(!h.doc.text.is_empty());
}

#[test]
fn tab_indents_and_backspace_removes() {
    let mut h = Harness::new("a.rs", "a\nb\n");
    h.key(Key::Tab);
    assert_eq!(h.doc.text, "    a\nb\n");
    h.key_with(Key::Tab, Modifiers::SHIFT);
    assert_eq!(h.doc.text, "a\nb\n");
    h.typed("(");
    assert_eq!(h.doc.text, "(a\nb\n");
    h.key(Key::Backspace);
    assert_eq!(h.doc.text, "a\nb\n");
}

#[cfg(target_os = "macos")]
#[test]
fn modified_mac_tab_never_falls_back_to_indentation() {
    let mut h = Harness::new("a.rs", "a\nb\n");
    for modifiers in [Modifiers::CTRL, Modifiers::CTRL | Modifiers::SHIFT, Modifiers::COMMAND] {
        h.key_with(Key::Tab, modifiers);
        assert_eq!(h.doc.text, "a\nb\n");
    }
    // TextEdit also receives a Tab if a preceding paste bypasses our normal key handler.
    h.frame(vec![Event::Paste("x".into()), Event::Key {
        key: Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::CTRL,
    }]);
    assert_eq!(h.doc.text, "xa\nb\n");
    h.frame(vec![Event::Ime(ImeEvent::Preedit { text: "に".into(), active_range_chars: None })]);
    let composing = h.doc.text.clone();
    h.key_with(Key::Tab, Modifiers::CTRL);
    assert_eq!(h.doc.text, composing);
    h.frame(vec![Event::Ime(ImeEvent::Commit("日".into()))]);
    assert_eq!(h.doc.text, "x日a\nb\n");
}

#[test]
fn replace_selection_survives_focus_loss_and_is_undoable() {
    let mut h = Harness::new("a.txt", "一二三\n四五\n");
    h.request(EditorRequest::GotoPosition { line: 1, col: 1 });
    let info = h.key_with(Key::End, Modifiers::SHIFT);
    assert_eq!(info.selection, 0..3);
    // 検索欄にフォーカスが移っても選択は残る。
    let info = h.request(EditorRequest::Find);
    assert_eq!(info.selection, 0..3);
    assert_eq!(h.view.find.query, "一二三");
    let info = h.request(EditorRequest::ReplaceSelection("x\r\ny".into()));
    assert_eq!(h.doc.text, "x\ny\n四五\n");
    assert_eq!((info.line, info.col), (2, 2));
    h.undo();
    assert_eq!(h.doc.text, "一二三\n四五\n");
}

#[test]
fn find_navigates_replaces_and_closes() {
    let mut h = Harness::new("a.txt", "猫 dog 猫 Dog\n");
    h.request(EditorRequest::Replace);
    let info = h.typed("dog");
    assert_eq!(h.view.find.matches.len(), 2);
    assert_eq!(info.selection, 2..5);
    let info = h.key(Key::Enter);
    assert_eq!(info.selection, 8..11);
    let info = h.key_with(Key::Enter, Modifiers::SHIFT);
    assert_eq!(info.selection, 2..5);
    h.view.find.replacement = "犬".into();
    let ctx = h.ctx.clone();
    h.view.handle_find(&ctx, &mut h.doc, editor_id(0, 1), FindAction::Replace);
    assert_eq!(h.doc.text, "猫 犬 猫 Dog\n");
    h.view.handle_find(&ctx, &mut h.doc, editor_id(0, 1), FindAction::ReplaceAll);
    assert_eq!(h.doc.text, "猫 犬 猫 犬\n");
    h.key(Key::Escape);
    assert!(!h.view.find.open);
    h.frame(Vec::new());
    assert!(h.ctx.memory(|m| m.has_focus(editor_id(0, 1))));
    h.undo();
    assert_eq!(h.doc.text, "猫 犬 猫 Dog\n");
}

#[test]
fn goto_line_and_toggle_comment() {
    let mut h = Harness::new("a.py", "a = 1\nif a:\n");
    h.request(EditorRequest::GotoLineDialog);
    h.typed("２");
    let info = h.key(Key::Enter);
    h.frame(Vec::new());
    assert!(h.view.goto.is_none());
    assert_eq!(info.line, 2);
    let info = h.request(EditorRequest::ToggleComment);
    assert_eq!(h.doc.text, "a = 1\n# if a:\n");
    assert_eq!(info.col, 3);
    h.undo();
    assert_eq!(h.doc.text, "a = 1\nif a:\n");
    h.request(EditorRequest::GotoPosition { line: 2, col: 99 });
    h.key(Key::Enter);
    assert_eq!(h.doc.text, "a = 1\nif a:\n    \n");
}

#[test]
fn ime_composition_is_one_undo_step() {
    let mut h = Harness::new("a.rs", "x");
    let preedit = |text: &str| {
        Event::Ime(ImeEvent::Preedit { text: text.to_owned(), active_range_chars: None })
    };
    for text in ["ｎ", "に", "にほｎ", "にほん"] {
        h.frame(vec![preedit(text)]);
    }
    h.frame(vec![Event::Ime(ImeEvent::Commit("日本".into()))]);
    h.frame(Vec::new());
    assert_eq!(h.doc.text, "日本x");
    h.undo();
    assert_eq!(h.doc.text, "x");
}

#[test]
fn external_change_is_undoable() {
    let mut h = Harness::new("a.rs", "old");
    h.doc.text = "new text".into();
    h.frame(Vec::new());
    h.undo();
    assert_eq!(h.doc.text, "old");
}

#[test]
fn draws_wrapped_long_and_empty_documents() {
    let long = format!("// {}\n", "長い行 ".repeat(300)).repeat(200);
    let mut h = Harness::new("a.rs", &long);
    for wrap in [true, false] {
        h.word_wrap = wrap;
        h.request(EditorRequest::GotoPosition { line: 150, col: 500 });
        let info = h.frame(Vec::new());
        assert_eq!(info.line, 150);
    }
    h.doc.text.clear();
    let info = h.frame(Vec::new());
    assert_eq!((info.line, info.col, info.selection), (1, 1, 0..0));
    h.view.forget(1);
}

const CTRL: Modifiers = Modifiers { ctrl: true, command: true, ..Modifiers::NONE };

fn edit(h: &mut Harness, command: EditCommand) -> CursorInfo {
    h.request(EditorRequest::Edit(command))
}

#[test]
fn line_commands_are_single_undo_steps() {
    let mut h = Harness::new("a.txt", "一\n二二\n三\n");
    h.request(EditorRequest::GotoPosition { line: 2, col: 2 });
    let info = edit(&mut h, EditCommand::MoveLinesUp);
    assert_eq!((h.doc.text.as_str(), info.line, info.col), ("二二\n一\n三\n", 1, 2));
    let info = edit(&mut h, EditCommand::CopyLinesDown);
    assert_eq!((h.doc.text.as_str(), info.line), ("二二\n二二\n一\n三\n", 2));
    edit(&mut h, EditCommand::DeleteLines);
    assert_eq!(h.doc.text, "二二\n一\n三\n");
    for _ in 0..3 {
        h.undo();
    }
    assert_eq!(h.doc.text, "一\n二二\n三\n");
    h.request(EditorRequest::GotoPosition { line: 1, col: 1 });
    assert_eq!(edit(&mut h, EditCommand::SelectLine).selection, 0..2);
    assert_eq!(edit(&mut h, EditCommand::SelectLine).selection, 0..5);
    // 選択した状態で打つと置き換わる。
    h.typed("x");
    assert_eq!(h.doc.text, "x三\n");
}

#[test]
fn next_occurrence_selects_the_word_then_moves() {
    let mut h = Harness::new("a.rs", "値x = 値x + y;\n");
    assert_eq!(edit(&mut h, EditCommand::SelectNextOccurrence).selection, 0..2);
    assert_eq!(edit(&mut h, EditCommand::SelectNextOccurrence).selection, 5..7);
    assert_eq!(edit(&mut h, EditCommand::SelectNextOccurrence).selection, 0..2);
}

#[test]
fn brackets_jump_back_and_forth() {
    let mut h = Harness::new("a.rs", "f(\")\", (1))\n");
    h.request(EditorRequest::GotoPosition { line: 1, col: 2 });
    let info = edit(&mut h, EditCommand::JumpToBracket);
    assert_eq!(info.col, 11);
    let info = edit(&mut h, EditCommand::JumpToBracket);
    assert_eq!(info.col, 2);
}

#[test]
fn regex_find_replaces_with_captures() {
    let mut h = Harness::new("a.txt", "a1 a2 ba3\n");
    h.request(EditorRequest::Replace);
    h.view.find.options.regex = true;
    h.view.find.options.whole_word = true;
    h.typed("a(\\d)");
    assert_eq!(h.view.find.matches, [(0, 2), (3, 5)]);
    h.view.find.replacement = "n$1$1".into();
    let ctx = h.ctx.clone();
    h.view.handle_find(&ctx, &mut h.doc, editor_id(0, 1), FindAction::Replace);
    assert_eq!(h.doc.text, "n11 a2 ba3\n");
    h.view.handle_find(&ctx, &mut h.doc, editor_id(0, 1), FindAction::ReplaceAll);
    assert_eq!(h.doc.text, "n11 n22 ba3\n");
    h.typed("(");
    assert!(h.view.find.error.is_some() && h.view.find.matches.is_empty());
}

#[test]
fn f3_searches_the_word_under_the_cursor() {
    let mut h = Harness::new("a.txt", "猫 dog 猫\n");
    let info = h.key(Key::F3);
    assert_eq!(info.selection, 0..1);
    assert_eq!(h.key(Key::F3).selection, 6..7);
    assert_eq!(h.key_with(Key::F3, Modifiers::SHIFT).selection, 0..1);
}

#[cfg(target_os = "macos")]
#[test]
fn mac_command_g_finds_next_without_stealing_physical_control_g() {
    let mut h = Harness::new("a.txt", "a dog a\n");
    let command = Modifiers::COMMAND | Modifiers::MAC_CMD;
    assert_eq!(h.key_with(Key::G, command).selection, 0..1);
    assert_eq!(h.key_with(Key::G, command).selection, 6..7);
    assert_eq!(h.key_with(Key::G, Modifiers::CTRL).selection, 6..7);
    assert_eq!(h.key_with(Key::G, command | Modifiers::SHIFT).selection, 6..7);
}

#[test]
fn suggestions_complete_words_without_a_language_server() {
    let mut h = Harness::new("a.rs", "let counter = 1;\n");
    h.request(EditorRequest::GotoPosition { line: 2, col: 1 });
    h.typed("cou");
    assert!(h.view.docs[&1].suggest.is_open());
    h.key(Key::Tab);
    assert_eq!(h.doc.text, "let counter = 1;\ncounter");
    h.undo();
    assert_eq!(h.doc.text, "let counter = 1;\ncou");

    // Esc で閉じたら、Enter は改行になる。
    h.typed("n");
    assert!(h.view.docs[&1].suggest.is_open());
    h.key(Key::Escape);
    assert!(!h.view.docs[&1].suggest.is_open());
    h.key(Key::Enter);
    assert_eq!(h.doc.text, "let counter = 1;\ncoun\n");

    // スニペットは名前の場所を選ぶ。
    h.typed("fn");
    let info = h.key(Key::Enter);
    assert!(h.doc.text.ends_with("fn name() {\n    \n}"), "{}", h.doc.text);
    assert_eq!(info.selection.len(), 4);
}

#[test]
fn escape_closes_suggestions_before_the_find_widget() {
    let mut h = Harness::new("a.rs", "let counter = 1;\n");
    h.request(EditorRequest::Find);
    h.request(EditorRequest::GotoPosition { line: 2, col: 1 });
    h.typed("cou");
    h.key(Key::Escape);
    assert!(!h.view.docs[&1].suggest.is_open());
    assert!(h.view.find.open);
    h.key(Key::Escape);
    assert!(!h.view.find.open);

    // Shift を押した矢印は、候補ではなく本文の選択に使う。
    h.typed("n");
    assert!(h.view.docs[&1].suggest.is_open());
    let info = h.key_with(Key::ArrowUp, Modifiers::SHIFT);
    assert!(!info.selection.is_empty());
    assert_eq!(h.doc.text, "let counter = 1;\ncoun");
}

#[test]
fn suggestions_stay_out_of_prose_comments_and_ime() {
    let mut h = Harness::new("a.md", "counter\n");
    h.request(EditorRequest::GotoPosition { line: 2, col: 1 });
    h.typed("cou");
    assert!(!h.view.docs[&1].suggest.is_open());
    // Ctrl+Space なら文章でも出る。
    h.request(EditorRequest::Intel(IntelCommand::TriggerSuggest));
    assert!(h.view.docs[&1].suggest.is_open());

    let mut h = Harness::new("a.rs", "let counter = 1;\n// ");
    h.request(EditorRequest::GotoPosition { line: 2, col: 4 });
    h.typed("cou");
    assert!(!h.view.docs[&1].suggest.is_open());
    h.key(Key::Enter);

    let mut h = Harness::new("a.rs", "let counter = 1;\n");
    h.request(EditorRequest::GotoPosition { line: 2, col: 1 });
    h.typed("co");
    h.frame(vec![Event::Ime(ImeEvent::Preedit { text: "う".into(), active_range_chars: None })]);
    h.frame(vec![Event::Ime(ImeEvent::Commit("うん".into()))]);
    h.frame(Vec::new());
    assert_eq!(h.doc.text, "let counter = 1;\ncoうん");
    assert!(!h.view.docs[&1].suggest.is_open());
}

#[test]
fn indentation_follows_the_file_then_the_settings() {
    let mut h = Harness::new("a.js", "a {\n  b\n}\n");
    h.request(EditorRequest::GotoPosition { line: 3, col: 2 });
    let info = h.key(Key::Enter);
    assert_eq!((info.indent_size, info.insert_spaces), (2, true));
    h.key(Key::Tab);
    assert_eq!(h.doc.text, "a {\n  b\n}\n  \n");

    let mut h = Harness::new("a.js", "");
    h.tab_size = 8;
    h.key(Key::Tab);
    assert_eq!(h.doc.text, " ".repeat(8));
}

#[test]
fn home_and_page_keys_move_the_cursor() {
    let text = "    abc\n".repeat(200);
    let mut h = Harness::new("a.rs", &text);
    h.request(EditorRequest::GotoPosition { line: 1, col: 7 });
    assert_eq!(h.key(Key::Home).col, 5);
    assert_eq!(h.key(Key::Home).col, 1);
    let page = h.key(Key::PageDown).line;
    assert!((10..40).contains(&page), "{page}");
    assert_eq!(h.key(Key::PageUp).line, 1);
    let info = h.key_with(Key::PageDown, Modifiers::SHIFT);
    assert_eq!(info.selection.start, 0);
}

#[test]
fn clicking_line_numbers_selects_lines() {
    let mut h = Harness::new("a.txt", "一\n二二\n三\n");
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: eframe::egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    // 余白は 8、行の高さは 20。2 行目の行番号を押して 3 行目までドラッグする。
    let second = Pos2::new(20.0, 40.0);
    let third = Pos2::new(20.0, 60.0);
    h.frame(vec![Event::PointerMoved(second)]);
    h.frame(vec![button(second, true)]);
    let info = h.frame(Vec::new());
    assert_eq!(info.selection, 2..5);
    h.frame(vec![Event::PointerMoved(third)]);
    let info = h.frame(vec![button(third, false)]);
    assert_eq!(info.selection, 2..7);
}

#[test]
fn draws_guides_sticky_headers_and_tabs() {
    let block = "impl A {\n\tfn f() {\n\t\tlet x = (1, \"　\");\t// 日本語\n\n\t}\n}\n";
    let mut h = Harness::new("a.rs", &block.repeat(40));
    for tab_size in [2, 4, 8] {
        h.tab_size = tab_size;
        for line in [1, 3, 120, 240, 2] {
            h.request(EditorRequest::GotoPosition { line, col: 2 });
            h.key(Key::ArrowUp);
        }
        h.key_with(Key::End, CTRL);
        h.key_with(Key::Home, CTRL);
    }
    assert_eq!(h.doc.text, block.repeat(40));
}

#[test]
fn enclosing_headers_stick_to_the_top() {
    let text = format!("impl A {{\n    fn f() {{\n{}    }}\n}}\n", "        x += 1;\n".repeat(200));
    let mut h = Harness::new("a.rs", &text);
    assert_eq!(h.view.docs[&1].sticky, 0);
    h.request(EditorRequest::GotoPosition { line: 150, col: 9 });
    h.frame(Vec::new());
    assert_eq!(h.view.docs[&1].sticky, 2);
    // 上へ移動しても、カーソルは見出しの下に隠れない。
    for _ in 0..40 {
        h.key(Key::ArrowUp);
    }
    let ctx = h.ctx.clone();
    let state = load_state(&ctx, editor_id(0, 1));
    assert_eq!(state.cursor.char_range().map(|r| r.primary.index.0), Some(h.view.docs[&1].sel.head));
    assert_eq!(h.view.docs[&1].sticky, 2);
}

#[test]
fn tabs_are_widened_without_breaking_sections() {
    let format = TextFormat::default();
    let section = |a: usize, b: usize| LayoutSection::new(ByteIndex(a)..ByteIndex(b), format.clone());
    let text = "\t\tあ x\t\n\ty";
    let sections = vec![section(0, 1), section(1, 2), section(2, text.len())];
    let out = expand_tabs(text, sections, 7.0);
    let mut at = 0;
    for s in &out {
        assert_eq!(s.byte_range.start.0, at);
        at = s.byte_range.end.0;
        assert!(text.get(s.byte_range.start.0..at).is_some());
    }
    assert_eq!(at, text.len());
    let widened: Vec<&str> = out
        .iter()
        .filter(|s| s.format.extra_letter_spacing != 0.0)
        .map(|s| &text[s.byte_range.start.0..s.byte_range.end.0])
        .collect();
    assert_eq!(widened, ["\t\tあ", "\t", "\ty"]);
}

/// `bash scripts/check.sh test --release typing_speed -- --ignored --nocapture` で入力 1 回の時間を確認する。
#[test]
#[ignore]
fn typing_speed_in_a_large_file() {
    let text = "    let value = compute(\"文字列\", 42); // コメント\n".repeat(5000);
    let mut h = Harness::new("a.rs", &text);
    let start = std::time::Instant::now();
    h.typed(&"a".repeat(30));
    println!("色付けの途中の 1 フレーム平均: {:?}", start.elapsed() / 31);
    while !h.view.docs[&1].layout.highlight.as_ref().is_some_and(HighlightCache::is_complete) {
        h.frame(Vec::new());
    }
    let start = std::time::Instant::now();
    for _ in 0..30 {
        h.frame(Vec::new());
    }
    println!("入力がないときの 1 フレーム平均: {:?}", start.elapsed() / 30);
    for line in [1, 2500, 4999] {
        h.request(EditorRequest::GotoPosition { line, col: 1 });
        let mut times = Vec::new();
        for _ in 0..30 {
            let start = std::time::Instant::now();
            h.frame(vec![Event::Text("a".into())]);
            times.push(start.elapsed());
        }
        times.sort();
        println!("{line} 行目で入力: 中央値 {:?} 最大 {:?}", times[15], times[29]);
    }
}

#[test]
fn a_language_added_by_a_plugin_applies_to_files_that_are_already_open() {
    use crate::plugin::contrib::{EditorContributions, LanguageSpec};
    let mut h = Harness::new("notes.zzz", "let x = 1;\n");
    assert_eq!(h.frame(Vec::new()).language, "Plain Text");
    // プラグインが有効になる(内容の版が上がる)と、開き直さなくても色分けの言語が変わる。
    h.contributions = EditorContributions {
        revision: 1,
        languages: vec![LanguageSpec {
            id: "zzz".into(),
            name: "Zzz".into(),
            extensions: vec!["zzz".into()],
            syntax: "Rust".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    assert_eq!(h.frame(Vec::new()).language, "Rust");
    // 無効にすると(版が変わって、言語がなくなる)、元に戻る。
    h.contributions = EditorContributions { revision: 2, ..Default::default() };
    assert_eq!(h.frame(Vec::new()).language, "Plain Text");
}

#[test]
fn commands_wait_while_either_view_is_composing() {
    let mut h = Harness::new("a.py", "a = 1");
    let preedit = Event::Ime(ImeEvent::Preedit { text: "にほん".to_owned(), active_range_chars: None });
    h.frame(vec![preedit]);
    let composing = h.doc.text.clone();
    h.request(EditorRequest::ToggleComment);
    assert_eq!(h.doc.text, composing, "自分の変換中");
    h.frame(vec![Event::Ime(ImeEvent::Commit("日本".into()))]);
    h.frame(Vec::new());

    // もう一方の表示が変換中(こちらにはフォーカスがない)。
    let text = h.doc.text.clone();
    if let Some(id) = h.ctx.memory(|m| m.focused()) {
        h.ctx.memory_mut(|m| m.surrender_focus(id));
    }
    h.doc.undo.composing = Some(99);
    h.request(EditorRequest::ToggleComment);
    h.view.find.query = "a".into();
    h.view.find.replacement = "b".into();
    let id = editor_id(0, h.doc.id);
    h.view.handle_find(&h.ctx.clone(), &mut h.doc, id, FindAction::ReplaceAll);
    assert_eq!(h.doc.text, text);
    h.doc.undo.composing = None;
    h.view.handle_find(&h.ctx.clone(), &mut h.doc, id, FindAction::ReplaceAll);
    assert_ne!(h.doc.text, text, "変換が終われば置換できる");
}

fn ime_preedit(s: &str) -> Event {
    Event::Ime(ImeEvent::Preedit { text: s.into(), active_range_chars: None })
}

fn ime_escape_key() -> Event {
    Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }
}

#[test]
fn xim_escape_control_and_paired_escape_cancel_without_replacing_selection() {
    for events in [
        vec![ime_preedit(""), Event::Ime(ImeEvent::Commit("\u{1b}".into()))],
        vec![Event::Text("\u{1b}".into())],
        vec![ime_escape_key(), ime_preedit("")],
        vec![ime_escape_key()],
    ] {
        let mut h = Harness::new("escape.txt", "original selection");
        let id = editor_id(0, h.doc.id);
        let selection = Sel::new(0, h.doc.text.chars().count());
        h.view.docs.get_mut(&h.doc.id).unwrap().select(&h.ctx, id, selection);
        h.ctx.memory_mut(|m| m.request_focus(id));
        let version = h.doc.undo.version;
        h.frame(vec![ime_preedit("とちゅう")]);
        assert_eq!(h.doc.text, "とちゅう");
        assert!(h.doc.undo.has_preedit());
        h.frame(events);
        assert_eq!(h.doc.text, "original selection");
        assert!(!h.doc.undo.has_preedit());
        assert_eq!(h.doc.undo.version, version);
        assert_eq!(h.view.position_of(h.doc.id).unwrap().sel, selection);
        // Some XIMs send a trailing Escape commit after ending composition.
        // Do not replace the restored selection or record a phantom edit.
        h.frame(vec![Event::Ime(ImeEvent::Commit("\u{1b}".into())), Event::Text("\u{1b}".into())]);
        assert_eq!(h.doc.text, "original selection");
        assert_eq!(h.doc.undo.version, version);
        assert_eq!(h.view.position_of(h.doc.id).unwrap().sel, selection);
        // Explicit clipboard bytes are not equivalent to native Escape.
        h.frame(vec![Event::Paste("\u{1b}".into())]);
        assert_eq!(h.doc.text, "\u{1b}");
        h.undo();
        assert_eq!(h.doc.text, "original selection");
    }
}

#[test]
fn escape_packet_does_not_discard_a_real_commit_before_new_preedit() {
    let mut h = Harness::new("escape-commit.txt", "base");
    let id = editor_id(0, h.doc.id);
    h.view.docs.get_mut(&h.doc.id).unwrap().select(&h.ctx, id, Sel::new(0, 4));
    h.ctx.memory_mut(|m| m.request_focus(id));
    h.frame(vec![ime_preedit("かくてい")]);
    h.frame(vec![ime_escape_key(), ime_preedit(""), Event::Ime(ImeEvent::Commit("確定".into())), ime_preedit("未確定")]);
    assert_eq!(h.doc.text, "確定未確定");
    assert!(h.doc.undo.has_preedit());
    h.frame(vec![ime_preedit(""), Event::Ime(ImeEvent::Commit("\u{1b}".into()))]);
    assert_eq!(h.doc.text, "確定");
    assert!(!h.doc.undo.has_preedit());
    h.undo();
    assert_eq!(h.doc.text, "base");
}

#[test]
fn oversized_document_skips_editor_layout_without_mutating_text() {
    let text = "x".repeat(4 * 1024 * 1024);
    let mut h = Harness::new("huge.txt", &text);
    assert_eq!(h.doc.text, text);
    assert!(h.view.docs[&h.doc.id].layout.job.is_none());
    h.word_wrap = true;
    h.frame(Vec::new());
    assert_eq!(h.doc.text, text);
    assert!(h.view.docs[&h.doc.id].layout.job.is_none());
}

#[test]
fn oversized_paste_does_not_replace_selection_or_enter_history() {
    let mut h = Harness::new("paste.txt", "日本語\noriginal");
    let id = editor_id(0, h.doc.id);
    let sel = Sel::new(0, 3);
    h.view.docs.get_mut(&h.doc.id).unwrap().select(&h.ctx, id, sel);
    h.ctx.memory_mut(|m| m.request_focus(id));
    let version = h.doc.undo.version;
    h.frame(vec![Event::Paste("x".repeat(2 * 1024 * 1024))]);
    assert_eq!(h.doc.text, "日本語\noriginal");
    assert_eq!(h.view.position_of(h.doc.id).unwrap().sel, sel);
    assert_eq!(h.doc.undo.version, version);
    h.frame(vec![Event::Paste("abc".into())]);
    assert_eq!(h.doc.text, "abc\noriginal");
}

fn drag_pointer_press(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE }
}

#[test]
fn drag_scrolls_selection_at_small_viewport_edges_and_stops_on_release() {
    let text = "one two three four five six seven eight nine ten\n".repeat(250);
    let mut h = Harness::new("drag.txt", &text);
    h.screen = vec2(480.0, 300.0);
    h.pane = Some(Rect::from_min_max(pos2(8.0, 8.0), pos2(360.0, 240.0)));
    h.frame(Vec::new());
    h.frame(Vec::new());
    let at = pos2(150.0, 65.0);
    let below = pos2(150.0, 275.0);
    h.frame(vec![Event::PointerMoved(at), drag_pointer_press(at, true)]);
    h.frame(vec![Event::PointerMoved(below)]);
    let first = h.view.position_of(h.doc.id).unwrap();
    for _ in 0..12 { h.frame(Vec::new()); }
    let later = h.view.position_of(h.doc.id).unwrap();
    assert!(later.offset > first.offset + 4.0, "held drag must scroll down");
    assert_eq!(later.sel.anchor, first.sel.anchor);
    assert!(later.sel.head > first.sel.head, "selection must extend with stationary pointer");
    h.frame(vec![drag_pointer_press(below, false)]);
    h.frame(Vec::new());
    let stopped = h.view.position_of(h.doc.id).unwrap();
    for _ in 0..6 { h.frame(Vec::new()); }
    assert!((h.view.position_of(h.doc.id).unwrap().offset - stopped.offset).abs() < 0.5);
    h.frame(vec![Event::PointerMoved(at), drag_pointer_press(at, true)]);
    let above = pos2(150.0, 0.0);
    h.frame(vec![Event::PointerMoved(above)]);
    let first = h.view.position_of(h.doc.id).unwrap();
    for _ in 0..12 { h.frame(Vec::new()); }
    let later = h.view.position_of(h.doc.id).unwrap();
    assert!(later.offset < first.offset - 4.0, "held drag must scroll up");
    assert_eq!(later.sel.anchor, first.sel.anchor);
    assert!(later.sel.head < first.sel.head, "selection must extend backwards");
    h.frame(vec![drag_pointer_press(above, false)]);
    assert_eq!(h.doc.text, text);
    assert_eq!(h.doc.undo.version, 0);
}

#[test]
fn drag_scroll_stays_in_originating_split_and_ignores_hover_from_outside() {
    let text = "line of text one two three four five\n".repeat(250);
    let mut h = Harness::new("drag.txt", &text);
    h.screen = vec2(720.0, 300.0);
    h.pane = Some(Rect::from_min_max(pos2(8.0, 8.0), pos2(360.0, 240.0)));
    let mut other = Document::untitled(2, 2);
    other.text = text.clone();
    h.other = Some((EditorView::new(1), other));
    h.frame(Vec::new());
    h.frame(Vec::new());
    let outside = pos2(500.0, 280.0);
    h.frame(vec![Event::PointerMoved(outside), drag_pointer_press(outside, true)]);
    h.frame(vec![Event::PointerMoved(pos2(150.0, 80.0))]);
    h.frame(vec![Event::PointerMoved(pos2(150.0, 280.0))]);
    for _ in 0..6 { h.frame(Vec::new()); }
    assert_eq!(h.view.position_of(h.doc.id).unwrap().offset, 0.0);
    h.frame(vec![drag_pointer_press(outside, false)]);
    h.frame(Vec::new());
    let start = pos2(150.0, 75.0);
    h.frame(vec![Event::PointerMoved(start), drag_pointer_press(start, true)]);
    h.frame(vec![Event::PointerMoved(outside)]);
    for _ in 0..12 { h.frame(Vec::new()); }
    assert!(h.view.position_of(h.doc.id).unwrap().offset > 4.0);
    let (other_view, other_doc) = h.other.as_ref().unwrap();
    assert_eq!(other_view.position_of(other_doc.id).unwrap().offset, 0.0);
    assert!(other_view.position_of(other_doc.id).unwrap().sel.is_empty());
    assert_eq!(other_doc.text, text);
    h.frame(vec![drag_pointer_press(outside, false)]);
}

#[test]
fn page_movement_uses_wrapped_rows_in_single_logical_line() {
    let mut h = Harness::new("long.txt", &"abcdefghij ".repeat(400));
    h.word_wrap = true;
    h.screen = vec2(450.0, 300.0);
    h.frame(Vec::new());
    h.frame(Vec::new());
    h.request(EditorRequest::GotoPosition { line: 1, col: 1 });
    let down = h.key(Key::PageDown);
    assert_eq!(down.line, 1);
    assert!(down.col > 50 && down.col < 2000, "{}", down.col);
    let up = h.key(Key::PageUp);
    assert_eq!(up.line, 1);
    assert_eq!(up.col, 1);
    let selected = h.key_with(Key::PageDown, Modifiers::SHIFT);
    assert_eq!(selected.selection.start, 0);
    assert!(selected.selection.end > 50);
}
