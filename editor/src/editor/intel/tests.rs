use eframe::egui::{self, Color32, Event, FontId, Key, Modifiers, Pos2, RawInput, Rect, Sense, vec2};

use super::completion::{accept, apply_changes, map_position, score};
use super::*;
use crate::lsp::{Severity, Span};

fn item(label: &str) -> CompletionItem {
    CompletionItem {
        label: label.into(),
        insert_text: label.into(),
        filter_text: label.into(),
        sort_text: label.into(),
        ..Default::default()
    }
}

fn span(a: (usize, usize), b: (usize, usize)) -> Span {
    Span { start: Pos { line: a.0, col: a.1 }, end: Pos { line: b.0, col: b.1 } }
}

#[test]
fn snippets_expand_and_select_the_first_stop() {
    let cases = [
        ("foo($0)", "", "foo()", (4, 4)),
        ("foo()$0", "", "foo()", (5, 5)),
        ("${1:名前} = $2;$0", "", "名前 = ;", (0, 2)),
        ("if $1 {\n    $0\n}", "  ", "if  {\n      \n  }", (3, 3)),
        (r"cost: \$5 $TM_FILENAME$0", "", "cost: $5 ", (9, 9)),
        ("${1|pub,crate|} fn", "", "pub fn", (0, 3)),
        ("a ${2:b ${1:c}} d", "", "a b c d", (4, 5)),
        ("plain", "", "plain", (5, 5)),
    ];
    for (source, indent, text, select) in cases {
        let expanded = snippet::expand(source, indent).unwrap();
        assert_eq!((expanded.text.as_str(), expanded.select), (text, select), "{source}");
    }
}

#[test]
fn fuzzy_matching_prefers_prefixes_and_word_boundaries() {
    let tier = |pattern, candidate| score(pattern, candidate).map(|s| s.0);
    assert_eq!(tier("to_s", "to_string"), Some(4));
    assert_eq!(tier("str", "String"), Some(3));
    assert_eq!(score("ts", "to_string"), Some((2, vec![0, 3])));
    assert_eq!(score("hm", "HashMap"), Some((2, vec![0, 4])));
    assert_eq!(tier("gs", "to_string"), None);
    assert_eq!(tier("rng", "read_to_string"), Some(1));
    assert_eq!(tier("xyz", "to_string"), None);
    assert_eq!(tier("挨", "挨拶する"), Some(4));
    assert_eq!(tier("", "anything"), Some(0));
}

#[test]
fn changes_are_applied_by_char_index() {
    let (text, applied) =
        apply_changes("あい😀うえ", vec![(3, 4, "X".into()), (0, 1, "長い".into()), (0, 2, "no".into())]);
    assert_eq!(text, "長いい😀Xえ");
    assert_eq!(map_position(5, &applied), 6);
    assert_eq!(map_position(0, &applied), 0);
    assert_eq!(map_position(1, &applied), 2);
}

#[test]
fn accepting_replaces_the_word_and_adds_imports() {
    let text = "fn main() {\n    let 地図 = Hash\n}\n";
    let caret = text.chars().position(|c| c == 'H').unwrap() + 4;
    let mut completion = item("HashMap");
    completion.replace = Some(span((2, 14), (2, 18)));
    completion.extra_edits =
        vec![TextChange { span: span((1, 1), (1, 1)), new_text: "use std::collections::HashMap;\n".into() }];
    let edit = accept(text, caret, caret - 4, &completion);
    assert_eq!(edit.text, "use std::collections::HashMap;\nfn main() {\n    let 地図 = HashMap\n}\n");
    let expected = edit.text.chars().take_while(|&c| c != 'H').count();
    let second = edit.text.char_indices().filter(|c| c.1 == 'H').nth(1).unwrap().0;
    assert!(edit.sel.head > expected);
    assert_eq!(edit.sel.head, edit.text[..second].chars().count() + 7);

    let mut call = item("push_str");
    call.insert_text = "push_str($0)".into();
    call.snippet = true;
    let edit = accept("s.pu", 4, 2, &call);
    assert_eq!((edit.text.as_str(), edit.sel), ("s.push_str()", Sel::caret(11)));
}

#[test]
fn oversized_snippet_rejects_the_entire_completion() {
    let text = "fn main() {\n    body\n}\n";
    let anchor = text.find("body").unwrap();
    let caret = anchor + "body".len();
    let mut c = item("body");
    c.snippet = true;
    c.insert_text = "body$0".into();
    c.extra_edits = vec![TextChange {
        span: span((1, 1), (1, 1)),
        new_text: "// import\n".into(),
    }];
    let normal = completion::accept_in(text, caret, anchor, &c, None, None, TokenMode::Plain).unwrap();
    assert_eq!(normal.text, "// import\nfn main() {\n    body\n}\n");

    // The input fits the byte budget; adding ordinary auto-indentation does not.
    c.insert_text = format!("{}\n", "x".repeat(1024 * 1024 - 1));
    assert!(completion::accept_in(text, caret, anchor, &c, None, None, TokenMode::Plain).is_none());
}

