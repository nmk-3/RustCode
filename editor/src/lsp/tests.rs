use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui;
use serde_json::json;

use super::discover::{ServerKind, ServerSpec, language_of};
use super::process::{Program, read_message, write_message};
use super::text::{LineIndex, LineShift, chars_of_utf16, key, path_to_uri, uri_to_path};
use super::*;

/// テストごとの作業フォルダー。サーバーのビルド先も一緒に消す。
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("rustcode-lsp-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        crate::paths::remove_dir_retrying(&self.0);
        let _ = std::fs::remove_dir_all(super::discover::cargo_target_dir(&self.0));
    }
}

#[test]
fn utf16_columns_become_char_columns() {
    let line = "let 挨拶 = \"😀é\"; x";
    let lines = LineIndex::new("一行目\n\nlet 挨拶 = \"😀é\"; x");
    assert_eq!(lines.count(), 3);
    assert_eq!(lines.line(2), line);
    for (chars, c) in line.char_indices().map(|(_, c)| c).enumerate() {
        let utf16: usize = line.chars().take(chars).map(char::len_utf16).sum();
        assert_eq!(chars_of_utf16(line, utf16 as u32), chars, "{c}");
        let pos = Pos { line: 3, col: chars + 1 };
        assert_eq!(lines.lsp(pos), (2, utf16 as u32));
        assert_eq!(lines.pos(2, utf16 as u32), pos);
    }
    // x は絵文字の後ろなので、UTF-16 では 1 つ多い。
    let x = line.chars().count();
    assert_eq!(lines.lsp(Pos { line: 3, col: x }), (2, x as u32));
    // サロゲートペアの途中と、範囲外。
    assert_eq!(chars_of_utf16("😀a", 1), 0);
    assert_eq!(chars_of_utf16("ab", 99), 2);
    assert_eq!(lines.pos(99, 0), Pos { line: 3, col: line.chars().count() + 1 });
    assert_eq!(lines.lsp(Pos { line: 99, col: 1 }), (2, 0));
    assert_eq!(LineIndex::new("a\r\nb").line(0), "a");
    assert_eq!(LineIndex::unknown().pos(4, 7), Pos { line: 5, col: 8 });
}

#[test]
fn line_shifts_follow_edits() {
    let at = |line| Pos { line, col: 3 };
    let inserted = LineShift::between("a\nb\nc", "a\nnew\nnew\nb\nc");
    assert_eq!([inserted.apply(at(1)), inserted.apply(at(2)), inserted.apply(at(3))], [at(1), at(4), at(5)]);
    let removed = LineShift::between("a\nb\nc\nd", "a\nd");
    assert_eq!([removed.apply(at(1)), removed.apply(at(3)), removed.apply(at(4))], [at(1), at(2), at(2)]);
    let edited = LineShift::between("a\nb\nc", "a\nbb\nc");
    assert_eq!([edited.apply(at(2)), edited.apply(at(3))], [at(2), at(3)]);
    // 同じ行が続いていても、数が合う。
    let repeated = LineShift::between("x\nx\ny", "x\nx\nx\ny");
    assert_eq!(repeated.apply(at(3)), at(4));
}

#[cfg(unix)]
#[test]
fn native_paths_round_trip_through_uris() {
    use std::os::unix::ffi::OsStringExt;
    for path in [
        PathBuf::from("/work/src/Main.rs"),
        PathBuf::from(r"/home/日本語/a #1%\name.rs"),
        PathBuf::from(std::ffi::OsString::from_vec(b"/tmp/name\xff.rs".to_vec())),
    ] {
        let uri = path_to_uri(&path);
        assert!(uri.starts_with("file:///") && !uri.contains(' ') && !uri.contains('\\'), "{uri}");
        assert_eq!(uri_to_path(&uri), Some(path));
    }
    assert_eq!(uri_to_path("file://localhost/tmp/a.rs"), Some(PathBuf::from("/tmp/a.rs")));
    assert!(uri_to_path("file://other-host/tmp/a.rs").is_none());
    assert!(uri_to_path("file:///tmp/a%f.rs").is_none());
    assert_ne!(key(Path::new("/src/Main.rs")), key(Path::new("/src/main.rs")));
    assert_ne!(key(Path::new("/src/a%20.rs")), key(Path::new("/src/a .rs")));
    assert_ne!(key(Path::new(r"/src/a\b.rs")), key(Path::new("/src/a/b.rs")));
}

