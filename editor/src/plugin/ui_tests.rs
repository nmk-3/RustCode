//! プラグインの画面に関するテスト(担当: UI)。
//!
//! 部品の検査、入力値の引き継ぎ、メニューの絞り込み、飾りと指摘、画面と設定の状態を調べる。
//! 画面に描いた結果は、app の `plugin_ui_tests` と ui の各ファイルのテストで調べる。
use std::path::Path;
use std::rc::Rc;

use serde_json::{Value, json};

use super::contrib::{
    CanvasShape, DecorationKind, MenuContext, MenuLocation, MenuSpec, Menus, Resource, Tone, UiEvent, UiEventKind,
    ViewState, Widget, parse_widgets,
};
use super::*;
use crate::lsp;
use crate::paths::TempDir;

fn ctx() -> EditorContext {
    EditorContext { line: 1, col: 1, ..Default::default() }
}

const ACT: &str = "[[commands]]\nid='act'\ntitle='act'\n";

/// 短い ID "go" だけを自分のコマンドとして認める。
fn own(command: &str) -> Option<String> {
    (command == "go").then(|| "plugin.p.go".to_owned())
}

fn parse(value: Value) -> Result<Vec<Widget>, String> {
    parse_widgets(value, &own)
}

// ---- 部品の検査 --------------------------------------------------------------

#[test]
fn new_widgets_are_parsed_and_their_values_are_fitted() {
    let widgets = parse(json!([
        { "type": "section", "title": "設定", "children": [
            { "type": "slider", "id": "s", "min": 0, "max": 10, "step": -3, "value": 99, "command": "go" },
            { "type": "label", "text": 42, "tone": "warning" },
        ]},
        { "type": "canvas", "id": "c", "width": 99999, "height": 0, "command": "go", "shapes": [
            { "kind": "rect", "x": 1, "y": 2, "w": 3, "h": 4, "fill": "accent" },
            { "kind": "line", "points": [[0, 0], [1e12, -1e12]] },
            { "kind": "text", "text": 5, "align": "center" },
        ]},
        { "type": "table", "id": "t", "columns": [1, 2], "rows": [[true, 3.5]] },
        { "type": "progress", "value": 7 },
    ]))
    .unwrap();
    let Widget::Section { id, title, expanded, children } = &widgets[0] else { panic!("{:?}", widgets[0]) };
    assert_eq!((id.as_str(), title.as_str(), *expanded), ("設定", "設定", true), "id は title、既定は開く");
    let Widget::Slider { value, step, command, .. } = &children[0] else { panic!() };
    assert_eq!((*value, *step), (Some(10.0), 0.0), "範囲に収め、刻みは負にしない");
    assert_eq!(command.as_deref(), Some("plugin.p.go"), "完全なコマンド ID にする");
    assert!(matches!(&children[1], Widget::Label { text, tone: Tone::Warning } if text == "42"));
    let Widget::Canvas { width, height, shapes, .. } = &widgets[1] else { panic!() };
    assert_eq!((*width, *height), (Some(4000.0), 1.0));
    assert!(matches!(&shapes[2], CanvasShape::Text { text, align, .. } if text == "5" && align == "center"));
    let CanvasShape::Line { points, .. } = &shapes[1] else { panic!() };
    assert!(points[1][0] <= 16_000.0 && points[1][1] >= -16_000.0, "{points:?}");
    let Widget::Table { columns, rows, .. } = &widgets[2] else { panic!() };
    assert_eq!((columns.clone(), rows.clone()), (vec!["1".into(), "2".into()], vec![vec!["true".into(), "3.5".into()]]));
    assert!(matches!(&widgets[3], Widget::Progress { value: Some(v), .. } if *v == 1.0));
}