#[test]
fn completion_honours_full_edit_and_rebases_only_changes_to_the_prefix() {
    let mut c = item("print");
    c.replace = Some(span((1, 3), (1, 8)));
    let origin = (Arc::new("😀 print; x".to_owned()), Pos { line: 1, col: 7 });
    let src = Some(&origin);
    // The protocol has converted UTF-16 offsets to one-based scalar columns.
    c.extra_edits = vec![
        TextChange { span: span((1, 7), (1, 8)), new_text: "overlap".into() },
        TextChange { span: span((1, 10), (1, 11)), new_text: "y".into() },
    ];
    let edit = completion::accept_in("😀 print; x", 6, 2, &c, src, None, TokenMode::Plain).unwrap();
    assert_eq!((edit.text.as_str(), edit.sel), ("😀 print; y", Sel::caret(7)));
    let typed = completion::accept_in("😀 prinsst; x", 8, 2, &c, src, None, TokenMode::Plain).unwrap();
    assert_eq!((typed.text.as_str(), typed.sel), ("😀 print; y", Sel::caret(7)));
    assert!(completion::accept_in("😀 print; elsewhere", 6, 2, &c, src, None, TokenMode::Plain).is_none());
    // Moving the caret, without typing, must not apply a range behind it.
    let moved = (Arc::new("printing".to_owned()), Pos { line: 1, col: 3 });
    let mut partial = item("printer");
    partial.replace = Some(span((1, 1), (1, 6)));
    assert!(completion::accept_in("printing", 6, 0, &partial, Some(&moved), None, TokenMode::Plain).is_none());

    let mut insert = item("two");
    insert.replace = Some(span((1, 2), (1, 2)));
    insert.extra_edits = vec![TextChange { span: span((1, 1), (1, 1)), new_text: "+".into() }];
    let edit = accept("ab", 1, 1, &insert);
    assert_eq!((edit.text.as_str(), edit.sel), ("+atwob", Sel::caret(5)));
}

#[test]
fn trigger_characters_and_words() {
    assert!(is_trigger("s.", 2, '.'));
    assert!(!is_trigger("1.", 2, '.'));
    assert!(!is_trigger("a..", 3, '.'));
    assert!(is_trigger("v2.", 3, '.'));
    assert!(is_trigger("std::", 5, ':'));
    assert!(!is_trigger("a:", 2, ':'));
    assert!(is_trigger("p->", 3, '>'));
    assert_eq!(word_around("あ 挨拶_1 x", 3), (2, 6));
    assert_eq!(slice("a😀挨拶", 1, 3), "😀挨");
}

#[test]
fn markdown_is_split_into_blocks() {
    use markdown::{Block, Kind, blocks};
    let found = blocks("```rust\n# hidden\nfn f()\n```\n\n---\n\n# 見出し\n使う [`Vec`] と **強調**。\n\n- a\n- b\n");
    assert_eq!(found[0], Block::Code("fn f()".into()));
    assert_eq!(found[1], Block::Rule);
    assert!(matches!(&found[2], Block::Text { heading: true, .. }));
    let Block::Text { spans, .. } = &found[3] else { panic!("{found:?}") };
    assert!(spans.iter().any(|s| s.1 == Kind::Code && s.0 == "Vec"));
    assert!(spans.iter().any(|s| s.1 == Kind::Strong && s.0 == "強調"));
    assert_eq!(found.len(), 6);
    // 長すぎる説明は、文字の途中で切らずに短くする。
    assert!(!blocks(&"あ".repeat(20_000)).is_empty());
}

/// 本文を持たずに `IntelState` を 1 フレームずつ動かす。
struct Driver {
    ctx: egui::Context,
    state: IntelState,
    text: String,
    sel: Sel,
    diagnostics: Vec<Diagnostic>,
    hover_generation: Option<u64>,
    time: f64,
}

impl Driver {
    fn new(text: &str) -> Self {
        let sel = Sel::caret(text.chars().count());
        let mut driver = Self {
            ctx: egui::Context::default(),
            state: IntelState::default(),
            text: text.into(),
            sel,
            diagnostics: Vec::new(),
            hover_generation: Some(1),
            time: 0.0,
        };
        driver.frame(Vec::new(), false);
        driver
    }

