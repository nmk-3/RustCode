use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui;
use rhai::Dynamic;
use serde_json::{Value, json};

use super::contrib::Widget;
use super::log::LogSink;
use super::manifest::Manifest;
use super::runtime::rhai::Script;
use super::state::CallState;
use super::*;
use crate::paths::TempDir;

fn samples_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../plugins")
}

const SAMPLES: [&str; 5] = ["insert-datetime", "monokai-theme", "text-tools", "todo-list", "word-count"];

/// 利用者が追加したプラグインに左右されないよう、同梱のサンプルだけを読む。
fn sample_host() -> (TempDir, PluginHost) {
    let temp = TempDir::new("plugin");
    for id in SAMPLES {
        install_from_folder(&temp.0, &samples_dir().join(id)).unwrap();
    }
    let mut host = PluginHost::default();
    host.load(&temp.0, &BTreeSet::new());
    for plugin in &host.plugins {
        assert_eq!(plugin.error, None, "{}", plugin.folder);
    }
    assert!(host.log_lines().is_empty(), "{:?}", host.log_lines());
    (temp, host)
}

fn context(text: &str, selection: &str, line: usize, col: usize) -> EditorContext {
    let root = PathBuf::from(if cfg!(windows) { r"C:\work" } else { "/work" });
    EditorContext {
        save_path: None,
        file_path: Some(root.join("メモ.txt")),
        language: "Plain Text".into(),
        text: text.into(),
        selection: selection.into(),
        selection_range: None,
        line,
        col,
        workspace_root: Some(root),
        workspace_trusted: false,
        plugin_opened: false,
    }
}

fn set_text_of(effects: &[PluginEffect]) -> &str {
    match effects.first() {
        Some(PluginEffect::SetText(text)) => text,
        other => panic!("SetText ではありません: {other:?}"),
    }
}

fn inserted(effects: &[PluginEffect]) -> &str {
    match effects {
        [PluginEffect::ReplaceSelection(text)] => text,
        other => panic!("ReplaceSelection ではありません: {other:?}"),
    }
}

fn notification(effects: &[PluginEffect]) -> &str {
    match effects {
        [PluginEffect::Notify(text)] => text,
        other => panic!("Notify ではありません: {other:?}"),
    }
}

#[test]
fn every_sample_command_runs_on_japanese_text() {
    if !crate::plugin::bundled_present(&["insert-datetime", "monokai-theme", "text-tools", "todo-list", "word-count"]) {
        return;
    }
    let (_temp, mut host) = sample_host();
    let ids: Vec<String> = host.plugins.iter().flat_map(|p| p.commands.iter().map(|c| c.id.clone())).collect();
    let ctx = context("ばなな  \nあっぷる abc\nTODO: 直す\n", "", 2, 3);
    for id in &ids {
        let effects = host.run_command(id, &ctx);
        assert!(
            !effects.iter().any(|e| matches!(e, PluginEffect::Notify(m) if m.contains("エラー"))),
            "{id}: {effects:?}"
        );
    }
    assert_eq!(ids.len(), 10);
    assert_eq!(host.commands().len(), 9, "隠しコマンドはパレットに出ない");
    assert!(host.commands().iter().any(|c| c.keybinding == "Ctrl+Alt+D"));
}

#[test]
fn text_tools_transform_selection_or_whole_text() {
    if !crate::plugin::bundled_present(&["insert-datetime", "monokai-theme", "text-tools", "todo-list", "word-count"]) {
        return;
    }
    let (_temp, mut host) = sample_host();
    let all = context("う\nあ  \nい\t\n", "", 1, 1);
    assert_eq!(set_text_of(&host.run_command("plugin.text-tools.sort", &all)), "あ  \nい\t\nう\n");
    assert_eq!(set_text_of(&host.run_command("plugin.text-tools.trim", &all)), "う\nあ\nい\n");

    let selected = context("前 abc 後", "abc", 1, 6);
    assert_eq!(inserted(&host.run_command("plugin.text-tools.upper", &selected)), "ABC");
    let lower = host.run_command("plugin.text-tools.lower", &selected);
    assert_eq!(notification(&lower), "変更はありません");
}

#[test]
fn datetime_is_inserted() {
    if !crate::plugin::bundled_present(&["insert-datetime", "monokai-theme", "text-tools", "todo-list", "word-count"]) {
        return;
    }
    let (_temp, mut host) = sample_host();
    let ctx = context("日付: ", "", 1, 5);
    let date = host.run_command("plugin.insert-datetime.date", &ctx);
    assert_eq!(inserted(&date).len(), 10);
    let full = host.run_command("plugin.insert-datetime.datetime", &ctx);
    assert_eq!(inserted(&full).len(), 19);
    let japanese = host.run_command("plugin.insert-datetime.japanese", &ctx);
    assert!(inserted(&japanese).contains('年') && inserted(&japanese).ends_with(')'));
}

#[test]
fn word_count_updates_status() {
    if !crate::plugin::bundled_present(&["insert-datetime", "monokai-theme", "text-tools", "todo-list", "word-count"]) {
        return;
    }
    let (_temp, mut host) = sample_host();
    assert!(host.wants_change_events());
    let effects = host.emit(PluginEvent::Change, &context("こんにちは 世界\nab\n", "世界", 1, 9));
    assert!(effects.is_empty(), "{effects:?}");
    assert_eq!(host.status_items(), ["文字数 10 | 3 行 | 3 単語 | 2 文字選択"]);

    let detail = host.run_command("plugin.word-count.show", &context("あ い\n\nう", "", 1, 1));
    assert_eq!(notification(&detail), "文字数 4(空白を除く 3) / 3 行(空行 1)");

    // ファイルをすべて閉じたら表示が消える。
    host.emit(PluginEvent::Change, &EditorContext::default());
    assert!(host.status_items().is_empty());
}

#[test]
fn todo_panel_lists_lines_and_jumps() {
    if !crate::plugin::bundled_present(&["insert-datetime", "monokai-theme", "text-tools", "todo-list", "word-count"]) {
        return;
    }
    let (_temp, mut host) = sample_host();
    let ctx = context("a\n  TODO: 日本語の対応\nb\n// FIXME 直す", "", 1, 1);
    host.emit(PluginEvent::Open, &ctx);
    let panel = host.plugins.iter().find(|p| p.id == "todo-list").unwrap().panel();
    let items: Vec<(String, i64)> = panel
        .iter()
        .filter_map(|w| match w {
            Widget::Button { text, arg, .. } => Some((text.clone(), arg.as_i64()?)),
            _ => None,
        })
        .collect();
    assert_eq!(items, [("2: TODO: 日本語の対応".to_owned(), 2), ("4: // FIXME 直す".to_owned(), 4)]);

    // パネルのボタンを押したのと同じ状態。
    assert_eq!(
        host.run_command_with("plugin.todo-list.jump", Value::from(4), &ctx),
        [PluginEffect::GotoPosition { line: 4, col: 1 }]
    );
    // 引数は一度きり。
    let again = host.run_command("plugin.todo-list.jump", &ctx);
    assert!(notification(&again).contains("クリック"));
}

#[test]
fn theme_sample_and_disabled_plugins() {
    if !crate::plugin::bundled_present(&["insert-datetime", "monokai-theme", "text-tools", "todo-list", "word-count"]) {
        return;
    }
    let (temp, mut host) = sample_host();
    let themes = host.themes();
    assert_eq!(themes.len(), 1);
    assert_eq!(themes[0].name, "Monokai");

    let disabled: BTreeSet<String> = ["monokai-theme", "word-count", "todo-list"].map(String::from).into();
    host.load(&temp.0, &disabled);
    assert_eq!(host.plugins.len(), 5, "無効でも一覧には出る");
    assert!(host.themes().is_empty());
    assert!(!host.wants_change_events());
    let effects = host.run_command("plugin.word-count.show", &context("a", "", 1, 1));
    assert!(notification(&effects).contains("not found"));
}

#[test]
fn extensions_open_plugins_folder_link_emits_only_the_folder_action() {
    use crate::commands::AppAction;
    use eframe::egui::{Event, Modifiers, PointerButton, Pos2, Rect, Shape, vec2};
    crate::i18n::set_language("en");
    let mut host = PluginHost::default();
    let ctx = egui::Context::default();
    let theme = Theme::dark();
    let mut actions = Vec::new();
    let mut link = None;
    let mut frame = |events| {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(270.0, 400.0))),
            focused: true,
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| actions.extend(host.extensions_ui(ui, &theme)));
        output.textures_delta.clear();
        for clipped in &output.shapes {
            if let Shape::Text(text) = &clipped.shape
                && text.galley.text() == "Open Plugins Folder"
            {
                link = Some(text.visual_bounding_rect().center());
            }
        }
        link
    };
    frame(Vec::new());
    let at = frame(Vec::new()).expect("Open Plugins Folder link");
    for pressed in [true, false] {
        frame(vec![
            Event::PointerMoved(at),
            Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE },
        ]);
    }
    assert!(matches!(actions.as_slice(), [AppAction::OpenPluginsFolder]));
}