#[test]
fn bad_widgets_are_rejected_without_panicking() {
    let many: Vec<Value> = (0..501).map(|_| json!({ "type": "separator" })).collect();
    let mut nested = json!({ "type": "label", "text": "x" });
    for _ in 0..10 {
        nested = json!({ "type": "row", "children": [nested] });
    }
    let cases = [
        ("他人のコマンド", json!([{ "type": "button", "text": "a", "command": "other" }]), "[[commands]]"),
        ("スライダーの範囲", json!([{ "type": "slider", "id": "s", "min": 5, "max": 5 }]), "min"),
        ("数が多すぎる", Value::Array(many), "500"),
        ("入れ子が深い", json!([nested]), "nested"),
        ("未知の部品", json!([{ "type": "iframe", "src": "http://example.com" }]), "Invalid"),
        ("配列でない", json!({ "type": "label" }), "Invalid"),
        (
            "項目が多すぎる",
            json!([{ "type": "list", "id": "l", "items": (0..5_001).map(|i| json!({ "label": i })).collect::<Vec<_>>() }]),
            "5000",
        ),
        ("定義が大きすぎる", json!([{ "type": "label", "text": "あ".repeat(2_100_000) }]), "too large"),
        (
            "木が深い",
            json!([{ "type": "tree", "id": "t", "nodes": [{ "label": "1", "children": [{ "label": "2", "children": [
                { "label": "3", "children": [{ "label": "4", "children": [{ "label": "5", "children": [
                    { "label": "6", "children": [{ "label": "7", "children": [{ "label": "8", "children": [
                        { "label": "9", "children": [{ "label": "10" }] }] }] }] }] }] }] }] }] }] }]),
            "levels deep",
        ),
    ];
    for (name, value, expected) in cases {
        let error = parse(value).expect_err(name);
        assert!(error.contains(expected), "{name}: {error}");
    }
}

#[test]
fn long_texts_are_shortened_and_args_are_kept() {
    let widgets = parse(json!([
        { "type": "label", "text": "あ".repeat(5_000) },
        { "type": "button", "text": "b", "command": "go", "arg": { "n": [1, 2, { "text": 7 }] } },
    ]))
    .unwrap();
    assert!(matches!(&widgets[0], Widget::Label { text, .. } if text.chars().count() == 2_001));
    // arg の中身は、利用者のデータなのでそのまま渡す(文字列に直さない)。
    assert!(matches!(&widgets[1], Widget::Button { arg, .. } if *arg == json!({ "n": [1, 2, { "text": 7 }] })));
}

// ---- 入力値の引き継ぎ --------------------------------------------------------

#[test]
fn typed_values_survive_a_redraw_unless_the_plugin_sets_them() {
    let build = |value: Option<&str>| {
        let mut input = json!({ "type": "input", "id": "name" });
        if let Some(value) = value {
            input["value"] = json!(value);
        }
        parse(json!([
            input,
            { "type": "section", "id": "s", "title": "s", "children": [{ "type": "checkbox", "id": "c", "checked": true }] },
            { "type": "dropdown", "id": "d", "options": ["a", "b"] },
        ]))
        .unwrap()
    };
    let mut state = ViewState::default();
    state.set_widgets(build(None));
    assert_eq!(state.values.get("c"), Some(&json!(true)), "入れ子の部品も数える");
    assert!(!state.values.contains_key("name") && !state.values.contains_key("d"));
    let first = state.revision;

    state.values.insert("name".into(), json!("入力中"));
    state.values.insert("c".into(), json!(false));
    state.set_widgets(build(None));
    assert_eq!(state.values["name"], json!("入力中"));
    assert_eq!(state.values["c"], json!(true), "定義に値があれば、その値に戻す");
    assert!(state.revision > first);

    state.set_widgets(build(Some("上書き")));
    assert_eq!(state.values["name"], json!("上書き"));

    // 画面から消えた部品の値は残さない。
    state.set_widgets(parse(json!([{ "type": "label", "text": "x" }])).unwrap());
    assert!(state.values.is_empty());
}

// ---- メニュー ----------------------------------------------------------------