    /// `before_keys` と `after_layout` の返した編集を本文に反映する。
    fn frame(&mut self, events: Vec<Event>, changed: bool) -> (Option<Edit>, Vec<Event>) {
        self.time += 0.05;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 700.0))),
            time: Some(self.time),
            focused: true,
            events,
            ..Default::default()
        };
        let mut made = None;
        let mut left = Vec::new();
        let (state, text, sel, diagnostics) = (&mut self.state, &mut self.text, &mut self.sel, &self.diagnostics);
        let hover_generation = self.hover_generation;
        let mut output = self.ctx.run_ui(input, |ui| {
            if made.is_some() {
                return;
            }
            let early = state.before_keys(ui, text, *sel);
            left = ui.input(|i| i.events.clone());
            let changed = changed || early.is_some();
            if let Some(edit) = &early {
                *text = edit.text.clone();
                *sel = edit.sel;
            }
            let galley =
                ui.fonts_mut(|f| f.layout_no_wrap(text.clone(), FontId::monospace(14.0), Color32::WHITE));
            let rows = Rows::new(&galley);
            let response = ui.allocate_response(vec2(900.0, 600.0), Sense::click());
            response.request_focus();
            let frame = IntelFrame {
                after: &[],
                galley: &galley,
                origin: response.rect.min,
                rows: &rows,
                clip: response.rect,
                response: &response,
                text,
                sel: *sel,
                theme: &Theme::dark(),
                diagnostics,
                focused: true,
                changed,
                enabled: true,
                hover_generation,
                composing: false,
            };
            let late = state.after_layout(ui, &frame);
            if let Some(edit) = &late {
                *text = edit.text.clone();
                *sel = edit.sel;
            }
            made = early.or(late);
        });
        output.textures_delta.clear();
        (made, left)
    }

    fn type_char(&mut self, c: char) {
        let edit = ops::replace_selection(&self.text, self.sel, &c.to_string());
        self.text = edit.text;
        self.sel = edit.sel;
        self.frame(vec![Event::Text(c.to_string())], true);
    }

    fn press(&mut self, key: Key) -> (Option<Edit>, Vec<Event>) {
        let event = Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        self.frame(vec![event], false)
    }

    fn reply(&mut self, labels: &[&str]) {
        let at = position(&self.text, self.sel.head);
        let items = labels.iter().map(|l| item(l)).collect();
        let command = IntelCommand::Completion { at, items, incomplete: false, source: None };
        self.state.command(command, &self.text, self.sel);
        self.frame(Vec::new(), false);
    }

    fn shown(&self) -> Vec<&str> {
        match &self.state.completion {
            Some(c) if c.visible() => c.filtered.iter().map(|&i| c.items[i].label.as_str()).collect(),
            _ => Vec::new(),
        }
    }
}

#[test]
fn completion_opens_filters_and_accepts_with_the_keyboard() {
    let mut d = Driver::new("s");
    d.type_char('.');
    let requests = d.state.take_requests();
    assert!(
        matches!(requests[..], [IntelRequest::Completion { at: Pos { line: 1, col: 3 }, trigger: Some('.') }]),
        "{requests:?}"
    );
    d.reply(&["len", "lines", "push"]);
    assert_eq!(d.shown(), ["len", "lines", "push"]);
    d.type_char('l');
    assert_eq!(d.shown(), ["len", "lines"]);
    let (_, left) = d.press(Key::ArrowDown);
    assert!(left.is_empty(), "一覧のキーは本文に渡さない");
    let (edit, left) = d.press(Key::Enter);
    assert_eq!(edit.map(|e| e.text), Some("s.lines".into()));
    assert!(left.is_empty());
    assert!(d.shown().is_empty());
    // 一覧がなければ、Enter は本文に渡る。
    assert_eq!(d.press(Key::Enter).1.len(), 1);
}

#[test]
fn hyphenated_server_edits_filter_their_actual_range_and_accept() {
    for (path, typed, expected, distractor) in [
        ("style.css", "background-c", "background-color", "color"),
        ("style.scss", "align-i", "align-items", "inset"),
        ("style.less", "font-siz", "font-size", "size"),
        ("index.html", "data-i", "data-id", "id"),
    ] {
        let prefix = "😀\n    ";
        let mut d = Driver::new(&format!("{prefix}{typed}"));
        d.state.set_completion_path(Some(std::path::Path::new(path)));
        d.state.command(IntelCommand::TriggerSuggest, &d.text, d.sel);
        let at = position(&d.text, d.sel.head);
        let from = Pos { line: at.line, col: at.col - typed.chars().count() };
        let mut correct = item(expected);
        correct.sort_text = "z".into();
        correct.replace = Some(Span { start: from, end: at });
        let mut wrong = item(distractor);
        wrong.sort_text = "a".into();
        wrong.replace = correct.replace;
        let source = Some(Arc::new(d.text.clone()));
        d.state.command(IntelCommand::Completion { at, items: vec![wrong, correct], incomplete: false, source }, &d.text, d.sel);
        d.frame(Vec::new(), false);
        assert_eq!(d.shown().first(), Some(&expected), "{path}");
        d.press(Key::Enter);
        assert_eq!(d.text, format!("{prefix}{expected}"), "{path}");
    }
}