#[cfg(windows)]
#[test]
fn paths_round_trip_through_uris() {
    for path in [r"C:\work\src\main.rs", r"D:\日本語 フォルダー\a b#1%.rs", r"\\server\share\x.rs"] {
        let uri = path_to_uri(Path::new(path));
        assert!(uri.starts_with("file://") && !uri.contains(' ') && !uri.contains('\\'), "{uri}");
        assert_eq!(uri_to_path(&uri).unwrap(), PathBuf::from(path), "{uri}");
    }
    assert_eq!(uri_to_path("file:///d%3A/a/b.rs").unwrap(), PathBuf::from(r"D:\a\b.rs"));
    assert_eq!(path_to_uri(Path::new(r"\\?\c:\a.rs")), "file:///C:/a.rs");
    assert!(uri_to_path("untitled:1").is_none());
    assert_eq!(uri_to_path("file://localhost/C:/a.rs").unwrap(), PathBuf::from(r"C:\a.rs"));
    assert_eq!(key(Path::new(r"C:\A\B.rs")), key(Path::new(r"c:/a/b.rs")));
}

#[test]
fn an_overlong_header_line_is_rejected() {
    let bytes = format!("X: {}\r\nContent-Length: 2\r\n\r\n{{}}", "a".repeat(9000));
    assert!(read_message(&mut BufReader::new(bytes.as_bytes())).is_err());
}

#[test]
fn messages_are_framed_by_content_length() {
    let mut bytes = Vec::new();
    write_message(&mut bytes, &json!({"method": "a", "params": "日本語"})).unwrap();
    write_message(&mut bytes, &json!({"id": 2})).unwrap();
    let mut reader = BufReader::with_capacity(5, bytes.as_slice());
    assert_eq!(read_message(&mut reader).unwrap()["params"], "日本語");
    assert_eq!(read_message(&mut reader).unwrap()["id"], 2);
    assert!(read_message(&mut reader).is_err());
    for broken in ["Content-Length: x\r\n\r\n{}", "Content-Length: 9\r\n\r\n{}", "Content-Length: 2\r\n\r\n}{"] {
        assert!(read_message(&mut broken.as_bytes()).is_err(), "{broken}");
    }
}

#[test]
fn completion_results_are_converted() {
    let lines = LineIndex::new("let 😀 = x.pu");
    let range = |a, b| json!({"start": {"line": 0, "character": a}, "end": {"line": 0, "character": b}});
    let result = json!({"isIncomplete": true, "items": [
        {"label": "push", "kind": 2, "insertTextFormat": 2, "sortText": "a", "data": {"n": 1},
         "labelDetails": {"detail": "(..)", "description": "fn(&mut self)"},
         "textEdit": {"newText": "push($0)", "insert": range(11, 13), "replace": range(11, 13)}},
        {"label": "old", "tags": [1], "documentation": {"kind": "markdown", "value": "doc"},
         "additionalTextEdits": [{"range": range(0, 0), "newText": "use a;\r\n"}]},
        {"nolabel": true},
    ]});
    let (items, incomplete) = protocol::completion(result, &lines, true);
    assert!(incomplete);
    assert_eq!(items.len(), 2);
    let push = &items[0];
    assert_eq!((push.insert_text.as_str(), push.snippet, push.detail.as_str()), ("push($0)", true, "fn(&mut self)"));
    // 絵文字の後ろなので、文字の列は UTF-16 より 1 小さい。
    assert_eq!(push.replace.unwrap().start, Pos { line: 1, col: 11 });
    assert!(push.data.is_some());
    assert!(items[1].deprecated);
    assert_eq!(items[1].documentation, "doc");
    assert_eq!(items[1].extra_edits[0].new_text, "use a;\n");
    let unicode = LineIndex::new("😀 print");
    let ordinary = protocol::completion_item(json!({"label":"println",
        "textEdit":{"newText":"println","range":range(3,8)}}), &unicode, false).unwrap();
    let insert = protocol::completion_item(json!({"label":"println",
        "textEdit":{"newText":"println","insert":range(3,6),"replace":range(3,8)}}), &unicode, false).unwrap();
    assert_eq!(ordinary.replace.unwrap().end.col, 8);
    assert_eq!(insert.replace.unwrap().end.col, 6);
    let (items, incomplete) = protocol::completion(json!([{"label": "x"}]), &lines, false);
    assert!(!incomplete && items[0].data.is_none() && items[0].insert_text == "x");
    assert!(protocol::completion(serde_json::Value::Null, &lines, false).0.is_empty());
}

