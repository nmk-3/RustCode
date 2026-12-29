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
    assert_eq!(key(Path::new(r"C:\A\B.rs")), key(Path::new(r"c:/A/B.rs")));
}

#[cfg(windows)]
#[test]
fn windows_keys_follow_actual_entry_spelling_without_unicode_folding() {
    let dir = crate::paths::TempDir::new("win-path-keys");
    let mixed = dir.file("Mixed.rs", "original");
    let alternate = dir.0.join("MIXED.RS");
    if alternate.exists() { assert_eq!(key(&mixed), key(&alternate)); }
    else { assert_ne!(key(&mixed), key(&alternate)); }
    let ordinary = dir.file("k.rs", "ordinary");
    let kelvin = dir.0.join("\u{212a}.rs");
    if !kelvin.exists() {
        std::fs::write(&kelvin, "distinct").unwrap();
        assert_ne!(key(&ordinary), key(&kelvin));
    }
    let hard = dir.0.join("another.rs");
    std::fs::hard_link(&ordinary, &hard).unwrap();
    assert_ne!(key(&ordinary), key(&hard));
    assert_ne!(key(&dir.0.join("Absent.rs")), key(&dir.0.join("absent.rs")));
    assert_eq!(key(&mixed), key(&uri_to_path(&path_to_uri(&mixed)).unwrap()));
}

#[cfg(windows)]
#[test]
fn windows_verbatim_keys_do_not_merge_win32_trimmed_or_device_names() {
    for (plain, verbatim) in [
        (r"C:\dir\name.", r"\\?\C:\dir\name."),
        (r"C:\dir\name ", r"\\?\C:\dir\name "),
        (r"C:\dir\.\name", r"\\?\C:\dir\.\name"),
        (r"C:\dir\..\name", r"\\?\C:\dir\..\name"),
        (r"C:\dir\NUL.txt", r"\\?\C:\dir\NUL.txt"),
    ] { assert_ne!(key(Path::new(plain)), key(Path::new(verbatim))); }
    assert_eq!(key(Path::new(r"\\server\share\name.rs")), key(Path::new(r"\\?\UNC\server\share\name.rs")));
    assert_ne!(key(Path::new(r"\\server\share\Name.rs")), key(Path::new(r"\\server\share\name.rs")));
    assert_ne!(key(Path::new(r"\\?\GLOBALROOT\Device\HarddiskVolume1\name.rs")), key(Path::new(r"GLOBALROOT\Device\HarddiskVolume1\name.rs")));
}

#[cfg(windows)]
#[test]
fn windows_case_sensitive_directory_keys_do_not_merge_case_twins() {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_CASE_SENSITIVE_INFO,
        FileCaseSensitiveInfo, SetFileInformationByHandle};
    let dir = crate::paths::TempDir::new("win-case-sensitive-keys");
    let handle = std::fs::OpenOptions::new().access_mode(0x100).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(&dir.0).unwrap();
    let info = FILE_CASE_SENSITIVE_INFO { Flags: 1 };
    // SAFETY: valid owned handle and a live, correctly sized FILE_CASE_SENSITIVE_INFO.
    let ok = unsafe { SetFileInformationByHandle(handle.as_raw_handle(), FileCaseSensitiveInfo,
        (&info as *const FILE_CASE_SENSITIVE_INFO).cast(), std::mem::size_of_val(&info) as u32) };
    drop(handle);
    if ok == 0 {
        eprintln!("case-sensitive fixture unsupported: {}", std::io::Error::last_os_error());
        return;
    }
    let upper = dir.file("Twin.rs", "upper");
    let lower = dir.0.join("twin.rs");
    let mut other = std::fs::OpenOptions::new().write(true).create_new(true).open(&lower).unwrap();
    std::io::Write::write_all(&mut other, b"lower").unwrap();
    drop(other);
    assert_ne!(key(&upper), key(&lower));
    assert_eq!(std::fs::read(&upper).unwrap(), b"upper");
    assert_eq!(std::fs::read(&lower).unwrap(), b"lower");
    assert_eq!(key(&upper), key(&uri_to_path(&path_to_uri(&upper)).unwrap()));
    assert_eq!(key(&lower), key(&uri_to_path(&path_to_uri(&lower)).unwrap()));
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
fn negotiated_sync_replaces_the_exact_previous_document_and_respects_save() {
    use protocol::DocumentSync;
    let full = DocumentSync::read(&json!(1));
    let legacy = DocumentSync::read(&Value::Null);
    assert_eq!(legacy.change_event("old", "new"), Some(json!({ "text": "new" })));
    assert_eq!(full.change_event("old", "new"), legacy.change_event("old", "new"));
    for old in ["", "a😀", "a\r\n日本😀", "a\r", "😀\n\n", "a\rb\n"] {
        let (line, character) = match old {
            "" => (0, 0),
            "a😀" => (0, 3),
            "a\r\n日本😀" => (1, 4),
            "a\r" => (1, 0),
            "😀\n\n" | "a\rb\n" => (2, 0),
            _ => unreachable!(),
        };
        let expected = Some(json!({
            "range": { "start": { "line": 0, "character": 0 }, "end": { "line": line, "character": character } },
            "text": "新😀",
        }));
        assert_eq!(DocumentSync::read(&json!(2)).change_event(old, "新😀"), expected);
        assert_eq!(DocumentSync::read(&json!({"openClose":true,"change":2})).change_event(old, "新😀"), expected);
    }
    let no_change = DocumentSync::read(&json!({"openClose":true,"change":0,"save":{"includeText":true}}));
    assert!(no_change.open_close && no_change.change_event("old", "new").is_none());
    assert_eq!(no_change.save_event("file:///test".into(), "新😀"), Some(json!({
        "textDocument": {"uri":"file:///test"}, "text":"新😀",
    })));
    let no_open = DocumentSync::read(&json!({"openClose":false,"change":2,"save":true}));
    assert!(!no_open.open_close && no_open.change_event("old", "new").is_none());
    assert_eq!(no_open.save_event("file:///test".into(), "not included"), Some(json!({"textDocument":{"uri":"file:///test"}})));
    for value in [json!(0), json!({"openClose":true,"change":0,"save":false}),
        json!({"change":2}), json!({"openClose":true}), json!(99)] {
        let absent = DocumentSync::read(&value);
        assert!(absent.change_event("old", "new").is_none());
        assert!(absent.save_event("file:///test".into(), "not sent").is_none());
    }
}

#[test]
fn only_the_advertised_utf16_position_encoding_is_accepted() {
    let accepts = protocol::utf16_positions;
    assert!(accepts(&json!({}), None));
    assert!(accepts(&json!({"positionEncoding":"utf-16"}), None));
    assert!(accepts(&json!({"offsetEncoding":"utf-16"}), Some(&json!("utf-16"))));
    for encoding in ["utf-8", "utf-32", "unknown"] {
        assert!(!accepts(&json!({"positionEncoding":encoding}), None));
        assert!(!accepts(&json!({"offsetEncoding":encoding}), None));
        assert!(!accepts(&json!({}), Some(&json!(encoding))));
    }
    assert!(!accepts(&json!({"positionEncoding":["utf-16","utf-8"]}), None));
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
    let (items, incomplete) = protocol::completion(result, &lines, true, Pos { line: 1, col: 13 });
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
        "textEdit":{"newText":"println","range":range(3,8)}}), &unicode, false, None).unwrap();
    let insert = protocol::completion_item(json!({"label":"println",
        "textEdit":{"newText":"println","insert":range(3,6),"replace":range(3,8)}}), &unicode, false, None).unwrap();
    assert_eq!(ordinary.replace.unwrap().end.col, 8);
    assert_eq!(insert.replace.unwrap().end.col, 6);
    let (items, incomplete) = protocol::completion(json!([{"label": "x"}]), &lines, false, Pos { line: 1, col: 13 });
    assert!(!incomplete && items[0].data.is_none() && items[0].insert_text == "x");
    assert!(protocol::completion(serde_json::Value::Null, &lines, false, Pos { line: 1, col: 13 }).0.is_empty());
}