#[test]
fn a_server_can_choose_a_suffix_range_or_omit_the_range() {
    let mut d = Driver::new("a {\n    background-");
    d.state.set_completion_path(Some(std::path::Path::new("style.css")));
    d.type_char('c');
    let at = position(&d.text, d.sel.head);
    let mut suffix = item("color");
    suffix.replace = Some(Span { start: Pos { line: at.line, col: at.col - 1 }, end: at });
    let source = Some(Arc::new(d.text.clone()));
    d.state.command(IntelCommand::Completion { at, items: vec![suffix], incomplete: false, source }, &d.text, d.sel);
    d.frame(Vec::new(), false);
    assert_eq!(d.shown(), ["color"]);
    d.type_char('o'); // 依頼した後に増えた文字も、同じ範囲として扱う。
    d.press(Key::Tab);
    assert_eq!(d.text, "a {\n    background-color");

    let mut d = Driver::new("<div data-");
    d.state.set_completion_path(Some(std::path::Path::new("index.html")));
    d.type_char('i');
    d.reply(&["data-id", "id"]);
    assert_eq!(d.shown().first(), Some(&"data-id"));
    d.press(Key::Enter);
    assert_eq!(d.text, "<div data-id");
}

#[test]
fn sigil_fallback_never_duplicates_or_loses_the_typed_leading_dollar() {
    for (mode, text, insertion, snippet, expected) in [
        (TokenMode::Php, "$", "$foobar", false, "$foobar"),
        (TokenMode::Php, "$fo", "$foobar", false, "$foobar"),
        (TokenMode::Php, "$fo", "foobar", false, "$foobar"),
        (TokenMode::Php, "$$fo", "$foobar", false, "$$foobar"),
        (TokenMode::Php, "$$fo", "foobar", false, "$$foobar"),
        (TokenMode::Php, "😀 $fo", r"\$foobar($0)", true, "😀 $foobar()"),
        (TokenMode::EcmaScript, "$fo", "$foobar", false, "$foobar"),
        (TokenMode::EcmaScript, "$fo", "foobar", false, "$foobar"),
        (TokenMode::EcmaScript, "foo$ba", "foo$baz", false, "foo$baz"),
        (TokenMode::EcmaScript, "$$fo", "$foobar", false, "$$foobar"),
    ] {
        let caret = text.chars().count();
        let anchor = mode.anchor(text, caret);
        let mut candidate = item(insertion);
        candidate.snippet = snippet;
        let edit = completion::accept_in(text, caret, anchor, &candidate, None, None, mode).unwrap();
        assert_eq!(edit.text, expected, "{text} → {insertion}");
        assert!(edit.sel.head <= edit.text.chars().count());
    }

    // 明示範囲は先頭 $ の有無にかかわらず、そのまま使う。
    for (from, new_text, expected) in [(1, "$foobar", "$foobar"), (2, "foobar", "$foobar"), (1, "foobar", "foobar")] {
        let mut candidate = item(new_text);
        candidate.replace = Some(span((1, from), (1, 4)));
        let edit = completion::accept_in("$fo", 3, 0, &candidate, None, None, TokenMode::Php).unwrap();
        assert_eq!(edit.text, expected);
    }
}

#[test]
fn php_and_javascript_accept_range_less_candidates_through_the_keyboard() {
    for (path, initial, label, inserted) in [
        ("main.php", "<?php\n$", "$foobar", "$foobar"),
        ("main.php", "<?php\n$$", "foobar", "foobar"),
        ("main.js", "let $", "$foobar", "$foobar"),
    ] {
        let mut d = Driver::new(initial);
        d.state.set_completion_path(Some(std::path::Path::new(path)));
        d.type_char('f');
        d.type_char('o');
        let at = position(&d.text, d.sel.head);
        let mut candidate = item(label);
        candidate.insert_text = inserted.into();
        let source = Some(Arc::new(d.text.clone()));
        d.state.command(IntelCommand::Completion { at, items: vec![candidate], incomplete: false, source }, &d.text, d.sel);
        d.frame(Vec::new(), false);
        assert_eq!(d.shown(), [label], "{path}");
        d.press(Key::Enter);
        assert_eq!(d.text, format!("{initial}foobar"), "{path}");
    }

    let mut d = Driver::new("<?php\n");
    d.state.set_completion_path(Some(std::path::Path::new("main.php")));
    d.type_char('$');
    d.reply(&["$foobar"]);
    assert_eq!(d.shown(), ["$foobar"]);
    d.press(Key::Enter);
    assert_eq!(d.text, "<?php\n$foobar");
}

#[test]
fn bad_completion_ranges_and_empty_implicit_edits_never_delete_input() {
    let mut malformed = item("greet");
    malformed.replace = Some(span((1, 1), (2, 1)));
    assert!(completion::accept_in("gre\nnext", 3, 0, &malformed, None, None, TokenMode::Plain).is_none());
    malformed.replace = Some(span((1, 1), (1, 400)));
    assert!(completion::accept_in("gre", 3, 0, &malformed, None, None, TokenMode::Plain).is_none());
    malformed.replace = None;
    malformed.insert_text.clear();
    assert!(completion::accept_in("gre", 3, 0, &malformed, None, None, TokenMode::Plain).is_none());
    let mut d = Driver::new("gre");
    d.state.command(IntelCommand::TriggerSuggest, &d.text, d.sel);
    let at = position(&d.text, d.sel.head);
    d.state.command(IntelCommand::Completion { at, items: vec![malformed], incomplete: false, source: None }, &d.text, d.sel);
    d.frame(Vec::new(), false);
    assert!(d.shown().is_empty());
    assert!(!d.press(Key::Enter).1.is_empty());
    assert_eq!(d.text, "gre");
}