#[test]
fn extensions_panel_renders() {
    if !crate::plugin::bundled_present(&["insert-datetime", "monokai-theme", "text-tools", "todo-list", "word-count"]) {
        return;
    }
    let (_temp, mut host) = sample_host();
    host.emit(PluginEvent::Open, &context("TODO あ", "", 1, 1));
    let ctx = egui::Context::default();
    let mut actions = Vec::new();
    for _ in 0..2 {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            actions.extend(host.extensions_ui(ui, &Theme::dark()));
        });
        output.textures_delta.clear();
    }
    assert!(actions.is_empty());
}

fn compile(source: &str) -> (Script, LogSink) {
    let sink = LogSink::default();
    let script = Script::compile("test", Vec::new(), source, &sink).unwrap_or_else(|e| panic!("{e}"));
    (script, sink)
}

// Functional assertions test the API, not how fast a shared CI runner executes it.
// Never let a watchdog timeout count as an expected API error.
fn run(source: &str) -> Result<Vec<PluginEffect>, String> {
    run_with_deadline(source, Duration::from_secs(5)).inspect_err(|error| {
        assert!(!is_deadline_error(error), "functional script timed out: {error}");
    })
}

fn is_deadline_error(error: &str) -> bool {
    error.contains(crate::tr!("Stopped because it exceeded the time limit").as_ref())
}

fn run_with_deadline(source: &str, limit: Duration) -> Result<Vec<PluginEffect>, String> {
    let (script, _) = compile(source);
    let mut call = CallState::new(&context("本文", "", 1, 1));
    script.call("f", &mut call, Dynamic::UNIT, limit).map(|()| call.finish())
}

#[test]
fn expired_script_deadline_is_reported() {
    let error = run_with_deadline("fn f() { for i in 0..100 { goto(1, 1); } }", Duration::ZERO).unwrap_err();
    assert!(is_deadline_error(&error), "{error}");
}

#[test]
fn infinite_loops_and_resource_bombs_are_stopped() {
    let bombs = [
        "fn f() { loop {} }",
        "fn f() { let n = 0; while true { n += 1; } }",
        "fn f() { loop { try { loop {} } catch {} } }",
        "fn f() { f() }",
        "fn f() { let s = \"あいうえお\"; loop { s += s; } }",
        "fn f() { let a = [1]; loop { a += a; } }",
        "fn f() { let s = \"a\"; s.pad(100000, 'a'); s.replace(\"a\", s); }",
        "fn f() { sleep(60); }",
        "fn f() { sleep(60.0); }",
        "fn f() { let s = \"x\"; s.pad(2000000000, 'x'); }",
    ];
    for source in bombs {
        let started = Instant::now();
        assert!(run_with_deadline(source, Duration::from_millis(200)).is_err(), "{source}");
        assert!(started.elapsed() < Duration::from_secs(5), "{source}: {:?}", started.elapsed());
    }
}

#[test]
fn dangerous_features_are_unavailable() {
    let source = "fn f() { eval(\"1\") }";
    let result = Script::compile("test", Vec::new(), source, &LogSink::default());
    assert!(result.is_err(), "{source}");
    // import は、プラグインのフォルダーの中の .rhai だけ(単体の実行環境にはフォルダーがない)。
    assert!(run("fn f() { import \"x\" as y; }").is_err());
    assert!(run("fn f() { open(\"C:/x\") }").is_err());
    assert!(run("fn f() { open_file(\"\") }").is_err());
    let error = run("fn f() {\n  nothing();\n}").unwrap_err();
    assert!(error.contains("line 2"), "{error}");
}

#[test]
fn script_api_reflects_edits_within_a_call() {
    let source = r#"
        fn f() {
            insert("日本");
            notify(`${get_text()} ${cursor_line()} ${cursor_col()} ${file_name()} ${language()}`);
            set_text("一\r\n二三");
            goto(2, 2);
            notify(selection() + get_text() + workspace_root() + file_path());
            goto(1, 1);
            replace_selection("零");
            print(get_text());
            debug("d");
            log("ログ");
        }
    "#;
    let (script, sink) = compile(source);
    let ctx = context("本文", "", 1, 1);
    let mut call = CallState::new(&ctx);
    script.call("f", &mut call, Dynamic::UNIT, Duration::from_secs(2)).unwrap();
    assert_eq!(
        call.finish(),
        [
            PluginEffect::Notify("日本本文 1 3 メモ.txt Plain Text".into()),
            PluginEffect::Notify(format!(
                "一\n二三{}{}",
                ctx.workspace_root.as_ref().unwrap().display(),
                ctx.file_path.as_ref().unwrap().display()
            )),
            PluginEffect::SetText("零一\n二三".into()),
            PluginEffect::GotoPosition { line: 1, col: 2 },
        ]
    );
    let log = sink.borrow();
    // 改行を含む文章は、1 行ずつ [id] を付けて残す(別のプラグインの行に見せかけられないように)。
    assert_eq!(log.len(), 4, "{log:?}");
    assert_eq!(log[0], "[test] 零一");
    assert_eq!(log[1], "[test] 二三");
}

#[test]
fn bad_plugins_do_not_break_others() {
    let temp = TempDir::new("plugin");
    let manifest = |id: &str| {
        format!("id='{id}'\nname='{id}'\n[[commands]]\nid='go'\ntitle='t'\nfunction='act'\nkeybinding='Ctrl+S'")
    };
    temp.write_plugin("a-good", &manifest("good"), "fn act() { notify(\"ok\") }");
    temp.write_plugin("b-syntax", &manifest("syntax"), "fn act( {");
    temp.write_plugin("c-missing", &manifest("missing"), "fn other() {}");
    temp.write_plugin("d-duplicate", &manifest("good"), "fn act() {}");
    temp.write_plugin("e-toml", "id = ", "");
    temp.write_plugin("f-escape", "id='f'\nname='f'\nmain='../a-good/main.rhai'", "");
    std::fs::create_dir(temp.0.join("g-empty")).unwrap();

    let mut host = PluginHost::default();
    host.load(&temp.0, &BTreeSet::new());
    assert_eq!(host.plugins.len(), 7);
    assert_eq!(host.plugins.iter().filter(|p| p.error.is_some()).count(), 6);
    assert_eq!(host.commands().len(), 1);
    assert_eq!(host.commands()[0].keybinding, "", "組み込みと重複するキーは外す");
    let effects = host.run_command("plugin.good.go", &EditorContext::default());
    assert_eq!(notification(&effects), "ok");
}

#[test]
fn failing_handlers_are_logged_and_on_change_is_disabled() {
    let temp = TempDir::new("plugin");
    temp.write_plugin(
        "bad",
        "id='bad'\nname='bad'",
        "fn on_change() { insert(\"x\"); throw \"失敗\"; }",
    );
    temp.write_plugin("good", "id='good'\nname='good'", "fn on_change() { insert(\"y\"); }");
    let mut host = PluginHost::default();
    host.load(&temp.0, &BTreeSet::new());
    let ctx = context("", "", 1, 1);
    for i in 1..=3 {
        let effects = host.emit(PluginEvent::Change, &ctx);
        // 失敗したプラグインの編集は捨て、ほかのプラグインの編集は残る。
        assert_eq!(effects[0], PluginEffect::SetText("y".into()));
        assert_eq!(effects.len(), if i == 3 { 3 } else { 2 });
    }
    assert_eq!(host.emit(PluginEvent::Change, &ctx).len(), 2);
    assert!(host.log_lines().iter().any(|l| l.contains("失敗")));
    assert!(host.plugins[0].runtime_error.is_some());
}

#[test]
fn on_save_cannot_save_again() {
    let temp = TempDir::new("plugin");
    temp.write_plugin("loop", "id='loop'\nname='l'", "fn on_save() { run_command(\"file.save\"); }");
    let mut host = PluginHost::default();
    host.load(&temp.0, &BTreeSet::new());
    assert!(host.emit(PluginEvent::Save, &context("", "", 1, 1)).is_empty());
    assert!(host.log_lines().iter().any(|l| l.contains("cannot be run from on_save")));
}

