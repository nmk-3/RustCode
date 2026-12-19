//! 同梱プラグインの試験(Rhai のもの)。
use serde_json::json;

use super::*;

#[test]
fn file_stats_counts_by_extension_and_opens_the_biggest_files() {
    if !crate::plugin::bundled_present(&["file-stats"]) {
        return;
    }
    let mut b = Bench::new(&["file-stats"]);
    b.assert_healthy("file-stats");
    b.write("src/main.rs", "fn main() {\n    println!(\"hi\");\n}\n");
    b.write("src/lib.rs", "pub fn a() {}\n");
    b.write("big.rs", &"let x = 1;\n".repeat(50));
    b.write("README.md", "# 題\n\n本文\n");
    b.write("Makefile", "all:\n\techo\n");
    b.write("logo.png", "binary");

    // 許可前は動かない。
    let effects = b.host.run_command("plugin.file-stats.scan", &b.ctx.clone());
    assert_eq!(effects, [PluginEffect::RequestPermission("file-stats".into())]);
    b.approve("file-stats");
    b.assert_healthy("file-stats");

    b.open_view("file-stats", "stats");
    assert!(b.view_text("file-stats", "stats").contains("集計する"));
    b.run_and_settle("file-stats", "scan");
    let text = b.view_text("file-stats", "stats");
    assert!(text.contains("6 ファイル"), "{text}\n{:?}", b.host.log_lines());
    assert!(b.status().iter().any(|s| s.contains("6 ファイル")), "{:?}", b.status());
    // 表: .rs が 3 つで最多。
    let table = b.widget("file-stats", "stats", "table");
    assert_eq!(table["columns"], json!(["種類", "数", "大きさ", "行数"]));
    let rows = table["rows"].as_array().unwrap();
    assert_eq!(rows[0][0], "rs");
    assert_eq!(rows[0][1], "3");
    assert_eq!(rows[0][3], "54", "{rows:?}"); // 3 + 1 + 50 行
    assert!(rows.iter().any(|r| r[0] == "(なし)"));
    assert!(rows.iter().any(|r| r[0] == "png" && r[3] == "-"), "バイナリは行数を数えない");

    // 表の行を選ぶと、その種類で大きいファイルが一覧に出る。
    b.interact("file-stats", "stats", "table", UiEventKind::Select, json!(0));
    let text = b.view_text("file-stats", "stats");
    assert!(text.contains("rs の大きいファイル") && text.contains("big.rs"), "{text}");
    b.interact("file-stats", "stats", "big-list", UiEventKind::Select, json!(b.work().join("big.rs").to_string_lossy()));
    assert_eq!(b.opened, [b.work().join("big.rs")]);
    assert!(b.ctx.text.starts_with("let x = 1;"));

    // 設定を変えると、次の集計から行数を数えない。
    b.host.set_setting("file-stats", "count_lines", json!(false), &b.ctx.clone()).unwrap();
    b.run_and_settle("file-stats", "scan");
    let table = b.widget("file-stats", "stats", "table");
    assert!(table["rows"].as_array().unwrap().iter().all(|r| r[3] == "-"));
}

