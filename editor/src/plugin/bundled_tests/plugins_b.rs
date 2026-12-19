//! 同梱プラグインの試験(外部プロセス型: Python と Node.js のもの)。
use serde_json::json;

use super::*;

/// 画面に `text` が出るまで待つ。
fn wait_view(b: &mut Bench, plugin: &str, view: &str, text: &str) {
    let (plugin, view, text) = (plugin.to_owned(), view.to_owned(), text.to_owned());
    b.until(&format!("画面に「{text}」"), move |b| b.view_text(&plugin, &view).contains(&text));
}

fn emit(b: &mut Bench, event: PluginEvent) {
    let effects = b.host.emit(event, &b.ctx.clone());
    b.apply(effects);
}

const OUTLINE_SOURCE: &str = "class Greeter:\n    def __init__(self):\n        pass\n\n    def greet(self, name):\n        return name\n\n\nasync def main():\n    pass\n";

fn long_function() -> String {
    let body: String = (0..14).map(|i| format!("    x{i} = {i}\n")).collect();
    format!("def long_one():\n{body}\n\ndef short():\n    pass\n")
}

#[test]
fn py_outline_lists_symbols_jumps_filters_and_marks_long_functions() {
    if !crate::plugin::bundled_present(&["py-outline"]) {
        return;
    }
    if !have("python") {
        return;
    }
    let mut b = Bench::new(&["py-outline"]);
    b.assert_healthy("py-outline");
    // 外部プロセス型は、許可するまで起動しない。確認の画面には process の説明が出る。
    b.host.request_review("py-outline");
    let shown = b.host.pending_review().unwrap();
    assert_eq!(shown.command, ["python", "main.py"]);
    b.approve("py-outline");
    b.assert_healthy("py-outline");

    b.show_text("sample.py", OUTLINE_SOURCE);
    b.open_view("py-outline", "outline");
    wait_view(&mut b, "py-outline", "outline", "Greeter");
    let tree = b.widget("py-outline", "outline", "symbols");
    let nodes = tree["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 2, "クラスと main: {tree}");
    assert_eq!(nodes[0]["label"], "Greeter");
    let children: Vec<_> = nodes[0]["children"].as_array().unwrap().iter().map(|n| n["label"].clone()).collect();
    assert_eq!(children, [json!("__init__"), json!("greet")]);
    assert_eq!(nodes[1]["label"], "main");
    b.until("ステータス", |b| b.status().iter().any(|s| s.contains("シンボル 4")));

    // 押すとその行へ移動する。
    b.interact("py-outline", "outline", "symbols", UiEventKind::Select, json!("L5"));
    b.until("移動", |b| b.ctx.line == 5);

    // 絞り込み(入力欄の change)。
    b.interact("py-outline", "outline", "filter", UiEventKind::Change, json!("gre"));
    wait_view(&mut b, "py-outline", "outline", "2 件");
    b.interact("py-outline", "outline", "filter", UiEventKind::Change, json!(""));
    wait_view(&mut b, "py-outline", "outline", "4 件");

    // 「シンボルへ移動」: 選択のダイアログ。
    b.run("py-outline", "goto-symbol");
    let DialogRequest::QuickPick { items, .. } = b.wait_dialog() else { panic!() };
    assert_eq!(items.len(), 4);
    assert!(items[3].description.contains("9 行"), "{:?}", items[3]);
    b.answer(json!(9));
    b.until("移動", |b| b.ctx.line == 9);

    // 打ち込みの途中の更新は、止まってからまとめて 1 回。
    b.show_text("sample.py", &format!("{OUTLINE_SOURCE}\n\ndef added_later():\n    pass\n"));
    emit(&mut b, PluginEvent::Change);
    emit(&mut b, PluginEvent::Change);
    assert!(!b.view_text("py-outline", "outline").contains("added_later"));
    wait_view(&mut b, "py-outline", "outline", "added_later");

    // 長い関数には、行末の印と「問題」の情報が付く(設定の行数を超えたもの)。
    b.host.set_setting("py-outline", "long_function", json!(10), &b.ctx.clone()).unwrap();
    b.show_text("long.py", &long_function());
    let path = b.ctx.file_path.clone().unwrap();
    emit(&mut b, PluginEvent::ActiveEditor);
    b.until("印", |b| !b.host.decorations(&path).is_empty());
    let marks = b.host.decorations(&path);
    assert_eq!(marks.len(), 1, "{marks:?}");
    assert_eq!(marks[0].line, 1);
    assert!(marks[0].text.contains("15 行"), "{marks:?}");
    b.until("指摘", |b| !b.host.file_diagnostics(&path).is_empty());
    let notes = b.host.file_diagnostics(&path);
    assert_eq!(notes.len(), 1);
    assert!(notes[0].message.contains("long_one"), "{notes:?}");
    // 印だけを消す設定。
    b.host.set_setting("py-outline", "show_marks", json!(false), &b.ctx.clone()).unwrap();
    b.until("印が消える", |b| b.host.decorations(&path).is_empty());

    // Markdown の見出しは入れ子になる。未対応の種類は、そう表示する。
    b.show_text("doc.md", "# 大見出し\n本文\n## 小見出し\n### さらに\n# 次の章\n");
    emit(&mut b, PluginEvent::ActiveEditor);
    wait_view(&mut b, "py-outline", "outline", "小見出し");
    let nodes = b.widget("py-outline", "outline", "symbols")["nodes"].clone();
    assert_eq!(nodes.as_array().unwrap().len(), 2);
    assert_eq!(nodes[0]["children"][0]["children"][0]["label"], "さらに");
    b.show_text("data.xyz", "x");
    emit(&mut b, PluginEvent::ActiveEditor);
    wait_view(&mut b, "py-outline", "outline", "対応していません");
    assert_eq!(b.plugin_error("py-outline"), None, "{:?}", b.host.log_lines());
}

#[test]
fn py_outline_stops_when_approval_is_revoked_and_leaves_no_process() {
    if !crate::plugin::bundled_present(&["py-outline"]) {
        return;
    }
    if !have("python") {
        return;
    }
    let mut b = Bench::new(&["py-outline"]);
    b.approve("py-outline");
    b.show_text("sample.py", OUTLINE_SOURCE);
    b.open_view("py-outline", "outline");
    wait_view(&mut b, "py-outline", "outline", "Greeter");
    b.host.revoke("py-outline").unwrap();
    assert_eq!(b.host.awaiting().len(), 1, "取り消すと、また許可待ちになる");
    let text = b.view_text("py-outline", "outline");
    let _ = text;
    // 取り消したあとは、コマンドを実行しても確認の画面を求めるだけ。
    let effects = b.host.run_command("plugin.py-outline.refresh", &b.ctx.clone());
    assert_eq!(effects, [PluginEffect::RequestPermission("py-outline".into())]);
    // 許可し直すと、また動く。
    b.approve("py-outline");
    b.open_view("py-outline", "outline");
    b.run("py-outline", "refresh");
    wait_view(&mut b, "py-outline", "outline", "Greeter");
}

const TABLE: &str = "| 名前 | 点数 | 備考 |\n|--|--:|:-:|\n| 山田太郎 | 5 | ok |\n| Bob | 100 | 欠席 |\n";

#[test]
fn js_markdown_tools_make_a_toc_align_tables_and_find_broken_links() {
    if !crate::plugin::bundled_present(&["js-markdown-tools"]) {
        return;
    }
    if !have("node") {
        return;
    }
    let mut b = Bench::new(&["js-markdown-tools"]);
    b.assert_healthy("js-markdown-tools");
    b.write("docs/other.md", "# 別のページ\n");
    b.write("images/a.png", "x");
    b.host.request_review("js-markdown-tools");
    let shown = b.host.pending_review().unwrap();
    assert_eq!(shown.permissions.len(), 2);
    assert_eq!(shown.command, ["node", "main.js"]);
    b.approve("js-markdown-tools");

    // 目次: 見出しの深さの設定に従い、コードブロックの中の # は無視する。
    let doc = "# 概要\n\n## はじめに\n```\n# コードの中\n```\n## 使い方 (応用)\n### 詳細\n#### 深すぎる\n## はじめに\n";
    b.show_text("README.md", doc);
    b.run("js-markdown-tools", "toc");
    b.until("目次", |b| b.ctx.text != doc);
    assert_eq!(
        b.ctx.text,
        "- [概要](#概要)\n  - [はじめに](#はじめに)\n  - [使い方 (応用)](#使い方-応用)\n    - [詳細](#詳細)\n  - [はじめに](#はじめに-1)\n# 概要\n\n## はじめに\n```\n# コードの中\n```\n## 使い方 (応用)\n### 詳細\n#### 深すぎる\n## はじめに\n"
    );

    // 表: 全角を 2 桁として桁をそろえ、列の寄せを保つ。
    b.show_text("table.md", &format!("前\n{TABLE}後\n"));
    b.run("js-markdown-tools", "table");
    b.until("表", |b| b.ctx.text.contains("| 名前     |"));
    let expected = "前\n| 名前     | 点数 | 備考 |\n| -------- | ---: | :--: |\n| 山田太郎 |    5 |  ok  |\n| Bob      |  100 | 欠席 |\n後\n";
    assert_eq!(b.ctx.text, expected);
    // 整った表は「整える表がありません」。選択だけを整えることもできる。
    b.run("js-markdown-tools", "table");
    b.until("通知", |b| b.note_has("整える表がありません"));
    b.show_text("sel.md", &format!("{TABLE}\n| a|b |\n|-|-|\n"));
    b.ctx.selection = TABLE.trim_end().to_owned();
    b.run("js-markdown-tools", "table");
    b.until("選択の表", |b| b.ctx.text.contains("| 名前     |"));
    assert!(b.ctx.text.ends_with("\n| a|b |\n|-|-|\n"), "選択の外は変えない: {}", b.ctx.text);

    // リンク切れ。
    let page = "[あり](other.md)\n[ない](missing.md)\n![画像](../images/a.png)\n[外](https://example.com/x)\n[節](#使い方)\n[ない節](#nothing)\n\n```\n[コード](zzz.md)\n```\n";
    b.show_text("docs/page.md", &format!("# 使い方\n{page}"));
    let path = b.ctx.file_path.clone().unwrap();
    b.run("js-markdown-tools", "links");
    b.until("通知", |b| b.note_has("リンクの問題が 2 件"));
    let problems = b.host.file_diagnostics(&path);
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert!(problems.iter().any(|p| p.span.start.line == 3 && p.message.contains("docs/missing.md")), "{problems:?}");
    assert!(problems.iter().any(|p| p.span.start.line == 7 && p.message.contains("nothing")), "{problems:?}");
    // 直して保存すると(save イベント)、指摘が消える。設定で止めることもできる。
    b.show_text("docs/page.md", "# 使い方\n[あり](other.md)\n");
    let path = b.ctx.file_path.clone().unwrap();
    let effects = b.host.emit(PluginEvent::Save, &b.ctx.clone());
    b.apply(effects);
    b.until("指摘が消える", |b| b.host.file_diagnostics(&path).is_empty());
    b.host.set_setting("js-markdown-tools", "check_on_save", json!(false), &b.ctx.clone()).unwrap();
    b.show_text("docs/page.md", "[ない](nope.md)\n");
    let path = b.ctx.file_path.clone().unwrap();
    let effects = b.host.emit(PluginEvent::Save, &b.ctx.clone());
    b.apply(effects);
    b.run("js-markdown-tools", "links");
    b.until("通知", |b| b.note_has("リンクの問題が 1 件"));
    assert_eq!(b.host.file_diagnostics(&path).len(), 1);
    b.show_text("data.txt", "x");
    b.run("js-markdown-tools", "links");
    b.until("通知", |b| b.note_has("Markdown のファイルを表示してから"));
    assert_eq!(b.plugin_error("js-markdown-tools"), None, "{:?}", b.host.log_lines());
}

#[test]
fn js_markdown_tools_offer_links_to_markdown_files_as_completions() {
    if !crate::plugin::bundled_present(&["js-markdown-tools"]) {
        return;
    }
    if !have("node") {
        return;
    }
    let mut b = Bench::new(&["js-markdown-tools"]);
    b.write("a.md", "# A\n");
    b.write("notes/b.md", "# B\n");
    b.write("c.txt", "x");
    b.approve("js-markdown-tools");
    // 承認の直後に、startup の出来事が届いて候補が登録される。
    b.until("候補", |b| b.host.editor_contributions().completions.iter().any(|(l, items)| l == "md" && items.len() == 2));
    let contributions = b.host.editor_contributions();
    let (_, items) = contributions.completions.iter().find(|(l, _)| l == "md").unwrap();
    assert!(items.iter().any(|i| i.insert == "[a](a.md)" && i.detail == "リンク"), "{items:?}");
    assert!(items.iter().any(|i| i.insert == "[b](notes/b.md)"), "{items:?}");
}
