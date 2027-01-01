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
        Self(dir.canonicalize().unwrap())
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        crate::paths::remove_dir_retrying(&self.0);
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
fn external_completion_disables_snippets_and_rejects_inherited_and_explicit_snippets() {
    let temp = TempDir::new("snippet-caps");
    for supported in [false, true] {
        let init = protocol::initialize_params(&temp.0, Value::Null, false, supported);
        assert_eq!(init["capabilities"]["textDocument"]["completion"]["completionItem"]["snippetSupport"], supported);
    }
    let lines = LineIndex::new("fo");
    let at = Pos { line: 1, col: 3 };
    let range = json!({"start":{"line":0,"character":0},"end":{"line":0,"character":0}});
    let mirrored = json!({"label":"foo", "insertTextFormat":2, "insertText":"fn ${1:foo}() { $1(); }",
        "additionalTextEdits":[{"range":range,"newText":"// import\n"}]});
    let plain = json!({"label":"foo", "insertTextFormat":1, "insertText":"$foo"});
    let simple = json!({"label":"food", "insertTextFormat":2, "insertText":"food($0)"});
    let ordinary = json!({"label":"foobar"});
    let reply = json!([mirrored.clone(), plain.clone(), simple.clone(), ordinary.clone()]);
    let (items, _) = protocol::completion_with_kotlin(reply.clone(), &lines, true, at, None, false);
    assert_eq!(items.iter().map(|i| i.insert_text.as_str()).collect::<Vec<_>>(), ["$foo", "foobar"]);
    assert!(items.iter().all(|i| !i.snippet && i.extra_edits.is_empty()));
    let (bundled, _) = protocol::completion(reply, &lines, true, at);
    assert_eq!(bundled.len(), 4);
    assert!(bundled[0].snippet && bundled[2].snippet);
    assert!(protocol::completion_item_with_snippets(mirrored, &lines, true, None, false).is_none());
    assert!(protocol::completion_item_with_snippets(simple, &lines, true, None, false).is_none());

    let defaults = json!({"isIncomplete":false,"itemDefaults":{"insertTextFormat":2},
        "items":[ordinary, plain]});
    let (items, _) = protocol::completion_with_kotlin(defaults, &lines, true, at, None, false);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].insert_text, "$foo");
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
    for (file, language) in [("a.js","javascript"),("a.jsx","javascriptreact"),("a.h","cpp"),("a.c","c"),("a.go","go"),("a.html","html"),("a.scss","css"),("a.json5","json5"),("a.java","java"),("a.cs","csharp"),("a.php","php"),("Gemfile","ruby"),("a.swift","swift"),("a.kt","kotlin"),("a.sh","shellscript"),("a.lua","lua"),("a.regex","regex")] {
        assert_eq!(kind(file).map(|(_,id)|id),Some(language));
    }
    for file in ["go.mod","go.work","a.less","a.ru"] { assert_eq!(kind(file),None); }
    let specs=discover::discover();
    assert_eq!(specs.len(),1);
    assert_eq!(specs[0].kind,ServerKind::Rx);
    assert!(discover::validate_bundled(&specs[0].program));
    let mut altered=specs[0].program.clone();
    altered.args.push("--other".into());
    assert!(!discover::validate_bundled(&altered));
}