#[test]
fn other_results_are_converted() {
    let lines = LineIndex::new("abc\ndef");
    let range = json!({"start": {"line": 1, "character": 0}, "end": {"line": 1, "character": 3}});
    let hover = protocol::hover(&json!({"contents": [{"language": "rust", "value": "x"}, "y"]}), &lines);
    assert_eq!(hover.unwrap().contents, "```rust\nx\n```\n\n---\n\ny");
    assert!(protocol::hover(&json!({"contents": ""}), &lines).is_none());
    assert!(protocol::hover(&serde_json::Value::Null, &lines).is_none());

    let one = protocol::locations(&json!({"uri": "file:///C:/a", "range": range}));
    let link = protocol::locations(&json!([{"targetUri": "file:///C:/b", "targetRange": range}]));
    assert_eq!((one[0].0.as_str(), link[0].0.as_str()), ("file:///C:/a", "file:///C:/b"));
    assert!(protocol::locations(&serde_json::Value::Null).is_empty());

    let help = protocol::signature_help(&json!({
        "activeSignature": 0, "activeParameter": 1,
        "signatures": [{"label": "f(😀: a, 値: b)", "parameters": [{"label": [2, 7]}, {"label": [9, 13]}]}],
    }))
    .unwrap();
    assert_eq!(help.active, Some((8, 12)));
    assert_eq!(help.label.chars().skip(8).take(4).collect::<String>(), "値: b");
    assert!(protocol::signature_help(&json!({"signatures": []})).is_none());

    let found = protocol::diagnostics(
        &json!([
            {"range": range, "severity": 2, "message": "w", "code": 12, "tags": [1]},
            {"range": range, "severity": 1, "message": "e", "code": "E1", "source": "rustc"},
        ]),
        &lines,
    );
    assert_eq!((found[0].message.as_str(), found[0].code.as_str()), ("e", "E1"));
    assert!(found[1].unnecessary && found[1].code == "12");
}

#[test]
fn files_are_matched_to_servers() {
    let kind = |name: &str| language_of(Path::new(name)).map(|l| (l.0, l.1));
    assert_eq!(kind("a.RS"), Some((ServerKind::Rust, "rust")));
    assert_eq!(kind("a.tsx"), Some((ServerKind::TypeScript, "typescriptreact")));
    assert_eq!(kind("a.py"), Some((ServerKind::Python, "python")));
    assert_eq!(kind("a.hpp"), Some((ServerKind::Clang, "cpp")));
    assert_eq!(kind("a.txt"), None);
    assert_eq!(kind("Makefile"), None);
}

fn fake(program: &str, args: &[&str]) -> ServerSpec {
    ServerSpec {
        kind: ServerKind::Rust,
        name: "fake",
        program: Program {
            program: program.into(),
            args: args.iter().map(|&a| a.to_owned()).collect(),
            env: Vec::new(),
        },
    }
}