#[test]
fn escape_closes_the_list_for_that_word() {
    let mut d = Driver::new("");
    d.type_char('p');
    d.reply(&["print", "println"]);
    assert_eq!(d.shown().len(), 2);
    let (_, left) = d.press(Key::Escape);
    assert!(left.is_empty() && d.shown().is_empty());
    d.state.take_requests();
    d.type_char('r');
    assert!(d.state.take_requests().is_empty(), "閉じた単語では自動で出さない");
    d.type_char(' ');
    d.type_char('p');
    assert_eq!(d.state.take_requests().len(), 1);
}

#[test]
fn late_replies_and_caret_moves_close_the_list() {
    let mut d = Driver::new("");
    d.type_char('a');
    d.type_char('b');
    d.reply(&["abc", "abd"]);
    assert_eq!(d.shown().len(), 2);
    d.sel = Sel::caret(0);
    d.frame(Vec::new(), false);
    assert!(d.shown().is_empty());
    d.reply(&["abc"]);
    assert!(d.state.completion.is_none());
}

#[test]
fn unresolved_items_wait_briefly_for_details() {
    let mut d = Driver::new("");
    d.type_char('H');
    let mut wanted = item("HashMap");
    wanted.data = Some(Default::default());
    let at = position(&d.text, d.sel.head);
    let command = IntelCommand::Completion { at, items: vec![wanted.clone()], incomplete: false, source: None };
    d.state.command(command, &d.text, d.sel);
    d.frame(Vec::new(), false);
    let token = d.state.take_requests().iter().find_map(|r| match r {
        IntelRequest::Resolve { token, .. } => Some(*token),
        _ => None,
    });
    let token = token.expect("選択中の候補の詳しい情報を聞く");
    assert!(d.press(Key::Tab).0.is_none(), "返事を待つ");
    // 待つ間に次の一覧が届いても、選んだ候補は失われない。
    let command = IntelCommand::Completion { at, items: vec![item("Hash")], incomplete: true, source: None };
    d.state.command(command, &d.text, d.sel);
    wanted.extra_edits = vec![TextChange { span: span((1, 1), (1, 1)), new_text: "use x::HashMap;\n".into() }];
    let command = IntelCommand::Resolved { token, item: Some(Box::new(wanted)), at, source: None };
    d.state.command(command, &d.text, d.sel);
    d.frame(Vec::new(), false);
    assert_eq!(d.text, "use x::HashMap;\nHashMap");
    assert_eq!(d.sel, Sel::caret(d.text.chars().count()));
}

#[test]
fn completion_resolve_rejects_incomplete_or_mutated_insertions_without_editing_text() {
    for variant in ["missing", "snippet", "changed"] {
        let mut d = Driver::new("");
        d.type_char('H');
        let mut wanted = item("HashMap");
        wanted.data = Some(Default::default());
        let at = position(&d.text, d.sel.head);
        let sel = d.sel;
        d.state.command(IntelCommand::Completion { at, items: vec![wanted.clone()], incomplete: false, source: None }, &d.text, d.sel);
        d.frame(Vec::new(), false);
        let token = d.state.take_requests().into_iter().find_map(|r| match r {
            IntelRequest::Resolve { token, .. } => Some(token), _ => None,
        }).unwrap();
        assert!(d.press(Key::Tab).0.is_none());
        wanted.extra_edits = vec![TextChange { span: span((1, 1), (1, 1)), new_text: "use x::HashMap;\n".into() }];
        let found = match variant {
            "missing" => None,
            "snippet" => { wanted.snippet = true; wanted.insert_text = "${1:value}($1)".into(); Some(Box::new(wanted)) }
            "changed" => { wanted.insert_text = "Different".into(); Some(Box::new(wanted)) }
            _ => unreachable!(),
        };
        d.state.command(IntelCommand::Resolved { token, item: found, at, source: None }, &d.text, d.sel);
        assert!(d.frame(Vec::new(), false).0.is_none());
        assert_eq!((d.text.as_str(), d.sel), ("H", sel), "{variant}");
        assert!(d.shown().is_empty());
    }
}