#[test]
fn stored_values_survive_reload_and_run_command_accepts_short_ids() {
    let temp = TempDir::new("plugin");
    temp.write_plugin(
        "counter",
        "id='counter'\nname='c'\n[[commands]]\nid='up'\ntitle='t'\nfunction='up'",
        r#"fn up() {
            let n = load_value("n");
            if n == () { n = 0; }
            store_value("n", n + 1);
            notify(`${n + 1}`);
            run_command("up");
        }"#,
    );
    let mut host = PluginHost::default();
    let ctx = EditorContext::default();
    for expected in ["1", "2"] {
        host.load(&temp.0, &BTreeSet::new());
        assert_eq!(
            host.run_command("plugin.counter.up", &ctx),
            [
                PluginEffect::Notify(expected.into()),
                PluginEffect::RunCommand("plugin.counter.up".into())
            ]
        );
    }
}

#[test]
fn template_works_and_is_never_overwritten() {
    let temp = TempDir::new("plugin");
    let script = create_template(&temp.0, " my-plugin ").unwrap();
    assert_eq!(script, temp.0.join("my-plugin").join("main.rhai"));
    assert!(create_template(&temp.0, "my-plugin").is_err());
    for bad in ["", "../x", "A B", "日本", "nul"] {
        assert!(create_template(&temp.0, bad).is_err(), "{bad}");
    }
    let mut host = PluginHost::default();
    host.load(&temp.0, &BTreeSet::new());
    assert_eq!(host.plugins[0].error, None);
    let effects = host.run_command("plugin.my-plugin.hello", &context("世界", "世界", 1, 3));
    assert!(effects.contains(&PluginEffect::ReplaceSelection("Hello, 世界!".into())), "{effects:?}");
    host.emit(PluginEvent::Save, &context("", "", 1, 1));
    assert!(host.log_lines().iter().any(|l| l.contains("Saved: メモ.txt")));
}

#[test]
fn install_validates_and_copies() {
    let source = TempDir::new("plugin");
    let plugins = TempDir::new("plugin");
    let dir = source.write_plugin("src", "id='tool'\nname='道具'", "fn on_save() {}");
    std::fs::create_dir_all(dir.join("data/.git")).unwrap();
    std::fs::write(dir.join("data/日本語.txt"), "x").unwrap();
    std::fs::write(dir.join("data/.git/config"), "x").unwrap();

    assert_eq!(install_from_folder(&plugins.0, &dir).unwrap(), "tool");
    assert!(plugins.0.join("tool/data/日本語.txt").is_file());
    assert!(!plugins.0.join("tool/data/.git").exists());
    assert!(install_from_folder(&plugins.0, &dir).is_err(), "上書きしない");
    assert!(install_from_folder(&plugins.0, &plugins.0.join("tool")).is_err());

    let invalid = source.write_plugin("invalid", "id='Bad Id'\nname='x'", "");
    assert!(install_from_folder(&plugins.0, &invalid).is_err());
    let huge = source.write_plugin("huge", "id='huge'\nname='x'", "");
    let file = std::fs::File::create(huge.join("big.bin")).unwrap();
    file.set_len(21 * 1024 * 1024).unwrap();
    assert!(install_from_folder(&plugins.0, &huge).is_err());
    assert_eq!(std::fs::read_dir(&plugins.0).unwrap().count(), 1, "失敗したコピーは残さない");
}

/// PLUGINS.md の ```lang ブロックを取り出す。
fn code_blocks(markdown: &str, lang: &str) -> Vec<String> {
    let fence = format!("```{lang}");
    let mut blocks = Vec::new();
    let mut current: Option<String> = None;
    // 一覧の中に字下げして書いたブロックも取り出す。
    let mut indent = 0;
    for line in markdown.lines() {
        match &mut current {
            Some(block) if line.trim() == "```" => {
                blocks.push(std::mem::take(block));
                current = None;
            }
            Some(block) => {
                let strip = indent.min(line.len());
                block.push_str(line.get(..strip).filter(|p| p.trim().is_empty()).map_or(line, |_| &line[strip..]));
                block.push('\n');
            }
            None if line.trim_start() == fence => {
                indent = line.len() - line.trim_start().len();
                current = Some(String::new());
            }
            None => {}
        }
    }
    blocks
}

#[test]
fn indented_doc_example_handles_short_blank_lines() {
    let markdown = "    ```rhai\n    let a = 1;\n\n  \n    a\n    ```";
    assert_eq!(code_blocks(markdown, "rhai"), ["let a = 1;\n\n\na\n"]);
}

#[test]
fn documented_examples_are_correct() {
    let guide = include_str!("../../../PLUGINS.md");
    let manifests = code_blocks(guide, "toml");
    let scripts = code_blocks(guide, "rhai");
    assert!(manifests.len() >= 7 && scripts.len() >= 8, "{} {}", manifests.len(), scripts.len());
    let find = |blocks: &[String], needle: &str| -> String {
        let found: Vec<_> = blocks.iter().filter(|b| b.contains(needle)).collect();
        assert_eq!(found.len(), 1, "{needle}");
        found[0].clone()
    };
    // 断片(設定だけの例など)は、最小の定義につないで読めることを確かめる。
    for source in &manifests {
        let whole = if source.starts_with("id = ") {
            source.clone()
        } else {
            format!("id = \"x\"\nname = \"x\"\n{source}\n[[commands]]\nid = \"hello\"\ntitle = \"hello\"\n")
        };
        let manifest = Manifest::parse(&whole).unwrap_or_else(|e| panic!("{e}\n{source}"));
        for theme in &manifest.themes {
            theme.build().unwrap();
        }
    }
    for source in &scripts {
        compile(source);
    }

    // 「最初の例」と「TODO 検索」は実際に読み込んで動かす。
    let temp = TempDir::new("plugin");
    temp.write_plugin("hello", &find(&manifests, "id = \"hello\""), &find(&scripts, "fn greet"));
    temp.write_plugin("todo-find", &find(&manifests, "id = \"todo-find\""), &find(&scripts, "fn scan"));
    let mut host = PluginHost::default();
    host.load(&temp.0, &BTreeSet::new());
    assert!(host.log_lines().is_empty(), "{:?}", host.log_lines());
    let effects = host.run_command("plugin.hello.greet", &context("世界", "世界", 1, 3));
    assert_eq!(inserted(&effects), "こんにちは、世界さん");
    // 権限のあるプラグインは、承認されるまで動かない。
    assert_eq!(host.awaiting().len(), 1);
    assert_eq!(
        host.run_command("plugin.todo-find.scan", &context("", "", 1, 1)),
        [PluginEffect::RequestPermission("todo-find".into())]
    );
    // 関数の外の const が関数から読める例と、ダイアログの例は、実行して確かめる。
    let (script, _) = compile(&find(&scripts, "const NAMES"));
    let mut call = CallState::new(&context("a\nb", "", 1, 1));
    script.call("act", &mut call, Dynamic::UNIT, Duration::from_secs(2)).unwrap();
    assert_eq!(notification(&call.finish()), "5 件 2 個");
    let (script, _) = compile(&find(&scripts, "fn picked"));
    let mut call = CallState::new(&context("a", "", 1, 1));
    script.call("act", &mut call, Dynamic::UNIT, Duration::from_secs(2)).unwrap();
}

#[test]
fn scripts_cannot_build_values_that_crash_the_editor() {
    let curry = "fn f() { let g = Fn(\"f\"); curry(g, 1); }";
    assert!(Script::compile("test", Vec::new(), curry, &LogSink::default()).is_err());
    let deep = "let a = []; for i in 0..100 { a = [a]; }";
    for source in [
        format!("fn f() {{ {deep} store_value(\"a\", a); }}"),
        format!("fn f() {{ {deep} set_panel([#{{ type: \"button\", command: \"c\", arg: a }}]); }}"),
        "fn f() { store_value(\"a\", [|| 1]); }".to_owned(),
    ] {
        let sink = LogSink::default();
        let script = Script::compile("test", vec!["c".into()], &source, &sink).unwrap();
        let mut call = CallState::new(&context("", "", 1, 1));
        let result = script.call("f", &mut call, Dynamic::UNIT, Duration::from_secs(5));
        assert!(result.is_err(), "{source}");
    }
    // 変数を取り込むクロージャを重ねると、破棄するときにスタックがあふれた。取り込み自体をできなくしてある。
    let chain = "fn f() { let f = 0; loop { let g = f; f = || g; } }";
    assert!(run_with_deadline(chain, Duration::from_millis(200)).is_err());
    // 取り込まないクロージャは使える。
    assert!(run("fn f() { [1, 2].map(|x| x + 1).filter(|x| x > 2); }").is_ok());
}