/// `done` が true になるまで毎回 `poll` する。
fn poll_until(
    service: &mut LanguageService,
    seconds: u64,
    mut done: impl FnMut(&mut LanguageService, &[LspEvent]) -> bool,
) -> bool {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(seconds) {
        let events = service.poll(None);
        if done(service, &events) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

#[test]
fn lsp_only_admits_documents_of_the_current_workspace() {
    let temp = TempDir::new("workspace-membership");
    let root = temp.0.join("project");
    let neighbor = temp.0.join("project-extra");
    for dir in [&root, &neighbor] {
        std::fs::create_dir(dir).unwrap();
        std::fs::write(dir.join("main.rs"), "").unwrap();
    }
    let here = root.join("main.rs");
    let outside = neighbor.join("main.rs");
    let ctx = egui::Context::default();
    let mut service = LanguageService::default();
    service.specs.found.insert(ServerKind::Rust, fake("unused", &[]));
    service.configure(true, Some(&root), &ctx);
    assert!(service.handles(&here));
    assert!(!service.handles(&outside));
    assert!(!service.did_open(&outside, 1, "outside buffer"));
    assert!(service.docs.is_empty());
    assert!(service.did_open(&here, 1, "inside buffer"));
    assert_eq!(service.docs.len(), 1);
    service.configure(true, Some(&neighbor), &ctx);
    assert!(service.docs.is_empty(), "the next server must not replay the previous workspace");
    assert!(!service.handles(&here));
    assert!(service.handles(&outside));
}

#[cfg(unix)]
#[test]
fn lsp_rechecks_document_membership_for_links_before_accepting_text() {
    use std::os::unix::fs::symlink;
    let temp = TempDir::new("workspace-links");
    let root = temp.0.join("project");
    std::fs::create_dir(&root).unwrap();
    let here = root.join("local.rs");
    let outside = temp.0.join("outside.rs");
    for path in [&here, &outside] { std::fs::write(path, "").unwrap(); }
    let link = root.join("view.rs");
    symlink(&here, &link).unwrap();
    let mut service = LanguageService::default();
    service.configure(true, Some(&root), &egui::Context::default());
    service.specs.found.insert(ServerKind::Rust, fake("unused", &[]));
    assert!(service.handles(&link));
    service.did_open(&link, 1, "inside");
    std::fs::remove_file(&link).unwrap();
    symlink(&outside, &link).unwrap();
    // The UI's previous positive result cannot authorize new content.
    assert!(!service.did_change(&link, 2, "external buffer"));
    assert_eq!(service.docs[&key(&link)].text.as_str(), "inside");
    service.did_close(&link);
    service.did_open(&link, 1, "external buffer");
    assert!(service.docs.is_empty());
    std::fs::remove_file(&outside).unwrap();
    service.did_open(&link, 1, "dangling link");
    assert!(service.docs.is_empty());
}

#[cfg(windows)]
#[test]
fn lsp_workspace_membership_resolves_junctions() {
    let temp = TempDir::new("workspace-junction");
    let root = temp.0.join("project");
    let outside = temp.0.join("other");
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("main.rs"), "").unwrap();
    let link = root.join("linked");
    let junction = std::process::Command::new("cmd").args(["/C", "mklink", "/J"])
        .arg(&link).arg(&outside).output().unwrap();
    assert!(junction.status.success(), "{}", String::from_utf8_lossy(&junction.stderr));
    let mut service = LanguageService::default();
    service.configure(true, Some(&root), &egui::Context::default());
    service.did_open(&link.join("main.rs"), 1, "external buffer");
    assert!(service.docs.is_empty());
    std::fs::remove_dir(link).unwrap();
}

#[test]
fn without_discovery_or_a_folder_nothing_is_started() {
    let ctx = egui::Context::default();
    let mut service = LanguageService::default();
    let temp = TempDir::new("disabled");
    let file = temp.0.join("main.rs");
    let file = file.as_path();
    service.configure(true, Some(&temp.0), &ctx);
    assert!(!service.handles(file));
    service.specs.found.insert(ServerKind::Rust, fake("no-such-program", &[]));
    assert!(service.handles(file));
    service.configure(true, None, &ctx);
    assert!(!service.handles(file), "フォルダーを開いていなければ扱わない");
    service.configure(false, Some(&temp.0), &ctx);
    assert!(!service.handles(file));
    assert!(service.completion(file, Pos { line: 1, col: 1 }, None).is_none());
}

#[test]
fn a_server_that_cannot_start_is_reported_once() {
    let temp = TempDir::new("missing");
    let ctx = egui::Context::default();
    let mut service = LanguageService::default();
    service.configure(true, Some(&temp.0), &ctx);
    service.specs.found.insert(ServerKind::Rust, fake("rustcode-no-such-program", &[]));
    service.did_open(&temp.0.join("main.rs"), 1, "fn main() {}");
    let mut messages = Vec::new();
    poll_until(&mut service, 3, |_, events| {
        messages.extend(events.iter().filter_map(|e| match e {
            LspEvent::Message(m) => Some(m.clone()),
            _ => None,
        }));
        false
    });
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(service.servers.is_empty());
    assert_eq!(service.status(), Some("fake: Stopped"));
}

#[test]
fn a_crashing_server_is_restarted_and_then_given_up() {
    let temp = TempDir::new("crash");
    let ctx = egui::Context::default();
    let mut service = LanguageService::default();
    service.configure(true, Some(&temp.0), &ctx);
    #[cfg(windows)]
    let crashing = fake("cmd.exe", &["/c", "exit 3"]);
    #[cfg(unix)]
    let crashing = fake("/bin/sh", &["-c", "exit 3"]);
    service.specs.found.insert(ServerKind::Rust, crashing);
    service.did_open(&temp.0.join("main.rs"), 1, "fn main() {}");
    let mut messages = Vec::new();
    let gave_up = poll_until(&mut service, 40, |service, events| {
        messages.extend(events.iter().filter_map(|e| match e {
            LspEvent::Message(m) => Some(m.clone()),
            _ => None,
        }));
        service.slots.get(&ServerKind::Rust).is_some_and(|s| s.failed)
    });
    assert!(gave_up, "{:?}", service.status());
    assert_eq!(service.generation, MAX_CRASHES as u64);
    assert!(messages.iter().any(|m| m.contains("Restart")), "{messages:?}");
    // 手動の再起動でやり直せる。
    service.restart();
    service.poll(None);
    assert_eq!(service.generation, MAX_CRASHES as u64 + 1);
}

#[test]
fn a_silent_server_can_be_stopped() {
    let temp = TempDir::new("silent");
    let ctx = egui::Context::default();
    let mut service = LanguageService::default();
    service.configure(true, Some(&temp.0), &ctx);
    // 返事をせず、入力を読み続けるだけのプログラム。
    #[cfg(windows)]
    let silent = fake("cmd.exe", &["/c", "more > nul"]);
    #[cfg(unix)]
    let silent = fake("/bin/sh", &["-c", "cat > /dev/null"]);
    service.specs.found.insert(ServerKind::Rust, silent);
    service.did_open(&temp.0.join("main.rs"), 1, "fn main() {}");
    service.poll(None);
    assert_eq!(service.status(), Some("fake: Starting…"));
    std::thread::sleep(Duration::from_millis(200));
    let started = Instant::now();
    service.configure(false, Some(&temp.0), &ctx);
    assert!(service.servers.is_empty() && service.status().is_none());
    drop(service);
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn diagnostics_are_kept_per_file_and_move_with_edits() {
    let temp = TempDir::new("publish");
    let file = temp.0.join("main.rs");
    let closed = temp.0.join("other.rs");
    let ctx = egui::Context::default();
    let mut service = LanguageService::default();
    service.configure(true, Some(&temp.0), &ctx);
    service.did_open(&file, 1, "a\nlet 😀 = 1;\n");
    let range = |line| json!({"start": {"line": line, "character": 7}, "end": {"line": line, "character": 8}});
    let publish = |path: &Path, line: u32| {
        json!({"uri": path_to_uri(path), "diagnostics": [{"range": range(line), "severity": 1, "message": "m"}]})
    };
    service.publish(ServerKind::Rust, &publish(&file, 1), None);
    service.publish(ServerKind::Rust, &publish(&closed, 0), Some("let 😀 = 2;".into()));
    assert_eq!(service.counts(), (2, 0));
    // "let 😀 = " の後ろは、UTF-16 で 7、文字では 7 文字目(列 7)。
    assert_eq!(service.diagnostics(&file)[0].span.start, Pos { line: 2, col: 7 });
    assert_eq!(service.diagnostics(&closed)[0].span.start, Pos { line: 1, col: 7 });
    service.did_change(&file, 2, "a\n\n\nlet 😀 = 1;\n");
    assert_eq!(service.diagnostics(&file)[0].span.start, Pos { line: 4, col: 7 });
    let empty = json!({"uri": path_to_uri(&file), "diagnostics": []});
    service.publish(ServerKind::Rust, &empty, None);
    assert_eq!(service.counts(), (1, 0));
    assert_eq!(service.all_diagnostics().count(), 1);
}

/// 同梱の rust-analyzer を実際に起動して、ひととおり問い合わせる。
#[test]
fn rust_analyzer_answers_about_a_small_project() {
    if !discover::discover().iter().any(|s| s.kind == ServerKind::Rust) {
        eprintln!("rust-analyzer がないので省略");
        return;
    }
    let temp = TempDir::new("real");
    let root = temp.0.clone();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"tiny\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n",
    )
    .unwrap();
    let helper = root.join("src").join("helper.rs");
    std::fs::write(&helper, "/// 二つの数を足す😀\npub fn add(a: i32, b: i32) -> i32 { a + b }\n").unwrap();
    let main = root.join("src").join("main.rs");
    let text = "mod helper;\n\nfn main() {\n    let 挨拶 = \"こんにちは😀\"; let _数: i32 = 挨拶;\n    helper::add(1, 2);\n}\n";
    std::fs::write(&main, text).unwrap();

    let ctx = egui::Context::default();
    let mut service = LanguageService::default();
    service.enable_discovery();
    service.configure(true, Some(&root), &ctx);
    assert!(poll_until(&mut service, 30, |s, _| {
        s.configure(true, Some(&root), &ctx);
        s.handles(&main)
    }));
    service.did_open(&main, 1, text);

    // 絵文字と日本語の後ろの型の間違いが、正しい文字の列で届く。
    let wanted = text.lines().nth(3).unwrap().split("= 挨拶").next().unwrap().chars().count() + 3;
    let found = poll_until(&mut service, 180, |s, _| {
        s.diagnostics(&main).iter().any(|d| d.span.start == Pos { line: 4, col: wanted })
    });
    assert!(found, "{:?} {:?}", service.diagnostics(&main), service.status());
    assert!(service.counts().0 >= 1);
    assert!(poll_until(&mut service, 120, |s, _| s.is_ready(&main)));

    let wait = |service: &mut LanguageService, id: RequestId| -> LspEvent {
        let mut answer = None;
        poll_until(service, 60, |_, events| {
            answer = events
                .iter()
                .find(|e| match e {
                    LspEvent::Completion { id: i, .. }
                    | LspEvent::Resolved { id: i, .. }
                    | LspEvent::Hover { id: i, .. }
                    | LspEvent::Definition { id: i, .. }
                    | LspEvent::SignatureHelp { id: i, .. }
                    | LspEvent::Formatting { id: i, .. } => *i == id,
                    _ => false,
                })
                .cloned();
            answer.is_some()
        });
        answer.expect("返事がない")
    };

    // 5 行目の `add` の上。
    let on_add = Pos { line: 5, col: 13 };
    let id = service.definition(&main, on_add).expect("definition");
    let LspEvent::Definition { locations, .. } = wait(&mut service, id) else { panic!() };
    assert_eq!(key(&locations[0].path), key(&helper));
    assert_eq!(locations[0].span.start, Pos { line: 2, col: 8 });

    let id = service.hover(&main, on_add).expect("hover");
    let LspEvent::Hover { hover, .. } = wait(&mut service, id) else { panic!() };
    let contents = hover.expect("hover contents").contents;
    assert!(contents.contains("fn add") && contents.contains("足す😀"), "{contents}");

    let id = service.signature_help(&main, Pos { line: 5, col: 20 }).expect("signature");
    let LspEvent::SignatureHelp { help, .. } = wait(&mut service, id) else { panic!() };
    let help = help.expect("signature help");
    let (a, b) = help.active.expect("active parameter");
    assert_eq!(help.label.chars().skip(a).take(b - a).collect::<String>(), "b: i32");

    // 入力の途中(未保存)の本文で補完する。
    let edited = text.replace("helper::add(1, 2);", "let 名 = String::new(); 名.le");
    service.did_change(&main, 2, &edited);
    let caret = Pos { line: 5, col: edited.lines().nth(4).unwrap().chars().count() + 1 };
    let id = service.completion(&main, caret, None).expect("completion");
    let LspEvent::Completion { items, .. } = wait(&mut service, id) else { panic!() };
    let len = items.iter().find(|i| i.filter_text == "len").expect("len");
    assert_eq!(len.replace.map(|r| (r.start.col, r.end.col)), Some((caret.col - 2, caret.col)));

    // use の自動追加は、詳しく聞くと分かる。
    let edited = text.replace("helper::add(1, 2);", "HashMa");
    service.did_change(&main, 3, &edited);
    let id = service.completion(&main, Pos { line: 5, col: 11 }, None).expect("completion");
    let LspEvent::Completion { items, .. } = wait(&mut service, id) else { panic!() };
    let map = items.iter().find(|i| i.filter_text == "HashMap").expect("HashMap");
    let id = service.resolve(&main, map).expect("resolve");
    let LspEvent::Resolved { item, .. } = wait(&mut service, id) else { panic!() };
    let imports = item.expect("resolved").extra_edits;
    assert!(imports.iter().any(|e| e.new_text.contains("use std::collections::HashMap")), "{imports:?}");

    service.did_change(&main, 4, "fn main(){let a=1;}\n");
    let id = service.format(&main, 4, true).expect("format");
    let LspEvent::Formatting { edits, .. } = wait(&mut service, id) else { panic!() };
    assert!(!edits.is_empty());

    let started = Instant::now();
    drop(service);
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn nothing_is_started_until_the_folder_is_trusted() {
    let temp = TempDir::new("trust");
    let ctx = egui::Context::default();
    let mut service = LanguageService::default();
    service.require_trust();
    service.configure(true, Some(&temp.0), &ctx);
    #[cfg(windows)]
    let silent = fake("cmd.exe", &["/c", "more > nul"]);
    #[cfg(unix)]
    let silent = fake("/bin/sh", &["-c", "cat > /dev/null"]);
    service.specs.found.insert(ServerKind::Rust, silent);
    let file = temp.0.join("main.rs");
    assert!(!service.handles(&file));
    // 通知を受けても、起動はしない。
    service.did_open(&file, 1, "fn main() {}");
    let frame = |service: &mut LanguageService| {
        let mut output = ctx.run_ui(egui::RawInput::default(), |_| {
            service.poll(None);
        });
        output.textures_delta.clear();
    };
    frame(&mut service);
    assert!(service.servers.is_empty());
    assert_eq!(service.status(), Some("fake: Untrusted folder"));

    let store = temp.0.join("data").join("trusted.json");
    service.trust = crate::trust::Trust::load(Some(store.clone()));
    service.trust.grant(&temp.0).unwrap();
    assert!(service.handles(&file));
    service.poll(None);
    assert_eq!(service.servers.len(), 1);
    // 保存され、中のフォルダーも信頼される。ほかのフォルダーは信頼しない。
    let saved = crate::trust::Trust::load(Some(store));
    assert!(saved.trusted(&temp.0.join("src")));
    assert!(!saved.trusted(temp.0.parent().unwrap()));
}

#[test]
fn diagnostics_for_the_previous_version_use_the_previous_text() {
    let temp = TempDir::new("version");
    let file = temp.0.join("main.rs");
    let ctx = egui::Context::default();
    let mut service = LanguageService::default();
    service.configure(true, Some(&temp.0), &ctx);
    service.did_open(&file, 1, "😀😀 x");
    let doc = service.docs.get_mut(&key(&file)).unwrap();
    // 版 2 を送った後に、版 1 の診断が届いた。
    doc.previous = doc.sent.clone();
    doc.sent = Arc::new("追加\n😀😀 x".into());
    doc.text = doc.sent.clone();
    doc.version = 2;
    let range = json!({"start": {"line": 0, "character": 5}, "end": {"line": 0, "character": 6}});
    let params = json!({"uri": path_to_uri(&file), "version": 1,
        "diagnostics": [{"range": range, "severity": 1, "message": "m"}]});
    service.publish(ServerKind::Rust, &params, None);
    assert_eq!(service.diagnostics(&file)[0].span.start, Pos { line: 2, col: 4 });
}

#[test]
fn diagnostics_ignore_unmappable_and_out_of_order_versions_even_after_clear() {
    let temp = TempDir::new("stale-publish");
    let path = temp.0.join("main.rs");
    let mut service = LanguageService::default();
    service.configure(true, Some(&temp.0), &egui::Context::default());
    service.did_open(&path, 1, "abc");
    service.docs.get_mut(&key(&path)).unwrap().version = 3;
    let diagnostic = json!([{"range": {"start": {"line": 0, "character": 0},
        "end": {"line": 0, "character": 1}}, "message": "active"}]);
    let publish = |svc: &mut LanguageService, version: Value, diagnostics: Value| {
        svc.publish(ServerKind::Rust, &json!({"uri": path_to_uri(&path), "version": version,
            "diagnostics": diagnostics}), None);
    };
    publish(&mut service, json!(3), diagnostic.clone());
    publish(&mut service, json!(1), json!([]));
    assert_eq!(service.diagnostics(&path).len(), 1);
    publish(&mut service, json!(3), json!([]));
    publish(&mut service, json!(2), diagnostic.clone());
    publish(&mut service, json!(4), diagnostic.clone());
    assert!(service.diagnostics(&path).is_empty());
    publish(&mut service, Value::Null, diagnostic);
    assert_eq!(service.diagnostics(&path).len(), 1);
}

/// 起動が終わる前に止めても、終了は必ず知らされる(知らせがないと「起動中」のまま残る)。
#[cfg(windows)]
#[test]
fn a_server_killed_while_it_is_starting_still_reports_its_exit() {
    use super::process::{Incoming, Program, launch};
    let (events, inbox) = std::sync::mpsc::channel();
    let program = Program { program: "cmd.exe".into(), args: vec!["/c".into(), "more > nul".into()], env: Vec::new() };
    let null = serde_json::Value::Null;
    let link = launch(program, std::env::temp_dir(), null.clone(), null, 7, events, egui::Context::default());
    link.kill();
    let (generation, incoming) = inbox.recv_timeout(std::time::Duration::from_secs(10)).expect("no Exited");
    assert_eq!(generation, 7);
    assert!(matches!(incoming, Incoming::Exited { .. }));
}