#[test]
fn completion_timeout_requires_an_explicit_choice_after_a_valid_resolution() {
    let mut d = Driver::new("");
    d.type_char('H');
    let mut wanted = item("HashMap");
    wanted.data = Some(Default::default());
    let at = position(&d.text, d.sel.head);
    let sel = d.sel;
    d.state.command(IntelCommand::Completion { at, items: vec![wanted.clone()], incomplete: false, source: None }, &d.text, d.sel);
    d.frame(Vec::new(), false);
    let token = d.state.take_requests().into_iter().find_map(|r| match r {
        IntelRequest::Resolve { token, .. } => Some(token), _ => None,
    }).unwrap();
    assert!(d.press(Key::Tab).0.is_none());
    for _ in 0..12 { assert!(d.frame(Vec::new(), false).0.is_none()); }
    assert_eq!((d.text.as_str(), d.sel), ("H", sel));
    wanted.extra_edits = vec![TextChange { span: span((1, 1), (1, 1)), new_text: "use x::HashMap;\n".into() }];
    d.state.command(IntelCommand::Resolved { token, item: Some(Box::new(wanted)), at, source: None }, &d.text, d.sel);
    assert!(d.frame(Vec::new(), false).0.is_none());
    assert_eq!((d.text.as_str(), d.sel), ("H", sel));
    assert!(d.press(Key::Tab).0.is_some());
    assert_eq!(d.text, "use x::HashMap;\nHashMap");
}

#[test]
fn completion_resolved_after_deadline_before_next_frame_does_not_auto_confirm() {
    let mut d = Driver::new("");
    d.type_char('H');
    let mut wanted = item("HashMap");
    wanted.data = Some(Default::default());
    let at = position(&d.text, d.sel.head);
    let sel = d.sel;
    d.state.command(IntelCommand::Completion { at, items: vec![wanted.clone()], incomplete: false, source: None }, &d.text, d.sel);
    d.frame(Vec::new(), false);
    let token = d.state.take_requests().into_iter().find_map(|r| match r {
        IntelRequest::Resolve { token, .. } => Some(token), _ => None,
    }).unwrap();
    assert!(d.press(Key::Tab).0.is_none());
    // No frames occur during the wait; the reply arrives before the next
    // frame can expire the old acceptance.
    d.time += RESOLVE_WAIT + 0.1;
    wanted.extra_edits = vec![TextChange { span: span((1, 1), (1, 1)), new_text: "use x::HashMap;\n".into() }];
    d.state.command(IntelCommand::Resolved { token, item: Some(Box::new(wanted)), at, source: None }, &d.text, d.sel);
    assert!(d.frame(Vec::new(), false).0.is_none());
    assert_eq!((d.text.as_str(), d.sel), ("H", sel));
    assert!(d.press(Key::Tab).0.is_some());
    assert_eq!(d.text, "use x::HashMap;\nHashMap");
}

#[test]
fn diagnostics_and_popups_draw_over_multibyte_text() {
    let mut d = Driver::new("let 値 = \"😀\";\n\nfn f(");
    let mk = |span, severity, unnecessary| Diagnostic {
        span,
        severity,
        message: "型が合いません".into(),
        source: "rustc".into(),
        code: "E0308".into(),
        unnecessary,
    };
    d.diagnostics = vec![
        mk(span((1, 5), (1, 6)), Severity::Error, false),
        mk(span((2, 1), (2, 1)), Severity::Warning, false),
        mk(span((3, 6), (9, 9)), Severity::Hint, true),
        mk(span((99, 1), (99, 2)), Severity::Info, false),
    ];
    d.sel = Sel::caret(4);
    d.frame(Vec::new(), false);
    d.state.command(IntelCommand::ShowHover, &d.text, d.sel);
    d.frame(Vec::new(), false);
    let hover = d.state.hover.as_ref().expect("hover");
    assert_eq!(hover.diagnostics.len(), 1);
    let at = hover.at;
    let reply = IntelCommand::Hover { at, hover: Some(Hover { contents: "`i32`".into(), span: None }) };
    d.state.command(reply, &d.text, d.sel);
    d.frame(Vec::new(), false);
    assert!(d.state.hover.as_ref().is_some_and(|h| h.rect.is_some()));
    d.press(Key::Escape);
    assert!(d.state.hover.is_none());

    d.sel = Sel::caret(d.text.chars().count() - 1);
    d.frame(Vec::new(), false);
    d.sel = Sel::caret(d.text.chars().count());
    d.type_char('1');
    let help = SignatureHelp {
        label: "fn f(値: i32)".into(),
        active: Some((5, 11)),
        documentation: "説明".into(),
        index: 0,
        count: 2,
    };
    d.text.push(',');
    d.sel = Sel::caret(d.text.chars().count());
    d.frame(vec![Event::Text(",".into())], true);
    let at = position(&d.text, d.sel.head);
    d.state.command(IntelCommand::SignatureHelp { at, help: Some(help) }, &d.text, d.sel);
    d.frame(Vec::new(), false);
    assert!(d.state.signature.as_ref().is_some_and(|s| s.rect.is_some()));
}