#[test]
fn memory_use_is_bounded() {
    // 変数の数には上限がないので、合計の確保量で止める。
    let mut source = "fn f() { let s = \"x\"; for i in 0..24 { s += s; }\n".to_owned();
    for i in 0..48 {
        source += &format!("let a{i} = s + \"a\";\n");
    }
    source += "}";
    let (script, _) = compile(&source);
    let mut call = CallState::new(&context("", "", 1, 1));
    let error = script.call("f", &mut call, Dynamic::UNIT, Duration::from_secs(30)).unwrap_err();
    assert!(error.contains("memory"), "{error}");

    let big = "let s = \"x\"; for i in 0..23 { s += s; }";
    for body in [
        "for i in 0..10 { store_value(`${i}`, s); }",
        "s.replace('x', s);",
        "for i in 0..6 { insert(s); }",
    ] {
        assert!(run_with_deadline(&format!("fn f() {{ {big} {body} }}"), Duration::from_millis(200)).is_err(), "{body}");
    }
}

#[test]
fn effects_are_bounded() {
    // 続けての移動は 1 つにまとめる。
    let effects = run("fn f() { for i in 0..1000 { goto(1, 1); } }").unwrap();
    assert_eq!(effects, [PluginEffect::GotoPosition { line: 1, col: 1 }]);
    assert!(run("fn f() { for i in 0..1000 { goto(1, 1); insert(\"a\"); } }").is_err());
    assert!(run("fn f() { for i in 0..20 { set_text(\"a\"); run_command(\"file.save\"); } }").is_err());
    // コマンドがコマンドを呼んで掛け算で増えないようにする。
    for id in ["plugin.a.b", "file.new"] {
        let source = format!("fn f() {{ for i in 0..3 {{ run_command(\"{id}\"); }} }}");
        assert!(run(&source).is_err(), "{id}");
    }
    // 長すぎる ID は通知に出さない。
    assert!(run("fn f() { let s = \"x\"; s.pad(1000, 'x'); run_command(s); }").is_err());
    let lines = run("fn f() { let s = \"\"; s.pad(400, '\\n'); notify(s); }").unwrap();
    assert!(notification(&lines).lines().count() <= 10);
}

#[test]
fn each_plugin_has_its_own_effect_allowance() {
    let temp = TempDir::new("plugin");
    temp.write_plugin("a", "id='a'\nname='a'", "fn on_open() { for i in 0..200 { notify(\"a\"); } }");
    temp.write_plugin("b", "id='b'\nname='b'", "fn on_open() { notify(\"b\"); }");
    let mut host = PluginHost::default();
    host.load(&temp.0, &BTreeSet::new());
    let effects = host.emit(PluginEvent::Open, &context("", "", 1, 1));
    assert_eq!(effects.len(), 201, "{:?}", host.log_lines());
}

#[test]
fn open_file_uses_real_names_and_rejects_remote_paths() {
    let temp = TempDir::new("plugin");
    let note = temp.file("workspace/Note.txt", "x");
    let root = temp.0.join("workspace");
    #[cfg(unix)]
    let root = {
        // Also exercise a symlinked workspace when the system temp directory is not an alias.
        let alias = temp.0.join("workspace-alias");
        std::os::unix::fs::symlink(&root, &alias).unwrap();
        alias
    };
    let ctx = EditorContext { workspace_root: Some(root.clone()), ..Default::default() };
    let open = |path: &str| {
        let (script, _) = compile(&format!("fn f() {{ open_file(`{path}`); }}"));
        let mut call = CallState::new(&ctx);
        script.call("f", &mut call, Dynamic::UNIT, Duration::from_secs(2)).map(|()| call.finish())
    };
    let assert_open = |spelling: &str, stored: &Path| {
        let effects = open(spelling).unwrap();
        let [PluginEffect::OpenFile(actual)] = effects.as_slice() else {
            panic!("expected one OpenFile for {spelling}: {effects:?}");
        };
        // Reuse the displayed workspace root, but the real file's name.
        assert_eq!(actual, &root.join(stored.file_name().unwrap()), "{spelling}");
        assert_eq!(actual.canonicalize().unwrap(), stored.canonicalize().unwrap(), "{spelling}");
    };
    let existing = [
        "Note.txt", "./Note.txt",
        #[cfg(windows)]
        "note.txt",
        #[cfg(windows)]
        r".\Note.Txt",
    ];
    for spelling in existing {
        assert_open(spelling, &note);
    }
    #[cfg(unix)]
    {
        if root.join("note.txt").try_exists().unwrap() {
            assert_open("note.txt", &note);
        } else {
            assert_ne!(open("note.txt").unwrap_or_default(), [PluginEffect::OpenFile(root.join("Note.txt"))]);
            let other = temp.file("workspace/note.txt", "different file");
            assert_open("note.txt", &other);
            assert_open("Note.txt", &note);
        }
        assert!(open("/dev/null").is_err());
    }
    #[cfg(windows)]
    for remote in [
        "//server/share/a",
        r"\\server\share\a",
        r"\\?\UNC\server\share\a",
        r"\\.\pipe\a",
    ] {
        assert!(open(remote).is_err(), "{remote}");
    }
}

#[test]
fn keybindings_cannot_take_editing_keys() {
    let used = super::manifest::reserved_keybindings();
    for key in ["Ctrl+Left", "Ctrl+Shift+End", "Ctrl+Backspace", "Ctrl+Enter", "Ctrl+Shift+V", "Alt+F4"] {
        assert!(used.contains(&crate::commands::parse_shortcut(key).unwrap()), "{key}");
    }
}

// ---- 自由なプラグイン: Rhai から使うホスト API ---------------------------------------------

/// 承認済みのプラグイン 1 つを読み込んだホスト。
struct Rig {
    /// プラグインのフォルダー。
    temp: TempDir,
    /// 開いているフォルダー(workspace)と設定フォルダー(data)。
    aux: TempDir,
    host: PluginHost,
    ctx: EditorContext,
}

const RIG_ACT: &str = "[[commands]]\nid='act'\ntitle='act'\n";

impl Rig {
    /// `permissions` は plugin.toml にそのまま書く(承認もする)。
    fn new(permissions: &[&str], script: &str) -> Self {
        let temp = TempDir::new("plugin");
        let list = permissions.iter().map(|p| format!("'{p}'")).collect::<Vec<_>>().join(",");
        let dir = temp.write_plugin("p", &format!("id='p'\nname='p'\npermissions=[{list}]\n{RIG_ACT}"), script);
        let _ = dir;
        let aux = TempDir::new("plugin");
        std::fs::create_dir_all(aux.0.join("workspace/sub")).unwrap();
        std::fs::create_dir_all(aux.0.join("data")).unwrap();
        let mut host = PluginHost::default();
        host.set_data_dir(&aux.0.join("data"));
        host.load(&temp.0, &BTreeSet::new());
        let ctx = EditorContext {
            workspace_root: Some(aux.0.join("workspace")),
            file_path: Some(aux.0.join("workspace/open.txt")),
            text: "本文".into(),
            line: 1,
            col: 1,
            ..Default::default()
        };
        let mut rig = Self { temp, aux, host, ctx };
        if !permissions.is_empty() {
            rig.host.request_review("p");
            let shown = rig.host.pending_review().expect("承認の画面が出る");
            rig.host.approve(&shown, &rig.ctx);
        }
        assert!(rig.host.log_lines().is_empty(), "{:?}", rig.host.log_lines());
        rig
    }

    fn workspace(&self) -> PathBuf {
        self.aux.0.join("workspace")
    }

    /// コマンド `act` を実行して、非同期の結果も含めてすべて処理する。
    fn act(&mut self) -> Vec<PluginEffect> {
        let mut effects = self.host.run_command("plugin.p.act", &self.ctx.clone());
        effects.extend(self.pump());
        effects
    }