fn spec(location: MenuLocation, command: &str) -> MenuSpec {
    MenuSpec {
        location,
        command: command.into(),
        title: command.into(),
        extensions: Vec::new(),
        selection: false,
        resource: Resource::Any,
    }
}

#[test]
fn menu_items_follow_selection_resource_and_extension() {
    let selected = MenuSpec { selection: true, ..spec(MenuLocation::EditorContext, "sel") };
    let folder = MenuSpec { resource: Resource::Folder, ..spec(MenuLocation::ExplorerContext, "dir") };
    let file = MenuSpec { resource: Resource::File, ..spec(MenuLocation::ExplorerContext, "file") };
    let md = MenuSpec { extensions: vec![".MD".into(), "txt".into()], ..spec(MenuLocation::ExplorerContext, "md") };
    let title = spec(MenuLocation::EditorTitle, "title");
    let menus = Menus(Rc::new(vec![selected, folder, file, md, title]));
    let names = |location, context: MenuContext| {
        menus.items(location, &context).into_iter().map(|i| i.command).collect::<Vec<_>>()
    };
    let path = Path::new("C:\\work\\読む.md");
    let at = |path, is_dir, has_selection| MenuContext { path: Some(path), is_dir, has_selection };

    assert_eq!(names(MenuLocation::EditorContext, at(path, false, false)), Vec::<String>::new());
    assert_eq!(names(MenuLocation::EditorContext, at(path, false, true)), ["sel"]);
    assert_eq!(names(MenuLocation::ExplorerContext, at(path, false, false)), ["file", "md"]);
    assert_eq!(names(MenuLocation::ExplorerContext, at(Path::new("C:\\work\\src"), true, false)), ["dir"]);
    // 拡張子は、大文字小文字と先頭の点を区別しない。拡張子のない対象には出さない。
    assert_eq!(names(MenuLocation::ExplorerContext, at(Path::new("a.TXT"), false, false)), ["file", "md"]);
    assert_eq!(names(MenuLocation::ExplorerContext, at(Path::new("Makefile"), false, false)), ["file"]);
    assert_eq!(names(MenuLocation::EditorTitle, at(path, false, false)), ["title"]);

    let item = &menus.items(MenuLocation::EditorTitle, &at(path, false, false))[0];
    assert_eq!(item.arg, json!({ "path": "C:\\work\\読む.md", "isDir": false }));
    let none = menus.items(MenuLocation::EditorTitle, &MenuContext::default());
    assert_eq!(none[0].arg, json!({ "path": null, "isDir": false }));
}

#[test]
fn limited_menu_items_preserve_filtered_order_and_arguments() {
    let location = MenuLocation::EditorTitle;
    let mut specs = vec![
        spec(MenuLocation::ExplorerContext, "other"),
        MenuSpec { resource: Resource::Folder, ..spec(location, "folder") },
        spec(location, "first"),
        MenuSpec { selection: true, ..spec(location, "selection") },
        MenuSpec { extensions: vec![".MD".into()], ..spec(location, "extension") },
    ];
    specs.extend(["second", "third", "fourth", "fifth"].map(|id| spec(location, id)));
    let menus = Menus(Rc::new(specs));
    let path = Path::new("日本語/例.MD");
    let context = MenuContext { path: Some(path), is_dir: false, has_selection: false };
    let all = menus.items(location, &context);
    assert_eq!(all.iter().map(|item| item.command.as_str()).collect::<Vec<_>>(),
        ["first", "extension", "second", "third", "fourth", "fifth"]);
    assert!(menus.items_limited(location, &context, 0).is_empty());
    assert_eq!(menus.items_limited(location, &context, 4), all[..4]);
    assert_eq!(menus.items_limited(location, &context, 10), all);
    assert!(all.iter().all(|item| item.arg == json!({ "path": "日本語/例.MD", "isDir": false })));
    let none = menus.items_limited(location, &MenuContext::default(), 1);
    assert_eq!(none[0].arg, json!({ "path": null, "isDir": false }));
    let selected = MenuContext { has_selection: true, ..context };
    assert_eq!(menus.items_limited(location, &selected, 2)[1].command, "selection");
}