#[test]
fn formatting_is_dropped_when_the_text_changed_meanwhile() {
    let mut d = Driver::new("fn  f(){}");
    let edits = vec![TextChange { span: span((1, 3), (1, 5)), new_text: " ".into() }];
    d.state.command(IntelCommand::FormatDocument, &d.text, d.sel);
    d.state.command(IntelCommand::Formatted { edits: edits.clone() }, "other", d.sel);
    d.frame(Vec::new(), false);
    assert_eq!(d.text, "fn  f(){}");
    d.state.command(IntelCommand::FormatDocument, &d.text, d.sel);
    d.state.command(IntelCommand::Formatted { edits }, &d.text, d.sel);
    d.frame(Vec::new(), false);
    assert_eq!(d.text, "fn f(){}");
    // 受け取ってから当てるまで(IME の確定待ちなど)に本文が変わった場合も捨てる。
    let edits = vec![TextChange { span: span((1, 1), (1, 3)), new_text: "xx".into() }];
    d.state.command(IntelCommand::FormatDocument, &d.text, d.sel);
    d.state.command(IntelCommand::Formatted { edits }, &d.text, d.sel);
    d.text.insert(0, 'あ');
    d.frame(Vec::new(), true);
    assert_eq!(d.text, "あfn f(){}");
}

/// 一覧を出したあとで前の行が変わったら、位置がずれているので確定しない。
#[test]
fn a_completion_is_not_applied_after_earlier_lines_changed() {
    let mut d = Driver::new("x = 1\n");
    d.type_char('H');
    let mut wanted = item("HashMap");
    wanted.extra_edits = vec![TextChange { span: span((1, 1), (1, 1)), new_text: "use x::HashMap;\n".into() }];
    let at = position(&d.text, d.sel.head);
    d.state.command(IntelCommand::Completion { at, items: vec![wanted], incomplete: false, source: None }, &d.text, d.sel);
    d.frame(Vec::new(), false);
    // 同じ長さの書き換え(キャレットの位置は変わらない)。
    d.text = d.text.replacen("x = 1", "y = 2", 1);
    d.press(Key::Enter);
    assert_eq!(d.text, "y = 2\nH");
}

#[test]
fn kotlin_busy_completion_preserves_candidates_and_retries_latest_caret() {
    let mut d = Driver::new("g");
    d.state.command(IntelCommand::TriggerSuggest, &d.text, d.sel);
    let at = position(&d.text, d.sel.head);
    d.state.command(IntelCommand::Completion { at, items: vec![item("greet")], incomplete: true, source: None }, &d.text, d.sel);
    d.frame(Vec::new(), false);
    d.state.take_requests();
    d.type_char('r');
    let busy = position(&d.text, d.sel.head);
    d.state.take_requests();
    d.state.command(IntelCommand::CompletionBusy { at: busy }, &d.text, d.sel);
    d.type_char('e');
    assert_eq!(d.shown(), ["greet"]);
    let mut requests = d.state.take_requests();
    for _ in 0..5 {
        d.frame(Vec::new(), false);
        requests.extend(d.state.take_requests());
    }
    let latest = position(&d.text, d.sel.head);
    let count = requests.iter().filter(|r| matches!(r, IntelRequest::Completion { at, .. } if *at == latest)).count();
    assert_eq!(count, 1, "{requests:?}");
    d.press(Key::Escape);
    d.state.take_requests();
    for _ in 0..6 { d.frame(Vec::new(), false); }
    assert!(d.state.take_requests().is_empty());
}

#[test]
fn busy_completion_retry_budget_stops_stale_suggestions() {
    let mut d = Driver::new("g");
    d.state.command(IntelCommand::TriggerSuggest, &d.text, d.sel);
    let at = position(&d.text, d.sel.head);
    d.state.command(IntelCommand::Completion { at, items: vec![item("greet")], incomplete: true, source: None }, &d.text, d.sel);
    d.state.take_requests();
    for _ in 0..MAX_BUSY_RETRIES {
        d.state.command(IntelCommand::CompletionBusy { at }, &d.text, d.sel);
        for _ in 0..5 { d.frame(Vec::new(), false); }
        assert!(d.state.take_requests().iter().any(|r| matches!(r, IntelRequest::Completion { .. })));
    }
    d.state.command(IntelCommand::CompletionBusy { at }, &d.text, d.sel);
    for _ in 0..20 { d.frame(Vec::new(), false); }
    assert!(d.state.take_requests().is_empty());
    assert!(d.shown().is_empty());
    assert!(d.state.completion.as_ref().is_some_and(|c| !c.waiting));
    d.state.command(IntelCommand::TriggerSuggest, &d.text, d.sel);
    assert!(d.state.take_requests().iter().any(|r| matches!(r, IntelRequest::Completion { .. })));
}