    /// 実行中の処理がなくなるまで、結果を届ける。
    fn pump(&mut self) -> Vec<PluginEffect> {
        let end = Instant::now() + Duration::from_secs(20);
        let mut effects = Vec::new();
        loop {
            while let Some(delivery) = self.host.next_delivery() {
                effects.extend(self.host.deliver(delivery, &self.ctx.clone()));
            }
            if self.host.services.borrow().tasks.running() == 0 || Instant::now() > end {
                return effects;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn notes(effects: &[PluginEffect]) -> Vec<String> {
        effects
            .iter()
            .filter_map(|e| match e {
                PluginEffect::Notify(m) => Some(m.clone()),
                _ => None,
            })
            .collect()
    }
}

#[test]
fn scripts_can_import_modules_from_their_own_folder_only() {
    let script = r#"
        fn act() {
            import "lib/util" as u;
            notify(u::shout("hi") + u::LIMIT);
            import "lib/util" as again;
            notify(again::shout("x"));
        }
        fn escape() { import "../outside" as o; o::f(); }
        fn absolute() { import "C:/Windows/x" as o; }
        fn missing() { import "nothing" as o; }
    "#;
    let mut rig = Rig::new(&[], script);
    let dir = rig.temp.0.join("p");
    std::fs::create_dir_all(dir.join("lib")).unwrap();
    std::fs::write(dir.join("lib/util.rhai"), "fn shout(s) { notify(\"module\"); s.to_upper() + \"!\" }\nexport const LIMIT = 5;").unwrap();
    std::fs::write(rig.temp.0.join("outside.rhai"), "fn f() { notify(\"escaped\") }").unwrap();
    rig.host.load(&rig.temp.0, &BTreeSet::new());
    // モジュールの中から、標準の関数とホストの関数が使える。1 回だけ実行され、2 回目は共有される。
    assert_eq!(Rig::notes(&rig.act()), ["module", "HI!5", "module", "X!"]);
    for function in ["escape", "absolute", "missing"] {
        std::fs::write(
            dir.join("plugin.toml"),
            format!("id='p'\nname='p'\n[[commands]]\nid='act'\ntitle='a'\nfunction='{function}'\n"),
        )
        .unwrap();
        rig.host.load(&rig.temp.0, &BTreeSet::new());
        let notes = Rig::notes(&rig.act());
        assert!(notes.len() == 1 && !notes[0].contains("escaped"), "{function}: {notes:?}");
    }
}

#[test]
fn nested_plugin_imports_are_bounded_without_stopping_the_host() {
    let script = r#"
        fn act() { import "m0" as first; notify("unexpected"); }
        fn normal() { import "outer" as first; notify(first::value()); }
    "#;
    let mut rig = Rig::new(&[], script);
    let dir = rig.temp.0.join("p");
    // A tiny finite chain exercises the resolver limit, not a stack overflow.
    for i in 0..9 {
        let source = if i == 8 { "export const VALUE = 42;".to_owned() } else {
            format!("import \"m{}\" as next; export const VALUE = 42;", i + 1)
        };
        std::fs::write(dir.join(format!("m{i}.rhai")), source).unwrap();
    }
    std::fs::write(dir.join("outer.rhai"), "import \"inner\" as inner; fn value() { inner::value() }").unwrap();
    std::fs::write(dir.join("inner.rhai"), "fn value() { \"alive\" }").unwrap();
    rig.host.load(&rig.temp.0, &BTreeSet::new());
    let notes = Rig::notes(&rig.act());
    assert!(!notes.is_empty() && !notes.iter().any(|n| n == "unexpected"), "{notes:?}");
    std::fs::write(dir.join("plugin.toml"),
        "id='p'\nname='p'\n[[commands]]\nid='act'\ntitle='a'\nfunction='normal'\n").unwrap();
    rig.host.load(&rig.temp.0, &BTreeSet::new());
    assert_eq!(Rig::notes(&rig.act()), ["alive"]);
}
#[test]
fn modules_cannot_loop_or_escape_through_links() {
    let script = "fn act() { import \"a\" as a; notify(\"loaded\"); }";
    let mut rig = Rig::new(&[], script);
    let dir = rig.temp.0.join("p");
    std::fs::write(dir.join("a.rhai"), "import \"b\" as b;\nfn f() {}").unwrap();
    std::fs::write(dir.join("b.rhai"), "import \"a\" as a;\nfn g() {}").unwrap();
    rig.host.load(&rig.temp.0, &BTreeSet::new());
    let notes = Rig::notes(&rig.act());
    assert!(notes.len() == 1 && notes[0].contains("imports itself"), "{notes:?}");
    // 文法エラーのモジュールは、失敗として知らせる。
    std::fs::write(dir.join("a.rhai"), "fn f( {").unwrap();
    rig.host.load(&rig.temp.0, &BTreeSet::new());
    assert!(Rig::notes(&rig.act())[0].contains("Syntax"));
    // 外を指すジャンクション。
    #[cfg(windows)]
    {
        std::fs::write(rig.workspace().join("leak.rhai"), "fn f() {}").unwrap();
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(dir.join("link"))
            .arg(rig.workspace())
            .output()
            .unwrap();
        if made.status.success() {
            std::fs::write(
                dir.join("main.rhai"),
                "fn act() { import \"link/leak\" as l; notify(\"loaded\"); }",
            )
            .unwrap();
            rig.host.load(&rig.temp.0, &BTreeSet::new());
            let notes = Rig::notes(&rig.act());
            assert!(notes.len() == 1 && notes[0].contains("outside"), "{notes:?}");
            let _ = std::process::Command::new("cmd").args(["/C", "rmdir"]).arg(dir.join("link")).output();
        }
    }
}

#[test]
fn powerful_functions_fail_without_approval_and_leave_no_trace() {
    let mut rig = Rig::new(&[], "fn act() { workspace_write(\"x.txt\", \"x\"); }");
    let notes = Rig::notes(&rig.act());
    assert!(notes[0].contains("workspace.write"), "{notes:?}");
    assert!(!rig.workspace().join("x.txt").exists());
    for call in [
        "workspace_read(\"a\")",
        "fs_read(\"C:\\\\Windows\\\\win.ini\")",
        "process_exec([\"cmd\"], \"done\")",
        "http_get(\"http://127.0.0.1:1/\", \"done\")",
        "clipboard_text()",
        "set_clipboard(\"x\")",
    ] {
        let mut rig = Rig::new(&[], &format!("fn act() {{ {call}; }} fn done(r) {{}}"));
        assert!(Rig::notes(&rig.act())[0].contains("permission"), "{call}");
    }
}

#[test]
fn workspace_functions_read_write_search_and_list_with_callbacks() {
    let script = r#"
        fn act() {
            workspace_write("日本語/メモ.txt", "TODO: 直す\nabc");
            notify("read:" + workspace_read("日本語/メモ.txt").len());
            let st = workspace_stat("日本語/メモ.txt");
            notify(`stat:${st.exists}:${st.isFile}`);
            workspace_list("日本語", "listed");
            workspace_find("**/*.txt", "found");
            workspace_search("todo", #{ include: "**/*.txt" }, "searched");
            workspace_search("abc", "searched");
            notify("after-call");
        }
        // 4 つの結果がそろってから消す(同時に動くので、先に消すと見つからない)。
        fn step() {
            let n = load_value("n"); if n == () { n = 0; }
            store_value("n", n + 1);
            if n == 3 { workspace_delete("日本語/メモ.txt", true, "deleted"); }
        }
        fn listed(r) { notify(`list:${r.ok}:${r.value[0].name}`); step(); }
        fn found(r) { notify(`find:${r.value}`); step(); }
        fn searched(r) { notify(`search:${r.value.len}:${r.value[0].line}`); step(); }
        fn deleted(r) { notify(`deleted:${r.ok}:${r.done}`); }
    "#;
    let mut rig = Rig::new(&["workspace.read", "workspace.write"], script);
    let notes = Rig::notes(&rig.act());
    // 同期の部分は先に、非同期の結果はあとで届く(順番は処理の速さによる)。
    assert_eq!(notes[..3], ["read:12", "stat:true:true", "after-call"]);
    for expected in ["list:true:メモ.txt", "find:[\"日本語/メモ.txt\"]", "search:1:1", "deleted:true:true"] {
        assert!(notes.iter().any(|n| n == expected), "{expected}: {notes:?}");
    }
    assert_eq!(notes.iter().filter(|n| n.starts_with("search:")).count(), 2);
    assert!(!rig.workspace().join("日本語/メモ.txt").exists());
    // 書き込みのあとは、画面の読み直しを頼む。
    assert!(rig.host.take_disk_changes() > 0);
}

#[test]
fn workspace_functions_refuse_paths_outside_and_protected_places() {
    let script = r#"
        fn act() {
            for path in ["../x.txt", "C:/Windows/win.ini", "sub/../../x.txt"] {
                try { workspace_write(path, "x"); notify("written " + path); } catch (e) { notify("refused"); }
            }
        }
    "#;
    let native = script.replace("C:/Windows/win.ini", "/outside-rustcode-test/not-in-workspace.txt");
    let mut rig = Rig::new(&["workspace.read", "workspace.write", "fs"], if cfg!(windows) { script } else { &native });
    assert_eq!(Rig::notes(&rig.act()), ["refused", "refused", "refused"]);
    assert!(!rig.aux.0.join("x.txt").exists());
    // fs でも、設定フォルダーとほかのプラグインには書けない。
    let source = format!(
        "fn act() {{ for path in [\"{d}\", \"{o}\"] {{ try {{ fs_write(path, \"x\"); notify(\"written\"); }} catch (e) {{ notify(\"refused\"); }} }} }}",
        d = rig.aux.0.join("data/plugin-permissions.json").to_string_lossy().replace('\\', "/"),
        o = rig.temp.0.join("other/main.rhai").to_string_lossy().replace('\\', "/"),
    );
    std::fs::create_dir_all(rig.temp.0.join("other")).unwrap();
    std::fs::write(rig.temp.0.join("other/plugin.toml"), "id='other'\nname='o'").unwrap();
    std::fs::write(rig.temp.0.join("p/main.rhai"), source).unwrap();
    rig.host.load(&rig.temp.0, &BTreeSet::new());
    assert_eq!(Rig::notes(&rig.act()), ["refused", "refused"]);
    assert!(!rig.temp.0.join("other/main.rhai").exists());
}

#[cfg(windows)]
#[test]
fn scripts_run_programs_without_blocking_and_get_their_output() {
    let script = r#"
        fn act() {
            let t = process_exec(["cmd", "/D", "/C", "type output.txt&exit 2"], "done");
            notify("started");
            let s = process_spawn(["findstr", "^"], "chunk");
            process_write(s, "a\r\nb\r\n");
            process_close(s);
        }
        fn done(r) { notify(`done:${r.value.code}:${trim_end(r.value.stdout)}`); }
        fn chunk(r) { if r.value.type == "exit" { notify(`exit:${r.value.code}:${r.done}`); } else { notify(`out:${r.value.data.len}`); } }
    "#;
    let mut rig = Rig::new(&["process"], script);
    rig.ctx.workspace_trusted = true;
    std::fs::write(rig.workspace().join("output.txt"), "出力\r\n").unwrap();
    let began = Instant::now();
    let notes = Rig::notes(&rig.act());
    assert_eq!(notes[0], "started");
    let detail = format!("{notes:?} 経過 {:?} {:?}", began.elapsed(), rig.host.log_lines());
    assert!(notes.contains(&"done:2:出力".to_owned()), "{detail}");
    assert!(notes.contains(&"exit:0:true".to_owned()), "{notes:?}");
    assert!(notes.iter().any(|n| n.starts_with("out:")), "{notes:?}");
    assert_eq!(rig.host.services.borrow().tasks.running(), 0);
}

#[test]
fn scripts_make_http_requests_to_a_local_server() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        use std::io::{Read, Write};
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            // 見出しと本文が別々に届いても、全部読んでから答える。
            let mut data = Vec::new();
            let mut buffer = [0; 4096];
            let request = loop {
                let n = stream.read(&mut buffer).unwrap();
                data.extend_from_slice(&buffer[..n]);
                let text = String::from_utf8_lossy(&data).into_owned();
                let Some(head) = text.find("\r\n\r\n") else { continue };
                let length = text[..head]
                    .lines()
                    .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0)))
                    .unwrap_or(0);
                if n == 0 || data.len() >= head + 4 + length {
                    break text;
                }
            };
            let body = if request.starts_with("POST") { "posted" } else { "got" };
            let reply = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            stream.write_all(reply.as_bytes()).unwrap();
        }
    });
    let script = format!(
        r#"
        fn act() {{
            http_get("http://127.0.0.1:{port}/", "got");
            http_request(#{{ url: "http://127.0.0.1:{port}/", method: "POST", body: "b", timeout_ms: 5000 }}, "got");
        }}
        fn got(r) {{ if r.ok {{ notify(`${{r.value.status}}:${{r.value.body}}`); }} else {{ notify(r.error); }} }}
        "#
    );
    let mut rig = Rig::new(&["network"], &script);
    let mut notes = Rig::notes(&rig.act());
    notes.sort();
    assert_eq!(notes, ["200:got", "200:posted"]);
    server.join().unwrap();
}