#[test]
fn completion_response_bounds_preserve_normal_candidates_and_exact_insertions() {
    let text = "a".repeat(100_000);
    let lines = LineIndex::new(&text);
    let at = Pos { line: 1, col: 100_001 };
    let item = json!({"label":"answer","textEdit":{"newText":"answer","range":{
        "start":{"line":0,"character":100000},"end":{"line":0,"character":100000}}}});
    let (items, incomplete) = protocol::completion(json!(vec![item; 1000]), &lines, false, at);
    assert!(!incomplete && !items.is_empty() && items.len() <= 83);
    assert!(items.iter().all(|i| i.replace.unwrap().start == at && i.insert_text == "answer"));
    let at = Pos { line: 1, col: 1 };
    let ordinary = json!({"label":"option"});
    assert_eq!(protocol::completion(json!(vec![ordinary.clone(); 888]), &lines, false, at).0.len(), 888);
    assert_eq!(protocol::completion(json!(vec![ordinary; 5000]), &lines, false, at).0.len(), 4096);
    assert!(protocol::completion_item(json!({"label":"x".repeat(4097)}), &lines, false, Some(at)).is_none());
    let insert = "文".repeat(5000);
    let item = protocol::completion_item(json!({"label":"ok","insertText":insert,
        "detail":"文".repeat(10000),"documentation":"文".repeat(30000)}), &lines, false, Some(at)).unwrap();
    assert_eq!(item.insert_text, insert);
    assert!(item.detail.len() <= 8192 && item.documentation.len() <= 65536);
}

#[test]
fn completion_edits_require_exact_utf16_ranges_and_the_request_position() {
    let lines = LineIndex::new("😀 font-s\nnext");
    let at = Pos { line: 1, col: 9 };
    let p = |line, character| json!({"line": line, "character": character});
    let range = |a, b| json!({"start": p(0, a), "end": p(0, b)});
    let decode = |edit| protocol::completion_item(json!({
        "label": "font-size", "textEdit": edit
    }), &lines, false, Some(at));
    assert!(decode(json!({"newText":"font-size", "range":range(3,9)})).is_some());
    for bad in [
        json!({"newText":"x", "range":range(1,9)}),    // サロゲートの途中
        json!({"newText":"x", "range":range(3,999)}),  // 行末を越える
        json!({"newText":"x", "range":range(9,3)}),    // 逆順
        json!({"newText":"x", "range":range(3,8)}),    // 依頼位置を含まない
        json!({"newText":"x", "range":{"start":p(0,3),"end":p(1,0)}}),
        json!({"newText":"x", "range":null}),
        json!({"newText":"x", "insert":range(3,9)}),
        json!({"newText":"x", "insert":range(3,9), "replace":range(2,9)}),
        json!({"newText":"x", "insert":range(3,9), "replace":range(3,8)}),
        json!({"range":range(3,9)}),
    ] {
        assert!(decode(bad.clone()).is_none(), "{bad}");
    }
    let good = decode(json!({"newText":"font-size", "insert":range(3,9), "replace":range(3,9)})).unwrap();
    assert_eq!(good.replace.unwrap().start, Pos { line: 1, col: 3 });
    let mut additional = json!({"label":"font-size", "textEdit":{"newText":"font-size","range":range(3,9)},
        "additionalTextEdits":[{"newText":"invalid","range":range(0,1)}]});
    assert!(protocol::completion_item(additional.clone(), &lines, false, Some(at)).is_none());
    additional["additionalTextEdits"][0]["range"] = range(0,0);
    assert!(protocol::completion_item(additional, &lines, false, Some(at)).is_some());
}

#[test]
fn command_only_completions_cannot_become_empty_word_replacements() {
    let lines = LineIndex::new("gre");
    let at = Pos { line: 1, col: 4 };
    let command = json!({"title":"insert selected name","command":"kotlin/unknown","arguments":[{}]});
    for item in [
        json!({"label":"greet","insertText":"","command":command}),
        json!({"label":"greet","textEdit":{"newText":"","range":{"start":{"line":0,"character":0},"end":{"line":0,"character":3}}},"command":command}),
        json!({"label":"greet","insertText":""}),
    ] {
        assert!(protocol::completion_item(item, &lines, false, Some(at)).is_none());
    }
    // null は省略された optional フィールドとして扱う。非空の挿入は従来どおり。
    let ordinary = protocol::completion_item(json!({"label":"greet","textEdit":null,"insertText":"greet","command":command}), &lines, false, Some(at)).unwrap();
    assert_eq!(ordinary.insert_text, "greet");
    assert!(ordinary.replace.is_none());
    // 明示的で妥当な空 TextEdit は、それ自体を選んだ場合の削除として維持。
    let deletion = protocol::completion_item(json!({"label":"remove","textEdit":{"newText":"","range":{
        "start":{"line":0,"character":0},"end":{"line":0,"character":3}}}}), &lines, false, Some(at)).unwrap();
    assert!(deletion.insert_text.is_empty() && deletion.replace.is_some());
}

#[test]
fn workspace_first_definition_skips_invalid_then_stops_before_next_target() {
    let result = json!([
        {"range": {}},
        {"uri": "bad", "range": null},
        {"targetUri": "valid", "targetRange": "fallback", "targetSelectionRange": "selected"},
        {"uri": "do-not-read", "range": "later"}
    ]);
    let mut visited = 0;
    let chosen = protocol::first_location(&result, |uri, range| {
        visited += 1;
        assert_ne!(uri, "do-not-read");
        if uri == "valid" && range.as_str() == Some("selected") { Some(uri.to_owned()) } else { None }
    });
    assert_eq!((chosen.as_deref(), visited), (Some("valid"), 2));
    let single = json!({"targetUri": "one", "targetRange": "whole", "targetSelectionRange": null});
    assert_eq!(protocol::first_location(&single, |_, r| r.as_str().map(str::to_owned)).as_deref(), Some("whole"));
    assert!(protocol::first_location::<()>(&serde_json::Value::Null, |_, _| panic!()).is_none());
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
        managed: false,
        kind: ServerKind::Rust,
        name: "fake",
        program: Program {
            program: program.into(),
            args: args.iter().map(|&a| a.to_owned()).collect(),
            env: Vec::new(),
        },
    }
}