// ---- 飾りと指摘 --------------------------------------------------------------

const MARKS: &str = r##"
    fn act() {
        set_decorations("C:\\work\\a.rs", [
            #{ line: 2, col: 3, end_col: 6, kind: "underline", color: "error", hover: "ここ" },
            #{ line: 1, kind: "gutter", color: "#112233" },
        ]);
        set_diagnostics("C:\\work\\a.rs", [
            #{ line: 4, col: 2, severity: "warning", message: "列だけ" },
            #{ line: 5, message: "行だけ" },
            #{ line: 6, col: 1, end_line: 8, end_col: 9, severity: "info", message: "範囲" },
            #{ line: 9, severity: "error", message: "エラー" },
        ]);
    }
"##;

#[test]
fn decorations_and_diagnostics_are_per_file_and_per_plugin() {
    let temp = TempDir::with_plugins();
    let native = MARKS.replace(r"C:\\work\\a.rs", "/work/a.rs");
    temp.plugin("p", ACT, if cfg!(windows) { MARKS } else { &native });
    let mut host = temp.host();
    host.run_command("plugin.p.act", &ctx());

    let path = Path::new(if cfg!(windows) { r"c:\work\a.rs" } else { "/work/a.rs" });
    let decorations = host.decorations(path);
    assert_eq!(decorations.len(), 2);
    #[cfg(windows)]
    assert!(host.decorations(Path::new(r"c:\WORK\a.rs")).is_empty(), "unknown paths are not guessed aliases");
    #[cfg(unix)]
    assert!(host.decorations(Path::new("/WORK/a.rs")).is_empty());
    assert_eq!(decorations[0].kind, DecorationKind::Underline);
    assert_eq!((decorations[0].line, decorations[0].col, decorations[0].end_col), (2, 3, 6));
    assert_eq!(host.decoration_lists(path).len(), 1, "プラグインごとの一覧(複製しない)");
    assert!(host.decoration_lists(Path::new("C:\\work\\b.rs")).is_empty());

    // 問題の形に直す: 列だけの指摘は 1 文字、行だけの指摘は行末まで、範囲はそのまま。
    let list = host.file_diagnostics(path);
    assert_eq!(list.len(), 4);
    let span = |i: usize| (list[i].span.start.line, list[i].span.start.col, list[i].span.end.line, list[i].span.end.col);
    assert_eq!(span(0), (4, 2, 4, 3));
    assert_eq!(list[0].severity, lsp::Severity::Warning);
    assert_eq!((span(1).0, span(1).1, span(1).2), (5, 1, 5));
    assert!(span(1).3 > 100_000, "行末まで");
    assert_eq!(span(2), (6, 1, 8, 9));
    assert_eq!(list[0].source, "p", "出どころはプラグインの名前");
    assert_eq!(host.diagnostic_counts(), (2, 1));

    let all = host.all_file_diagnostics();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].1.len(), 4);
    assert_eq!(host.diagnostics().len(), 4);

    // 無効にすると、飾りも指摘も消える。
    host.load(&temp.plugins(), &["p".to_owned()].into());
    assert!(host.decorations(path).is_empty());
    assert_eq!(host.diagnostic_counts(), (0, 0));
    assert!(host.all_file_diagnostics().is_empty());
}