#[test]
fn timers_and_cancel_work_from_scripts() {
    let script = r#"
        fn act() {
            after(ONCE_DELAY, "once");
            let t = every(100, "tick");
            store_value("t", t);
        }
        fn once(r) { notify(`once:${r.value}:${r.done}:${r.ok}`); }
        fn tick(r) {
            notify(`tick:${r.value}:${r.done}:${r.ok}`);
            if r.value >= 2 { notify(`cancel:${cancel_task(load_value("t"))}`); }
        }
    "#;
    // Independent timer workers may deliver in either order. Exercise both
    // relative delays without requiring their callbacks to arrive in that order.
    for delay in [30, 300] {
        let mut rig = Rig::new(&[], &script.replace("ONCE_DELAY", &delay.to_string()));
        let notes = Rig::notes(&rig.act());
        eprintln!("timer callback order ({delay}ms): {notes:?}");
        assert_eq!(notes.iter().filter(|n| n.as_str() == "once:1:true:true").count(), 1, "{notes:?}");
        let ticks = notes.iter().filter(|n| n.as_str() != "once:1:true:true").map(String::as_str).collect::<Vec<_>>();
        assert_eq!(ticks, ["tick:1:false:true", "tick:2:false:true", "cancel:true"]);
        assert_eq!(rig.host.services.borrow().tasks.running(), 0);
        std::thread::sleep(Duration::from_millis(300));
        assert!(rig.host.next_delivery().is_none(), "timer callback after completion or cancellation");
    }
}

#[test]
fn a_missing_callback_is_reported_before_anything_starts() {
    let mut rig = Rig::new(&["network"], "fn act() { http_get(\"http://127.0.0.1:1/\", \"nope\"); }");
    let notes = Rig::notes(&rig.act());
    assert!(notes[0].contains("nope"), "{notes:?}");
    assert_eq!(rig.host.services.borrow().tasks.running(), 0);
}

#[test]
fn stopping_or_reloading_a_plugin_cancels_its_tasks() {
    let script = "fn act() { every(100, \"tick\"); after(60000, \"tick\"); } fn tick(r) { notify(\"late\"); }";
    let mut rig = Rig::new(&[], script);
    rig.host.run_command("plugin.p.act", &rig.ctx.clone());
    assert_eq!(rig.host.services.borrow().tasks.running(), 2);
    rig.host.load(&rig.temp.0, &BTreeSet::new());
    assert_eq!(rig.host.services.borrow().tasks.running(), 0);
    std::thread::sleep(Duration::from_millis(300));
    assert!(rig.host.next_delivery().is_none());
    rig.host.run_command("plugin.p.act", &rig.ctx.clone());
    rig.host.shutdown();
    assert_eq!(rig.host.services.borrow().tasks.running(), 0);
}