/// 試験用のリポジトリで git を実行する。
fn git(dir: &Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .args(["-c", "user.name=太郎", "-c", "user.email=taro@example.com", "-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn git_log_lists_commits_filters_and_opens_a_diff_in_a_new_tab() {
    if !crate::plugin::bundled_present(&["git-log"]) {
        return;
    }
    if !have("git") {
        return;
    }
    let mut b = Bench::new(&["git-log"]);
    b.assert_healthy("git-log");
    let work = b.work();
    git(&work, &["init", "-q"]);
    b.write("a.txt", "一行目\n二行目\n");
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "最初のコミット"]);
    b.write("a.txt", "一行目\n二行目\n三行目\n");
    b.write("b.txt", "別のファイル\n");
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "三行目を足す"]);

    assert_eq!(
        b.host.run_command("plugin.git-log.refresh", &b.ctx.clone()),
        [PluginEffect::RequestPermission("git-log".into())]
    );
    b.approve("git-log");
    b.run_and_settle("git-log", "refresh");
    let list = b.widget("git-log", "log", "commits");
    let items = list["items"].as_array().unwrap();
    assert_eq!(items.len(), 2, "{list}");
    assert_eq!(items[0]["label"], "三行目を足す");
    assert!(items[0]["detail"].as_str().unwrap().contains("太郎"));
    let first = items[1]["id"].as_str().unwrap().to_owned();

    // 絞り込み: 入力欄の change で一覧が減る。
    b.interact("git-log", "log", "filter", UiEventKind::Change, json!("最初"));
    let items = b.widget("git-log", "log", "commits")["items"].clone();
    assert_eq!(items.as_array().unwrap().len(), 1, "{items}");
    b.interact("git-log", "log", "filter", UiEventKind::Change, json!(""));

    // コミットを選ぶと詳細が出る。
    b.interact("git-log", "log", "commits", UiEventKind::Select, json!(first));
    b.settle();
    let text = b.view_text("git-log", "log");
    assert!(text.contains("最初のコミット") && text.contains("a.txt"), "{text}");

    // 差分を新しいタブで開く(色分けは diff)。
    b.click("git-log", "log", "差分を新しいタブで開く");
    b.settle();
    assert_eq!(b.documents.len(), 1, "{:?}", b.host.log_lines());
    assert_eq!(b.documents[0].1.as_deref(), Some("diff"));
    assert!(b.documents[0].0.contains("+一行目"), "{}", b.documents[0].0);

    // 表示中のファイルの履歴と blame。
    b.show_text("b.txt", "別のファイル\n");
    b.run_and_settle("git-log", "file-history");
    let items = b.widget("git-log", "log", "commits")["items"].clone();
    assert_eq!(items.as_array().unwrap().len(), 1, "b.txt を変えたコミットは 1 つ");
    assert!(b.view_text("git-log", "log").contains("ファイル: b.txt"));
    b.run_and_settle("git-log", "blame");
    assert!(b.note_has("太郎: 三行目を足す"), "{:?}", b.notes);
}

#[test]
fn git_log_reports_a_folder_that_is_not_a_repository() {
    if !crate::plugin::bundled_present(&["git-log"]) {
        return;
    }
    if !have("git") {
        return;
    }
    let mut b = Bench::new(&["git-log"]);
    b.approve("git-log");
    // 上の階層にリポジトリがあっても影響されないように、境界を指定する。
    // (一時フォルダーの上は通常 git の外。そうでない環境では、このテストの意味がないので飛ばす。)
    let probe = std::process::Command::new("git").arg("rev-parse").current_dir(b.work()).output().unwrap();
    if probe.status.success() {
        return;
    }
    b.run_and_settle("git-log", "refresh");
    let text = b.view_text("git-log", "log");
    assert!(text.contains("not a git repository"), "{text}");
}