fn silent_server(kind: ServerKind) -> ServerSpec {
    #[cfg(windows)]
    let mut spec = fake("cmd.exe", &["/c", "more > nul"]);
    #[cfg(unix)]
    let mut spec = fake("/bin/sh", &["-c", "cat > /dev/null"]);
    spec.kind = kind;
    spec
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
fn on_demand_servers_keep_same_kind_documents_and_retire_only_unused_kinds() {
    let temp = TempDir::new("demand");
    let go = temp.0.join("main.go");
    let second = temp.0.join("other.go");
    let third = temp.0.join("third.go");
    let lua = temp.0.join("init.lua");
    let mut service = LanguageService::default();
    service.require_trust();
    service.configure(true, Some(&temp.0), &egui::Context::default());
    service.specs.found.insert(ServerKind::Go, silent_server(ServerKind::Go));
    service.specs.found.insert(ServerKind::Lua, silent_server(ServerKind::Lua));
    service.poll(None);
    assert!(service.servers.is_empty());
    assert!(!service.handles(&go));
    assert!(!service.handles(&temp.0.join("missing.java")));
    service.did_open(&go, 1, "package main");
    service.poll(None);
    assert!(service.servers.is_empty(), "untrusted workspace");
    service.trust.grant(&temp.0).unwrap();
    service.poll(None);
    assert!(service.servers.contains_key(&ServerKind::Go));
    assert!(!service.servers.contains_key(&ServerKind::Lua), "installed but unused");
    let go_generation = service.servers[&ServerKind::Go].generation;
    let old_stop = service.servers[&ServerKind::Go].link.stop_handle();
    service.did_open(&second, 1, "package main");
    service.did_open(&lua, 1, "return 1");
    service.poll(None);
    assert_eq!(service.servers.len(), 2);
    let lua_generation = service.servers[&ServerKind::Lua].generation;

    service.did_close(&go);
    service.poll(None);
    assert_eq!(service.servers[&ServerKind::Go].generation, go_generation);
    service.did_close(&second);
    service.did_open(&third, 1, "package main");
    service.poll(None);
    assert_eq!(service.servers[&ServerKind::Go].generation, go_generation, "same frame close/open");

    let diag = |file: &Path| json!({"uri":path_to_uri(file),"diagnostics":[{
        "range":{"start":{"line":0,"character":0},"end":{"line":0,"character":1}},
        "severity":1,"message":"test",
    }]});
    service.publish(ServerKind::Go, &diag(&third), None);
    service.publish(ServerKind::Lua, &diag(&lua), None);
    assert_eq!(service.counts(), (2, 0));
    service.did_close(&third);
    service.poll(None);
    assert!(!service.servers.contains_key(&ServerKind::Go));
    assert_eq!(service.servers[&ServerKind::Lua].generation, lua_generation);
    assert!(service.diagnostics(&third).is_empty());
    assert_eq!(service.diagnostics(&lua).len(), 1);
    // The detached generation cannot restore its old diagnostics.
    service.sender.send((go_generation, Incoming::Diagnostics { params: diag(&third), disk: None })).unwrap();
    service.poll(None);
    assert!(service.diagnostics(&third).is_empty());
    assert!(poll_until(&mut service, 10, |s, _| !s.retiring.contains_key(&ServerKind::Go)));

    // A deterministic retirement barrier: a fast reopen must not start another process yet.
    let (finished, waiting) = channel();
    service.retiring.insert(ServerKind::Go, Retirement { done: waiting, stop: old_stop });
    service.did_open(&go, 1, "package main");
    service.poll(None);
    assert!(!service.servers.contains_key(&ServerKind::Go));
    finished.send(()).unwrap();
    service.poll(None);
    assert!(service.servers[&ServerKind::Go].generation > go_generation);
    assert_eq!(service.servers[&ServerKind::Lua].generation, lua_generation);
    service.configure(false, Some(&temp.0), &egui::Context::default());
    assert!(service.servers.is_empty());
    assert!(poll_until(&mut service, 10, |s, _| s.retiring.is_empty()));
}

#[test]
fn quitting_immediately_also_cancels_a_retiring_server() {
    let temp = TempDir::new("retire-quit");
    let file = temp.0.join("test.go");
    let mut service = LanguageService::default();
    service.configure(true, Some(&temp.0), &egui::Context::default());
    service.specs.found.insert(ServerKind::Go, silent_server(ServerKind::Go));
    service.did_open(&file, 1, "package main");
    service.poll(None);
    let server = service.servers.get_mut(&ServerKind::Go).unwrap();
    // Exercise graceful retirement with an inert child that cannot answer shutdown.
    server.ready = true;
    let stop = server.link.stop_handle();
    service.did_close(&file);
    service.poll(None);
    assert!(service.retiring.contains_key(&ServerKind::Go));
    let started = Instant::now();
    drop(service);
    assert!(stop.cancellation_requested());
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn disabled_sync_never_uses_a_new_local_buffer_as_the_server_version() {
    let temp = TempDir::new("sync-none");
    let file = temp.0.join("test.go");
    let mut service = LanguageService::default();
    service.configure(true, Some(&temp.0), &egui::Context::default());
    service.specs.found.insert(ServerKind::Go, silent_server(ServerKind::Go));
    service.did_open(&file, 1, "old😀");
    service.poll(None);
    let server = service.servers.get_mut(&ServerKind::Go).unwrap();
    server.ready = true;
    server.capabilities = Capabilities::read(&json!({
        "textDocumentSync":{"openClose":true,"change":0}, "completionProvider":{},
    }));
    let key = key(&file);
    service.send_open(&key);
    let version = service.docs[&key].version;
    service.did_change(&file, 2, "new text");
    service.flush(&key);
    assert_eq!(service.docs[&key].sent.as_str(), "old😀");
    assert_eq!(service.docs[&key].version, version);
    assert!(service.completion(&file, Pos { line: 1, col: 2 }, None).is_none());
    service.did_close(&file);
    service.poll(None);
    assert!(service.servers.is_empty());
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
    // Do not launch a new generation until the previous child is safely retired.
    assert!(poll_until(&mut service, 10, |s, _| s.generation == MAX_CRASHES as u64 + 1), "{:?}", service.status());
    assert_eq!(service.generation, MAX_CRASHES as u64 + 1);
}

#[test]
fn initialization_timeout_stops_once_without_waiting_for_reader_eof() {
    let temp = TempDir::new("init-timeout");
    let mut service = LanguageService::default();
    service.configure(true, Some(&temp.0), &egui::Context::default());
    service.specs.found.insert(ServerKind::Rust, silent_server(ServerKind::Rust));
    service.did_open(&temp.0.join("main.rs"), 1, "fn main() {}");
    service.poll(None);
    let generation = service.generation;
    let server = service.servers.get_mut(&ServerKind::Rust).unwrap();
    server.started = Instant::now() - START_TIMEOUT - Duration::from_secs(1);
    service.poll(None);
    assert!(service.slots[&ServerKind::Rust].failed);
    assert!(!service.servers.contains_key(&ServerKind::Rust));
    assert!(poll_until(&mut service, 10, |s, _| !s.retiring.contains_key(&ServerKind::Rust)));
    assert_eq!(service.generation, generation);
    service.restart();
    service.poll(None);
    assert_eq!(service.generation, generation + 1);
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
fn diagnostics_from_other_kinds_do_not_overwrite_open_document_versions() {
    let temp = TempDir::new("diagnostic-kind");
    let path = temp.0.join("main.go");
    let mut service = LanguageService::default();
    service.configure(true, Some(&temp.0), &egui::Context::default());
    let diag = json!([{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":1}},"message":"test"}]);
    let params = |version, diagnostics: Value| json!({
        "uri":path_to_uri(&path),"version":version,"diagnostics":diagnostics,
    });
    // A closed file may be reported by one or more workspace servers.
    service.publish(ServerKind::Lua, &params(Value::Null, diag.clone()), None);
    assert_eq!(service.diagnostics(&path).len(), 1);
    service.did_open(&path, 1, "go");
    assert!(service.diagnostics(&path).is_empty());
    service.docs.get_mut(&key(&path)).unwrap().version = 2;
    service.publish(ServerKind::Lua, &params(json!(2), diag.clone()), None);
    assert!(service.docs[&key(&path)].latest_diagnostic_version.is_none());
    assert!(service.diagnostics(&path).is_empty());
    service.publish(ServerKind::Go, &params(json!(1), diag.clone()), None);
    service.publish(ServerKind::Lua, &params(json!(2), json!([])), None);
    assert_eq!(service.docs[&key(&path)].latest_diagnostic_version, Some(1));
    assert_eq!(service.diagnostics(&path).len(), 1);
    service.did_close(&path);
    service.publish(ServerKind::Lua, &params(Value::Null, json!([])), None);
    assert_eq!(service.diagnostics(&path).len(), 1);
    service.publish(ServerKind::Go, &params(Value::Null, json!([])), None);
    assert!(service.diagnostics(&path).is_empty());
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

/// 実サーバーは、明示的に指定した検証環境だけで起動する。
/// RUSTCODE_LSP_NATIVE_SMOKE=go / swift / all
#[test]
fn opt_in_native_go_and_swift_servers() {
    let mode = std::env::var("RUSTCODE_LSP_NATIVE_SMOKE").unwrap_or_default();
    if mode.is_empty() { return; }
    assert!(matches!(mode.as_str(), "go" | "swift" | "all"));
    let installed = discover::discover();
    for kind in [ServerKind::Go, ServerKind::Swift] {
        let selected = if kind == ServerKind::Go { "go" } else { "swift" };
        if mode != "all" && mode != selected { continue; }
        let temp = TempDir::new(if kind == ServerKind::Go { "go-smoke" } else { "swift-smoke" });
        let mut spec = installed.iter().find(|s| s.kind == kind).expect("requested server not installed").clone();
        let tool_cache = tempfile::tempdir().unwrap();
        let (file, text, at) = if kind == ServerKind::Go {
            std::fs::write(temp.0.join("go.mod"), "module example.com/rustcode-smoke\n\ngo 1.21\n").unwrap();
            // ローカルの Go ツールチェーンだけで外部依存のないプロジェクトを使う。
            for (name, value) in [
                ("GOPROXY", "off"), ("GOSUMDB", "off"), ("GOTOOLCHAIN", "local"),
                ("GOWORK", "off"), ("GOENV", "off"), ("GOFLAGS", ""), ("GOPACKAGESDRIVER", "off"),
            ] {
                spec.program.env.retain(|(key, _)| key != name);
                spec.program.env.push((name.into(), value.into()));
            }
            for (name, relative) in [("GOMODCACHE", "modcache"), ("GOPATH", "gopath"), ("GOCACHE", "buildcache")] {
                spec.program.env.retain(|(key, _)| key != name);
                let path = tool_cache.path().join(relative);
                std::fs::create_dir(&path).unwrap();
                spec.program.env.push((name.into(), path.into_os_string()));
            }
            (temp.0.join("main.go"), "package main\n\nfunc value() int { return 42 }\n\nfunc main() { _ = value() }\n",
                Pos { line: 5, col: 20 })
        } else {
            // 外部パッケージのない最小 SwiftPM プロジェクト。
            std::fs::write(temp.0.join("Package.swift"), "// swift-tools-version: 5.9\nimport PackageDescription\nlet package = Package(name: \"RustCodeSmoke\", targets: [.executableTarget(name: \"Smoke\")])\n").unwrap();
            std::fs::create_dir_all(temp.0.join("Sources/Smoke")).unwrap();
            (temp.0.join("Sources/Smoke/main.swift"), "let answer: Int = 42\nprint(answer)\n",
                Pos { line: 2, col: 8 })
        };
        std::fs::write(&file, text).unwrap();
        let mut service = LanguageService::default();
        service.specs.found.insert(kind, spec);
        service.configure(true, Some(&temp.0), &egui::Context::default());
        service.poll(None);
        assert!(service.servers.is_empty());
        assert!(service.handles(&file));
        assert!(service.did_open(&file, 1, text));
        assert!(poll_until(&mut service, 90, |s, _| s.is_ready(&file)), "{kind:?}: {:?}", service.status());
        let generation = service.servers[&kind].generation;
        assert_eq!(service.servers.len(), 1);
        // 実際の文書で hover が返ることを確認する。索引の初回作成が終わるまで再試行する。
        let mut answered = false;
        let deadline = Instant::now() + Duration::from_secs(60);
        while !answered && Instant::now() < deadline {
            if let Some(id) = service.hover(&file, at) {
                poll_until(&mut service, 10, |_, events| {
                    if let Some(LspEvent::Hover { hover, .. }) = events.iter().find(|e| matches!(e, LspEvent::Hover { id: seen, .. } if *seen == id)) {
                        answered = hover.as_ref().is_some_and(|hover| !hover.contents.is_empty());
                        return true;
                    }
                    false
                });
            }
            if !answered { std::thread::sleep(Duration::from_millis(200)); }
        }
        assert!(answered, "{kind:?}: actual hover returned no information");
        service.did_close(&file);
        service.poll(None);
        assert!(!service.servers.contains_key(&kind));
        assert!(poll_until(&mut service, 10, |s, _| !s.retiring.contains_key(&kind)));
        assert!(service.did_open(&file, 2, text));
        assert!(poll_until(&mut service, 90, |s, _| s.is_ready(&file)));
        assert!(service.servers[&kind].generation > generation);
        service.did_close(&file);
        service.poll(None);
        assert!(poll_until(&mut service, 10, |s, _| s.retiring.is_empty()));
        eprintln!("{kind:?}: ready, real hover, retirement and reopen passed");
    }
}

/// 起動が終わる前に止めても、終了は必ず知らされる(知らせがないと「起動中」のまま残る)。
#[test]
fn a_server_killed_while_it_is_starting_still_reports_its_exit() {
    use super::process::{LaunchRequest, launch};
    let temp = TempDir::new("cancel-start");
    let (events, inbox) = channel();
    let request = LaunchRequest {
        managed: false,
        kind: ServerKind::Go, program: silent_server(ServerKind::Go).program,
        cwd: temp.0.clone(), canonical_root: temp.0.canonicalize().unwrap(),
        trust: Trust::default(), initialize: Value::Null, settings: Value::Null,
    };
    let link = launch(request, 7, events, egui::Context::default());
    link.cancel_start();
    link.retire(false, Instant::now() + Duration::from_secs(3));
    let (generation, incoming) = inbox.recv_timeout(Duration::from_secs(10)).expect("no Exited");
    assert_eq!(generation, 7);
    assert!(matches!(incoming, Incoming::Exited { .. }));
}

#[test]
fn a_queued_launch_rechecks_the_reviewed_workspace() {
    use super::process::{LaunchRequest, launch};
    let root = TempDir::new("launch-root");
    let other = TempDir::new("launch-other");
    let (events, inbox) = channel();
    let request = LaunchRequest {
        managed: false,
        kind: ServerKind::Go, program: silent_server(ServerKind::Go).program,
        cwd: other.0.clone(), canonical_root: root.0.canonicalize().unwrap(),
        trust: Trust::default(), initialize: Value::Null, settings: Value::Null,
    };
    let link = launch(request, 8, events, egui::Context::default());
    let (generation, incoming) = inbox.recv_timeout(Duration::from_secs(10)).expect("no Exited");
    assert_eq!(generation, 8);
    assert!(matches!(incoming, Incoming::Exited { reason, started: false } if reason == "Operation cancelled"));
    link.retire(false, Instant::now() + Duration::from_secs(3));
}

#[test]
fn pull_diagnostics_are_opt_in_and_reject_invalid_full_reports() {
    let temp = TempDir::new("pull-caps");
    let options = json!({"interFileDependencies":false,"workspaceDiagnostics":false,"identifier":"ruby"});
    let read = Capabilities::read(&json!({"diagnosticProvider":options}));
    assert_eq!(read.pull.unwrap().identifier.as_deref(), Some("ruby"));
    assert!(Capabilities::read(&json!({})).pull.is_none());
    assert!(Capabilities::read(&json!({"diagnosticProvider":true})).pull.is_none());
    assert!(pull_kind(ServerKind::Ruby) && pull_kind(ServerKind::Kotlin));
    assert!(!pull_kind(ServerKind::Rust) && !pull_kind(ServerKind::Go));
    let no_pull = protocol::initialize_params(&temp.0, Value::Null, false);
    let pull = protocol::initialize_params(&temp.0, Value::Null, true);
    assert!(no_pull["capabilities"]["textDocument"]["diagnostic"].is_null());
    assert_eq!(pull["capabilities"]["textDocument"]["diagnostic"]["relatedDocumentSupport"], false);
    let lines = LineIndex::new("a😀\n");
    let item = json!({"range":{"start":{"line":0,"character":1},"end":{"line":0,"character":3}},"message":"diagnostic"});
    assert_eq!(protocol::pull_diagnostics(&json!({"kind":"full","items":[item.clone()]}), &lines).unwrap()[0].span.end,
        Pos { line: 1, col: 3 });
    assert!(protocol::pull_diagnostics(&json!({"kind":"full","items":[]}), &lines).unwrap().is_empty());
    assert!(protocol::pull_diagnostics(&json!({"kind":"unchanged","resultId":"x"}), &lines).is_none());
    assert!(protocol::pull_diagnostics(&json!({"kind":"full","items":[{}]}), &lines).is_none());
    assert!(protocol::pull_diagnostics(&json!({"kind":"full","items":vec![item.clone();1025]}), &lines).is_none());
    let large = "x".repeat(3 * 1024 * 1024);
    let large_lines = LineIndex::new(&large);
    let late_span = json!({"range":{"start":{"line":0,"character":large.len()-2},"end":{"line":0,"character":large.len()}},"message":"large"});
    assert!(protocol::pull_diagnostics(&json!({"kind":"full","items":vec![late_span;4]}), &large_lines).is_none());
    let outside = json!({"range":{"start":{"line":0,"character":200},"end":{"line":0,"character":201}},"message":"outside"});
    assert!(protocol::pull_diagnostics(&json!({"kind":"full","items":[outside]}), &lines).is_none());
}

#[test]
fn pull_diagnostics_coalesce_and_reject_stale_reopened_documents() {
    let temp = TempDir::new("pull-stale");
    let file = temp.0.join("example.rb");
    let other = temp.0.join("other.rb");
    let mut service = LanguageService::default();
    service.configure(true, Some(&temp.0), &egui::Context::default());
    service.specs.found.insert(ServerKind::Ruby, silent_server(ServerKind::Ruby));
    service.did_open(&file, 1, "abc");
    service.poll(None);
    let kind = ServerKind::Ruby;
    let server = service.servers.get_mut(&kind).unwrap();
    server.ready = true;
    server.capabilities = Capabilities::read(&json!({
        "textDocumentSync":{"openClose":true,"change":2},
        "diagnosticProvider":{"interFileDependencies":false,"workspaceDiagnostics":false},
    }));
    let key = key(&file);
    service.send_open(&key);
    let launch_pull = |s: &mut LanguageService| {
        s.docs.get_mut(&key).unwrap().pull_due = Some(Instant::now());
        s.poll_pull_diagnostics();
        s.servers[&kind].pull.as_ref().unwrap().id
    };
    let diagnostic = json!({"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":1}},"message":"old"});
    let report = |id, items: Value| json!({"id":id,"result":{"kind":"full","items":items}});
    let id = launch_pull(&mut service);
    service.poll_pull_diagnostics();
    assert_eq!(service.servers[&kind].pull.as_ref().unwrap().id, id);
    service.response(kind, report(id, json!([diagnostic.clone()])));
    assert_eq!(service.diagnostics(&file)[0].message, "old");

    let id = launch_pull(&mut service);
    service.did_change(&file, 2, "changed");
    service.flush(&key);
    assert!(service.servers[&kind].pull.as_ref().unwrap().cancelled);
    service.response(kind, report(id, json!([])));
    assert_eq!(service.diagnostics(&file)[0].message, "old");

    let id = launch_pull(&mut service);
    service.response(kind, json!({"id":id,"result":{"kind":"full"}}));
    assert_eq!(service.diagnostics(&file)[0].message, "old");

    let id = launch_pull(&mut service);
    service.did_open(&other, 1, "other");
    let generation = service.servers[&kind].generation;
    service.did_close(&file);
    assert!(service.diagnostics(&file).is_empty());
    service.did_open(&file, 1, "changed"); // same path and bytes, different document identity
    assert_eq!(service.servers[&kind].generation, generation);
    service.response(kind, report(id, json!([diagnostic.clone()])));
    assert!(service.diagnostics(&file).is_empty());

    let id = launch_pull(&mut service);
    service.response(kind, report(id, json!([diagnostic])));
    assert_eq!(service.diagnostics(&file).len(), 1);
    let id = launch_pull(&mut service);
    service.response(kind, report(id, json!([])));
    assert!(service.diagnostics(&file).is_empty());

    // A bounded server-cancel retry and no request storm on timeout.
    let id = launch_pull(&mut service);
    service.response(kind, json!({"id":id,"error":{"code":protocol::SERVER_CANCELLED}}));
    assert!(service.docs[&key].pull_due.is_some());
    let id = launch_pull(&mut service);
    service.response(kind, json!({"id":id,"error":{"code":protocol::SERVER_CANCELLED}}));
    assert!(service.docs[&key].pull_due.is_none());
    let id = launch_pull(&mut service);
    service.servers.get_mut(&kind).unwrap().pull.as_mut().unwrap().deadline = Instant::now();
    service.poll_pull_diagnostics();
    assert_eq!(service.servers[&kind].pull_timeout.as_ref().unwrap().id, id);
    assert!(service.servers[&kind].pull.is_none());
    service.update_status();
    assert!(service.status().unwrap().ends_with("Has problems"));
    let next_id = service.next_id;
    service.did_change(&file, 3, "again");
    service.flush(&key);
    service.docs.get_mut(&key).unwrap().pull_due = Some(Instant::now());
    // Neither repeated polls, typing, another document, nor a response with
    // a different ID releases the old request's slot.
    service.docs.get_mut(&super::text::key(&other)).unwrap().pull_due = Some(Instant::now());
    service.response(kind, report(id + 12345, json!([])));
    service.response(kind, json!({"id":id}));
    service.response(kind, json!({"id":id,"result":null,"error":{"code":protocol::SERVER_CANCELLED}}));
    for _ in 0..100 { service.poll_pull_diagnostics(); }
    assert_eq!(service.next_id, next_id);
    assert_eq!(service.servers[&kind].pull_timeout.as_ref().unwrap().id, id);
    assert!(service.servers[&kind].pull.is_none());
    service.response(kind, report(id, json!([{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":1}},"message":"late and stale"}])));
    assert!(service.diagnostics(&file).is_empty());
    assert!(service.servers[&kind].pull_timeout.is_none());
    assert!(!service.docs[&key].pull_timeout_retried, "new document version has a new budget");
    assert!(service.docs[&key].pull_due.is_some());
    service.poll_pull_diagnostics();
    let current = service.servers[&kind].pull.as_ref().unwrap();
    assert_eq!(current.id, next_id);
    assert_eq!(current.key, key);
    assert_eq!(current.text.as_str(), "again");
    let current_id = current.id;
    // Duplicate acknowledgement cannot release a new in-flight request.
    service.response(kind, report(id, json!([])));
    assert_eq!(service.servers[&kind].pull.as_ref().unwrap().id, current_id);
    service.response(kind, report(current_id, json!([{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":1}},"message":"current"}])));
    assert_eq!(service.diagnostics(&file)[0].message, "current");
    assert!(!service.docs[&key].pull_failed);
    service.poll_pull_diagnostics();
    let other_pull = service.servers[&kind].pull.as_ref().unwrap();
    assert_eq!(other_pull.key, super::text::key(&other));
    let other_id = other_pull.id;
    service.response(kind, report(other_id, json!([])));
    service.update_status();
    assert!(service.status().unwrap().ends_with("Ready"));
    service.did_close(&file);
    service.did_close(&other);
}

#[test]
fn overdue_pull_response_cannot_update_diagnostics() {
    let temp = TempDir::new("pull-delayed-response");
    let file = temp.0.join("example.rb");
    let mut service = LanguageService::default();
    service.configure(true, Some(&temp.0), &egui::Context::default());
    let kind = ServerKind::Ruby;
    service.specs.found.insert(kind, silent_server(kind));
    service.did_open(&file, 1, "abc");
    service.poll(None);
    let server = service.servers.get_mut(&kind).unwrap();
    server.ready = true;
    server.capabilities = Capabilities::read(&json!({
        "textDocumentSync":{"openClose":true,"change":2},
        "diagnosticProvider":{"interFileDependencies":false,"workspaceDiagnostics":false},
    }));
    let key = key(&file);
    service.send_open(&key);
    service.docs.get_mut(&key).unwrap().pull_due = Some(Instant::now());
    service.poll_pull_diagnostics();
    let pending = service.servers.get_mut(&kind).unwrap().pull.as_mut().unwrap();
    let id = pending.id;
    pending.deadline = Instant::now();
    let report = json!({"id":id,"result":{"kind":"full","items":[
        {"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":1}},"message":"overdue"}
    ]}});
    // Inbox dispatch precedes timeout polling. The late response itself is
    // an acknowledgement, not a permanent stall and never a diagnostic.
    // The user is editing, but didChange has not been sent yet.
    service.did_change(&file, 2, "intermediate");
    service.response(kind, report.clone());
    assert!(service.servers[&kind].pull_timeout.is_none());
    assert!(service.docs[&key].pull_failed);
    assert!(service.docs[&key].pull_timeout_retried);
    assert!(service.docs[&key].pull_due.is_some());
    assert!(service.diagnostics(&file).is_empty());
    service.update_status();
    assert!(service.status().unwrap().ends_with("Has problems"));

    // Do not send a pull for the old text while the edit is unsent, but keep
    // the due request if the user immediately reverts to that exact version.
    let next_id = service.next_id;
    service.docs.get_mut(&key).unwrap().pull_due = Some(Instant::now());
    service.poll_pull_diagnostics();
    assert_eq!(service.next_id, next_id);
    assert!(service.docs[&key].pull_due.is_some());
    service.did_change(&file, 3, "abc");
    service.flush(&key);
    // One retry of the same version. A second late response releases the
    // slot but must not schedule it forever, nor incorrectly report Ready.
    service.poll_pull_diagnostics();
    let retry = service.servers[&kind].pull.as_ref().unwrap().id;
    assert_ne!(retry, id);
    // Server-cancelled/content-modified retries have separate budgets.
    service.response(kind, json!({"id":retry,"error":{"code":protocol::SERVER_CANCELLED}}));
    assert!(service.docs[&key].pull_retried);
    assert!(service.docs[&key].pull_timeout_retried);
    assert!(service.docs[&key].pull_due.is_some());
    service.docs.get_mut(&key).unwrap().pull_due = Some(Instant::now());
    service.poll_pull_diagnostics();
    let pending = service.servers.get_mut(&kind).unwrap().pull.as_mut().unwrap();
    let retry = pending.id;
    pending.deadline = Instant::now();
    service.poll_pull_diagnostics();
    assert_eq!(service.servers[&kind].pull_timeout.as_ref().unwrap().id, retry);
    let mut late = report;
    late["id"] = json!(retry);
    service.response(kind, late);
    assert!(service.servers[&kind].pull_timeout.is_none());
    assert!(service.docs[&key].pull_due.is_none());
    let next_id = service.next_id;
    for _ in 0..100 { service.poll_pull_diagnostics(); }
    assert_eq!(service.next_id, next_id);
    service.update_status();
    assert!(service.status().unwrap().ends_with("Has problems"));

    // An actual edit resets the timeout budget; only a fresh accepted report
    // clears the diagnostic failure state.
    service.did_change(&file, 2, "new text");
    service.flush(&key);
    assert!(!service.docs[&key].pull_timeout_retried);
    assert!(service.docs[&key].pull_failed);
    service.docs.get_mut(&key).unwrap().pull_due = Some(Instant::now());
    service.poll_pull_diagnostics();
    let fresh = service.servers[&kind].pull.as_ref().unwrap().id;
    service.response(kind, json!({"id":fresh,"result":{"kind":"full","items":[]}}));
    assert!(!service.docs[&key].pull_failed);
    assert_eq!(service.docs[&key].latest_diagnostic_version, Some(i64::from(service.docs[&key].version)));
    service.update_status();
    assert!(service.status().unwrap().ends_with("Ready"));
    service.did_close(&file);
}

#[test]
fn timed_out_pull_does_not_keep_old_text_or_confuse_reopened_document() {
    let temp = TempDir::new("pull-timeout-reopen");
    let file = temp.0.join("example.rb");
    let other = temp.0.join("other.rb");
    let key = key(&file);
    let other_key = super::text::key(&other);
    let kind = ServerKind::Ruby;
    let mut service = LanguageService::default();
    service.configure(true, Some(&temp.0), &egui::Context::default());
    service.specs.found.insert(kind, silent_server(kind));
    service.did_open(&file, 1, "same text");
    service.poll(None);
    let server = service.servers.get_mut(&kind).unwrap();
    server.ready = true;
    server.capabilities = Capabilities::read(&json!({
        "textDocumentSync":{"openClose":true,"change":2},
        "diagnosticProvider":{"interFileDependencies":false,"workspaceDiagnostics":false},
    }));
    service.send_open(&key);
    service.did_open(&other, 1, "other");
    service.docs.get_mut(&other_key).unwrap().pull_due = None;
    service.docs.get_mut(&key).unwrap().pull_due = Some(Instant::now());
    service.poll_pull_diagnostics();
    let pending = service.servers.get_mut(&kind).unwrap().pull.as_mut().unwrap();
    let id = pending.id;
    let generation = pending.generation;
    let old_version = pending.version;
    pending.deadline = Instant::now();
    service.poll_pull_diagnostics();
    service.did_close(&file);
    service.did_open(&file, 1, "same text");
    assert_eq!(service.docs[&key].version, old_version, "same path/version is not an identity");
    assert_eq!(service.docs[&key].opened, Some(generation));
    let tombstone = service.servers[&kind].pull_timeout.as_ref().unwrap();
    assert_eq!(tombstone.text.strong_count(), 0, "old contents are not retained by the fence");
    service.docs.get_mut(&key).unwrap().pull_due = Some(Instant::now());
    let next_id = service.next_id;
    service.poll_pull_diagnostics();
    assert_eq!(service.next_id, next_id);
    service.response(kind, json!({"id":id,"result":{"kind":"full","items":[
        {"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":1}},"message":"late old document"}
    ]}}));
    assert!(service.servers[&kind].pull_timeout.is_none());
    assert!(service.diagnostics(&file).is_empty());
    assert!(!service.docs[&key].pull_timeout_retried);
    service.poll_pull_diagnostics();
    let fresh = service.servers[&kind].pull.as_ref().unwrap();
    assert_eq!(fresh.id, next_id);
    assert_eq!(fresh.key, key);
    let fresh_id = fresh.id;
    service.response(kind, json!({"id":fresh_id,"result":{"kind":"full","items":[]}}));
    assert_eq!(service.docs[&key].latest_diagnostic_version, Some(i64::from(old_version)));
    service.did_close(&file);
    service.did_close(&other);
}

#[test]
fn timed_out_pull_is_retired_on_restart_and_cannot_release_a_new_generation() {
    let temp = TempDir::new("pull-timeout-restart");
    let file = temp.0.join("example.rb");
    let key = key(&file);
    let kind = ServerKind::Ruby;
    let mut service = LanguageService::default();
    service.configure(true, Some(&temp.0), &egui::Context::default());
    service.specs.found.insert(kind, silent_server(kind));
    service.did_open(&file, 1, "abc");
    service.poll(None);
    let make_ready = |s: &mut LanguageService| {
        let server = s.servers.get_mut(&kind).unwrap();
        server.ready = true;
        server.capabilities = Capabilities::read(&json!({
            "textDocumentSync":{"openClose":true,"change":2},
            "diagnosticProvider":{"interFileDependencies":false,"workspaceDiagnostics":false},
        }));
        s.send_open(&key);
        s.docs.get_mut(&key).unwrap().pull_due = Some(Instant::now());
        s.poll_pull_diagnostics();
    };
    make_ready(&mut service);
    let pending = service.servers.get_mut(&kind).unwrap().pull.as_mut().unwrap();
    let old_id = pending.id;
    let old_generation = pending.generation;
    pending.deadline = Instant::now();
    service.poll_pull_diagnostics();
    service.restart();
    assert!(poll_until(&mut service, 8, |s, _| s.servers.get(&kind).is_some_and(|server| server.generation > old_generation)));
    make_ready(&mut service);
    let fresh = service.servers[&kind].pull.as_ref().unwrap().id;
    service.sender.send((old_generation, Incoming::Message(json!({"id":old_id,"result":{"kind":"full","items":[]}})))).unwrap();
    service.poll(None);
    assert_eq!(service.servers[&kind].pull.as_ref().unwrap().id, fresh);
    assert!(service.servers[&kind].pull_timeout.is_none());
    assert!(!service.docs[&key].pull_timeout_retried);
    // A revoked workspace stops the pending request and ignores any late report.
    let fresh_generation = service.servers[&kind].generation;
    service.require_trust();
    service.sender.send((fresh_generation, Incoming::Message(json!({"id":fresh,"result":{"kind":"full","items":[
        {"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":1}},"message":"not trusted"}
    ]}})))).unwrap();
    service.poll(None);
    assert!(service.servers.is_empty());
    assert!(service.docs.is_empty());
    assert!(service.diagnostics(&file).is_empty());
}

#[test]
fn pull_response_during_unsent_edit_recovers_once_after_revert() {
    let temp = TempDir::new("pull-in-time-revert");
    let file = temp.0.join("example.rb");
    let key = key(&file);
    let kind = ServerKind::Ruby;
    let mut service = LanguageService::default();
    service.configure(true, Some(&temp.0), &egui::Context::default());
    service.specs.found.insert(kind, silent_server(kind));
    service.did_open(&file, 1, "abc");
    service.poll(None);
    let server = service.servers.get_mut(&kind).unwrap();
    server.ready = true;
    server.capabilities = Capabilities::read(&json!({
        "textDocumentSync":{"openClose":true,"change":2},
        "diagnosticProvider":{"interFileDependencies":false,"workspaceDiagnostics":false},
    }));
    service.send_open(&key);
    let run_pull = |s: &mut LanguageService| {
        s.docs.get_mut(&key).unwrap().pull_due = Some(Instant::now());
        s.poll_pull_diagnostics();
        s.servers[&kind].pull.as_ref().unwrap().id
    };
    let report = |id| json!({"id":id,"result":{"kind":"full","items":[
        {"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":1}},"message":"not synchronized"}
    ]}});
    let id = run_pull(&mut service);
    service.did_change(&file, 2, "temporary");
    service.response(kind, report(id));
    assert!(service.diagnostics(&file).is_empty());
    assert!(service.docs[&key].pull_retried);
    assert!(!service.docs[&key].pull_timeout_retried);
    assert!(service.docs[&key].pull_failed);
    service.docs.get_mut(&key).unwrap().pull_due = Some(Instant::now());
    let next_id = service.next_id;
    service.poll_pull_diagnostics();
    assert_eq!(service.next_id, next_id);
    assert!(service.docs[&key].pull_due.is_some());
    service.did_change(&file, 3, "abc");
    service.flush(&key);
    service.poll_pull_diagnostics();
    let retry = service.servers[&kind].pull.as_ref().unwrap().id;
    assert_eq!(retry, next_id);
    service.did_change(&file, 4, "another temporary edit");
    service.response(kind, report(retry));
    service.did_change(&file, 5, "abc");
    service.flush(&key);
    assert!(service.docs[&key].pull_due.is_none());
    let next_id = service.next_id;
    for _ in 0..100 { service.poll_pull_diagnostics(); }
    assert_eq!(service.next_id, next_id);
    service.update_status();
    assert!(service.status().unwrap().ends_with("Has problems"));
    service.did_change(&file, 6, "real update");
    service.flush(&key);
    assert!(!service.docs[&key].pull_retried);
    assert!(service.docs[&key].pull_failed);
    let fresh = run_pull(&mut service);
    service.response(kind, json!({"id":fresh,"result":{"kind":"full","items":[]}}));
    assert!(!service.docs[&key].pull_failed);
    service.update_status();
    assert!(service.status().unwrap().ends_with("Ready"));
    service.did_close(&file);
}

#[test]
fn formatting_no_edits_is_distinct_from_invalid_utf16_or_overlapping_edits() {
    let lines = LineIndex::new("a😀b\nxyz");
    let edit = |a,b| json!({"range":{"start":{"line":0,"character":a},"end":{"line":0,"character":b}},"newText":"z"});
    assert_eq!(protocol::text_changes(&json!([]), &lines), Some(Vec::new()));
    assert_eq!(protocol::text_changes(&json!(null), &lines), Some(Vec::new()));
    assert!(protocol::text_changes(&json!([edit(1,3)]), &lines).is_some());
    assert!(protocol::text_changes(&json!([edit(1,2)]), &lines).is_none()); // inside emoji
    assert!(protocol::text_changes(&json!([edit(1,3), edit(0,3)]), &lines).is_none());
    assert_eq!(protocol::text_changes(&json!([edit(1,99)]), &lines).unwrap()[0].span.end, Pos { line:1,col:4 });
    assert!(matches!(Request::Formatting.empty(42), LspEvent::Formatting { id: 42, success: false, .. }));
}


#[test]
fn evening_review_formatter_eof_reply_applies_through_editor_and_saves_utf8() {
    use crate::document::Document;
    use crate::editor::{EditorOptions, EditorRequest, EditorView};
    use crate::editor::intel::{IntelCommand, IntelRequest};
    let temp=TempDir::new("evening-format-eof");
    let file=temp.0.join("example.py");
    let original="# 😀\nprint( 1 )"; // no final newline
    let formatted="# 😀\nprint(1)\n";
    std::fs::write(&file,original).unwrap();
    let mut doc=Document::open(1,&file).unwrap();
    let ctx=egui::Context::default();
    let mut service=LanguageService::default();
    let kind=ServerKind::Python;
    service.configure(true,Some(&temp.0),&ctx);
    service.specs.found.insert(kind,silent_server(kind));
    assert!(service.did_open(&file,1,original));
    service.poll(None);
    let server=service.servers.get_mut(&kind).unwrap();
    server.ready=true;
    server.capabilities=Capabilities::read(&json!({
        "textDocumentSync":{"openClose":true,"change":2},"documentFormattingProvider":true,
    }));
    service.send_open(&key(&file));
    let theme=crate::theme::Theme::dark();
    let contributions=crate::plugin::contrib::EditorContributions::default();
    let menus=crate::plugin::contrib::Menus::default();
    let opts=EditorOptions {
        theme:&theme,font_size:14.,word_wrap:false,minimap:true,tab_size:4,insert_spaces:true,
        render_whitespace:false,indent_guides:true,line_markers:&[],diagnostics:&[],lsp:true,
        hover_generation:Some(1),focus_allowed:true,contributions:&contributions,decorations:&[],menus:&menus,
    };
    let mut view=EditorView::default();
    let frame=|view:&mut EditorView,doc:&mut Document| {
        let mut requests=Vec::new();
        ctx.run_ui(Default::default(),|ui|{
            egui::CentralPanel::default().show(ui,|ui|{
                requests.extend(view.ui(ui,doc,&opts).intel);
            });
        }).textures_delta.clear();
        requests
    };
    frame(&mut view,&mut doc);
    view.request(doc.id,EditorRequest::Intel(IntelCommand::FormatDocument));
    assert!(frame(&mut view,&mut doc).iter().any(|r|matches!(r,IntelRequest::Format{..})));
    let id=service.format(&file,4,true).unwrap();
    // Simulate a formatter which uses len(document.lines),0 as its end.
    service.response(kind,json!({"id":id,"result":[{
        "range":{"start":{"line":0,"character":0},"end":{"line":2,"character":0}},
        "newText":formatted,
    }]}));
    let (success,edits)=service.events.iter().find_map(|event| match event {
        LspEvent::Formatting{id:i,edits,success} if *i==id => Some((*success,edits.clone())),
        _=>None,
    }).expect("formatter reply");
    assert!(success,"formatter's one-past-last-line endpoint must work");
    view.request_quietly(doc.id,EditorRequest::Intel(IntelCommand::Formatted{edits}));
    frame(&mut view,&mut doc);
    assert_eq!(doc.text,formatted);
    doc.save_to(&file).unwrap();
    assert_eq!(std::fs::read(&file).unwrap(),formatted.as_bytes());
    service.did_close(&file);
}

#[test]
fn evening_review_format_end_clamp_only_preserves_strict_edit_validation() {
    let lines=LineIndex::new("a😀b\nxyz");
    let edit=|start_line,start_char,end_line,end_char| json!({
        "range":{"start":{"line":start_line,"character":start_char},
                 "end":{"line":end_line,"character":end_char}},
        "newText":"replacement",
    });
    let eof=protocol::text_changes(&json!([edit(0,0,2,0)]),&lines).unwrap();
    assert_eq!(eof[0].span.end,Pos{line:2,col:4});
    let end=protocol::text_changes(&json!([edit(0,1,0,99)]),&lines).unwrap();
    assert_eq!(end[0].span.end,Pos{line:1,col:4});
    for invalid in [edit(0,2,0,4),edit(0,1,0,2),edit(0,99,0,99),
        edit(2,0,2,0),edit(0,0,2,1),edit(0,0,3,0),edit(1,2,0,99)] {
        assert!(protocol::text_changes(&json!([invalid]),&lines).is_none());
    }
    assert!(protocol::text_changes(&json!([edit(0,0,0,99),edit(0,1,1,2)]),&lines).is_none());
}

#[cfg(windows)]
#[test]
fn evening_review_case_only_rename_closes_the_exact_old_document() {
    let temp=TempDir::new("evening-case-rename");
    let old=temp.0.join("before.rs");
    let tmp=temp.0.join("temporary.rs");
    let new=temp.0.join("Before.rs");
    std::fs::write(&old,"fn main() {}\n").unwrap();
    let mut service=LanguageService::default();
    service.configure(true,Some(&temp.0),&egui::Context::default());
    let kind=ServerKind::Rust;
    service.specs.found.insert(kind,silent_server(kind));
    assert!(service.did_open(&old,1,"fn main() {}\n"));
    service.poll(None);
    let server=service.servers.get_mut(&kind).unwrap();
    server.ready=true;
    server.capabilities=Capabilities::read(&json!({"textDocumentSync":{"openClose":true,"change":2}}));
    let old_key=key(&old);
    service.send_open(&old_key);
    assert!(service.docs[&old_key].opened.is_some());
    std::fs::rename(&old,&tmp).unwrap();
    std::fs::rename(&tmp,&new).unwrap();
    // The exact spelling cache is time-limited. A case-insensitive NTFS
    // directory eventually resolves the old lexical spelling to the new one.
    std::thread::sleep(Duration::from_millis(1100));
    if old.exists() { assert_eq!(key(&old),key(&new)); }
    service.did_close(&old);
    assert!(!service.docs.contains_key(&old_key),"stale LSP document remains after close");
    assert!(service.did_open(&new,2,"fn main() {}\n"));
    assert_eq!(service.docs.len(),1);
    assert_eq!(service.docs[&key(&new)].path,new);
    service.did_close(&new);
    assert!(service.docs.is_empty());
    service.poll(None);
    assert!(!service.servers.contains_key(&kind),"server must retire after last document closes");
}