#[test]
fn storage_settings_clipboard_and_editor_state_are_available() {
    let manifest_script = r#"
        fn act() {
            storage_set("n", #{ list: [1, 2], name: "名前" });
            let v = storage_get("n");
            notify(`${v.list.len}:${v.name}:${storage_keys()}`);
            set_clipboard("コピーした");
            notify(clipboard_text());
            let e = editor_state();
            notify(`${e.name}:${e.line}:${e.col}:${e.text}`);
            notify(`level=${get_setting("level")}`);
        }
        fn remove() { storage_remove("n"); }
    "#;
    let temp = TempDir::new("plugin");
    temp.write_plugin(
        "p",
        &format!(
            "id='p'\nname='p'\npermissions=['clipboard']\n{RIG_ACT}\n[[settings]]\nkey='level'\ntype='number'\ntitle='t'\ndefault=3\n[[commands]]\nid='remove'\ntitle='Remove'\nfunction='remove'\n"
        ),
        manifest_script,
    );
    let aux = TempDir::new("plugin");
    std::fs::create_dir_all(aux.0.join("data")).unwrap();
    let mut host = PluginHost::default();
    host.set_data_dir(&aux.0.join("data"));
    host.load(&temp.0, &BTreeSet::new());
    host.request_review("p");
    let ctx = context("本文", "", 1, 1);
    let shown = host.pending_review().unwrap();
    host.approve(&shown, &ctx);
    let effects = host.run_command("plugin.p.act", &ctx);
    let notes: Vec<_> = effects
        .iter()
        .filter_map(|e| if let PluginEffect::Notify(m) = e { Some(m.as_str()) } else { None })
        .collect();
    assert_eq!(notes, ["2:名前:[\"n\"]", "コピーした", "メモ.txt:1:1:本文", "level=3"]);
    assert!(effects.contains(&PluginEffect::CopyText("コピーした".into())));
    let file = aux.0.join("data/plugin-storage/p.json");
    assert!(file.is_file());
    let allowed_at = host.services.borrow().storage_next["p"];
    std::thread::sleep(allowed_at.saturating_duration_since(Instant::now()));
    let removed = host.run_command("plugin.p.remove", &ctx);
    assert!(removed.is_empty(), "{removed:?}");
    let saved = std::fs::read_to_string(file).unwrap();
    assert!(serde_json::from_str::<Value>(&saved).unwrap().get("n").is_none());
}

#[test]
fn ui_functions_queue_dialogs_decorations_and_statuses() {
    let script = r##"
        fn act() {
            quick_pick(#{ title: "選ぶ", items: ["a", #{ label: "b", value: 2 }], multiple: true }, "picked");
            input_box("名前は?", "既定", "typed");
            confirm("消しますか?", ["はい", "いいえ"], "answered");
            set_status("sb", "状態");
            set_status(#{ id: "cmd", text: "押す", tooltip: "説明", command: "act" });
            set_decorations([#{ line: 1, col: 1, end_col: 2, kind: "underline", color: "warning" }]);
            set_diagnostics([#{ line: 1, message: "問題", severity: "warning" }]);
            set_completions("md", [#{ label: "見出し", insert: "# " }, "plain"]);
            show_view("main");
            set_view("main", [#{ type: "label", text: "本文" }]);
        }
        fn picked(r) { notify(`picked:${r.value}`); }
        fn typed(r) { notify(`typed:${r.value}`); }
        fn answered(r) { notify(`answered:${r.value}`); }
    "##;
    let temp = TempDir::new("plugin");
    temp.write_plugin(
        "p",
        &format!("id='p'\nname='p'\n{RIG_ACT}\n[[contributes.views]]\nid='main'\ntitle='画面'\n"),
        script,
    );
    let mut host = PluginHost::default();
    host.load(&temp.0, &BTreeSet::new());
    let ctx = context("本文", "", 1, 1);
    let effects = host.run_command("plugin.p.act", &ctx);
    assert!(effects.iter().any(|e| matches!(e, PluginEffect::ShowView(_))), "{effects:?}");
    assert_eq!(host.status_entries().len(), 2);
    assert!(host.log_lines().is_empty(), "{:?}", host.log_lines());
    // ダイアログは順に出て、答えがコールバックに届く。
    let mut answers = Vec::new();
    for answer in [json!([2]), json!("入力"), json!("はい")] {
        assert!(host.front_dialog().is_some());
        host.answer_dialog(answer);
        while let Some(delivery) = host.next_delivery() {
            answers.extend(host.deliver(delivery, &ctx));
        }
    }
    let notes: Vec<_> = answers
        .iter()
        .filter_map(|e| if let PluginEffect::Notify(m) = e { Some(m.as_str()) } else { None })
        .collect();
    assert_eq!(notes, ["picked:[2]", "typed:入力", "answered:はい"]);
    assert!(host.front_dialog().is_none());
    assert_eq!(host.editor_contributions().completions.len(), 1);
}

#[test]
fn text_helpers_json_regex_and_paths() {
    let source = r##"
        fn f() {
            let v = json_parse("{\"a\":[1,2,{\"b\":\"日本\"}],\"c\":null}");
            notify(`${v.a.len}:${v.a[2].b}:${v.c}`);
            notify(json_stringify(#{ x: [1, "二"], y: true }));
            notify(json_pretty([1]).len.to_string());
            notify(regex_find_all("a1 b22 c333", "\\d+").join(","));
            notify(regex_replace("2026-01-02", "(\\d+)-(\\d+)-(\\d+)", "${3}/${2}/${1}"));
            notify(`${regex_is_match("abc", "^a.c$")}:${regex_captures("k=v", "(\\w)=(\\w)")}:${regex_captures("x", "y")}`);
            notify(regex_split("a, b,c", ",\\s*").join("|"));
            notify(path_join("C:\\a", "b.txt") + ":" + path_name("C:\\a\\b.txt") + ":" + path_ext("x/y.tar.gz") + ":" + path_stem("b.txt") + ":" + path_dir("C:\\a\\b.txt"));
            notify(lines("a\nb\r\nc").len.to_string());
        }
    "##;
    let native = source.replace(r"C:\\a\\b.txt", "/a/b.txt").replace(r"C:\\a", "/a");
    let effects = run(if cfg!(windows) { source } else { &native }).unwrap();
    let notes: Vec<_> = effects.iter().map(|e| if let PluginEffect::Notify(m) = e { m.clone() } else { String::new() }).collect();
    assert_eq!(
        notes,
        [
            "3:日本:",
            "{\"x\":[1,\"二\"],\"y\":true}",
            "7",
            "1,22,333",
            "02/01/2026",
            "true:[\"k=v\", \"k\", \"v\"]:",
            "a|b|c",
            if cfg!(windows) { "C:\\a\\b.txt:b.txt:gz:b:C:\\a" } else { "/a/b.txt:b.txt:gz:b:/a" },
            "3",
        ]
    );
    let nested = format!("json_parse(\"{}{}\")", "[".repeat(40), "]".repeat(40));
    for (bad, expected) in [
        ("json_parse(\"{\")", "Invalid JSON:"),
        ("regex_is_match(\"a\", \"(\")", "Invalid regular expression:"),
        ("regex_is_match(\"a\", \"a{1000}{1000}{1000}\")", "Invalid regular expression:"),
        (nested.as_str(), "JSON can be nested up to 32 levels"),
    ] {
        let error = run(&format!("fn f() {{ {bad}; }}")).unwrap_err();
        assert!(error.contains(expected), "{bad}: {error}");
    }
    // 巨大な置換結果は作らない。
    assert!(run_with_deadline(
        "fn f() { let s = \"x\"; s.pad(1000000, 'x'); s = regex_replace(s, \"x\", \"yyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyy\"); regex_replace(s, \"y\", s); }",
        Duration::from_millis(200),
    ).is_err());
}


#[test]
fn new_document_opens_a_tab_with_text_and_counts_against_the_switching_limit() {
    let effects = run("fn f() { new_document(\"結果\\n\", \"json\"); }").unwrap();
    assert_eq!(effects, [PluginEffect::NewDocument { text: "結果\n".into(), language: Some("json".into()) }]);
    let effects = run("fn f() { new_document(\"a\"); }").unwrap();
    assert_eq!(effects, [PluginEffect::NewDocument { text: "a".into(), language: None }]);
    // file.new と合わせて 2 回まで。開いたあとは、元のタブの本文を編集できない。
    assert!(run("fn f() { new_document(\"a\"); new_document(\"b\"); new_document(\"c\"); }").is_err());
    assert!(run("fn f() { new_document(\"a\"); run_command(\"file.new\"); run_command(\"file.new\"); }").is_err());
    assert!(run("fn f() { new_document(\"a\"); set_text(\"x\"); }").is_err());
    let big = "fn f() { new_document(repeat_str(\"x\", 9000000)); }";
    assert!(run(big).unwrap_err().contains("8 MB"));
}

// ---- 文書と実装が食い違わないことの確認 ----------------------------------------------

/// Rhai に登録されている関数の名前(ソースの文字列から集める)。
fn registered_functions() -> BTreeSet<String> {
    let sources = [
        include_str!("runtime/rhai/bindings.rs"),
        include_str!("runtime/rhai/io.rs"),
        include_str!("runtime/rhai/text.rs"),
        include_str!("runtime/rhai/mod.rs"),
    ]
    .concat();
    let direct = regex::Regex::new(r#"(?:bind!\(engine, shared, |register_fn\()"([a-z_0-9]+)""#).unwrap();
    let mut names: BTreeSet<String> = direct.captures_iter(&sources).map(|c| c[1].to_owned()).collect();
    // ループで登録しているもの。
    names.extend(["get_text", "selection", "cursor_line", "cursor_col", "replace_selection", "insert", "goto", "set_decorations", "set_diagnostics"].map(String::from));
    names
}

/// 文書の散文の部分(コードブロックを除く)。
fn prose(markdown: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for line in markdown.lines() {
        if line.starts_with("```") {
            inside = !inside;
        } else if !inside {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

#[test]
fn every_documented_function_is_registered_and_every_registered_function_is_documented() {
    let registered = registered_functions();
    let call = regex::Regex::new(r"`([a-z][a-z0-9_]*)\(").unwrap();
    for guide in [include_str!("../../../PLUGINS.md"), include_str!("../../../PLUGINS.ja.md")] {
        let text = prose(guide);
        let documented: BTreeSet<String> = call.captures_iter(&text).map(|c| c[1].to_owned()).collect();
        // イベントの関数や、Rhai の標準の関数は、登録したものではない。
        let standard = ["s", "array", "e", "cb", "print", "debug", "sub_string", "pad", "truncate", "crop", "to_upper", "to_lower", "t", "tf", "mark", "t_dyn"];
        for name in &documented {
            let known = registered.contains(name) || name.starts_with("on_") || standard.contains(&name.as_str());
            assert!(known, "PLUGINS.md の `{name}(` は、登録されていない関数です");
        }
        // 無効にしている sleep と、標準を上書きしている replace は、文書にない。
        for name in registered.iter().filter(|n| !["sleep", "replace"].contains(&n.as_str())) {
            assert!(documented.contains(name), "関数 {name} が PLUGINS.md に書かれていません");
        }
    }
}

#[test]
fn the_api_table_matches_the_host_calls_the_permissions_and_both_sdks() {
    let call_source = include_str!("api/call.rs");
    let python = include_str!("../../../sdk/python/rustcode.py");
    let javascript = include_str!("../../../sdk/javascript/rustcode.js");
    let registered = registered_functions();

    // 実装側: メソッド名 → 権限(call.rs の `permission` の分類から)。
    let variants = regex::Regex::new(r#"#\[serde\(rename = "([A-Za-z.]+)"\)\]\s*(\w+)"#).unwrap();
    let method_of: std::collections::BTreeMap<String, String> =
        variants.captures_iter(call_source).map(|c| (c[2].to_owned(), c[1].to_owned())).collect();
    assert!(method_of.len() >= 50, "{}", method_of.len());
    let permission_fn = &call_source[call_source.find("fn permission").unwrap()..];
    let arm = regex::Regex::new(r"((?:\s*\|?\s*Self::\w+\s*\{[^}]*\}\s*)+)=>\s*(None|Some\(P::(\w+)\))").unwrap();
    let mut needed = std::collections::BTreeMap::new();
    let variant_name = regex::Regex::new(r"Self::(\w+)").unwrap();
    for caps in arm.captures_iter(permission_fn) {
        let permission = match caps.get(3).map(|m| m.as_str()) {
            None => "None",
            Some("WorkspaceRead") => "workspace.read",
            Some("WorkspaceWrite") => "workspace.write",
            Some("Fs") => "fs",
            Some("Process") => "process",
            Some("Network") => "network",
            Some("Clipboard") => "clipboard",
            Some(other) => panic!("{other}"),
        };
        for variant in variant_name.captures_iter(&caps[1]) {
            needed.insert(method_of[&variant[1]].clone(), permission);
        }
    }
    assert_eq!(needed.len(), method_of.len(), "権限の分類に漏れがあります");

    for (guide, process_doc, no_permission) in [
        (include_str!("../../../PLUGINS.md"), include_str!("../../../docs/plugins-process.md"), "None"),
        (include_str!("../../../PLUGINS.ja.md"), include_str!("../../../docs/plugins-process.ja.md"), "なし"),
    ] {
        // 文書側: 対応表。
        let start = guide.find("<!-- api-table -->").unwrap();
        let end = guide.find("<!-- /api-table -->").unwrap();
        let mut seen = BTreeSet::new();
        for row in guide[start..end].lines().filter(|l| l.starts_with("| `")) {
            let cells: Vec<&str> = row.split('|').map(str::trim).collect();
            let method = cells[1].trim_matches('`');
            assert!(seen.insert(method.to_owned()), "{method} が二重に書かれています");
            let permission = *needed.get(method).unwrap_or_else(|| panic!("{method} は実装にありません"));
            let permission = if permission == "None" { no_permission } else { permission };
            assert!(cells[3].trim_matches('`').starts_with(permission), "{method}: 権限の欄 {:?} が実装の {permission} と違います", cells[3]);
            // Rhai の関数がすべて登録されている。
            let names: Vec<&str> = cells[2].split('`').filter_map(|part| part.split_once('(').map(|(n, _)| n)).collect();
            assert!(!names.is_empty(), "{method} に Rhai の関数がありません");
            for name in names {
                assert!(registered.contains(name), "{method}: Rhai に {name} がありません");
            }
            // どちらの SDK からも呼べて、外部プロセス型の文書にも載っている。
            assert!(python.contains(&format!("\"{method}\"")), "{method} が Python の SDK にありません");
            assert!(javascript.contains(&format!("\"{method}\"")), "{method} が JavaScript の SDK にありません");
            assert!(process_doc.contains(&format!("`{method}`")), "{method} が docs/plugins-process.md にありません");
        }
        let all: BTreeSet<String> = needed.keys().cloned().collect();
        assert_eq!(seen, all, "対応表に載っていない(または余分な)メソッド");
    }
}

#[test]
fn localized_plugin_guides_keep_the_same_executable_examples() {
    for (english, japanese) in [
        (include_str!("../../../PLUGINS.md"), include_str!("../../../PLUGINS.ja.md")),
        (include_str!("../../../docs/plugins-process.md"), include_str!("../../../docs/plugins-process.ja.md")),
        (include_str!("../../../docs/plugins-ui.md"), include_str!("../../../docs/plugins-ui.ja.md")),
    ] {
        for language in ["toml", "rhai", "python", "js", "javascript", "json", "powershell", "rust", "bash", "sh", "text"] {
            assert_eq!(code_blocks(english, language), code_blocks(japanese, language), "{language}");
        }
    }
}

#[test]
fn documented_python_and_javascript_blocks_are_valid_code() {
    let guide = include_str!("../../../PLUGINS.md");
    let temp = TempDir::new("plugin");
    let check = |program: &str, args: &[&str], file: &str, source: &str| {
        let ok = std::process::Command::new(program).arg("--version").output().is_ok_and(|o| o.status.success());
        if !ok {
            eprintln!("{program} がないので飛ばします");
            return;
        }
        let path = temp.0.join(file);
        std::fs::write(&path, source).unwrap();
        let output = std::process::Command::new(program).args(args).arg(&path).output().unwrap();
        assert!(output.status.success(), "{file}\n{}\n{source}", String::from_utf8_lossy(&output.stderr));
    };
    let python = code_blocks(guide, "python");
    let javascript = code_blocks(guide, "js");
    assert!(!python.is_empty() && !javascript.is_empty());
    for (i, source) in python.iter().enumerate() {
        check("python", &["-I", "-m", "py_compile"], &format!("block{i}.py"), source);
    }
    for (i, source) in javascript.iter().enumerate() {
        check("node", &["--check"], &format!("block{i}.js"), source);
    }
}

#[test]
fn top_level_consts_are_visible_in_functions_but_lets_are_not() {
    let source = r#"
        const A = 2 * 3;
        const B = A + 1;
        const WORDS = ["a", "b"];
        const TABLE = #{ x: 1, y: [1, 2] };
        const GREETING = "こんにちは";
        let hidden = 5;
        fn f() {
            let A = 100;                 // 同じ名前の変数があれば、そちらが先
            notify(`${A} ${B} ${WORDS.len} ${TABLE.y[1]} ${GREETING}`);
        }
        fn g() { notify(`${hidden}`); }
    "#;
    assert_eq!(notification(&run(source).unwrap()), "100 7 2 2 こんにちは");
    // let の変数は、これまでどおり関数から見えない。
    let (script, _) = compile(source);
    let mut call = CallState::new(&context("", "", 1, 1));
    let error = script.call("g", &mut call, Dynamic::UNIT, Duration::from_secs(1)).unwrap_err();
    assert!(error.contains("hidden"), "{error}");
}

#[test]
fn the_error_for_a_variable_outside_functions_says_why_it_cannot_be_read() {
    let source = "let counter = 5;\nconst NOW = now();\nconst OK = 1;\nfn a() { notify(`${counter}`); }\nfn b() { notify(`${NOW}`); }\nfn c() { notify(`${missing}`); }\nfn d() { notify(`${OK}`); }";
    let (script, _) = compile(source);
    let error_of = |function: &str| {
        let mut call = CallState::new(&context("", "", 1, 1));
        script.call(function, &mut call, Dynamic::UNIT, Duration::from_secs(1))
    };
    assert!(error_of("a").unwrap_err().contains("A let variable outside functions"), "{:?}", error_of("a"));
    assert!(error_of("b").unwrap_err().contains("not a constant expression"), "{:?}", error_of("b"));
    let plain = error_of("c").unwrap_err();
    assert!(plain.contains("missing") && !plain.contains("not a constant expression") && !plain.contains("outside functions"), "{plain}");
    assert!(error_of("d").is_ok());
}

#[test]
fn review_plugin_a5_2_cached_imports_do_not_exhaust_distinct_load_budget() {
    let mut rig = Rig::new(&[], r#"fn f() { import "util" as u; u::value() }
        fn act() { let sum = 0; for i in 0..100 { sum += f(); } notify(sum.to_string()); }"#);
    std::fs::write(rig.temp.0.join("p/util.rhai"), "fn value() { 1 }").unwrap();
    rig.host.load(&rig.temp.0, &BTreeSet::new());
    assert_eq!(Rig::notes(&rig.act()), ["100"]);
}
#[test]
fn review_plugin_a3_6_stopped_runtime_notifies_actual_exit_reason() {
    let mut rig = Rig::new(&[], "fn act() {}");
    rig.host.stop(0);
    rig.host.plugins[0].runtime_error = Some("fixture process exited".into());
    let notes = Rig::notes(&rig.act());
    assert!(notes.iter().any(|n| n.contains("fixture process exited")), "{notes:?}");
}