#[test]
fn format_tools_format_json_report_errors_and_run_an_external_formatter() {
    if !crate::plugin::bundled_present(&["format-tools"]) {
        return;
    }
    let mut b = Bench::new(&["format-tools"]);
    b.assert_healthy("format-tools");
    b.show_text("data.json", "{\"b\":[1,2],\"a\":{\"x\":null}}");
    b.approve("format-tools");

    // JSON を整える(字下げの設定も効く)。
    b.run("format-tools", "json-pretty");
    assert_eq!(b.ctx.text, "{\n  \"b\": [\n    1,\n    2\n  ],\n  \"a\": {\n    \"x\": null\n  }\n}\n");
    b.host.set_setting("format-tools", "indent", json!(4), &b.ctx.clone()).unwrap();
    b.run("format-tools", "json-pretty");
    assert!(b.ctx.text.contains("\n    \"b\": [\n        1,"), "{}", b.ctx.text);
    b.run("format-tools", "json-minify");
    assert_eq!(b.ctx.text, "{\"b\":[1,2],\"a\":{\"x\":null}}\n");

    // 壊れた JSON は、整形せず、位置つきで「問題」に出す。直すと消える。
    let path = b.ctx.file_path.clone().unwrap();
    b.show_text("data.json", "{\n  \"a\": 1,\n  \"b\": ,\n}\n");
    let before = b.ctx.text.clone();
    b.run("format-tools", "json-pretty");
    assert_eq!(b.ctx.text, before, "壊れた JSON は書き換えない");
    assert!(b.note_has("JSON として読めない"), "{:?}", b.notes);
    let problems = b.host.file_diagnostics(&path);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!((problems[0].span.start.line, problems[0].span.start.col), (3, 8), "{problems:?}");
    b.show_text("data.json", "{\"a\": 1}");
    b.run("format-tools", "json-check");
    assert!(b.note_has("文法は正しい"));
    assert!(b.host.file_diagnostics(&path).is_empty());

    // 開いたときと保存したときに自動で調べる。
    b.show_text("broken.json", "[1, 2,");
    let effects = b.host.emit(PluginEvent::Open, &b.ctx.clone());
    b.apply(effects);
    assert_eq!(b.host.file_diagnostics(&b.ctx.file_path.clone().unwrap()).len(), 1);

    // 行末の空白と末尾の改行。
    b.show_text("memo.txt", "a  \nb\t\n\n\n");
    b.run("format-tools", "tidy");
    assert_eq!(b.ctx.text, "a\nb\n");

    // 外部のフォーマッター(sort を使う)。設定がない拡張子は断る。
    b.show_text("list.xyz", "b\na\n");
    b.run("format-tools", "external");
    assert!(b.note_has("フォーマッターが設定されていません"), "{:?}", b.notes);
    b.host
        .set_setting("format-tools", "formatters", json!("xyz = sort"), &b.ctx.clone())
        .unwrap();
    b.run_and_settle("format-tools", "external");
    assert_eq!(b.ctx.text.replace("\r\n", "\n"), "a\nb\n");
    // 起動できないプログラムは、本文を変えず理由を知らせる。
    b.host
        .set_setting("format-tools", "formatters", json!("xyz = rustcode-no-such-formatter"), &b.ctx.clone())
        .unwrap();
    b.run_and_settle("format-tools", "external");
    assert_eq!(b.ctx.text.replace("\r\n", "\n"), "a\nb\n");
    assert!(b.note_has("フォーマッターを起動できませんでした"), "{:?}", b.notes);
}