fn fake(program: &str, args: &[&str]) -> ServerSpec {
    ServerSpec {
        managed: false,
        kind: ServerKind::Rx,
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
    service.specs.found.insert(ServerKind::Rx, fake("unused", &[]));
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
    service.specs.found.insert(ServerKind::Rx, fake("unused", &[]));
    assert!(!service.handles(&link));
    assert!(!service.did_open(&link, 1, "inside"));
    std::fs::remove_file(&link).unwrap();
    symlink(&outside, &link).unwrap();
    // The UI's previous positive result cannot authorize new content.
    assert!(!service.did_change(&link, 2, "external buffer"));
    assert!(service.docs.is_empty());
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
    service.specs.found.insert(ServerKind::Rx, fake("no-such-program", &[]));
    assert!(service.handles(file));
    service.configure(true, None, &ctx);
    assert!(!service.handles(file), "フォルダーを開いていなければ扱わない");
    service.configure(false, Some(&temp.0), &ctx);
    assert!(!service.handles(file));
    assert!(service.completion(file, Pos { line: 1, col: 1 }, None).is_none());
}

#[test]
fn on_demand_bundled_server_is_shared_and_retires_only_when_unused() {
    let temp = TempDir::new("shared-rx");
    let go = temp.0.join("main.go");
    let lua = temp.0.join("init.lua");
    let mut service = LanguageService::default();
    service.require_trust();
    service.configure(true,Some(&temp.0),&egui::Context::default());
    let kind=ServerKind::Rx;
    service.specs.found.insert(kind,silent_server(kind));
    assert!(!service.handles(&go));
    assert!(service.did_open(&go,1,"package main"));
    service.poll(None);
    assert!(service.servers.is_empty());
    service.trust.grant(&temp.0).unwrap();
    service.poll(None);
    let generation=service.servers[&kind].generation;
    let old_stop=service.servers[&kind].link.stop_handle();
    assert!(service.did_open(&lua,1,"return 1"));
    service.poll(None);
    assert_eq!(service.servers.len(),1);
    assert_eq!(service.servers[&kind].generation,generation);
    assert_eq!(service.docs[&key(&go)].language,"go");
    assert_eq!(service.docs[&key(&lua)].language,"lua");
    service.did_close(&go);
    service.poll(None);
    assert_eq!(service.servers[&kind].generation,generation);
    service.did_close(&lua);
    service.poll(None);
    assert!(service.servers.is_empty());
    assert!(poll_until(&mut service,10,|s,_|s.retiring.is_empty()));
    let (done,waiting)=channel();
    service.retiring.insert(kind,Retirement{done:waiting,stop:old_stop});
    service.did_open(&go,2,"package main");
    service.poll(None);
    assert!(service.servers.is_empty());
    done.send(()).unwrap();
    service.poll(None);
    assert!(service.servers[&kind].generation>generation);
    service.configure(false,Some(&temp.0),&egui::Context::default());
    assert!(poll_until(&mut service,10,|s,_|s.retiring.is_empty()));
}


#[test]
fn quitting_immediately_also_cancels_a_retiring_server() {
    let temp = TempDir::new("retire-quit");
    let file = temp.0.join("test.go");
    let mut service = LanguageService::default();
    service.configure(true, Some(&temp.0), &egui::Context::default());
    service.specs.found.insert(ServerKind::Rx, silent_server(ServerKind::Rx));
    service.did_open(&file, 1, "package main");
    service.poll(None);
    let server = service.servers.get_mut(&ServerKind::Rx).unwrap();
    // Exercise graceful retirement with an inert child that cannot answer shutdown.
    server.ready = true;
    let stop = server.link.stop_handle();
    service.did_close(&file);
    service.poll(None);
    assert!(service.retiring.contains_key(&ServerKind::Rx));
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
    service.specs.found.insert(ServerKind::Rx, silent_server(ServerKind::Rx));
    service.did_open(&file, 1, "old😀");
    service.poll(None);
    let server = service.servers.get_mut(&ServerKind::Rx).unwrap();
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
    service.specs.found.insert(ServerKind::Rx, fake("rustcode-no-such-program", &[]));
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
    service.specs.found.insert(ServerKind::Rx, crashing);
    service.did_open(&temp.0.join("main.rs"), 1, "fn main() {}");
    let mut messages = Vec::new();
    let gave_up = poll_until(&mut service, 40, |service, events| {
        messages.extend(events.iter().filter_map(|e| match e {
            LspEvent::Message(m) => Some(m.clone()),
            _ => None,
        }));
        service.slots.get(&ServerKind::Rx).is_some_and(|s| s.failed)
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
    service.specs.found.insert(ServerKind::Rx, silent_server(ServerKind::Rx));
    service.did_open(&temp.0.join("main.rs"), 1, "fn main() {}");
    service.poll(None);
    let generation = service.generation;
    let server = service.servers.get_mut(&ServerKind::Rx).unwrap();
    server.started = Instant::now() - START_TIMEOUT - Duration::from_secs(1);
    service.poll(None);
    assert!(service.slots[&ServerKind::Rx].failed);
    assert!(!service.servers.contains_key(&ServerKind::Rx));
    assert!(poll_until(&mut service, 10, |s, _| !s.retiring.contains_key(&ServerKind::Rx)));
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
    service.specs.found.insert(ServerKind::Rx, silent);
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
    service.publish(ServerKind::Rx, &publish(&file, 1), None);
    service.publish(ServerKind::Rx, &publish(&closed, 0), Some("let 😀 = 2;".into()));
    assert_eq!(service.counts(), (2, 0));
    // "let 😀 = " の後ろは、UTF-16 で 7、文字では 7 文字目(列 7)。
    assert_eq!(service.diagnostics(&file)[0].span.start, Pos { line: 2, col: 7 });
    assert_eq!(service.diagnostics(&closed)[0].span.start, Pos { line: 1, col: 7 });
    service.did_change(&file, 2, "a\n\n\nlet 😀 = 1;\n");
    assert_eq!(service.diagnostics(&file)[0].span.start, Pos { line: 4, col: 7 });
    let empty = json!({"uri": path_to_uri(&file), "diagnostics": []});
    service.publish(ServerKind::Rx, &empty, None);
    assert_eq!(service.counts(), (1, 0));
    assert_eq!(service.all_diagnostics().count(), 1);
}

/// Exercise the same 18 formats as the upstream communication suite together
/// in one actual RustCode self-worker, plus JSX and regex document IDs.
#[test]
fn bundled_rx_answers_mixed_language_requests_when_executable_supplied() {
    let Some(binary)=std::env::var_os("RUSTCODE_RX_SMOKE_EXE") else { return };
    let temp=TempDir::new("real-rx");
    let samples = [
        ("main.go", "go", "package main\nfunc value() int {\nreturn 42\n}\nfunc main() { _ = value() }\n"),
        ("example.py", "python", "answer = 42\nprint(answer)\n"),
        ("main.rs", "rust", "fn value() -> i32 { 1 }\nfn main() { value(); }\n"),
        ("app.js", "javascript", "const value = 1;\n"),
        ("app.ts", "typescript", "const value: number = 1;\n"),
        ("main.c", "c", "int value(void) { return 1; }\n"),
        ("main.cpp", "cpp", "int value() { return 1; }\n"),
        ("Main.java", "java", "class Main { int value() { return 1; } }\n"),
        ("Main.cs", "csharp", "class Main { int Value() { return 1; } }\n"),
        ("main.php", "php", "<?php function value() { return 1; }\n"),
        ("main.rb", "ruby", "def value\n  1\nend\n"),
        ("main.swift", "swift", "func value() -> Int { return 1 }\n"),
        ("main.kt", "kotlin", "fun value(): Int { return 1 }\n"),
        ("main.sh", "shellscript", "value=1\nprintf '%s' \"$value\"\n"),
        ("main.lua", "lua", "local value = 1\nreturn value\n"),
        ("index.html", "html", "<main id=\"sample\">Example</main>\n"),
        ("main.css", "css", ".sample { color: red; }\n"),
        ("main.json", "json", "{\"sample\": 1}\n"),
        ("view.tsx", "typescriptreact", "const View = () => <div/>;\n"),
        ("pattern.regex", "regex", "(ab)+"),
    ];
    let mut service=LanguageService::default();
    service.use_test_rx_executable(Path::new(&binary));
    service.configure(true,Some(&temp.0),&egui::Context::default());
    let files: Vec<_> = samples.iter().map(|(name,language,source)| {
        let file = temp.0.join(name);
        std::fs::write(&file,source).unwrap();
        assert!(service.did_open(&file,1,source));
        (file,*language,*source)
    }).collect();
    assert!(poll_until(&mut service,20,|s,_|files.iter().all(|(file,_,_)|s.is_ready(file))));
    assert_eq!(service.servers.len(),1);
    let generation=service.servers[&ServerKind::Rx].generation;
    assert_eq!(service.docs.len(),files.len());
    for (file,language,source) in &files {
        let doc=&service.docs[&key(file)];
        assert_eq!(doc.kind,ServerKind::Rx);
        assert_eq!(doc.language,*language);
        assert_eq!(doc.opened,Some(generation));
        assert_eq!(doc.sent.as_str(),*source);
    }
    let go=&files[0].0;
    let python=&files[1].0;
    let id=service.format(go,4,true).expect("Go formatting capability");
    let expected="package main\nfunc value() int {\n    return 42\n}\nfunc main() { _ = value() }\n";
    assert!(poll_until(&mut service,10,|_,events| events.iter().any(|event| matches!(event,
        LspEvent::Formatting{id:seen,success:true,edits} if *seen==id && edits.len()==1
        && edits[0].span.start==(Pos{line:1,col:1})
        && edits[0].span.end==(Pos{line:6,col:1})
        && edits[0].new_text==expected))));
    for file in [&files[13].0,&files[19].0] {
        let id=service.format(file,4,true).expect("shared formatting capability");
        assert!(poll_until(&mut service,10,|_,events| events.iter().any(|event| matches!(event,
            LspEvent::Formatting{id:seen,success:true,edits} if *seen==id && edits.is_empty()))));
    }
    // Stage20 advertises Quick Fix once for the shared server. Python's
    // extract action is not negotiated by this client, so the actual request
    // must return an empty array rather than be rejected at dispatch.
    let id=service.feature(python,FeatureKind::Actions,Pos{line:2,col:8},"").expect("shared code action capability");
    assert!(poll_until(&mut service,10,|_,events|events.iter().any(|e|matches!(e,
        LspEvent::Feature{id:seen,result:Some(value),..} if *seen==id && *value==json!([])))));
    assert!(!service.servers[&ServerKind::Rx].capabilities.kotlin_apply);
    assert!(service.servers[&ServerKind::Rx].capabilities.pull.is_none());
    for (file,pos) in [(go,Pos{line:5,col:20}),(python,Pos{line:2,col:8})] {
        let id=service.definition(file,pos).expect("definition capability");
        assert!(poll_until(&mut service,10,|_,events| {
            events.iter().any(|e|matches!(e,LspEvent::Definition{id:seen,locations} if *seen==id && locations.iter().any(|loc|loc.path==*file)))
        }));
    }
    let json_file=&files[17].0;
    let id=service.feature(json_file,FeatureKind::DocumentSymbols,Pos{line:1,col:1},"").expect("outline capability");
    assert!(poll_until(&mut service,10,|_,events|events.iter().any(|e|matches!(e,
        LspEvent::Feature{id:seen, result:Some(value), ..} if *seen==id && value.as_array().is_some_and(|items|!items.is_empty())))));
    // Prove the new capability on a synchronized ordinary JSON object:
    // one diagnostic, one version-bound comma insertion, no command or
    // server-side mutation. The client does not apply the proposed edit.
    let broken = r#"{"a":1 "b":2}"#;
    assert!(service.did_change(json_file,2,broken));
    service.flush(&key(json_file));
    let version=service.docs[&key(json_file)].version;
    assert!(poll_until(&mut service,10,|s,_| {
        let diagnostics=s.diagnostics(json_file);
        diagnostics.len()==1 && diagnostics[0].code=="rx-lsp.json.objectMissingComma"
    }));
    let diagnostic=&service.diagnostics(json_file)[0];
    assert_eq!(diagnostic.span.start, Pos{line:1,col:8});
    let position=diagnostic.span.start;
    let id=service.feature(json_file,FeatureKind::Actions,position,"").expect("JSON quickfix capability");
    let uri=path_to_uri(json_file);
    let edit=json!([{"textDocument":{"uri":uri,"version":version},"edits":[{
        "range":{"start":{"line":0,"character":6},"end":{"line":0,"character":6}},"newText":","
    }]}]);
    assert!(poll_until(&mut service,10,|_,events|events.iter().any(|e| {
        let LspEvent::Feature{id:seen,result:Some(value),..}=e else {return false};
        *seen==id && value.as_array().is_some_and(|a|a.len()==1)
            && value[0]["title"]=="Insert missing comma"
            && value[0]["kind"]=="quickfix"
            && value[0].get("command").is_none()
            && value[0]["edit"]==json!({"documentChanges":edit})
            && parse_actions(value).is_some_and(|actions|actions.len()==1
                && actions[0].1.len()==1 && actions[0].1[0].version==Some(version)
                && actions[0].1[0].uri==uri && actions[0].1[0].edits.len()==1)
    })));
    assert_eq!(service.docs[&key(json_file)].text.as_str(),broken);
    assert_eq!(std::fs::read_to_string(json_file).unwrap(),files[17].2);
    // Restore the previous ordinary fixture; diagnostic must clear.
    assert!(service.did_change(json_file,3,files[17].2));
    service.flush(&key(json_file));
    assert!(poll_until(&mut service,10,|s,_|s.diagnostics(json_file).is_empty()));
    for (file,_,_) in &files[..10] { service.did_close(file); }
    service.poll(None);
    assert_eq!(service.servers.len(),1);
    assert_eq!(service.servers[&ServerKind::Rx].generation,generation);
    assert!(!service.is_ready(go));
    for (file,_,_) in &files[10..] { service.did_close(file); }
    service.poll(None);
    assert!(service.servers.is_empty());
    assert!(poll_until(&mut service,10,|s,_|s.retiring.is_empty()));
}

#[test]
fn startup_watcher_replays_actual_changes_after_ready() {
    let temp=TempDir::new("watch-startup");
    let path=temp.0.join("closed.rs");
    std::fs::write(&path,"fn old() {}\n").unwrap();
    let mut service=LanguageService::default();
    service.configure(true,Some(&temp.0),&egui::Context::default());
    let (link,outbound)=process::test_selected_link();
    service.servers.insert(ServerKind::Rx,Server {
        name:"rx-lsp",generation:1,link,ready:false,started:Instant::now(),
        capabilities:Capabilities::default(),pending:HashMap::new(),pull:None,pull_timeout:None,
        kotlin:kotlin::State::default(),progress:BTreeMap::new(),quiescent:true,unhealthy:false,
    });
    std::fs::write(&path,"fn new() {}\n").unwrap();
    service.did_change_watched_files(&[(path.clone(),2)]);
    assert!(outbound.try_recv().is_err());
    assert_eq!(service.watch_pending.len(),1);
    service.receive(ServerKind::Rx,Incoming::Ready(json!({"textDocumentSync":{"openClose":true,"change":2}})));
    let msg=outbound.try_recv().unwrap();
    assert_eq!(msg["method"],"workspace/didChangeWatchedFiles");
    assert_eq!(msg["params"]["changes"],json!([{"uri":path_to_uri(&path),"type":2}]));
    assert!(service.watch_pending.is_empty());
    assert_eq!(service.watch_pending_bytes,0);
    service.servers.get_mut(&ServerKind::Rx).unwrap().ready=false;
    service.invalidate_watched_files();
    service.invalidate_watched_files();
    assert!(service.watch_rescan_on_ready);
    assert!(service.servers.contains_key(&ServerKind::Rx));
    service.receive(ServerKind::Rx,Incoming::Ready(json!({"textDocumentSync":{"openClose":true,"change":2}})));
    assert!(service.servers.is_empty());
    assert!(!service.watch_rescan_on_ready);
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
    service.specs.found.insert(ServerKind::Rx, silent);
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
    service.publish(ServerKind::Rx, &params, None);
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
    service.publish(ServerKind::Rx, &params(json!(1), diag.clone()), None);
    service.publish(ServerKind::Lua, &params(json!(2), json!([])), None);
    assert_eq!(service.docs[&key(&path)].latest_diagnostic_version, Some(1));
    assert_eq!(service.diagnostics(&path).len(), 1);
    service.did_close(&path);
    service.publish(ServerKind::Lua, &params(Value::Null, json!([])), None);
    assert_eq!(service.diagnostics(&path).len(), 1);
    service.publish(ServerKind::Rx, &params(Value::Null, json!([])), None);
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
        svc.publish(ServerKind::Rx, &json!({"uri": path_to_uri(&path), "version": version,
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
fn a_server_killed_while_it_is_starting_still_reports_its_exit() {
    use super::process::{LaunchRequest, launch};
    let temp = TempDir::new("cancel-start");
    let (events, inbox) = channel();
    let request = LaunchRequest {
        managed: false, external_approval: None,
        kind: ServerKind::Rx, program: silent_server(ServerKind::Rx).program,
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
        managed: false, external_approval: None,
        kind: ServerKind::Rx, program: silent_server(ServerKind::Rx).program,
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
    assert!(!pull_kind(ServerKind::Rx));
    let no_pull = protocol::initialize_params(&temp.0, Value::Null, false, true);
    let pull = protocol::initialize_params(&temp.0, Value::Null, true, false);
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
    service.specs.found.insert(ServerKind::Rx, silent_server(ServerKind::Rx));
    service.did_open(&file, 1, "abc");
    service.poll(None);
    let kind = ServerKind::Rx;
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
    let kind = ServerKind::Rx;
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
    let kind = ServerKind::Rx;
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
    let kind = ServerKind::Rx;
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
    let kind = ServerKind::Rx;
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
    let kind=ServerKind::Rx;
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
    let kind=ServerKind::Rx;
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

#[test]
fn manual_external_routes_are_lazy_and_leave_other_bundled_languages() {
    let temp = TempDir::new("external-route");
    let rust = temp.0.join("main.rs");
    let python = temp.0.join("main.py");
    let ctx = egui::Context::default();
    let mut service = LanguageService::default();
    service.specs.found.insert(ServerKind::Rx, fake("unused", &[]));
    service.configure(true, Some(&temp.0), &ctx);
    let mut choices = external::ExternalServers::new();
    // An unverified configured choice remains selected (unavailable), never
    // silently falls back to the bundled worker.
    choices.insert("rust".into(), external::ExternalServer::default());
    assert!(service.configure_external(&choices));
    assert!(service.servers.is_empty());
    assert_eq!(service.route(&rust), Some((ServerKind::Rust,"rust")));
    assert_eq!(service.route(&python), Some((ServerKind::Rx,"python")));
    assert!(service.did_open(&rust, 1, "fn main(){}"));
    assert!(service.did_open(&python, 1, "answer = 1"));
    assert_eq!(service.docs[&key(&rust)].kind, ServerKind::Rust);
    assert_eq!(service.docs[&key(&python)].kind, ServerKind::Rx);
    assert_eq!(service.route(&temp.0.join("view.tsx")), Some((ServerKind::Rx,"typescriptreact")));
    assert!(!service.configure_external(&choices));
    choices.clear();
    assert!(service.configure_external(&choices));
    assert!(!service.docs.contains_key(&key(&rust)));
    assert_eq!(service.docs[&key(&python)].kind, ServerKind::Rx);
    assert!(service.did_open(&rust, 2, "fn main(){}"));
    assert_eq!(service.docs[&key(&rust)].kind, ServerKind::Rx);
}

/// Actual stdio through the core LanguageService. The external executable is
/// a separately supplied, known harmless local LSP for the isolated test.
#[test]
fn approved_external_and_bundled_worker_can_switch_without_restarting_other_documents() {
    let (Some(bundled),Some(external)) = (std::env::var_os("RUSTCODE_RX_SMOKE_EXE"),std::env::var_os("RUSTCODE_EXTERNAL_SMOKE_EXE")) else { return };
    let temp = TempDir::new("external-real");
    let rust = temp.0.join("main.rs");
    let python = temp.0.join("main.py");
    let rust_text = "fn value() -> i32 { 1 }\nfn main() { value(); }\n";
    let python_text = "answer = 42\nprint(answer)\n";
    std::fs::write(&rust,rust_text).unwrap();
    std::fs::write(&python,python_text).unwrap();
    let mut service = LanguageService::default();
    service.use_test_rx_executable(Path::new(&bundled));
    service.configure(true,Some(&temp.0),&egui::Context::default());
    assert!(service.did_open(&rust,1,rust_text));
    assert!(service.did_open(&python,1,python_text));
    assert!(poll_until(&mut service,20,|s,_|s.is_ready(&rust)&&s.is_ready(&python)));
    let shared = service.servers[&ServerKind::Rx].generation;
    let approved = external::ExternalServer::review(external.to_str().unwrap(),Vec::new()).unwrap();
    let mut choices = external::ExternalServers::new();
    choices.insert("rust".into(), approved);
    assert!(service.configure_external(&choices));
    assert!(service.did_open(&rust,1,rust_text));
    assert!(poll_until(&mut service,20,|s,_|s.is_ready(&rust)&&s.is_ready(&python)));
    assert_eq!(service.servers.len(),2);
    assert_eq!(service.servers[&ServerKind::Rx].generation,shared);
    assert_eq!(service.docs[&key(&rust)].kind,ServerKind::Rust);
    let id=service.definition(&rust,Pos{line:2,col:13}).expect("external definition");
    assert!(poll_until(&mut service,10,|_,events|events.iter().any(|e| matches!(e,
        LspEvent::Definition{id:seen,locations} if *seen==id && locations.iter().any(|loc|loc.path==rust)))));
    // A distinct explicitly approved argv is used literally. The known
    // RustCode test image supports --rx-lsp, a harmless stdio-only entry.
    let old_external = service.servers[&ServerKind::Rust].generation;
    let argv_server = external::ExternalServer::review(bundled.to_str().unwrap(),vec!["--rx-lsp".into()]).unwrap();
    choices.insert("rust".into(),argv_server);
    assert!(service.configure_external(&choices));
    assert!(service.did_open(&rust,1,rust_text));
    assert!(poll_until(&mut service,20,|s,_|s.is_ready(&rust)&&s.is_ready(&python)&&s.retiring.is_empty()));
    assert_ne!(service.servers[&ServerKind::Rust].generation,old_external);
    assert_eq!(service.servers[&ServerKind::Rx].generation,shared);
    // Restore bundled mode without changing the other document's worker.
    choices.clear();
    assert!(service.configure_external(&choices));
    assert!(service.did_open(&rust,1,rust_text));
    assert!(poll_until(&mut service,20,|s,_|s.is_ready(&rust)&&s.is_ready(&python)&&s.retiring.is_empty()));
    assert_eq!(service.servers.len(),1);
    assert_eq!(service.servers[&ServerKind::Rx].generation,shared);
    service.did_close(&rust);
    service.did_close(&python);
    assert!(poll_until(&mut service,10,|s,_|s.servers.is_empty()&&s.retiring.is_empty()));
}


#[cfg(unix)]
#[test]
fn untrusted_and_changed_external_programs_do_not_launch_or_fallback() {
    use std::os::unix::fs::PermissionsExt;
    let temp = TempDir::new("external-denied");
    let root = temp.0.join("workspace");
    std::fs::create_dir(&root).unwrap();
    let file = root.join("main.rs");
    std::fs::write(&file,"fn main() {}").unwrap();
    let executable = temp.0.join("server");
    std::fs::write(&executable,b"ordinary test fixture").unwrap();
    std::fs::set_permissions(&executable,std::fs::Permissions::from_mode(0o700)).unwrap();
    let approved = external::ExternalServer::review(executable.to_str().unwrap(),Vec::new()).unwrap();
    let mut choices = external::ExternalServers::new();
    choices.insert("rust".into(),approved);
    let mut service = LanguageService::default();
    service.require_trust();
    service.configure(true,Some(&root),&egui::Context::default());
    assert!(service.configure_external(&choices));
    assert!(!service.handles(&file));
    service.did_open(&file,1,"fn main() {}");
    service.poll(None);
    assert!(service.servers.is_empty());
    std::fs::write(&executable,b"changed ordinary fixture").unwrap();
    service.trust.grant(&root).unwrap();
    assert!(service.handles(&file));
    let error = poll_until(&mut service,10,|s,events| {
        s.slots.get(&ServerKind::Rust).is_some_and(|slot|slot.failed)
        && events.iter().any(|e|matches!(e,LspEvent::Message(m) if m.contains("External language server could not be verified")))
    });
    assert!(error);
    assert!(service.status().is_some_and(|s|s.contains("Stopped")));
    assert!(service.servers.is_empty());
    assert_eq!(service.docs[&key(&file)].kind,ServerKind::Rust);
    std::fs::remove_file(&executable).unwrap();
    service.restart();
    assert!(poll_until(&mut service,10,|s,events|s.slots.get(&ServerKind::Rust).is_some_and(|slot|slot.failed)
        && events.iter().any(|e|matches!(e,LspEvent::Message(m) if m.contains("External language server could not be verified")))));
    assert!(service.servers.is_empty());
}

#[test]
fn closing_document_releases_only_its_pending_snapshots() {
    let temp = TempDir::new("closed-pending");
    let first = temp.0.join("first.rs");
    let peer = temp.0.join("peer.rs");
    let mut service = LanguageService::default();
    service.specs.wanted = false;
    service.configure(true, Some(&temp.0), &egui::Context::default());
    assert!(service.did_open(&first, 1, "fn first() {}"));
    assert!(service.did_open(&peer, 1, "fn peer() {}"));
    let outbound = service.test_feature_link(&first, false);
    let caps = &mut service.servers.get_mut(&ServerKind::Rx).unwrap().capabilities;
    caps.hover = true;
    caps.completion = true;
    let at = Pos { line: 1, col: 4 };
    let old = service.hover(&first, at).unwrap();
    let weak_old = Arc::downgrade(&service.servers[&ServerKind::Rx].pending[&old].text);
    assert!(service.did_change(&first, 2, "fn first_new() {}"));
    let new = service.completion(&first, at, None).unwrap();
    let weak_new = Arc::downgrade(&service.servers[&ServerKind::Rx].pending[&new].text);
    let other = service.hover(&peer, at).unwrap();
    let weak_peer = Arc::downgrade(&service.servers[&ServerKind::Rx].pending[&other].text);
    while outbound.try_recv().is_ok() {}
    service.events.clear();

    service.did_close(&first);
    assert!(weak_old.upgrade().is_none());
    assert!(weak_new.upgrade().is_none());
    assert!(weak_peer.upgrade().is_some());
    let pending = &service.servers[&ServerKind::Rx].pending;
    assert_eq!(pending.len(), 1);
    assert!(pending.contains_key(&other));
    let cancelled: BTreeSet<_> = outbound.try_iter()
        .filter(|message| message["method"] == "$/cancelRequest")
        .filter_map(|message| message["params"]["id"].as_u64())
        .collect();
    assert_eq!(cancelled, BTreeSet::from([old, new]));
    assert!(service.events.iter().any(|event| matches!(event, LspEvent::Hover { id, hover: None } if *id == old)));
    assert!(service.events.iter().any(|event| matches!(event, LspEvent::Completion { id, items, source: None, .. } if *id == new && items.is_empty())));
    service.events.clear();
    service.response(ServerKind::Rx, json!({"id":old,"result":{"contents":"late"}}));
    service.response(ServerKind::Rx, json!({"id":new,"result":[]}));
    assert!(service.events.is_empty());
    service.response(ServerKind::Rx, json!({"id":other,"result":null}));
    assert!(service.events.iter().any(|event| matches!(event, LspEvent::Hover { id, .. } if *id == other)));
}

#[test]
fn closing_kotlin_completion_releases_text_but_keeps_serial_fence() {
    let temp = TempDir::new("closed-kotlin-pending");
    let first = temp.0.join("first.kt");
    let mut service = LanguageService::default();
    service.specs.wanted = false;
    service.configure(true, Some(&temp.0), &egui::Context::default());
    assert!(service.did_open(&first, 1, "fun first() {}"));
    let outbound = service.test_feature_link(&first, true);
    service.servers.get_mut(&ServerKind::Kotlin).unwrap().capabilities.completion = true;
    let at = Pos { line: 1, col: 5 };
    let id = service.completion(&first, at, None).unwrap();
    let weak = Arc::downgrade(&service.servers[&ServerKind::Kotlin].pending[&id].text);
    while outbound.try_recv().is_ok() {}
    service.did_close(&first);
    assert!(weak.upgrade().is_none());
    let pending = &service.servers[&ServerKind::Kotlin].pending[&id];
    assert!(pending.cancelled && pending.text.is_empty() && pending.params.is_null());
    assert!(service.servers[&ServerKind::Kotlin].kotlin.latest.is_none());
    assert!(outbound.try_iter().any(|message| message["method"] == "$/cancelRequest" && message["params"]["id"] == id));
    service.events.clear();
    service.response(ServerKind::Kotlin, json!({"id":id,"result":[]}));
    assert!(!service.servers[&ServerKind::Kotlin].pending.contains_key(&id));
    assert!(service.events.is_empty());
}