#[test]
fn busy_resolve_retries_without_discarding_selected_candidate() {
    let mut d = Driver::new("H");
    d.state.command(IntelCommand::TriggerSuggest, &d.text, d.sel);
    let at = position(&d.text, d.sel.head);
    let mut wanted = item("HashMap");
    wanted.data = Some(Default::default());
    d.state.command(IntelCommand::Completion { at, items: vec![wanted], incomplete: false, source: None }, &d.text, d.sel);
    d.frame(Vec::new(), false);
    let token = d.state.take_requests().into_iter().find_map(|r| match r {
        IntelRequest::Resolve { token, .. } => Some(token), _ => None,
    }).unwrap();
    d.state.command(IntelCommand::ResolveBusy { token }, &d.text, d.sel);
    let mut requests = Vec::new();
    for _ in 0..6 {
        d.frame(Vec::new(), false);
        requests.extend(d.state.take_requests());
    }
    assert_eq!(d.shown(), ["HashMap"]);
    assert_eq!(requests.iter().filter(|r| matches!(r, IntelRequest::Resolve { token: next, .. } if *next == token)).count(), 1);
}

#[test]
fn negative_pointer_hover_is_cached_until_target_changes() {
    let mut d = Driver::new("alpha beta");
    let pointer = Pos2::new(12.0, 12.0);
    d.frame(vec![Event::PointerMoved(pointer)], false);
    let mut requests = Vec::new();
    for _ in 0..15 {
        d.frame(Vec::new(), false);
        requests.extend(d.state.take_requests());
    }
    let asked = requests.into_iter().find_map(|r| match r {
        IntelRequest::Hover { at } => Some(at), _ => None,
    }).expect("pointer hover request");
    d.state.command(IntelCommand::Hover { at: asked, hover: None }, &d.text, d.sel);
    for _ in 0..20 { d.frame(Vec::new(), false); }
    assert!(!d.state.take_requests().iter().any(|r| matches!(r, IntelRequest::Hover { .. })));
    assert!(d.state.hover.as_ref().is_some_and(|h| !h.waiting && h.empty() && h.rect.is_none()));
    d.hover_generation = None;
    for _ in 0..15 { d.frame(Vec::new(), false); }
    assert!(!d.state.take_requests().iter().any(|r| matches!(r, IntelRequest::Hover { .. })));
    d.hover_generation = Some(2);
    for _ in 0..15 { d.frame(Vec::new(), false); }
    assert!(d.state.take_requests().iter().any(|r| matches!(r, IntelRequest::Hover { .. })));
}

#[test]
fn formatting_changes_use_index_and_reject_invalid_batch() {
    let text = "a😀\n日本\nb";
    let edits = vec![
        TextChange { span: span((2, 1), (2, 3)), new_text: "ok".into() },
        TextChange { span: span((1, 2), (1, 3)), new_text: "X".into() },
    ];
    let changes = completion::char_changes(text, edits.clone()).unwrap();
    assert_eq!(apply_changes(text, changes).0, "aX\nok\nb");
    let mut bad = edits;
    bad.push(TextChange { span: span((8, 1), (8, 1)), new_text: "N".into() });
    assert!(completion::char_changes(text, bad).is_none());
    assert!(completion::char_changes(text, vec![
        TextChange { span: span((1, 1), (1, 3)), new_text: "X".into() },
        TextChange { span: span((1, 2), (1, 3)), new_text: "Y".into() },
    ]).is_none());
    let text = "x\n".repeat(10_000);
    let edits: Vec<_> = (1..=10_000).map(|line| TextChange {
        span: span((line, 1), (line, 2)), new_text: "y".into(),
    }).collect();
    assert_eq!(completion::char_changes(&text, edits).unwrap().len(), 10_000);
}


#[test]
fn evening_review_keyboard_hover_is_not_replaced_by_stationary_pointer() {
    let mut d = Driver::new("alpha beta");
    d.frame(vec![Event::PointerMoved(Pos2::new(12.0, 12.0))], false);
    for _ in 0..15 { d.frame(Vec::new(), false); }
    let pointer_at = d.state.take_requests().into_iter().find_map(|r| match r {
        IntelRequest::Hover {at} => Some(at), _ => None,
    }).expect("pointer hover");
    d.sel = Sel::caret(8);
    d.frame(Vec::new(), false);
    let at = position(&d.text,d.sel.head);
    assert_ne!(at,pointer_at);
    d.state.take_requests();
    d.state.command(IntelCommand::ShowHover,&d.text,d.sel);
    d.frame(Vec::new(),false);
    assert!(d.state.hover.as_ref().is_some_and(|p|p.keyboard && p.at==at));
    d.state.command(IntelCommand::Hover {at,hover:Some(crate::lsp::Hover {contents:"keyboard hover".into(),span:None})},&d.text,d.sel);
    for _ in 0..20 { d.frame(Vec::new(),false); }
    assert!(d.state.hover.as_ref().is_some_and(|p|p.keyboard && p.at==at && p.contents=="keyboard hover"));
    assert!(d.state.take_requests().iter().all(|r| !matches!(r,IntelRequest::Hover {at:asked} if *asked!=at)));
}