#[cfg(windows)]
#[test]
fn current_document_plugin_marks_accept_verified_ascii_case_alias() {
    let temp = TempDir::with_plugins();
    let current = temp.file("Mixed.rs", "ordinary real file");
    let alias = temp.0.join("MIXED.RS");
    if !alias.exists() {
        eprintln!("ordinary case-insensitive fixture unavailable");
        return;
    }
    let script = MARKS.replace(r"C:\\work\\a.rs", &alias.to_string_lossy().replace('\\', "\\\\"));
    temp.plugin("p", ACT, &script);
    let mut host = temp.host();
    host.run_command("plugin.p.act", &EditorContext { file_path: Some(current.clone()), ..ctx() });
    assert_eq!(host.decorations(&current).len(), 2);
    assert_eq!(host.file_diagnostics(&current).len(), 4);
    assert!(host.decorations(&temp.0.join("unrelated.rs")).is_empty());
}

#[cfg(windows)]
#[test]
fn current_document_plugin_marks_keep_real_case_twins_separate() {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{FILE_CASE_SENSITIVE_INFO, FILE_FLAG_BACKUP_SEMANTICS,
        FileCaseSensitiveInfo, SetFileInformationByHandle};
    let temp = TempDir::with_plugins();
    let sensitive = temp.0.join("case-sensitive");
    std::fs::create_dir(&sensitive).unwrap();
    let dir = std::fs::OpenOptions::new().access_mode(0x100).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(&sensitive).unwrap();
    let info = FILE_CASE_SENSITIVE_INFO { Flags: 1 };
    // SAFETY: the owned directory handle and correctly sized buffer remain live.
    let enabled = unsafe { SetFileInformationByHandle(dir.as_raw_handle(), FileCaseSensitiveInfo,
        (&raw const info).cast(), std::mem::size_of_val(&info) as u32) };
    drop(dir);
    if enabled == 0 {
        eprintln!("case-sensitive fixture unavailable: {}", std::io::Error::last_os_error());
        return;
    }
    let current = sensitive.join("Twin.rs");
    let other = sensitive.join("twin.rs");
    std::fs::write(&current, "upper").unwrap();
    std::fs::OpenOptions::new().write(true).create_new(true).open(&other).unwrap();
    let script = MARKS.replace(r"C:\\work\\a.rs", &other.to_string_lossy().replace('\\', "\\\\"));
    temp.plugin("p", ACT, &script);
    let mut host = temp.host();
    host.run_command("plugin.p.act", &EditorContext { file_path: Some(current.clone()), ..ctx() });
    assert!(host.decorations(&current).is_empty());
    assert!(host.file_diagnostics(&current).is_empty());
    assert_eq!(host.decorations(&other).len(), 2);
    assert_eq!(host.file_diagnostics(&other).len(), 4);
}