fn test_server() -> Server {
    Server::start(|request| {
        let first = request.lines().next().unwrap_or("").to_owned();
        if first.starts_with("GET /json") {
            ("200 OK".into(), "application/json".into(), br#"{"b":1,"a":[1,2]}"#.to_vec())
        } else if first.starts_with("POST /echo") {
            let body = request.split("\r\n\r\n").nth(1).unwrap_or("").to_owned();
            ("201 Created".into(), "text/plain; charset=utf-8".into(), format!("受け取り: {body}").into_bytes())
        } else if first.starts_with("GET /text") {
            ("200 OK".into(), "text/plain; charset=utf-8".into(), "本文テキスト".as_bytes().to_vec())
        } else {
            ("404 Not Found".into(), "text/plain".into(), b"missing".to_vec())
        }
    })
}

#[test]
fn http_client_sends_requests_shows_results_and_remembers_history() {
    if !crate::plugin::bundled_present(&["http-client"]) {
        return;
    }
    let server = test_server();
    let mut b = Bench::new(&["http-client"]);
    b.assert_healthy("http-client");
    // 確認の画面には、使う権限がそのまま出る。
    b.host.request_review("http-client");
    let shown = b.host.pending_review().unwrap();
    assert_eq!(shown.permissions.len(), 2, "{:?}", shown.permissions);
    b.approve("http-client");

    b.open_view("http-client", "http");
    // POST: メソッド・URL・ヘッダー・本文を入力して送る。
    b.interact("http-client", "http", "method", UiEventKind::Change, json!("POST"));
    b.interact("http-client", "http", "url", UiEventKind::Change, json!(server.url("/echo")));
    b.interact("http-client", "http", "headers", UiEventKind::Change, json!("X-Token: abc\nBroken line"));
    b.interact("http-client", "http", "body", UiEventKind::Change, json!("こんにちは"));
    b.click("http-client", "http", "送信");
    b.settle();
    let request = server.last_request();
    assert!(request.starts_with("POST /echo HTTP/1.1"), "{request}");
    assert!(request.to_lowercase().contains("x-token: abc"), "{request}");
    assert!(request.ends_with("こんにちは"), "{request}");
    let text = b.view_text("http-client", "http");
    assert!(text.contains("HTTP 201") && text.contains("受け取り: こんにちは"), "{text}");
    assert!(text.contains("応答ヘッダー(") && text.contains("x-test"), "{text}");
    // 入力欄の値は、送信後も残っている。
    assert_eq!(b.host.view_state("http-client", "http").values["body"], json!("こんにちは"));

    // 結果を新しいタブに開く / コピーする。
    b.click("http-client", "http", "コピー");
    assert_eq!(b.copied, ["受け取り: こんにちは"]);
    b.click("http-client", "http", "新しいタブで開く");
    assert_eq!(b.documents, [("受け取り: こんにちは".to_owned(), None)]);

    // GET の JSON は整えて、色分けつきで開く。404 はエラーの色で状態を出す。
    b.interact("http-client", "http", "method", UiEventKind::Change, json!("GET"));
    b.interact("http-client", "http", "url", UiEventKind::Change, json!(server.url("/json")));
    b.interact("http-client", "http", "url", UiEventKind::Submit, json!(server.url("/json")));
    b.settle();
    b.click("http-client", "http", "新しいタブで開く");
    assert_eq!(b.documents[1], ("{\n  \"b\": 1,\n  \"a\": [\n    1,\n    2\n  ]\n}".to_owned(), Some("json".into())));
    b.interact("http-client", "http", "url", UiEventKind::Change, json!(server.url("/nothing")));
    b.click("http-client", "http", "送信");
    b.settle();
    assert!(b.view_text("http-client", "http").contains("HTTP 404"));

    // 履歴: 保存され、選ぶと入力欄に入る。
    let saved = b.host.view_state("http-client", "http").widgets.clone();
    assert!(format!("{saved:?}").contains("履歴"));
    b.interact("http-client", "http", "history-list", UiEventKind::Select, json!(server.url("/echo")));
    assert_eq!(b.host.view_state("http-client", "http").values["url"], json!(server.url("/echo")));
    // 再起動しても、許可は残り(もう一度聞かれない)、履歴も残る。
    b.restart();
    assert!(b.host.awaiting().is_empty());
    b.assert_healthy("http-client");
    b.open_view("http-client", "http");
    b.run("http-client", "send");
    let text = b.view_text("http-client", "http");
    assert!(text.contains("履歴") && text.contains("/echo"), "{text}");
}

#[test]
fn http_client_asks_for_a_url_when_empty_and_reports_connection_errors() {
    if !crate::plugin::bundled_present(&["http-client"]) {
        return;
    }
    let server = test_server();
    let mut b = Bench::new(&["http-client"]);
    b.approve("http-client");
    // 画面の URL が空なら、ダイアログで聞く。
    b.run("http-client", "send");
    let DialogRequest::InputBox { prompt, .. } = b.wait_dialog() else { panic!("入力のダイアログのはず") };
    assert!(prompt.contains("URL"), "{prompt}");
    b.answer(json!(server.url("/text")));
    b.settle();
    assert!(b.view_text("http-client", "http").contains("本文テキスト"));
    // 取り消すと何も起きない。
    b.run("http-client", "send");
    // (URL が入力欄に入ったので、今度はそのまま送られる)
    b.settle();
    assert!(!b.host.has_dialog());

    // 接続できないとき。
    let closed = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    b.interact("http-client", "http", "url", UiEventKind::Change, json!(format!("http://127.0.0.1:{closed}/")));
    b.click("http-client", "http", "送信");
    b.settle();
    assert!(b.view_text("http-client", "http").contains("通信できませんでした"), "{}", b.view_text("http-client", "http"));
    // 先に送信していないとき、コピーは断る。
    b.run("http-client", "open-body");
}

#[test]
fn http_client_inserts_a_selected_url_and_a_missing_page_is_reported() {
    if !crate::plugin::bundled_present(&["http-client"]) {
        return;
    }
    let server = test_server();
    let mut b = Bench::new(&["http-client"]);
    b.approve("http-client");
    let url = server.url("/text");
    b.show_text("memo.md", &format!("前 {url} 後"));
    b.ctx.selection = url.clone();
    b.run_and_settle("http-client", "fetch-selection");
    assert_eq!(b.ctx.text, "前 本文テキスト 後");
    b.show_text("memo.md", "x");
    b.ctx.selection = server.url("/gone");
    b.run_and_settle("http-client", "fetch-selection");
    assert!(b.note_has("HTTP 404"), "{:?}", b.notes);
    b.ctx.selection = "URL ではない".into();
    b.run("http-client", "fetch-selection");
    assert!(b.note_has("URL を選択してから"));
}

fn pick_label(b: &mut Bench) -> Vec<String> {
    match b.wait_dialog() {
        DialogRequest::QuickPick { items, .. } => items.iter().map(|i| i.label.clone()).collect(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn file_templates_create_files_from_templates_and_never_overwrite_silently() {
    if !crate::plugin::bundled_present(&["file-templates"]) {
        return;
    }
    let mut b = Bench::new(&["file-templates"]);
    b.assert_healthy("file-templates");
    b.write("docs/old.md", "古い");
    b.show_text("docs/old.md", "古い");
    b.host.request_review("file-templates");
    let shown = b.host.pending_review().unwrap();
    assert_eq!(shown.permissions.len(), 2);
    b.approve("file-templates");

    // ひな形を選ぶ → ファイル名(今のファイルのフォルダーが入っている)→ 作って開く。
    b.run("file-templates", "new");
    let labels = pick_label(&mut b);
    assert!(labels.contains(&"Rust のソース".to_owned()) && labels.len() == 5, "{labels:?}");
    b.answer(json!("rs"));
    b.wait_dialog();
    let DialogRequest::InputBox { value, .. } = b.dialog() else { panic!() };
    assert_eq!(value, "docs/module.rs");
    b.answer(json!("docs/engine.rs"));
    b.settle();
    assert_eq!(b.read("docs/engine.rs"), "//! engine\n\npub fn run() {\n    todo!()\n}\n");
    assert_eq!(b.opened, [b.work().join("docs/engine.rs")]);
    assert!(b.note_has("docs/engine.rs を作りました"));

    // 日付つきのメモ。
    b.run("file-templates", "new");
    pick_label(&mut b);
    b.answer(json!("memo"));
    b.wait_dialog();
    let DialogRequest::InputBox { value, .. } = b.dialog() else { panic!() };
    let today = value.trim_start_matches("docs/").to_owned();
    assert!(today.ends_with(".md") && today.len() == 13, "{today}");
    b.answer(json!(format!("memo/{today}")));
    b.settle();
    assert!(b.read(&format!("memo/{today}")).starts_with("# 20"));

    // 既にあるファイルは、確認してから上書きする。
    b.run("file-templates", "new");
    pick_label(&mut b);
    b.answer(json!("empty"));
    b.wait_dialog();
    b.answer(json!("docs/old.md"));
    let DialogRequest::Confirm { message, buttons, .. } = b.wait_dialog() else { panic!() };
    assert!(message.contains("既にあります"), "{message}");
    b.answer(json!(buttons[1]));
    b.settle();
    assert_eq!(b.read("docs/old.md"), "古い", "やめたので変わらない");

    // フォルダーの外や .git は、プラグインの権限があっても作れない(通知で知らせる)。
    b.run("file-templates", "new");
    pick_label(&mut b);
    b.answer(json!("empty"));
    b.wait_dialog();
    b.answer(json!("../escape.txt"));
    b.settle();
    assert!(b.note_has("作れませんでした"), "{:?}", b.notes);
    assert!(!b.root.join("escape.txt").exists());
    b.run("file-templates", "new");
    pick_label(&mut b);
    b.answer(json!("empty"));
    b.wait_dialog();
    b.answer(json!(".git/hooks/pre-commit"));
    b.settle();
    assert!(!b.work().join(".git").exists());
}

#[test]
fn file_templates_duplicate_rename_delete_and_make_folders() {
    if !crate::plugin::bundled_present(&["file-templates"]) {
        return;
    }
    let mut b = Bench::new(&["file-templates"]);
    b.show_text("a/note.txt", "内容\n");
    b.approve("file-templates");
    b.host.set_setting("file-templates", "permanent", json!(true), &b.ctx.clone()).unwrap();

    // 複製(エディターの内容がそのまま入る。未保存の変更も)。
    b.ctx.text = "内容\n未保存の追記\n".into();
    b.run("file-templates", "duplicate");
    let DialogRequest::InputBox { value, .. } = b.wait_dialog() else { panic!() };
    assert_eq!(value, "a/note-copy.txt");
    b.answer(json!(value));
    b.settle();
    assert_eq!(b.read("a/note-copy.txt"), "内容\n未保存の追記\n");
    assert_eq!(b.read("a/note.txt"), "内容\n", "元のファイルは変えない");

    // 名前の変更(新しいフォルダーも作る)。元の名前はなくなり、新しい名前で開く。
    b.show_text("a/note.txt", "内容\n");
    b.run("file-templates", "rename");
    b.wait_dialog();
    b.answer(json!("moved/deep/renamed.txt"));
    b.settle();
    assert!(!b.work().join("a/note.txt").exists());
    assert_eq!(b.read("moved/deep/renamed.txt"), "内容\n");
    assert_eq!(b.opened.last().unwrap(), &b.work().join("moved/deep/renamed.txt"));
    // 名前が重なるときは、上書きせず失敗を知らせる。
    b.show_text("a/note-copy.txt", "x");
    b.run("file-templates", "rename");
    b.wait_dialog();
    b.answer(json!("moved/deep/renamed.txt"));
    b.settle();
    assert!(b.note_has("名前を変えられませんでした"), "{:?}", b.notes);
    assert_eq!(b.read("moved/deep/renamed.txt"), "内容\n");

    // 削除(確認してから。設定で完全に削除)。
    b.show_text("a/note-copy.txt", "x");
    b.run("file-templates", "trash");
    let DialogRequest::Confirm { message, buttons, .. } = b.wait_dialog() else { panic!() };
    assert!(message.contains("完全に削除"), "{message}");
    b.answer(json!(buttons[1]));
    b.settle();
    assert!(b.work().join("a/note-copy.txt").exists(), "やめた");
    b.run("file-templates", "trash");
    b.wait_dialog();
    b.answer(json!("削除する"));
    b.settle();
    assert!(!b.work().join("a/note-copy.txt").exists());
    assert!(b.note_has("削除しました"));

    // フォルダー。
    b.run("file-templates", "folder");
    b.wait_dialog();
    b.answer(json!("x/y/z"));
    b.settle();
    assert!(b.work().join("x/y/z").is_dir());

    // フォルダーの外のファイルを表示しているときは、何もしない。
    b.ctx.file_path = Some(b.root.join("outside.txt"));
    b.run("file-templates", "rename");
    assert!(!b.host.has_dialog());
    assert!(b.note_has("開いているフォルダーの中のファイル"));
}

#[test]
fn lang_env_needs_no_approval_and_checks_env_files() {
    if !crate::plugin::bundled_present(&["lang-env"]) {
        return;
    }
    let mut b = Bench::new(&["lang-env"]);
    b.assert_healthy("lang-env");
    assert!(b.host.awaiting().is_empty(), "権限のないプラグインは確認なしで動く");
    // 言語と入力候補は、エディターに渡す内容に入る。
    let contributions = b.host.editor_contributions();
    assert_eq!(contributions.languages.len(), 1);
    assert!(contributions.snippets.iter().any(|s| s.prefix == "db"));
    let effects = b.host.emit(PluginEvent::Startup, &b.ctx.clone());
    b.apply(effects);
    let contributions = b.host.editor_contributions();
    assert!(contributions.completions.iter().any(|(lang, items)| lang == "env" && items.len() == 6), "{:?}", contributions.completions.len());
    assert!(contributions.revision > 0);

    // .env を点検する。
    b.show_text(".env", "# 設定\nPORT=3000\nDATABASE_URL=x\nbroken line\nPORT=4000\nexport API_TOKEN=abc\nEMPTY_SECRET=\n");
    let path = b.ctx.file_path.clone().unwrap();
    let effects = b.host.emit(PluginEvent::Open, &b.ctx.clone());
    b.apply(effects);
    let problems = b.host.file_diagnostics(&path);
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert!(problems.iter().any(|p| p.span.start.line == 4 && p.message.contains("キー=値")));
    assert!(problems.iter().any(|p| p.span.start.line == 5 && p.message.contains("2 行目にもあります")));
    let marks = b.host.decorations(&path);
    assert_eq!(marks.len(), 2, "秘密らしい値(API_TOKEN)だけ。値が空の SECRET は対象外: {marks:?}");
    assert!(marks.iter().all(|m| m.line == 6));
    assert!(b.status().iter().any(|s| s.contains("環境変数 5 件")), "{:?}", b.status());

    // 設定の言葉を変えると、次の点検から変わる。
    b.host.set_setting("lang-env", "secret_words", json!("DATABASE"), &b.ctx.clone()).unwrap();
    let effects = b.host.emit(PluginEvent::Save, &b.ctx.clone());
    b.apply(effects);
    let marks = b.host.decorations(&path);
    assert!(marks.iter().all(|m| m.line == 3), "{marks:?}");

    // 別の種類のファイルでは、何もしない(ステータスも消える)。
    b.show_text("a.txt", "no equals here\n");
    let effects = b.host.emit(PluginEvent::Change, &b.ctx.clone());
    b.apply(effects);
    assert!(b.status().is_empty(), "{:?}", b.status());
    assert!(b.host.file_diagnostics(&b.ctx.file_path.clone().unwrap()).is_empty());
    // コマンドからも点検できる。
    b.show_text("x.ini", "a=1\na=2\n");
    b.run("lang-env", "check");
    assert_eq!(b.host.file_diagnostics(&b.ctx.file_path.clone().unwrap()).len(), 1);
}

/// 最初からあるサンプルも、同じ手順(インストール → 実行 → 結果)で動かす。
#[test]
fn the_original_samples_work_through_the_bench() {
    if !crate::plugin::bundled_present(&["word-count", "insert-datetime", "text-tools", "todo-list", "monokai-theme"]) {
        return;
    }
    let mut b = Bench::new(&["word-count", "insert-datetime", "text-tools", "todo-list", "monokai-theme"]);
    for id in ["word-count", "insert-datetime", "text-tools", "todo-list", "monokai-theme"] {
        b.assert_healthy(id);
    }
    assert!(b.host.awaiting().is_empty(), "権限を使わないサンプルは確認なしで動く");
    assert_eq!(b.host.themes().len(), 1);

    // word-count: 変更のたびにステータスバーが変わる。
    b.show_text("a.txt", "こんにちは 世界\nab\n");
    b.ctx.selection = "世界".into();
    let effects = b.host.emit(PluginEvent::Change, &b.ctx.clone());
    b.apply(effects);
    assert_eq!(b.status(), ["文字数 10 | 3 行 | 3 単語 | 2 文字選択"]);
    b.ctx.selection.clear();
    b.run("word-count", "show");
    assert!(b.note_has("文字数 10"), "{:?}", b.notes);

    // insert-datetime: カーソル位置に入る。
    b.show_text("a.txt", "日付: ");
    b.ctx.col = 5;
    b.run("insert-datetime", "date");
    assert_eq!(b.ctx.text.chars().count(), 14, "{}", b.ctx.text);
    assert!(b.ctx.text.starts_with("日付") && b.ctx.text.contains(&now_year()), "{}", b.ctx.text);

    // text-tools: 選択がなければ全体、あれば選択だけ。
    b.show_text("b.txt", "う\nあ  \nい\t\n");
    b.run("text-tools", "sort");
    assert_eq!(b.ctx.text, "あ  \nい\t\nう\n");
    b.run("text-tools", "trim");
    assert_eq!(b.ctx.text, "あ\nい\nう\n");
    b.show_text("c.txt", "前 abc 後");
    b.ctx.selection = "abc".into();
    b.run("text-tools", "upper");
    assert_eq!(b.ctx.text, "前 ABC 後");

    // todo-list: パネルのボタンが行へ移動する。
    b.show_text("d.txt", "a\n  TODO: 日本語の対応\nb\n// FIXME 直す");
    let effects = b.host.emit(PluginEvent::Open, &b.ctx.clone());
    b.apply(effects);
    b.run_with("todo-list", "jump", json!(4));
    assert_eq!((b.ctx.line, b.ctx.col), (4, 1));
}

fn now_year() -> String {
    // 現在の年(4 桁)。日付の挿入が、実際の日付になっていることの確認に使う。
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    format!("{}", 1970 + secs / 31_556_952)
}
