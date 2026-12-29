//! ホスト API(`dispatch`)のテスト。実行方式には依存せず、権限・ファイル・非同期の処理を確かめる。
use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::net::TcpListener;
#[cfg(windows)]
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::*;
use crate::plugin::EditorContext;
use crate::plugin::tasks::Completion;

struct Harness {
    root: PathBuf,
    info: PluginInfo,
    state: PluginState,
    context: EditorContext,
    call: CallState,
    services: Services,
}

impl Harness {
    fn new(permissions: &[Permission]) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let root = std::env::temp_dir().join(format!("rustcode-api-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for dir in ["ws/sub", "data", "plugins/me", "plugins/other", "outside"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        let root = PathBuf::from(super::files::display_path(&root.canonicalize().unwrap()));
        let info = PluginInfo {
            id: "me".into(),
            name: "me".into(),
            instance: 1,
            dir: root.join("plugins/me"),
            permissions: permissions.iter().copied().collect::<BTreeSet<_>>(),
            commands: vec!["go-on".into()],
            ..Default::default()
        };
        let services = Services {
            env: Env {
                data_dir: root.join("data"),
                storage_dir: Some(root.join("data")),
                plugins_dir: root.join("plugins"),
                plugin_folders: vec![root.join("plugins/me"), root.join("plugins/other")],
                ..Default::default()
            },
            ..Default::default()
        };
        let context = EditorContext {
            line: 1,
            col: 1,
            workspace_root: Some(root.join("ws")),
            workspace_trusted: true,
            file_path: Some(root.join("ws/open.txt")),
            text: "本文".into(),
            ..Default::default()
        };
        Self { root, info, state: PluginState::default(), call: CallState::new(&context), context, services }
    }

    fn path(&self, relative: &str) -> PathBuf {
        relative.split('/').fold(self.root.clone(), |path, part| path.join(part))
    }

    /// これまでの依頼で溜まった、アプリへの操作。
    fn effects(&mut self) -> Vec<crate::plugin::PluginEffect> {
        std::mem::replace(&mut self.call, CallState::new(&self.context)).finish()
    }

    /// 絶対パスの文字列(`fs.*` に渡す形)。
    fn abs(&self, relative: &str) -> String {
        self.path(relative).to_string_lossy().into_owned()
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Outcome, HostError> {
        let request = HostCall::parse(method, params)?;
        let mut cx = CallCx {
            info: &self.info,
            state: &mut self.state,
            call: &mut self.call,
            services: &mut self.services,
            origin: Origin::Command,
        };
        dispatch(&mut cx, request)
    }

    fn ready(&mut self, method: &str, params: Value) -> Value {
        match self.call(method, params) {
            Ok(Outcome::Ready(value)) => value,
            other => panic!("{method}: {other:?}"),
        }
    }

    fn error(&mut self, method: &str, params: Value) -> HostError {
        match self.call(method, params) {
            Err(e) => e,
            other => panic!("{method} は失敗するはずです: {other:?}"),
        }
    }

    /// 非同期の依頼。終わるまで待って、そのタスクの結果を返す。
    fn later(&mut self, method: &str, params: Value) -> Vec<Completion> {
        match self.call(method, params) {
            Ok(Outcome::Pending(task) | Outcome::Stream(task)) => self.wait(task),
            other => panic!("{method}: {other:?}"),
        }
    }

    fn wait(&mut self, task: u64) -> Vec<Completion> {
        let end = Instant::now() + Duration::from_secs(20);
        let mut found = Vec::new();
        while Instant::now() < end {
            while let Some(completion) = self.services.tasks.next() {
                if completion.task == task {
                    let done = completion.done;
                    found.push(completion);
                    if done {
                        return found;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("task {task} が終わりません: {found:?}");
    }

    /// 1 つの結果で終わる依頼の値。
    fn value(&mut self, method: &str, params: Value) -> Value {
        let mut results = self.later(method, params);
        assert_eq!(results.len(), 1, "{results:?}");
        results.remove(0).result.unwrap_or_else(|e| panic!("{method}: {e:?}"))
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.services.tasks.cancel_all();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

use crate::plugin::state::CallState;

const ALL: [Permission; 6] = [
    Permission::WorkspaceRead,
    Permission::WorkspaceWrite,
    Permission::Fs,
    Permission::Process,
    Permission::Network,
    Permission::Clipboard,
];

fn names(value: &Value) -> Vec<String> {
    value.as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_owned()).collect()
}

// ---- 権限 ----------------------------------------------------------------------

#[test]
fn every_powerful_request_needs_its_permission() {
    let mut h = Harness::new(&[]);
    let calls = [
        ("workspace.readFile", json!({ "path": "a" })),
        ("workspace.stat", json!({ "path": "a" })),
        ("workspace.list", json!({})),
        ("workspace.findFiles", json!({ "pattern": "*" })),
        ("workspace.search", json!({ "query": "a" })),
        ("workspace.writeFile", json!({ "path": "a", "text": "x" })),
        ("workspace.createDir", json!({ "path": "a" })),
        ("workspace.rename", json!({ "from": "a", "to": "b" })),
        ("workspace.delete", json!({ "path": "a" })),
        ("fs.readFile", json!({ "path": "C:\\a" })),
        ("fs.writeFile", json!({ "path": "C:\\a", "text": "" })),
        ("fs.list", json!({ "path": "C:\\" })),
        ("fs.stat", json!({ "path": "C:\\" })),
        ("fs.createDir", json!({ "path": "C:\\a" })),
        ("fs.rename", json!({ "from": "C:\\a", "to": "C:\\b" })),
        ("fs.delete", json!({ "path": "C:\\a" })),
        ("process.exec", json!({ "command": ["cmd"] })),
        ("process.spawn", json!({ "command": ["cmd"] })),
        ("process.write", json!({ "task": 1 })),
        ("http.request", json!({ "url": "http://127.0.0.1:1/" })),
        ("clipboard.readText", json!({})),
        ("clipboard.writeText", json!({ "text": "x" })),
    ];
    for (method, params) in calls {
        let error = h.error(method, params);
        assert_eq!(error.code, HostError::DENIED, "{method}: {error:?}");
    }
    // 権限が要らないものは使える。
    assert_eq!(h.ready("workspace.root", json!({})), json!(h.abs("ws")));
    assert_eq!(h.ready("log", json!({ "message": "x" })), Value::Null);
}

#[test]
fn one_permission_does_not_grant_another() {
    let mut h = Harness::new(&[Permission::WorkspaceRead]);
    std::fs::write(h.path("ws/a.txt"), "a").unwrap();
    assert_eq!(h.ready("workspace.readFile", json!({ "path": "a.txt" })), json!("a"));
    assert_eq!(h.error("workspace.writeFile", json!({ "path": "a.txt", "text": "b" })).code, HostError::DENIED);
    assert_eq!(h.error("fs.readFile", json!({ "path": h.abs("ws/a.txt") })).code, HostError::DENIED);
    assert_eq!(std::fs::read_to_string(h.path("ws/a.txt")).unwrap(), "a");
}

#[test]
fn unknown_methods_and_bad_params_are_reported() {
    let mut h = Harness::new(&ALL);
    assert!(h.error("nothing.here", json!({})).message.contains("nothing.here"));
    assert_eq!(h.error("workspace.readFile", json!({})).code, HostError::INVALID);
    assert_eq!(h.error("workspace.readFile", json!({ "path": 1 })).code, HostError::INVALID);
}

// ---- フォルダー内のファイル ----------------------------------------------------------

#[test]
fn workspace_files_can_be_written_read_listed_and_removed() {
    let mut h = Harness::new(&[Permission::WorkspaceRead, Permission::WorkspaceWrite]);
    h.ready("workspace.writeFile", json!({ "path": "sub/新規.txt", "text": "日本語\nline2" }));
    assert_eq!(h.ready("workspace.readFile", json!({ "path": "sub/新規.txt" })), json!("日本語\nline2"));
    // 書き込みのあと、画面の読み直しを頼む。
    assert!(h.call.pending_copy().is_none());
    let effects = h.effects();
    assert!(effects.contains(&crate::plugin::PluginEffect::FilesChanged), "{effects:?}");

    // 新しいフォルダーに、途中のフォルダーごと作る。
    h.ready("workspace.writeFile", json!({ "path": "a/b/c.txt", "text": "x" }));
    h.ready("workspace.createDir", json!({ "path": "empty/dir" }));
    let stat = h.ready("workspace.stat", json!({ "path": "sub/新規.txt" }));
    assert_eq!((stat["exists"].clone(), stat["isFile"].clone(), stat["size"].clone()), (json!(true), json!(true), json!(15)));
    assert_eq!(h.ready("workspace.stat", json!({ "path": "nothing" }))["exists"], json!(false));

    let listed = h.value("workspace.list", json!({ "path": "" }));
    let names_of = |v: &Value| v.as_array().unwrap().iter().map(|e| e["name"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
    assert_eq!(names_of(&listed), ["a", "empty", "sub"]);
    let recursive = h.value("workspace.list", json!({ "recursive": true }));
    let paths: Vec<String> = recursive.as_array().unwrap().iter().map(|e| e["path"].as_str().unwrap().to_owned()).collect();
    assert!(paths.contains(&"a/b/c.txt".to_owned()) && paths.contains(&"sub/新規.txt".to_owned()), "{paths:?}");

    h.ready("workspace.rename", json!({ "from": "sub/新規.txt", "to": "moved/名前.txt" }));
    assert!(h.path("ws/moved/名前.txt").is_file() && !h.path("ws/sub/新規.txt").exists());
    // 移動先があれば失敗する。
    h.ready("workspace.writeFile", json!({ "path": "x.txt", "text": "" }));
    assert!(h.error("workspace.rename", json!({ "from": "x.txt", "to": "moved/名前.txt" })).message.contains("already exists"));

    h.value("workspace.delete", json!({ "path": "a", "permanent": true }));
    assert!(!h.path("ws/a").exists());
    assert!(h.error("workspace.delete", json!({ "path": "a" })).message.contains("does not exist"));
    assert!(h.error("workspace.delete", json!({ "path": "." })).message.contains("itself"));
    assert!(h.error("workspace.rename", json!({ "from": ".", "to": "z" })).message.contains("itself"));
}

#[test]
fn text_files_keep_their_encoding_and_line_endings() {
    let mut h = Harness::new(&[Permission::WorkspaceRead, Permission::WorkspaceWrite]);
    let (sjis, _, _) = encoding_rs::SHIFT_JIS.encode("日本語\r\n二行目\r\n");
    std::fs::write(h.path("ws/sjis.txt"), sjis.as_ref()).unwrap();
    assert_eq!(h.ready("workspace.readFile", json!({ "path": "sjis.txt" })), json!("日本語\n二行目\n"));
    h.ready("workspace.writeFile", json!({ "path": "sjis.txt", "text": "更新\n行" }));
    let (back, _, _) = encoding_rs::SHIFT_JIS.encode("更新\r\n行");
    assert_eq!(std::fs::read(h.path("ws/sjis.txt")).unwrap(), back.as_ref());
    // 表せない文字は、ファイルを壊さず失敗にする。
    let error = h.error("workspace.writeFile", json!({ "path": "sjis.txt", "text": "😀" }));
    assert!(error.message.contains("Shift_JIS"), "{error:?}");
    assert_eq!(std::fs::read(h.path("ws/sjis.txt")).unwrap(), back.as_ref());
    // テキストではないファイルは読まない。
    std::fs::write(h.path("ws/bin.dat"), [0u8, 159, 146, 150, 0, 0, 1]).unwrap();
    assert!(h.call("workspace.readFile", json!({ "path": "bin.dat" })).is_err());
}

#[test]
fn workspace_paths_cannot_leave_the_folder() {
    let mut h = Harness::new(&[Permission::WorkspaceRead, Permission::WorkspaceWrite]);
    std::fs::write(h.path("outside/secret.txt"), "s").unwrap();
    let outside = h.abs("outside/secret.txt");
    let paths = [
        "../outside/secret.txt", "sub/../../outside/secret.txt", outside.as_str(),
        #[cfg(windows)]
        r"C:\Windows\win.ini",
        #[cfg(windows)]
        r"\\server\share\a",
        "//server/share/a",
    ];
    for path in paths {
        assert!(h.call("workspace.readFile", json!({ "path": path })).is_err(), "{path}");
        assert!(h.call("workspace.writeFile", json!({ "path": path, "text": "x" })).is_err(), "{path}");
        assert!(h.call("workspace.stat", json!({ "path": path })).is_err(), "{path}");
    }
    assert_eq!(std::fs::read_to_string(h.path("outside/secret.txt")).unwrap(), "s");
    // フォルダーの中を指す絶対パスは使える。
    assert!(h.call("workspace.readFile", json!({ "path": h.abs("ws/sub/../open.txt") })).is_err(), "存在しない");
}

#[cfg(windows)]
#[test]
fn a_junction_inside_the_workspace_cannot_reach_outside() {
    let mut h = Harness::new(&[Permission::WorkspaceRead, Permission::WorkspaceWrite]);
    std::fs::write(h.path("outside/secret.txt"), "s").unwrap();
    let status = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(h.path("ws/link"))
        .arg(h.path("outside"))
        .output()
        .unwrap();
    if !status.status.success() {
        return;
    }
    assert!(h.call("workspace.readFile", json!({ "path": "link/secret.txt" })).is_err());
    assert!(h.call("workspace.writeFile", json!({ "path": "link/new.txt", "text": "x" })).is_err());
    assert!(!h.path("outside/new.txt").exists());
    // ジャンクション自体を消しても、行き先は消えない。
    assert!(h.call("workspace.delete", json!({ "path": "link", "permanent": true })).is_err());
    assert!(h.path("outside/secret.txt").is_file());
    let _ = std::process::Command::new("cmd").args(["/C", "rmdir"]).arg(h.path("ws/link")).output();
}

#[test]
fn the_data_folder_and_other_plugins_are_protected_from_every_permission() {
    // フォルダーとして開いているものが、設定フォルダーやプラグインのフォルダーを含む場合。
    let mut h = Harness::new(&ALL);
    let root = h.root.clone();
    h.call = CallState::new(&EditorContext { workspace_root: Some(root), line: 1, col: 1, ..Default::default() });
    let targets = [
        ("data/plugin-permissions.json", "ws を含む親が開かれていても、設定は書けない"),
        #[cfg(windows)]
        ("DATA/plugin-permissions.json", "大文字小文字"),
        ("plugins/other/main.rhai", "ほかのプラグイン"),
        #[cfg(windows)]
        ("plugins/OTHER/main.rhai", "ほかのプラグイン(大文字)"),
        ("ws/.git/hooks/pre-commit", ".git"),
    ];
    for (target, why) in targets {
        let relative = json!({ "path": target, "text": "x" });
        assert!(h.call("workspace.writeFile", relative).is_err(), "workspace: {why}");
        let absolute = json!({ "path": h.abs(target), "text": "x" });
        assert!(h.call("fs.writeFile", absolute).is_err(), "fs: {why}");
        assert!(!h.path(target).exists(), "{why}");
    }
    // 自分のフォルダーは書ける。
    h.ready("workspace.writeFile", json!({ "path": "plugins/me/note.txt", "text": "x" }));
    assert!(h.path("plugins/me/note.txt").is_file());
    // 設定を含むフォルダーや、ほかのプラグインを含むフォルダーは消せない。
    for target in ["data", "plugins/other", "plugins"] {
        assert!(h.call("workspace.delete", json!({ "path": target, "permanent": true })).is_err(), "{target}");
        assert!(h.call("fs.delete", json!({ "path": h.abs(target), "permanent": true })).is_err(), "{target}");
        assert!(h.call("fs.rename", json!({ "from": h.abs(target), "to": h.abs("elsewhere") })).is_err(), "{target}");
    }
    assert!(h.path("data").is_dir() && h.path("plugins/other").is_dir());
    assert!(h.call("fs.rename", json!({ "from": h.abs("ws/sub"), "to": h.abs("data/sub") })).is_err());
}

#[test]
fn editing_the_open_document_is_refused_for_protected_files() {
    let mut h = Harness::new(&[]);
    let protected = h.abs("data/settings.json");
    let context = EditorContext { file_path: Some(protected.into()), line: 1, col: 1, ..Default::default() };
    h.call = CallState::new(&context);
    assert!(h.error("editor.setText", json!({ "text": "x" })).message.contains("settings folder"));
    assert!(h.call("editor.replaceSelection", json!({ "text": "x" })).is_err());
    // 確認用の path が合わなければ編集しない。
    let context = EditorContext { file_path: Some(h.path("ws/open.txt")), line: 1, col: 1, ..Default::default() };
    h.call = CallState::new(&context);
    assert!(h.error("editor.setText", json!({ "text": "x", "path": h.abs("ws/other.txt") })).message.contains("changed"));
    h.ready("editor.setText", json!({ "text": "x", "path": h.abs("ws/open.txt") }));
}

// ---- 検索 ------------------------------------------------------------------------------

#[cfg(unix)]
#[test]
fn list_and_find_omit_paths_that_cannot_round_trip_through_json() {
    use std::os::unix::ffi::OsStrExt;
    let mut h = Harness::new(&[Permission::WorkspaceRead]);
    let root = h.path("ws");
    let invalid = std::ffi::OsStr::from_bytes(b"a\xff.rs");
    // Test serialization even on filesystems (including APFS) that reject invalid UTF-8.
    assert!(super::files::json_relative(&root, &root.join(invalid)).is_none());
    crate::paths::write_non_utf8_fixture(&root.join(invalid), "invalid");
    std::fs::write(root.join("a�.rs"), "valid").unwrap();
    for recursive in [false, true] {
        let list = h.value("workspace.list", json!({ "recursive": recursive }));
        assert_eq!(list.as_array().unwrap().iter().filter(|e| e["path"] == "a�.rs").count(), 1);
    }
    assert_eq!(h.value("workspace.findFiles", json!({ "pattern": "*.rs" })), json!(["a�.rs"]));
}

#[test]
fn find_files_and_search_use_glob_regex_and_gitignore() {
    let mut h = Harness::new(&[Permission::WorkspaceRead]);
    for (path, text) in [
        ("a.rs", "fn main() {\n    let 名前 = 1;\n}\n"),
        ("sub/b.rs", "// TODO: 直す\nfn b() {}\n"),
        ("sub/c.txt", "todo lower\n"),
        (".gitignore", "ignored.rs\n"),
        ("ignored.rs", "fn ignored() {}\n"),
        (".git/config", "fn git() {}\n"),
    ] {
        let path = h.path("ws").join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let found = h.value("workspace.findFiles", json!({ "pattern": "**/*.rs" }));
    assert_eq!(names(&found), ["a.rs", "sub/b.rs"]);
    assert_eq!(names(&h.value("workspace.findFiles", json!({ "pattern": "/*.txt", "limit": 5 }))), Vec::<String>::new());
    assert_eq!(names(&h.value("workspace.findFiles", json!({ "pattern": "**/*.txt", "limit": 1 }))), ["sub/c.txt"]);
    assert!(h.call("workspace.findFiles", json!({ "pattern": "" })).is_err());
    assert!(h.call("workspace.findFiles", json!({ "pattern": "!*.rs" })).is_err());

    std::fs::write(h.path("ws").join("columns.txt"), "🍵 あabcああ\nあ").unwrap();
    let columns = h.value("workspace.search", json!({ "query": "あ", "include": "columns.txt" }));
    let positions: Vec<_> = columns.as_array().unwrap().iter()
        .map(|v| (v["line"].as_u64().unwrap(), v["col"].as_u64().unwrap(), v["endCol"].as_u64().unwrap()))
        .collect();
    assert_eq!(positions, [(1, 3, 4), (1, 7, 8), (1, 8, 9), (2, 1, 2)]);

    let hits = h.value("workspace.search", json!({ "query": "todo" }));
    let hits = hits.as_array().unwrap();
    assert_eq!(hits.len(), 2, "{hits:?}");
    assert_eq!((hits[0]["path"].clone(), hits[0]["line"].clone(), hits[0]["col"].clone()), (json!("sub/b.rs"), json!(1), json!(4)));
    let strict = h.value("workspace.search", json!({ "query": "todo", "caseSensitive": true }));
    assert_eq!(strict.as_array().unwrap().len(), 1);
    let japanese = h.value("workspace.search", json!({ "query": "名前" }));
    assert_eq!(japanese[0]["col"], json!(9), "{japanese:?}");
    let pattern = h.value("workspace.search", json!({ "query": "fn\\s+(\\w+)\\(", "regex": true, "include": "**/*.rs" }));
    assert_eq!(pattern.as_array().unwrap().len(), 2);
    assert!(h.call("workspace.search", json!({ "query": "(", "regex": true })).is_err());
    assert!(h.call("workspace.search", json!({ "query": "" })).is_err());
}

// ---- PC 全体のファイル ------------------------------------------------------------------

#[test]
fn fs_needs_an_absolute_local_path_and_still_protects_rustcode() {
    let mut h = Harness::new(&[Permission::Fs]);
    let file = h.abs("outside/f.txt");
    h.ready("fs.writeFile", json!({ "path": file, "text": "ファイル" }));
    assert_eq!(h.ready("fs.readFile", json!({ "path": file })), json!("ファイル"));
    assert_eq!(h.ready("fs.stat", json!({ "path": file }))["isFile"], json!(true));
    h.ready("fs.createDir", json!({ "path": h.abs("outside/d/e") }));
    let listed = h.value("fs.list", json!({ "path": h.abs("outside") }));
    let entries: Vec<String> = listed.as_array().unwrap().iter().map(|e| e["name"].as_str().unwrap().to_owned()).collect();
    assert_eq!(entries, ["d", "f.txt"]);
    assert_eq!(listed[0]["path"], json!(h.abs("outside/d")));
    h.ready("fs.rename", json!({ "from": file, "to": h.abs("outside/g.txt") }));
    h.value("fs.delete", json!({ "path": h.abs("outside/g.txt"), "permanent": true }));
    assert!(!h.path("outside/g.txt").exists());

    for path in ["relative.txt", "..\\x", "\\\\server\\share\\x", "\\\\?\\GLOBALROOT\\Device\\x", "/rooted", ""] {
        assert!(h.call("fs.readFile", json!({ "path": path })).is_err(), "{path:?}");
    }
    assert!(h.call("fs.writeFile", json!({ "path": h.abs("data/x.json"), "text": "" })).is_err());
    assert!(h.call("fs.delete", json!({ "path": h.abs("plugins/other/main.rhai") })).is_err());
}

// ---- 外部プログラム --------------------------------------------------------------------

#[test]
fn process_working_directory_without_workspace_is_confined_before_program_lookup() {
    let mut h = Harness::new(&[Permission::Process]);
    h.context.workspace_root = None;
    h.call = CallState::new(&h.context);
    let outside = h.abs("outside");
    // The nonexistent program must not even be looked up for an outside cwd.
    let error = h.error("process.exec", json!({ "command": ["audit-nonexistent"], "cwd": outside }));
    assert!(error.message.contains("Locations outside the open folder cannot be used"), "{error:?}");
}

#[cfg(windows)]
#[test]
fn process_exec_returns_the_output_without_blocking() {
    let mut h = Harness::new(&[Permission::Process]);
    // echo は日本語を表せないコードページで「?」に変換する。UTF-8 をそのままパイプに流す。
    std::fs::write(h.path("ws/output.txt"), "こんにちは\r\n").unwrap();
    let started = Instant::now();
    let task = match h.call("process.exec", json!({ "command": ["cmd", "/D", "/C", "type output.txt& echo err 1>&2& exit 3"] })) {
        Ok(Outcome::Pending(task)) => task,
        other => panic!("{other:?}"),
    };
    assert!(started.elapsed() < Duration::from_millis(500), "呼び出しが待っている");
    let result = h.wait(task).remove(0).result.unwrap();
    assert_eq!(result["code"], json!(3));
    assert!(result["stdout"].as_str().unwrap().contains("こんにちは"), "{result}");
    assert!(result["stderr"].as_str().unwrap().contains("err"), "{result}");

    // 標準入力。
    let echoed = h.value("process.exec", json!({ "command": ["findstr", "^"], "stdin": "a\r\nb\r\n" }));
    assert_eq!(echoed["stdout"].as_str().unwrap().replace("\r\n", "\n"), "a\nb\n");
    // 作業フォルダー(フォルダーの中が基準)。
    let cwd = h.value("process.exec", json!({ "command": ["cmd", "/C", "cd"], "cwd": "sub" }));
    assert!(cwd["stdout"].as_str().unwrap().trim_end().ends_with("sub"), "{cwd}");
    assert!(h.call("process.exec", json!({ "command": ["cmd"], "cwd": "missing" })).is_err());
    // 起動できないものは失敗。
    assert!(h.call("process.exec", json!({ "command": ["no-such-program-xyz"] })).is_err());
    assert!(h.call("process.exec", json!({ "command": [] })).is_err());
    // 時間切れ。
    let slow = h.later("process.exec", json!({ "command": ["ping", "-n", "30", "127.0.0.1"], "timeoutMs": 300 }));
    assert!(slow[0].result.as_ref().unwrap_err().message.contains("did not finish"), "{slow:?}");
}

#[cfg(windows)]
#[test]
fn process_spawn_streams_output_and_accepts_input() {
    let mut h = Harness::new(&[Permission::Process]);
    let task = match h.call("process.spawn", json!({ "command": ["findstr", "^"] })) {
        Ok(Outcome::Stream(task)) => task,
        other => panic!("{other:?}"),
    };
    h.ready("process.write", json!({ "task": task, "data": "one\r\ntwo\r\n" }));
    h.ready("process.write", json!({ "task": task, "close": true }));
    let results = h.wait(task);
    let mut out = String::new();
    for r in &results[..results.len() - 1] {
        let value = r.result.as_ref().unwrap();
        assert_eq!(value["type"], json!("stdout"));
        out += value["data"].as_str().unwrap();
        assert!(!r.done);
    }
    assert_eq!(out.replace("\r\n", "\n"), "one\ntwo\n");
    let last = results.last().unwrap();
    assert!(last.done);
    assert_eq!(last.result.as_ref().unwrap(), &json!({ "type": "exit", "code": 0 }));
    // 終わったプロセスや、ほかのプラグインのプロセスには書けない。
    assert!(h.call("process.write", json!({ "task": task, "data": "x" })).is_err());
}

#[cfg(windows)]
#[test]
fn cancelled_processes_are_killed_including_their_children() {
    let mut h = Harness::new(&[Permission::Process]);
    let marker = h.abs("outside/survived.txt");
    // 孫のプロセスまで含めて、止まったあとにファイルを作らないこと。
    let script = format!("ping -n 3 127.0.0.1 >nul & echo x> \"{marker}\"");
    let task = match h.call("process.spawn", json!({ "command": ["cmd", "/C", script] })) {
        Ok(Outcome::Stream(task)) => task,
        other => panic!("{other:?}"),
    };
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(h.ready("tasks.cancel", json!({ "task": task })), json!(true));
    assert_eq!(h.ready("tasks.cancel", json!({ "task": task })), json!(false));
    std::thread::sleep(Duration::from_millis(3_500));
    assert!(!Path::new(&marker).exists(), "キャンセルしたあとも孫のプロセスが動いていた");
    // プラグインを止めたときも同様。
    let script = format!("ping -n 3 127.0.0.1 >nul & echo x> \"{marker}\"");
    h.call("process.exec", json!({ "command": ["cmd", "/C", script] })).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    h.services.tasks.cancel_instance(1);
    std::thread::sleep(Duration::from_millis(3_500));
    assert!(!Path::new(&marker).exists());
    assert_eq!(h.services.tasks.running(), 0);
}

#[test]
fn a_plugin_cannot_cancel_or_write_to_another_plugins_task() {
    let mut h = Harness::new(&[Permission::Process]);
    let other_task = h.services.tasks.reserve(2).unwrap();
    assert_eq!(h.ready("tasks.cancel", json!({ "task": other_task })), json!(false));
    assert!(h.call("process.write", json!({ "task": other_task, "data": "x" })).is_err());
    assert_eq!(h.services.tasks.running(), 1);
}

// ---- ネットワーク -----------------------------------------------------------------------

/// テストのスコープ内で1回だけ応答し、クライアントの結果とサーバーが実際に受け取った要求を返す。
fn serve_once<T>(
    status: &str,
    content_type: &str,
    body: &[u8],
    request: impl FnOnce(u16, std::sync::mpsc::Sender<()>) -> T,
) -> (T, String) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (release, gate) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        let server = scope.spawn(move || {
            gate.recv_timeout(Duration::from_secs(20)).expect("client did not release the reply");
            reply_once(listener, status, content_type, body)
        });
        let result = request(port, release);
        (result, server.join().unwrap())
    })
}

fn reply_once(listener: TcpListener, status: &str, content_type: &str, body: &[u8]) -> String {
    // The scoped server must also be able to join if the client never connects.
    listener.set_nonblocking(true).unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => panic!("HTTP test server did not accept a connection: {e}"),
        }
    };
    stream.set_nonblocking(false).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    stream.set_write_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut request = Vec::new();
    let mut buffer = [0; 4096];
    let mut expected = None;
    loop {
        let n = stream.read(&mut buffer).unwrap_or(0);
        request.extend_from_slice(&buffer[..n]);
        let text = String::from_utf8_lossy(&request).into_owned();
        if let Some(head_end) = text.find("\r\n\r\n") {
            let length = text[..head_end]
                .lines()
                .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0)))
                .unwrap_or(0);
            expected.get_or_insert(head_end + 4 + length);
        }
        if n == 0 || expected.is_some_and(|e| request.len() >= e) {
            break;
        }
    }
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nX-Test: yes\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).unwrap();
    stream.write_all(body).unwrap();
    String::from_utf8_lossy(&request).into_owned()
}

#[test]
fn http_requests_work_against_a_local_server_without_blocking() {
    let mut h = Harness::new(&[Permission::Network]);
    let (response, request) = serve_once("200 OK", "text/plain; charset=utf-8", "こんにちは".as_bytes(), |port, release| {
        let task = match h.call(
            "http.request",
            json!({ "url": format!("http://127.0.0.1:{port}/path?q=1"), "headers": { "X-Mine": "1" } }),
        ) {
            Ok(Outcome::Pending(task)) => task,
            other => panic!("{other:?}"),
        };
        // The server cannot reply until dispatch has already returned Pending.
        release.send(()).unwrap();
        h.wait(task).remove(0).result.unwrap()
    });
    assert_eq!(response["status"], json!(200));
    assert_eq!(response["body"], json!("こんにちは"));
    assert_eq!(response["headers"]["x-test"], json!("yes"));
    assert!(request.starts_with("GET /path?q=1 HTTP/1.1"), "{request}");
    assert!(request.to_lowercase().contains("x-mine: 1"), "{request}");

    // POST と、HTTP のエラー状態(エラーにせず、状態を返す)。
    let (response, request) = serve_once("404 Not Found", "application/json", b"{\"e\":1}", |port, release| {
        release.send(()).unwrap();
        h.value("http.request", json!({ "url": format!("http://127.0.0.1:{port}/"), "method": "post", "body": "データ" }))
    });
    assert_eq!(response["status"], json!(404));
    assert_eq!(response["body"], json!("{\"e\":1}"));
    assert!(request.starts_with("POST / HTTP/1.1") && request.ends_with("データ"), "{request}");

    // Shift_JIS の応答。
    let (sjis, _, _) = encoding_rs::SHIFT_JIS.encode("日本語");
    let (response, _) = serve_once("200 OK", "text/html; charset=Shift_JIS", &sjis, |port, release| {
        release.send(()).unwrap();
        h.value("http.request", json!({ "url": format!("http://127.0.0.1:{port}/") }))
    });
    assert_eq!(response["body"], json!("日本語"));
}

#[test]
fn http_rejects_bad_urls_and_reports_connection_errors() {
    let mut h = Harness::new(&[Permission::Network]);
    for url in ["file:///C:/Windows/win.ini", "ftp://example.com/", "not a url", "", "http://", "javascript:1"] {
        assert!(h.call("http.request", json!({ "url": url })).is_err(), "{url}");
    }
    // 接続できない(使われていないポート)。
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let results = h.later("http.request", json!({ "url": format!("http://127.0.0.1:{port}/"), "timeoutMs": 3000 }));
    let error = results[0].result.as_ref().unwrap_err();
    assert!(error.message.contains("Could not connect"), "{error:?}");
}

// ---- クリップボード・保存・タイマー --------------------------------------------------------

#[test]
fn clipboard_writes_are_applied_by_the_app_and_visible_to_later_reads() {
    let mut h = Harness::new(&[Permission::Clipboard]);
    h.ready("clipboard.writeText", json!({ "text": "コピー" }));
    assert_eq!(h.ready("clipboard.readText", json!({})), json!("コピー"));
    assert!(h.effects().contains(&crate::plugin::PluginEffect::CopyText("コピー".into())));
    assert!(h.error("clipboard.writeText", json!({ "text": "x".repeat(17 * 1024 * 1024) })).code == HostError::LIMIT);
}

#[test]
fn storage_persists_across_reloads_and_is_limited() {
    let mut h = Harness::new(&[]);
    h.ready("storage.set", json!({ "key": "k", "value": { "n": [1, 2, "三"] } }));
    h.ready("storage.set", json!({ "key": "j", "value": 5 }));
    assert_eq!(h.ready("storage.get", json!({ "key": "k" })), json!({ "n": [1, 2, "三"] }));
    assert_eq!(h.ready("storage.keys", json!({})), json!(["j", "k"]));
    // 別の起動(読み込み直し)でも残る。
    h.services.storage.clear();
    assert_eq!(h.ready("storage.get", json!({ "key": "j" })), json!(5));
    h.ready("storage.set", json!({ "key": "j", "value": null }));
    assert_eq!(h.ready("storage.get", json!({ "key": "j" })), Value::Null);
    assert_eq!(h.ready("storage.keys", json!({})), json!(["k"]));
    // プラグインごとに分かれる。
    h.info.id = "you".into();
    assert_eq!(h.ready("storage.get", json!({ "key": "k" })), Value::Null);
    h.info.id = "me".into();
    // 上限。
    assert!(h.call("storage.set", json!({ "key": "", "value": 1 })).is_err());
    assert!(h.call("storage.set", json!({ "key": "big", "value": "x".repeat(6 * 1024 * 1024) })).is_err());
    let mut deep = json!(1);
    for _ in 0..40 {
        deep = json!([deep]);
    }
    assert!(h.call("storage.set", json!({ "key": "deep", "value": deep })).is_err());
    assert_eq!(h.ready("storage.keys", json!({})), json!(["k"]));
    // 壊れたファイルは、空で上書きせずに失敗にする。
    h.services.storage.clear();
    std::fs::write(h.path("data/plugin-storage/me.json"), "{壊れ").unwrap();
    assert!(h.call("storage.get", json!({ "key": "k" })).is_err());
    assert!(h.call("storage.set", json!({ "key": "k", "value": 1 })).is_err());
    assert_eq!(std::fs::read_to_string(h.path("data/plugin-storage/me.json")).unwrap(), "{壊れ");
}

#[test]
fn storage_set_merges_another_editors_latest_values() {
    let mut h = Harness::new(&[]);
    h.ready("storage.set", json!({ "key": "first", "value": 1 }));
    let path = h.path("data/plugin-storage/me.json");
    std::fs::write(&path, r#"{"first":1,"another":2}"#).unwrap();
    h.services.storage_next.clear();
    h.ready("storage.set", json!({ "key": "third", "value": 3 }));
    let stored: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(stored, json!({"first":1,"another":2,"third":3}));
}

#[test]
fn timers_fire_once_or_repeatedly_until_cancelled() {
    let mut h = Harness::new(&[]);
    let started = Instant::now();
    let results = h.later("timers.start", json!({ "delayMs": 50 }));
    assert_eq!(results.len(), 1);
    assert!(results[0].done && started.elapsed() >= Duration::from_millis(45));

    let task = match h.call("timers.start", json!({ "delayMs": 100, "repeat": true })) {
        Ok(Outcome::Stream(task)) => task,
        other => panic!("{other:?}"),
    };
    let mut counts = Vec::new();
    let end = Instant::now() + Duration::from_secs(10);
    while counts.len() < 3 && Instant::now() < end {
        // Cancel after exactly three deliveries, even if more ticks were queued
        // while the test thread was descheduled.
        while counts.len() < 3 {
            let Some(c) = h.services.tasks.next() else { break };
            assert_eq!(c.task, task);
            assert!(!c.done);
            counts.push(c.result.unwrap());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(counts, [json!(1), json!(2), json!(3)]);
    assert_eq!(h.ready("tasks.cancel", json!({ "task": task })), json!(true));
    std::thread::sleep(Duration::from_millis(300));
    assert!(h.services.tasks.next().is_none(), "止めたあとに結果が届いた");
}

#[test]
fn a_plugin_cannot_start_unlimited_tasks() {
    let mut h = Harness::new(&[]);
    let mut failed = None;
    for i in 0..200 {
        if let Err(e) = h.call("timers.start", json!({ "delayMs": 60_000 })) {
            failed = Some((i, e));
            break;
        }
    }
    let (count, error) = failed.expect("上限がない");
    assert_eq!((count, error.code), (64, HostError::LIMIT));
    h.services.tasks.cancel_instance(1);
    assert_eq!(h.services.tasks.running(), 0);
    assert!(h.call("timers.start", json!({ "delayMs": 1 })).is_ok());
}

// ---- エディターとウィンドウ ---------------------------------------------------------------

#[test]
fn editor_and_window_requests_still_work_through_dispatch() {
    let mut h = Harness::new(&[]);
    let editor = h.ready("editor.get", json!({}));
    assert_eq!((editor["text"].clone(), editor["line"].clone(), editor["name"].clone()), (json!("本文"), json!(1), json!("open.txt")));
    h.ready("editor.replaceSelection", json!({ "text": "追加" }));
    assert_eq!(h.ready("editor.getText", json!({})), json!("追加本文"));
    h.ready("window.setStatus", json!({ "id": "a", "text": "状態", "command": "go-on" }));
    assert_eq!(h.state.status["a"].command.as_deref(), Some("plugin.me.go-on"));
    assert!(h.call("window.setStatus", json!({ "id": "b", "text": "x", "command": "plugin.other.cmd" })).is_err());
    h.ready("window.setStatus", json!({ "id": "a", "text": "" }));
    assert!(h.state.status.is_empty());
    h.ready("editor.setDecorations", json!({ "decorations": [{ "line": 1, "col": 1, "endCol": 3, "color": "error" }] }));
    assert_eq!(h.state.decorations.len(), 1);
    h.ready("editor.setDecorations", json!({ "decorations": [] }));
    assert!(h.state.decorations.is_empty());
    h.ready("languages.setCompletions", json!({ "language": ".RS", "items": [{ "label": "x" }] }));
    assert_eq!(h.state.completions.keys().collect::<Vec<_>>(), [".rs"]);
    assert!(h.error("config.get", json!({ "key": "none" })).message.contains("settings"));
}

#[test]
fn dialogs_are_asynchronous_and_limited() {
    let mut h = Harness::new(&[]);
    let task = match h.call("window.quickPick", json!({ "items": ["a", { "label": "b", "value": 2 }] })) {
        Ok(Outcome::Pending(task)) => task,
        other => panic!("{other:?}"),
    };
    assert_eq!(h.services.dialogs.len(), 1);
    h.services.tasks.resolve(task, Ok(json!(2)));
    assert_eq!(h.wait(task)[0].result, Ok(json!(2)));
    h.services.dialogs.clear();
    // 1 つのプラグインが回答を待たせられるのは 4 つまで(ほかのプラグインの分を残す)。
    for _ in 0..4 {
        h.call("window.confirm", json!({ "message": "?" })).unwrap();
    }
    assert_eq!(h.error("window.inputBox", json!({})).code, HostError::LIMIT);
    assert_eq!(h.services.dialogs.len(), 4);
    // 全体の上限は 16。
    let template = h.services.dialogs[0].clone();
    for other in 0..12 {
        h.services.dialogs.push_back(crate::plugin::contrib::PendingDialog { instance: 1_000 + other, ..template.clone() });
    }
    assert_eq!(h.error("window.inputBox", json!({})).code, HostError::LIMIT);
}

#[test]
fn run_command_cannot_borrow_another_plugins_permissions() {
    let mut h = Harness::new(&[]);
    h.services.command_owners.insert("plugin.strong.act".into(), [Permission::Process].into_iter().collect());
    h.services.command_owners.insert("plugin.weak.act".into(), BTreeSet::new());
    let error = h.error("commands.run", json!({ "command": "plugin.strong.act" }));
    assert_eq!(error.code, HostError::DENIED);
    h.ready("commands.run", json!({ "command": "plugin.weak.act" }));
    // 自分のコマンドは短い ID でも呼べる。
    h.ready("commands.run", json!({ "command": "go-on", "arg": { "x": 1 } }));
    let effects = h.effects();
    assert!(effects.iter().any(|e| matches!(e, crate::plugin::PluginEffect::RunCommandWith { id, .. } if id == "plugin.me.go-on")));
}

#[test]
fn an_unknown_method_is_reported_as_such_not_as_bad_arguments() {
    let unknown = HostCall::parse("no.such.method", json!({})).unwrap_err();
    assert_eq!(unknown.code, HostError::UNKNOWN_METHOD, "{unknown:?}");
    let bad = HostCall::parse("editor.goto", json!({ "line": "x" })).unwrap_err();
    assert_eq!(bad.code, HostError::INVALID, "{bad:?}");
}

#[test]
fn writing_over_a_file_that_cannot_be_read_back_is_refused_or_keeps_its_format() {
    let mut h = Harness::new(&ALL);
    // 読み取りの上限(16 MB)を超えても、改行を保って書く。
    let big = h.path("ws/big.txt");
    std::fs::write(&big, "a\r\n".repeat(6 * 1024 * 1024)).unwrap();
    h.ready("workspace.writeFile", json!({ "path": "big.txt", "text": "x\ny\n" }));
    assert_eq!(std::fs::read(&big).unwrap(), b"x\r\ny\r\n");
    // The larger write-side format-read boundary is inclusive, independent
    // of the editable Document's 8 MiB limit and readFile's 16 MiB limit.
    let ceiling = 32 * 1024 * 1024;
    let mut original = vec![b'a'; ceiling];
    original[ceiling - 2..].copy_from_slice(b"\r\n");
    std::fs::write(&big, &original).unwrap();
    assert!(crate::document::Document::open(1, &big).is_err());
    h.ready("workspace.writeFile", json!({ "path": "big.txt", "text": "x\ny\n" }));
    assert_eq!(std::fs::read(&big).unwrap(), b"x\r\ny\r\n");
    original.push(b'x');
    std::fs::write(&big, &original).unwrap();
    h.error("workspace.writeFile", json!({ "path": "big.txt", "text": "x" }));
    assert_eq!(std::fs::read(&big).unwrap(), original);
    drop(original);
    // UTF-16 は元の形を保てないので、書かない。
    let wide = h.path("ws/wide.txt");
    let original = [0xff, 0xfe, b'a', 0, b'\n', 0];
    std::fs::write(&wide, original).unwrap();
    h.error("workspace.writeFile", json!({ "path": "wide.txt", "text": "x" }));
    assert_eq!(std::fs::read(&wide).unwrap(), original);
}

#[test]
fn long_paths_for_decorations_are_refused_and_keys_are_counted() {
    let mut h = Harness::new(&[]);
    let long = "a".repeat(5_000);
    h.error("editor.setDiagnostics", json!({ "path": long, "diagnostics": [{ "line": 1, "col": 1, "message": "m" }] }));
    h.error("editor.setDecorations", json!({ "path": long, "decorations": [{ "line": 1 }] }));
    assert!(h.state.retained.is_empty());
    h.ready("editor.setDecorations", json!({ "path": "a.txt", "decorations": [{ "line": 1 }] }));
    let (slot, size) = h.state.retained.iter().next().unwrap();
    assert!(*size >= 64 + slot.len() * 2 - "decorations:".len(), "{slot}: {size}");
}

#[test]
fn cancelling_requests_does_not_free_their_threads_early() {
    // 返事をしないサーバー。中止しても、通信中のスレッドは時間切れまで残る。
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let mut h = Harness::new(&ALL);
    let params = json!({ "url": url, "timeoutMs": 3_000 });
    let start = |h: &mut Harness| match h.call("http.request", params.clone()) {
        Ok(Outcome::Pending(task)) => Ok(task),
        other => Err(format!("{other:?}")),
    };
    let tasks: Vec<u64> = (0..64).map(|_| start(&mut h).unwrap()).collect();
    // 通信を始めてから中止する(始める前の中止なら、スレッドはすぐ終わる)。
    std::thread::sleep(Duration::from_millis(500));
    for task in tasks {
        h.services.tasks.cancel(h.info.instance, task);
    }
    assert!(start(&mut h).is_err(), "中止を繰り返すと、スレッドがいくらでも増える");
}

#[test]
fn review_plugin_a5_3_invalid_enum_is_not_unknown_method() {
    for invalid in ["warn", "editor.setDiagnostics"] {
        let error = HostCall::parse("editor.setDiagnostics", json!({"diagnostics":[{"line":1,"message":"x","severity":invalid}]})).err().unwrap();
        assert_ne!(error.code, HostError::UNKNOWN_METHOD, "{error:?}");
        assert!(error.message.contains(invalid), "{error:?}");
    }
    let error = HostCall::parse("missing.method", json!({})).err().unwrap();
    assert_eq!(error.code, HostError::UNKNOWN_METHOD);
}
#[test]
fn review_plugin_a5_7_relative_editor_guard_targets_open_document() {
    let mut h = Harness::new(&[]);
    h.ready("editor.setText", json!({"path":"open.txt","text":"replacement"}));
    assert!(h.call("editor.replaceSelection", json!({"path":"open.txt","text":"x"})).is_ok());
    assert!(h.call("editor.setText", json!({"path":"different.txt","text":"bad"})).is_err());
}
#[test]
fn review_plugin_a5_5_missing_cwd_is_distinct_from_untrusted_workspace() {
    let mut h = Harness::new(&[Permission::Process]);
    let error = h.error("process.exec", json!({"command":["audit-nonexistent"],"cwd":"missing-directory"}));
    assert!(error.message.contains("working folder does not exist"), "{error:?}");
    h.context.workspace_trusted = false;
    h.call = CallState::new(&h.context);
    let error = h.error("process.exec", json!({"command":["audit-nonexistent"],"cwd":"sub"}));
    assert!(error.message.contains("Untrusted folder"), "{error:?}");
}