#[test]
fn diagnostic_counts_follow_replacements_removals_and_multiple_plugins() {
    let temp = TempDir::with_plugins();
    let manifest = format!("{ACT}\n[[commands]]\nid='replace'\ntitle='replace'\n[[commands]]\nid='clear'\ntitle='clear'\n");
    temp.plugin("p", &manifest, r#"
    fn act() {
        set_diagnostics("a.rs", [#{ line: 1, message: "entry", severity: "error" }]);
    }
    fn replace() {
        set_diagnostics("a.rs", [#{ line: 1, message: "entry", severity: "warning" }, #{ line: 1, message: "entry", severity: "hint" }]);
        set_diagnostics("b.rs", [#{ line: 1, message: "entry", severity: "error" }]);
    }
    fn clear() {
        set_diagnostics("b.rs", []);
    }"#);
    temp.plugin("q", ACT, r#"fn act() {
        set_diagnostics("a.rs", [#{ line: 1, message: "entry", severity: "error" }, #{ line: 1, message: "entry", severity: "info" }]);
    }"#);
    let mut host = temp.host();
    // The Explorer-only counts must match the same grouped path and severity totals as Problems.
    let check_files = |host: &PluginHost| {
        let expected: Vec<_> = host.all_file_diagnostics().into_iter().map(|(path, list)| {
            let errors = list.iter().filter(|d| d.severity == lsp::Severity::Error).count();
            let warnings = list.iter().filter(|d| d.severity == lsp::Severity::Warning).count();
            (path, (errors, warnings))
        }).collect();
        assert_eq!(host.file_diagnostic_counts(), expected);
    };
    assert_eq!(host.diagnostic_counts(), (0, 0));
    check_files(&host);
    host.run_command("plugin.p.act", &ctx());
    assert_eq!(host.diagnostic_counts(), (1, 0));
    check_files(&host);
    host.run_command("plugin.p.replace", &ctx());
    assert_eq!(host.diagnostic_counts(), (1, 1));
    check_files(&host);
    host.run_command("plugin.p.clear", &ctx());
    assert_eq!(host.diagnostic_counts(), (0, 1));
    check_files(&host);
    host.run_command("plugin.q.act", &ctx());
    assert_eq!(host.diagnostic_counts(), (1, 1));
    assert_eq!(host.diagnostics().len(), 4);
    check_files(&host);
    assert_eq!(host.file_diagnostic_counts().len(), 1);
    host.load(&temp.plugins(), &["p".to_owned(), "q".to_owned()].into());
    check_files(&host);
    assert!(host.file_diagnostic_counts().is_empty());
}

#[test]
fn decorations_are_replaced_and_cleared_by_an_empty_list() {
    let temp = TempDir::with_plugins();
    temp.plugin(
        "p",
        ACT,
        r#"fn act() {
            set_decorations("C:\\work\\a.rs", [#{ line: 1 }, #{ line: 2 }]);
            set_decorations("C:\\work\\a.rs", [#{ line: 3 }]);
            set_decorations("C:\\work\\b.rs", [#{ line: 1 }]);
            set_decorations("C:\\work\\b.rs", []);
        }"#,
    );
    let mut host = temp.host();
    host.run_command("plugin.p.act", &ctx());
    assert_eq!(host.decorations(Path::new("C:\\work\\a.rs")).len(), 1);
    assert!(host.decorations(Path::new("C:\\work\\b.rs")).is_empty());
}

// ---- 画面と操作 --------------------------------------------------------------

fn event(widget: &str, kind: UiEventKind, value: Value) -> UiEvent {
    UiEvent {
        plugin: "p".into(),
        view: "v".into(),
        widget: widget.into(),
        kind,
        value,
        command: None,
        arg: Value::Null,
    }
}

const VIEW: &str = r#"
    [[commands]]
    id = 'act'
    title = 'act'
    [[contributes.views]]
    id = 'v'
    title = '画面'
    icon = 'bug'
"#;

#[test]
fn widget_events_reach_commands_and_on_ui_with_their_values() {
    let temp = TempDir::with_plugins();
    temp.plugin(
        "p",
        VIEW,
        r#"fn act() {
               let a = command_arg();
               notify(`cmd ${a.widget} ${a.kind} ${a.value} ${a.arg}`);
           }
           fn on_ui(e) {
               if e.kind == "open" {
                   set_view("v", [
                       #{ type: "slider", id: "s", min: 0, max: 10, value: 3, command: "act", arg: "A" },
                       #{ type: "canvas", id: "c", command: "act" },
                       #{ type: "list", id: "l", items: ["x", #{ id: "k", label: "y" }] },
                   ]);
               } else {
                   notify(`ui ${e.widget} ${e.kind} ${e.value}`);
               }
           }"#,
    );
    let mut host = temp.host();
    let key = host.views()[0].key;
    assert_eq!(host.views()[0].spec.icon, "bug");
    let open = host.open_view(key).unwrap();
    host.ui_event(open, &ctx());
    let state = host.view_state("p", "v");
    assert_eq!(state.widgets.len(), 3);
    assert_eq!(state.values["s"], json!(3.0), "つまみの初期値");

    // command がある部品: コマンドに {view, widget, kind, value, arg} が渡る。
    let mut slider = event("s", UiEventKind::Change, json!(7.0));
    slider.command = Some("plugin.p.act".into());
    slider.arg = json!("A");
    assert_eq!(host.ui_event(slider, &ctx()), [PluginEffect::Notify("cmd s change 7.0 A".into())]);
    assert_eq!(host.view_state("p", "v").values["s"], json!(7.0), "値は覚えておく");

    let mut canvas = event("c", UiEventKind::Select, json!({ "x": 4, "y": 9 }));
    canvas.command = Some("plugin.p.act".into());
    let effects = host.ui_event(canvas, &ctx());
    assert!(matches!(&effects[..], [PluginEffect::Notify(m)] if m.starts_with("cmd c select")), "{effects:?}");

    // command がない部品: on_ui に届く。
    assert_eq!(
        host.ui_event(event("l", UiEventKind::Select, json!("k")), &ctx()),
        [PluginEffect::Notify("ui l select k".into())]
    );

    // 他のプラグインのコマンドは、画面の操作から実行できない。
    let mut foreign = event("s", UiEventKind::Click, Value::Null);
    foreign.command = Some("plugin.other.act".into());
    assert!(host.ui_event(foreign, &ctx()).is_empty());
    // 存在しないプラグインへの操作は何もしない。
    let mut ghost = event("s", UiEventKind::Click, Value::Null);
    ghost.plugin = "ghost".into();
    assert!(host.ui_event(ghost, &ctx()).is_empty());
}

#[test]
fn a_view_is_opened_once_and_explains_why_it_does_not_work() {
    let temp = TempDir::with_plugins();
    temp.plugin("p", &format!("permissions=['network']\n{VIEW}"), "fn act() {} fn on_ui(e) {}");
    temp.plugin("ok", VIEW.replace("'v'", "'w'").as_str(), "fn act() {} fn on_ui(e) {}");
    let mut host = temp.host();
    let first = host.views().iter().find(|v| v.plugin == "ok").unwrap().key;
    assert_eq!(host.open_view(first).unwrap().kind, UiEventKind::Open);
    assert!(host.open_view(first).is_none(), "2 回目は知らせない");
    assert!(host.open_view(12345).is_none());

    let (waiting, text) = host.view_problem("p").expect("承認待ち");
    assert!(waiting && text.contains("approval"), "{text}");
    assert!(host.view_problem("ok").is_none());
    assert!(host.view_problem("nobody").is_none());
    // 承認前のプラグインの画面は、中身が空のまま。
    assert!(host.view_state("p", "v").widgets.is_empty());
}

#[test]
fn status_entries_keep_their_plugin_and_command() {
    let temp = TempDir::with_plugins();
    temp.plugin(
        "p",
        ACT,
        r#"fn act() {
               set_status(#{ id: "a", text: "一", tooltip: "説明", command: "act" });
               set_status("b", "二");
               set_status("b", "");
           }"#,
    );
    let mut host = temp.host();
    host.run_command("plugin.p.act", &ctx());
    let entries = host.status_entries();
    assert_eq!(entries.len(), 1, "空の文字は区画を消す");
    assert_eq!(entries[0].plugin, "p");
    assert_eq!((entries[0].item.text.as_str(), entries[0].item.tooltip.as_str()), ("一", "説明"));
    assert_eq!(entries[0].item.command.as_deref(), Some("plugin.p.act"));
}

// ---- 設定 --------------------------------------------------------------------

#[test]
fn every_setting_kind_is_validated_and_listed_for_the_page() {
    let temp = TempDir::with_plugins();
    temp.plugin(
        "p",
        r#"
        [[settings]]
        key = 'on'
        type = 'boolean'
        title = '有効'
        [[settings]]
        key = 'name'
        type = 'string'
        title = '名前'
        default = '既定'
        [[settings]]
        key = 'memo'
        type = 'text'
        title = 'メモ'
        [[settings]]
        key = 'mode'
        type = 'select'
        title = '方式'
        options = ['a', 'b']
        [[settings]]
        key = 'n'
        type = 'number'
        title = '数'
        min = 1
        max = 5
        "#,
        "fn on_config(c) { notify(`${c.key}`) }",
    );
    let mut host = temp.host();
    let section = &host.settings_sections()[0];
    assert_eq!(section.name, "p");
    let values: Vec<Value> = section.settings.iter().map(|(_, v)| v.clone()).collect();
    assert_eq!(values, [json!(false), json!("既定"), json!(""), json!("a"), json!(1.0)]);

    for (key, bad) in [("on", json!("yes")), ("n", json!(0)), ("n", json!("3")), ("mode", json!("c")), ("name", json!(1))] {
        assert!(host.set_setting("p", key, bad.clone(), &ctx()).is_err(), "{key}={bad}");
    }
    assert!(host.set_setting("p", "memo", json!("x".repeat(70_000)), &ctx()).is_err(), "大きすぎる文字");
    for (key, good) in [("on", json!(true)), ("mode", json!("b")), ("n", json!(5)), ("memo", json!("複数行\nの文"))] {
        let effects = host.set_setting("p", key, good.clone(), &ctx()).unwrap();
        assert_eq!(effects, [PluginEffect::Notify(key.into())]);
    }
    let reloaded = temp.host();
    let values: Vec<Value> = reloaded.settings_sections()[0].settings.iter().map(|(_, v)| v.clone()).collect();
    assert_eq!(values, [json!(true), json!("既定"), json!("複数行\nの文"), json!("b"), json!(5)]);

    // 無効なプラグインの設定は、画面に出さない。
    let mut host = temp.host();
    host.load(&temp.plugins(), &["p".to_owned()].into());
    assert!(host.settings_sections().is_empty());
}

#[test]
fn dialog_requests_are_kept_in_order_with_the_plugin_name() {
    let temp = TempDir::with_plugins();
    temp.plugin(
        "p",
        ACT,
        r#"fn act() {
               input_box(#{ title: "名前", prompt: "どうぞ", value: "x", password: true }, "a");
               confirm("消しますか", ["はい", "いいえ"], "a");
               quick_pick(#{ items: ["一", "二"], multiple: true }, "a");
           }
           fn a(r) { notify(`${r.ok} ${r.value}`) }"#,
    );
    let mut host = temp.host();
    host.run_command("plugin.p.act", &ctx());
    let first = host.front_dialog().unwrap();
    assert_eq!(first.plugin_name, "p");
    assert_eq!(host.plugin_of_instance(first.instance).as_deref(), Some("p"));
    assert_eq!(host.front_dialog_task(), Some(first.task));
    // 複数選択に、選択肢にない値や単独の値は返せない。
    host.answer_dialog(json!(5));
    host.answer_dialog(json!("いいえ"));
    host.answer_dialog(json!(["一", "三"]));
    assert!(!host.has_dialog());
    let mut results = Vec::new();
    while let Some(delivery) = host.next_delivery() {
        results.extend(host.deliver(delivery, &ctx()));
    }
    // 入力欄に数値、複数選択に不正な値: どちらも取り消し(値なし)になる。
    assert_eq!(
        results,
        [
            PluginEffect::Notify("true ".into()),
            PluginEffect::Notify("true いいえ".into()),
            PluginEffect::Notify("true ".into()),
        ]
    );
}

#[test]
fn list_items_may_be_plain_strings() {
    let widgets = parse(json!([{ "type": "list", "id": "l", "items": ["a", { "label": "b", "icon": "bug" }] }])).unwrap();
    let Widget::List { items, .. } = &widgets[0] else { panic!() };
    assert_eq!((items[0].id.as_str(), items[0].label.as_str()), ("a", "a"), "id を省くと label");
    assert_eq!((items[1].id.as_str(), items[1].icon.as_str()), ("b", "bug"));
    assert!(parse(json!([{ "type": "list", "id": "l", "items": [5] }])).is_err());
}
