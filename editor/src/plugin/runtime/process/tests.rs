//! 外部プロセス型と、ひな形・例のテスト。Python や Node がない PC では、その分を飛ばす。
use std::collections::BTreeSet;
#[cfg(windows)]
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

#[cfg(any(windows, target_os = "linux"))]
use super::resolve;
use super::*;
use crate::plugin::contrib::{UiEvent, UiEventKind, Widget};
use crate::plugin::{
    EditorContext, PluginEffect, PluginEvent, PluginHost, TemplateKind, create_template_of, install_from_folder,
};

const WAIT: Duration = Duration::from_secs(30);

struct Temp(PathBuf);

impl Temp {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("rustcode-process-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("plugins")).unwrap();
        Self(dir)
    }

    fn plugins(&self) -> PathBuf {
        self.0.join("plugins")
    }

    /// Python のプラグイン "p"。SDK も置く。
    fn python(&self, extra: &str, script: &str) -> PathBuf {
        let dir = self.plugins().join("p");
        std::fs::create_dir_all(&dir).unwrap();
        let manifest = format!(
            "id='p'\nname='試験'\nruntime='process'\ncommand=['python','main.py']\npermissions=['process']\n\
             [[commands]]\nid='act'\ntitle='act'\n{extra}"
        );
        std::fs::write(dir.join("plugin.toml"), manifest).unwrap();
        std::fs::write(dir.join("main.py"), script).unwrap();
        std::fs::write(dir.join("rustcode.py"), include_str!("../../../../../sdk/python/rustcode.py")).unwrap();
        dir
    }

    fn host(&self) -> PluginHost {
        let mut host = PluginHost::default();
        host.set_data_dir(&self.0.join("data"));
        host.load(&self.plugins(), &BTreeSet::new());
        host
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        // 子プロセスが作業フォルダーにしていると、終わるまで消せない。
        for _ in 0..100 {
            if std::fs::remove_dir_all(&self.0).is_ok() || !self.0.exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

fn have(program: &str) -> bool {
    let found = find_program(program, Path::new(".")).is_ok_and(|path| {
        std::process::Command::new(path).arg("--version").output().is_ok_and(|o| o.status.success())
    });
    if !found {
        eprintln!("{program} がないので飛ばします");
    }
    found
}

fn ctx() -> EditorContext {
    EditorContext { line: 1, col: 1, ..Default::default() }
}

fn approve(host: &mut PluginHost, id: &str, ctx: &EditorContext) -> Vec<PluginEffect> {
    host.request_review(id);
    let shown = host.pending_review().expect("確認の対象");
    host.approve(&shown, ctx)
}

/// `done` が真になるまで、非同期の依頼を処理する。
fn pump_until(
    host: &mut PluginHost,
    ctx: &EditorContext,
    effects: &mut Vec<PluginEffect>,
    mut done: impl FnMut(&PluginHost, &[PluginEffect]) -> bool,
) {
    let started = Instant::now();
    while !done(host, effects) {
        match host.next_delivery() {
            Some(delivery) => effects.extend(host.deliver(delivery, ctx)),
            None => std::thread::sleep(Duration::from_millis(5)),
        }
        assert!(
            started.elapsed() < WAIT,
            "時間切れ: {effects:?}\n{:?}\n{:?}",
            host.log_lines(),
            host.plugins.iter().map(|p| (&p.error, &p.runtime_error)).collect::<Vec<_>>()
        );
    }
}

fn notified(effects: &[PluginEffect], text: &str) -> bool {
    effects.iter().any(|e| matches!(e, PluginEffect::Notify(m) if m.contains(text)))
}

fn logged(host: &PluginHost, text: &str) -> bool {
    host.log_lines().iter().any(|l| l.contains(text))
}

#[cfg(windows)]
#[test]
fn programs_are_never_picked_from_the_plugin_folder_by_name() {
    let temp = Temp::new();
    let plugin = temp.0.join("plugins/p");
    let bin = temp.0.join("bin");
    std::fs::create_dir_all(plugin.join("tools")).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    for file in [plugin.join("tool.exe"), plugin.join("tools/own.cmd"), bin.join("tool.exe")] {
        std::fs::write(file, "").unwrap();
    }
    // 相対の項目と、プラグインフォルダーの中の項目は使わない。
    let search = std::env::join_paths([Path::new("."), &plugin, &bin]).unwrap();
    let find = |name: &str| resolve::program(name, &plugin, Some(&search));
    assert_eq!(find("tool").unwrap(), bin.join("tool.exe"));
    assert_eq!(find("tool.exe").unwrap(), bin.join("tool.exe"));
    assert_eq!(find("tools/own").unwrap(), plugin.join("tools/own.cmd"));
    assert!(find("./missing").is_err());
    assert!(find("rustcode-no-such-program").unwrap_err().contains("PATH"));
    assert!(find("C:tool").is_err());
}

#[cfg(target_os = "linux")]
#[test]
fn linux_program_lookup_requires_an_absolute_path_entry_and_executable_file() {
    use std::os::unix::fs::PermissionsExt;

    let temp = Temp::new();
    let plugin = temp.0.join("plugins/p");
    let bin = temp.0.join("bin");
    std::fs::create_dir_all(&plugin).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    for file in [plugin.join("tool"), bin.join("tool"), bin.join("python3")] {
        std::fs::write(&file, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    std::fs::write(bin.join("document"), "not a program").unwrap();
    let search = std::env::join_paths([Path::new(""), Path::new("."), &plugin, &bin]).unwrap();
    let find = |name: &str| resolve::program(name, &plugin, Some(&search));
    assert_eq!(find("tool").unwrap(), bin.canonicalize().unwrap().join("tool"));
    assert_eq!(find("./tool").unwrap(), plugin.canonicalize().unwrap().join("tool"));
    assert_eq!(find("python").unwrap(), bin.canonicalize().unwrap().join("python3"));
    assert!(find("document").is_err());
}

fn run_hello_template(kind: TemplateKind) {
    let temp = Temp::new();
    let opened = create_template_of(&temp.plugins(), "hello-ext", kind).unwrap();
    assert!(opened.is_file());
    let mut host = temp.host();
    assert_eq!(host.awaiting().len(), 1, "ひな形は自動で許可しない");
    let context = EditorContext {
        file_path: Some(temp.0.join("メモ.txt")),
        text: "世界".into(),
        selection: "世界".into(),
        col: 3,
        ..ctx()
    };
    let mut effects = approve(&mut host, "hello-ext", &context);
    effects.extend(host.run_command("plugin.hello-ext.hello", &context));
    // Deliver the reply after the user has switched to a different buffer.
    let other = EditorContext { text: "untouched".into(), ..ctx() };
    pump_until(&mut host, &other, &mut effects, |_, e| notified(e, "Created a greeting in a new tab"));
    assert!(effects.contains(&PluginEffect::NewDocument { text: "Hello, 世界!".into(), language: None }), "{effects:?}");
    assert!(!effects.iter().any(|e| matches!(e, PluginEffect::ReplaceSelection(_) | PluginEffect::SetText(_))));
    let big = "x".repeat(1024 * 1024 + 1);
    let large = EditorContext { text: big.clone(), selection: big, ..ctx() };
    let mut declined = host.run_command("plugin.hello-ext.hello", &large);
    pump_until(&mut host, &other, &mut declined, |_, e| notified(e, "Selection preview is incomplete; no greeting created"));
    assert!(!declined.iter().any(|e| matches!(e, PluginEffect::NewDocument { .. } | PluginEffect::ReplaceSelection(_) | PluginEffect::SetText(_))));
    effects.extend(host.emit(PluginEvent::Save, &context));
    pump_until(&mut host, &context, &mut effects, |h, _| logged(h, "Saved: メモ.txt"));
    // 受け取らないイベントは送らない。
    assert!(host.wants(PluginEvent::Save));
    assert!(!host.wants_change_events());
    assert_eq!(host.plugins[0].runtime_error, None);
}

#[test]
fn the_python_template_works() {
    if have("python") {
        run_hello_template(TemplateKind::Python);
    }
}

#[test]
fn the_javascript_template_works() {
    if have("node") {
        run_hello_template(TemplateKind::JavaScript);
    }
}

#[test]
fn every_template_loads_without_errors() {
    for kind in TemplateKind::ALL {
        let temp = Temp::new();
        let opened = create_template_of(&temp.plugins(), "sample", kind).unwrap();
        assert!(opened.is_file(), "{kind:?}");
        assert!(create_template_of(&temp.plugins(), "sample", kind).is_err());
        let host = temp.host();
        assert_eq!(host.plugins[0].error, None, "{kind:?}");
        assert!(!temp.0.join("data/plugin-permissions.json").exists());
        let external = matches!(kind, TemplateKind::Python | TemplateKind::JavaScript);
        assert_eq!(host.awaiting().len(), usize::from(external), "{kind:?}");
        assert_eq!(host.themes().len(), usize::from(kind == TemplateKind::Theme), "{kind:?}");
    }
}

#[test]
fn the_view_template_adds_items_from_the_view_and_the_menu() {
    let temp = Temp::new();
    create_template_of(&temp.plugins(), "board", TemplateKind::View).unwrap();
    let mut host = temp.host();
    let key = host.views()[0].key;
    let open = host.open_view(key).unwrap();
    host.ui_event(open, &ctx());
    let submit = UiEvent {
        plugin: "board".into(),
        view: "main".into(),
        widget: "text".into(),
        kind: UiEventKind::Submit,
        value: json!(" 牛乳 "),
        command: None,
        arg: Value::Null,
    };
    host.ui_event(submit.clone(), &ctx());
    let selected = EditorContext { text: "卵".into(), selection: "卵".into(), col: 2, ..ctx() };
    host.run_command("plugin.board.add-selection", &selected);
    let state = host.view_state("board", "main");
    let labels: Vec<&str> = state
        .widgets
        .iter()
        .find_map(|w| match w {
            Widget::List { items, .. } => Some(items.iter().map(|i| i.label.as_str()).collect()),
            _ => None,
        })
        .unwrap();
    assert_eq!(labels, ["牛乳", "卵"], "{:?}", host.log_lines());
    let select = UiEvent { widget: "items".into(), kind: UiEventKind::Select, value: json!("1"), ..submit };
    assert_eq!(host.ui_event(select, &ctx()), [PluginEffect::ReplaceSelection("卵".into())]);
}

#[test]
fn requests_replies_errors_and_dialogs_round_trip() {
    if !have("python") {
        return;
    }
    let temp = Temp::new();
    temp.python(
        "[[commands]]\nid='boom'\ntitle='boom'\n",
        r#"
import os
import rustcode

@rustcode.command("act")
def act(context, arg):
    print("標準出力は通信に使わない", arg)
    try:
        rustcode.workspace.read_file("a.txt")
    except rustcode.RustCodeError as error:
        rustcode.window.notify(f"拒否 {error.code}")
    try:
        rustcode.call("no.such")
    except rustcode.RustCodeError as error:
        rustcode.window.notify(f"不明 {error.code}")
    choice = rustcode.window.quick_pick(["あ", {"label": "い", "value": 2}])
    rustcode.window.notify(f"選択 {choice} {os.path.basename(os.getcwd())} {os.environ['RUSTCODE_PLUGIN_ID']}")

@rustcode.command("boom")
def boom(context, arg):
    raise ValueError("こわれた")

rustcode.run()
"#,
    );
    let mut host = temp.host();
    let mut effects = approve(&mut host, "p", &ctx());
    effects.extend(host.run_command_with("plugin.p.act", json!({ "n": 1 }), &ctx()));
    pump_until(&mut host, &ctx(), &mut effects, |h, _| h.has_dialog());
    assert!(notified(&effects, &format!("拒否 {}", HostError::DENIED)), "{effects:?}");
    assert!(notified(&effects, &format!("不明 {}", HostError::UNKNOWN_METHOD)), "{effects:?}");
    host.answer_dialog(json!(2));
    pump_until(&mut host, &ctx(), &mut effects, |_, e| notified(e, "選択 2 p p"));
    pump_until(&mut host, &ctx(), &mut effects, |h, _| logged(h, "標準出力は通信に使わない"));

    effects.extend(host.run_command("plugin.p.boom", &ctx()));
    // The RPC error and the traceback arrive on separate reader threads.
    pump_until(&mut host, &ctx(), &mut effects, |h, e| {
        notified(e, "ValueError: こわれた") && logged(h, "Traceback")
    });
    assert!(host.plugins[0].runtime.is_some(), "例外があっても動き続ける");
}

fn next_message(runtime: &mut ProcessRuntime) -> Message {
    let started = Instant::now();
    loop {
        if let Some(message) = runtime.poll() {
            return message;
        }
        assert!(started.elapsed() < WAIT, "返事がない");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn next_request(runtime: &mut ProcessRuntime) -> (u64, String, Value) {
    loop {
        match next_message(runtime) {
            Message::Request { request, method, params } => return (request, method, params),
            Message::Exited(reason) => panic!("{reason}"),
            Message::Log(line) => eprintln!("{line}"),
        }
    }
}

#[test]
fn streams_and_notifications_follow_the_protocol() {
    if !have("python") {
        return;
    }
    let temp = Temp::new();
    // SDK を使わない、素の書き方。
    let dir = temp.python(
        "",
        r#"
import json, sys

def send(message):
    sys.stdout.write(json.dumps(message) + "\n")
    sys.stdout.flush()

def read():
    return json.loads(sys.stdin.buffer.readline())

assert read()["method"] == "initialize"
print("not json", flush=True)
send({"jsonrpc": "2.0", "id": "initialize", "result": {"events": ["change"]}})
send({"jsonrpc": "2.0", "id": "abc", "method": "timers.start", "params": {"delayMs": 1}})
reply = read()
send({"method": "log", "params": {"message": json.dumps(reply, sort_keys=True)}})
for _ in range(2):
    message = read()
    send({"method": "log", "params": {"message": json.dumps([message["method"], message["params"]["value"], message["params"]["done"]])}})
message = read()
send({"method": "log", "params": {"message": "event " + message["params"]["name"]}})
send({"method": "log", "params": {"message": "closed " + read()["method"]}})
"#,
    );
    let info = PluginInfo { id: "p".into(), name: "試験".into(), dir, ..Default::default() };
    let command = ["python".to_owned(), "main.py".to_owned()];
    let mut runtime = ProcessRuntime::launch(&info, &command, Arc::new(|| {})).unwrap();
    assert!(!runtime.handles(PluginEvent::Change), "返事の前は on_change を送らない");
    assert!(runtime.handles(PluginEvent::Save));

    assert!(matches!(next_message(&mut runtime), Message::Log(l) if l.contains("not json")));
    let (request, method, params) = next_request(&mut runtime);
    assert_eq!((method.as_str(), params), ("timers.start", json!({ "delayMs": 1 })));
    assert!(runtime.handles(PluginEvent::Change));
    assert!(!runtime.handles(PluginEvent::Save));
    runtime.reply(request, Ok(Outcome::Stream(7)));
    let message = |runtime: &mut ProcessRuntime| next_request(runtime).2["message"].as_str().unwrap().to_owned();
    assert_eq!(message(&mut runtime), r#"{"id": "abc", "jsonrpc": "2.0", "result": {"task": 7}}"#);

    let mut call = CallState::new(&ctx());
    for (value, done) in [(1, false), (2, true)] {
        let result = Ok(json!(value));
        runtime
            .invoke(Invocation::Completion { task: 7, result: &result, done }, &mut call, WAIT)
            .unwrap();
        assert_eq!(message(&mut runtime), format!(r#"["task", {value}, {done}]"#).replace("true", "true"));
    }
    let payload = json!({});
    runtime
        .invoke(Invocation::Event { event: PluginEvent::Change, payload: &payload }, &mut call, WAIT)
        .unwrap();
    assert_eq!(message(&mut runtime), "event change");
    // 通知の失敗は返せないので、記録に残す。
    runtime.requests.insert(999, (None, "editor.goto".into()));
    runtime.reply(999, Err(HostError::invalid("だめ")));
    assert!(matches!(runtime.poll(), Some(Message::Log(l)) if l == "editor.goto: だめ"));
    runtime.shutdown();
    assert!(runtime.poll().is_none());
    assert!(!runtime.handles(PluginEvent::Change));
}

#[test]
fn a_crashing_plugin_reports_its_last_error_line() {
    if !have("python") {
        return;
    }
    let temp = Temp::new();
    temp.python("", "raise RuntimeError('起動に失敗')\n");
    let mut host = temp.host();
    let mut effects = approve(&mut host, "p", &ctx());
    pump_until(&mut host, &ctx(), &mut effects, |h, _| h.plugins[0].runtime_error.is_some());
    let reason = host.plugins[0].runtime_error.clone().unwrap();
    assert!(reason.contains("exit code 1") && reason.contains("RuntimeError: 起動に失敗"), "{reason}");
    assert!(host.plugins[0].runtime.is_none());
}

#[test]
fn an_oversized_line_stops_the_plugin() {
    if !have("python") {
        return;
    }
    let temp = Temp::new();
    temp.python(
        "",
        "import sys, time\nsys.stdout.write('x' * (33 * 1024 * 1024))\nsys.stdout.flush()\ntime.sleep(60)\n",
    );
    let mut host = temp.host();
    let mut effects = approve(&mut host, "p", &ctx());
    pump_until(&mut host, &ctx(), &mut effects, |h, _| h.plugins[0].runtime.is_none());
    assert!(logged(&host, "too large"), "{:?}", host.log_lines());
}

// 並列テストで別のプログラムに PID が再利用されても、起動した親子だけを待てるようにする。
#[cfg(windows)]
fn observe(pid: u32) -> OwnedHandle {
    use std::ffi::c_void;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
    }
    const SYNCHRONIZE: u32 = 0x0010_0000;
    // SAFETY: OpenProcess が成功したときだけ、所有権を一度だけ渡す。
    unsafe {
        let handle = OpenProcess(SYNCHRONIZE, 0, pid);
        assert!(!handle.is_null(), "PID {pid}: {}", std::io::Error::last_os_error());
        OwnedHandle::from_raw_handle(handle)
    }
}

#[cfg(windows)]
fn exited(handle: &OwnedHandle, milliseconds: u32) -> bool {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn WaitForSingleObject(handle: *mut std::ffi::c_void, milliseconds: u32) -> u32;
    }
    // SAFETY: 待っている間は SYNCHRONIZE 権限のあるハンドルを保持する。
    match unsafe { WaitForSingleObject(handle.as_raw_handle(), milliseconds) } {
        0 => true,
        258 => false,
        _ => panic!("{}", std::io::Error::last_os_error()),
    }
}

#[cfg(windows)]
fn wait_for_exit(processes: &[(u32, OwnedHandle)]) {
    let deadline = Instant::now() + Duration::from_secs(10);
    for (pid, handle) in processes {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(exited(handle, remaining.as_millis() as u32), "プロセスが残っています: {pid}");
    }
}

/// 孫プロセスを作るプラグインを起動して、両方の番号とハンドルを返す。
#[cfg(windows)]
fn start_with_grandchild(temp: &Temp, last: &str) -> (PluginHost, Vec<(u32, OwnedHandle)>) {
    temp.python(
        "",
        &format!(
            r#"
import json, os, subprocess, sys, time
child = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(60)"])
def send(message):
    sys.stdout.write(json.dumps(message) + "\n")
    sys.stdout.flush()
send({{"method": "window.notify", "params": {{"message": f"pids {{os.getpid()}} {{child.pid}}"}}}})
{last}
"#
        ),
    );
    let mut host = temp.host();
    let mut effects = approve(&mut host, "p", &ctx());
    pump_until(&mut host, &ctx(), &mut effects, |_, e| notified(e, "pids "));
    let processes: Vec<_> = effects
        .iter()
        .find_map(|e| match e {
            PluginEffect::Notify(m) => m.strip_prefix("pids "),
            _ => None,
        })
        .unwrap()
        .split(' ')
        .map(|p| {
            let pid = p.parse().unwrap();
            (pid, observe(pid))
        })
        .collect();
    assert_eq!(processes.len(), 2);
    assert!(processes.iter().all(|(_, handle)| !exited(handle, 0)));
    (host, processes)
}

#[cfg(windows)]
#[test]
fn no_process_is_left_after_disable_drop_or_exit() {
    if !have("python") {
        return;
    }
    let stubborn = "time.sleep(60)";
    // 無効化(再読み込み)。
    let temp = Temp::new();
    let (mut host, processes) = start_with_grandchild(&temp, stubborn);
    let started = Instant::now();
    host.load(&temp.plugins(), &["p".to_owned()].into());
    assert!(started.elapsed() < Duration::from_millis(400), "止めるのを待たない");
    wait_for_exit(&processes);

    // アプリの終了。
    let temp = Temp::new();
    let (host, processes) = start_with_grandchild(&temp, stubborn);
    drop(host);
    wait_for_exit(&processes);

    // プラグインが自分で終わったときは、残した孫も止める。
    let temp = Temp::new();
    let (mut host, processes) = start_with_grandchild(&temp, "time.sleep(0.5)");
    let mut effects = Vec::new();
    pump_until(&mut host, &ctx(), &mut effects, |h, _| h.plugins[0].runtime.is_none());
    wait_for_exit(&processes);
}

fn example(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sdk/examples").join(name)
}

#[test]
fn examples_carry_the_current_sdk() {
    let python = include_str!("../../../../../sdk/python/rustcode.py");
    let javascript = include_str!("../../../../../sdk/javascript/rustcode.js");
    assert_eq!(std::fs::read_to_string(example("python-todo").join("rustcode.py")).unwrap(), python);
    assert_eq!(std::fs::read_to_string(example("js-json-tools").join("rustcode.js")).unwrap(), javascript);
    assert_eq!(std::fs::read_to_string(example("python-web-tools").join("rustcode.py")).unwrap(), python);
}

#[test]
fn the_python_todo_example_works() {
    if !have("python") {
        return;
    }
    let temp = Temp::new();
    install_from_folder(&temp.plugins(), &example("python-todo")).unwrap();
    let work = temp.0.join("work");
    std::fs::create_dir_all(work.join("sub")).unwrap();
    std::fs::write(work.join("sub/a.rs"), "fn a() {}\n// TODO: 直す\n").unwrap();
    let context = EditorContext {
        workspace_root: Some(work.clone()),
        file_path: Some(work.join("sub/a.rs")),
        text: "fn a() {}\n// TODO: 直す\n".into(),
        ..ctx()
    };
    let mut host = temp.host();
    let mut effects = approve(&mut host, "python-todo", &context);
    effects.extend(host.run_command("plugin.python-todo.scan", &context));
    pump_until(&mut host, &context, &mut effects, |_, e| {
        e.iter().any(|e| matches!(e, PluginEffect::ShowView(_)))
    });
    let state = host.view_state("python-todo", "todo");
    let node = state
        .widgets
        .iter()
        .find_map(|w| match w {
            Widget::Tree { nodes, .. } => nodes.first().cloned(),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{:?}", host.log_lines()));
    assert!(node.label.ends_with("a.rs"), "{}", node.label);
    assert_eq!(node.children[0].label, "// TODO: 直す");
    assert_eq!(host.status_items(), ["TODO 1"]);

    let select = UiEvent {
        plugin: "python-todo".into(),
        view: "todo".into(),
        widget: "hits".into(),
        kind: UiEventKind::Select,
        value: json!(node.children[0].id),
        command: None,
        arg: Value::Null,
    };
    effects.clear();
    effects.extend(host.ui_event(select, &context));
    pump_until(&mut host, &context, &mut effects, |_, e| {
        e.iter().any(|e| matches!(e, PluginEffect::GotoPosition { line: 2, .. }))
    });
    assert!(effects.iter().any(|e| matches!(e, PluginEffect::OpenFile(p) if p.ends_with("a.rs"))), "{effects:?}");

    effects.extend(host.emit(PluginEvent::Save, &context));
    pump_until(&mut host, &context, &mut effects, |h, _| !h.diagnostics().is_empty());
}

#[test]
fn the_javascript_json_example_works() {
    if !have("node") {
        return;
    }
    let temp = Temp::new();
    install_from_folder(&temp.plugins(), &example("js-json-tools")).unwrap();
    let context = EditorContext {
        file_path: Some("C:\\work\\a.json".into()),
        text: "{\"b\":12345678901234567890,\"a\":\"\u{2028}\"}\n".into(),
        ..ctx()
    };
    let mut host = temp.host();
    let mut effects = approve(&mut host, "js-json-tools", &context);
    effects.extend(host.run_command("plugin.js-json-tools.format", &context));
    pump_until(&mut host, &context, &mut effects, |_, e| e.iter().any(|e| matches!(e, PluginEffect::NewDocument { .. })));
    let formatted = "{\n  \"b\": 12345678901234567890,\n  \"a\": \"\u{2028}\"\n}\n";
    assert!(effects.contains(&PluginEffect::NewDocument { text: formatted.into(), language: Some("json".into()) }), "{effects:?}");

    effects.clear();
    effects.extend(host.run_command("plugin.js-json-tools.choose", &context));
    pump_until(&mut host, &context, &mut effects, |h, _| h.has_dialog());
    host.answer_dialog(json!("minify"));
    pump_until(&mut host, &context, &mut effects, |_, e| e.iter().any(|e| matches!(e, PluginEffect::NewDocument { .. })));

    let broken = EditorContext { text: "{\n  \"a\": ,\n}".into(), ..context.clone() };
    effects.extend(host.emit(PluginEvent::Save, &broken));
    pump_until(&mut host, &broken, &mut effects, |h, _| !h.diagnostics().is_empty());
    assert_eq!(host.plugins[0].runtime_error, None, "{:?}", host.log_lines());
}

/// 1 回だけ応答する、この PC の中のサーバー。
fn serve_once(body: &'static str) -> (String, std::thread::JoinHandle<()>) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = [0; 2048];
        let _ = stream.read(&mut request);
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(body.as_bytes());
    });
    (url, server)
}

#[test]
fn the_python_web_example_uses_network_clipboard_and_process() {
    if !have("python") {
        return;
    }
    let temp = Temp::new();
    install_from_folder(&temp.plugins(), &example("python-web-tools")).unwrap();
    let (url, server) = serve_once("取得した本文\n");
    let context = EditorContext {
        file_path: Some("C:\\work\\メモ.txt".into()),
        text: url.clone(),
        selection: url,
        ..ctx()
    };
    let mut host = temp.host();
    assert_eq!(host.awaiting().len(), 1);
    // 許可する前は、何も動かない。
    assert!(host.run_command("plugin.python-web-tools.fetch", &context).iter().all(|e| !matches!(e, PluginEffect::NewDocument { .. } | PluginEffect::ReplaceSelection(_))));
    let mut effects = approve(&mut host, "python-web-tools", &context);
    effects.extend(host.run_command("plugin.python-web-tools.fetch", &context));
    pump_until(&mut host, &context, &mut effects, |_, e| notified(e, "文字を新しいタブに表示しました"));
    server.join().unwrap();
    assert!(effects.contains(&PluginEffect::NewDocument { text: "取得した本文\n".into(), language: None }), "{effects:?}");

    effects.clear();
    effects.extend(host.run_command("plugin.python-web-tools.copy-path", &context));
    pump_until(&mut host, &context, &mut effects, |_, e| notified(e, "パスをコピーしました"));
    assert!(effects.contains(&PluginEffect::CopyText("C:\\work\\メモ.txt".into())), "{effects:?}");

    // 権限を取り消すと、起動中のプロセスも止まり、使えなくなる。
    host.revoke("python-web-tools").unwrap();
    assert!(host.plugins[0].runtime.is_none());
}

#[test]
fn the_python_sdk_runs_programs_and_streams_without_blocking() {
    if !have("python") {
        return;
    }
    let temp = Temp::new();
    temp.python(
        "",
        r#"
import sys
import rustcode

lines = []

def on_output(result):
    if result["done"]:
        rustcode.window.notify("終了 " + "|".join(lines) + f" {result['value']['code']}")
    elif result["value"]["type"] == "stdout":
        lines.append(result["value"]["data"].strip())

@rustcode.command("act")
def act(context, arg):
    done = rustcode.process.exec([sys.executable, "-X", "utf8", "-c", "print('一括')"])
    rustcode.window.notify("exec " + done["stdout"].strip())
    rustcode.process.spawn([sys.executable, "-X", "utf8", "-c", "print('逐次')"], on_output)
    ticks = []
    def on_tick(result):
        ticks.append(1)
        if len(ticks) == 3:
            rustcode.window.notify("tick 3")
            rustcode.tasks.cancel(result["task"])
    rustcode.timers.start(on_tick, 10, repeat=True)

rustcode.run()
"#,
    );
    let mut host = temp.host();
    let mut effects = approve(&mut host, "p", &ctx());
    effects.extend(host.run_command("plugin.p.act", &ctx()));
    pump_until(&mut host, &ctx(), &mut effects, |_, e| notified(e, "tick 3") && notified(e, "終了 逐次 0"));
    assert!(notified(&effects, "exec 一括"), "{effects:?}");
}

#[test]
fn the_javascript_sdk_runs_programs_and_streams() {
    if !have("node") {
        return;
    }
    let temp = Temp::new();
    let dir = temp.plugins().join("p");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("plugin.toml"),
        "id='p'\nname='試験'\nruntime='process'\ncommand=['node','main.js']\npermissions=['process']\n\
         [[commands]]\nid='act'\ntitle='act'\n",
    )
    .unwrap();
    std::fs::write(dir.join("rustcode.js"), include_str!("../../../../../sdk/javascript/rustcode.js")).unwrap();
    std::fs::write(
        dir.join("main.js"),
        r#"
const rustcode = require("./rustcode");
rustcode.command("act", async () => {
  const done = await rustcode.processes.exec([process.execPath, "-e", "console.log('一括')"]);
  await rustcode.window.notify("exec " + done.stdout.trim());
  const lines = [];
  await rustcode.processes.spawn([process.execPath, "-e", "console.log('逐次')"], async (result) => {
    if (result.done) await rustcode.window.notify(`終了 ${lines.join("|")} ${result.value.code}`);
    else if (result.value.type === "stdout") lines.push(result.value.data.trim());
  });
  let ticks = 0;
  await rustcode.timers.start(async (result) => {
    if (++ticks === 3) {
      await rustcode.window.notify("tick 3");
      await rustcode.tasks.cancel(result.task);
    }
  }, 10, true);
  try {
    await rustcode.workspace.readFile("a.txt");
  } catch (error) {
    await rustcode.window.notify(`拒否 ${error.code}`);
  }
});
rustcode.run();
"#,
    )
    .unwrap();
    let mut host = temp.host();
    let mut effects = approve(&mut host, "p", &ctx());
    effects.extend(host.run_command("plugin.p.act", &ctx()));
    pump_until(&mut host, &ctx(), &mut effects, |_, e| {
        notified(e, "tick 3") && notified(e, "終了 逐次 0") && notified(e, &format!("拒否 {}", HostError::DENIED))
    });
    assert!(notified(&effects, "exec 一括"), "{effects:?}");
}

#[test]
fn both_sdks_open_a_new_tab_and_stat_workspace_files_and_one_shot_timers_return_at_once() {
    if have("python") {
        let temp = Temp::new();
        temp.python(
            "",
            r#"
import rustcode

@rustcode.command("act")
def act(context, arg):
    rustcode.editor.new_document("結果\n", "json")
    # 1 回だけのタイマーも、待たされずに番号が返る。
    task = rustcode.timers.start(lambda result: rustcode.window.notify("鳴った"), 20)
    rustcode.window.notify("番号 " + str(isinstance(task, int)))
    try:
        rustcode.workspace.stat("a.txt")
    except rustcode.RustCodeError as error:
        rustcode.window.notify(f"拒否 {error.code}")

rustcode.run()
"#,
        );
        let mut host = temp.host();
        let mut effects = approve(&mut host, "p", &ctx());
        effects.extend(host.run_command("plugin.p.act", &ctx()));
        pump_until(&mut host, &ctx(), &mut effects, |_, e| {
            notified(e, "鳴った") && notified(e, "番号 True") && notified(e, &format!("拒否 {}", HostError::DENIED))
        });
        assert!(
            effects.contains(&PluginEffect::NewDocument { text: "結果\n".into(), language: Some("json".into()) }),
            "{effects:?}"
        );
    }
    if have("node") {
        let temp = Temp::new();
        let dir = temp.plugins().join("p");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("plugin.toml"),
            "id='p'\nname='試験'\nruntime='process'\ncommand=['node','main.js']\npermissions=['process']\n\
             [[commands]]\nid='act'\ntitle='act'\n",
        )
        .unwrap();
        std::fs::write(dir.join("rustcode.js"), include_str!("../../../../../sdk/javascript/rustcode.js")).unwrap();
        std::fs::write(
            dir.join("main.js"),
            r#"
const rustcode = require("./rustcode");
rustcode.command("act", async () => {
  await rustcode.editor.newDocument("差分", "diff");
  await rustcode.timers.start(() => rustcode.window.notify("鳴った"), 20);
  try { await rustcode.workspace.stat("a.txt"); } catch (error) { await rustcode.window.notify(`拒否 ${error.code}`); }
});
rustcode.run();
"#,
        )
        .unwrap();
        let mut host = temp.host();
        let mut effects = approve(&mut host, "p", &ctx());
        effects.extend(host.run_command("plugin.p.act", &ctx()));
        pump_until(&mut host, &ctx(), &mut effects, |_, e| {
            notified(e, "鳴った") && notified(e, &format!("拒否 {}", HostError::DENIED))
        });
        assert!(
            effects.contains(&PluginEffect::NewDocument { text: "差分".into(), language: Some("diff".into()) }),
            "{effects:?}"
        );
    }
}

#[test]
fn a_plugin_that_floods_or_sends_garbage_cannot_stall_or_crash_the_host() {
    if !have("python") {
        return;
    }
    let temp = Temp::new();
    temp.python(
        "",
        r#"
import json, sys, time
out = sys.stdout
def send(message):
    out.write(json.dumps(message) + "\n")
init = json.loads(sys.stdin.readline())
send({"jsonrpc": "2.0", "id": init["id"], "result": {"events": ["save", "change"]}})
# 壊れた行、型の違う行、深すぎる入れ子、バイナリ。
for line in ['not json', '{"method": 5}', '[1,2,3]', '{"id": {}, "result": 1}', '[' * 300000, '{"method":"log","params":' + '[' * 300000]:
    out.write(line + "\n")
out.flush()
sys.stdout.buffer.write(b"\xff\xfe\x00 binary \x80\n")
sys.stdout.flush()
# 大量の依頼(通知と、失敗する依頼と、巨大な画面)。
for i in range(5000):
    send({"jsonrpc": "2.0", "method": "window.notify", "params": {"message": "x" * 1000}})
for i in range(1000):
    send({"jsonrpc": "2.0", "id": i, "method": "window.setView", "params": {"view": "nope", "widgets": []}})
for i in range(10):
    send({"jsonrpc": "2.0", "id": f"w{i}", "method": "window.setPanel", "params": {"widgets": [{"type": "label", "text": "あ" * 1500000}]}})
for i in range(1000):
    send({"jsonrpc": "2.0", "method": "log", "params": {"message": "line\n[other] 偽の行\n" * 50}})
send({"jsonrpc": "2.0", "method": "log", "params": {"message": "全部送りました"}})
out.flush()
time.sleep(60)
"#,
    );
    let mut host = temp.host();
    let mut effects = approve(&mut host, "p", &ctx());
    let started = Instant::now();
    let mut frames = 0;
    let mut worst = Duration::ZERO;
    // 1 フレームぶんの処理(アプリと同じ上限: 64 件か 10 ミリ秒)を繰り返し、1 回あたりの最長を測る。
    while !logged(&host, "全部送りました") {
        let frame = Instant::now();
        for count in 1.. {
            let Some(delivery) = host.next_delivery() else { break };
            effects.extend(host.deliver(delivery, &ctx()));
            if count >= 64 || frame.elapsed() >= Duration::from_millis(10) {
                break;
            }
        }
        worst = worst.max(frame.elapsed());
        frames += 1;
        std::thread::sleep(Duration::from_millis(1));
        assert!(started.elapsed() < Duration::from_secs(60), "処理しきれない: {frames} フレーム");
    }
    eprintln!("{frames} フレーム、最長 {worst:?}、操作 {}", effects.len());
    assert!(worst < Duration::from_millis(1_500), "1 フレームが長すぎる: {worst:?}");
    assert!(host.plugins[0].runtime.is_some(), "壊れた行で止まった");
    // 本体の行や別のプラグインの行に見せかけられない: 改行を含む文章も、行ごとに自分の ID が付く。
    assert!(host.log_lines().iter().all(|l| l.starts_with("[p]") || l.starts_with("出力")), "{:?}", &host.log_lines()[..5]);
    assert!(host.log_lines().len() <= 1_000);
}

#[test]
fn the_plugin_process_starts_with_an_environment_that_the_open_folder_cannot_steer() {
    if !have("python") {
        return;
    }
    let temp = Temp::new();
    temp.python(
        "",
        r#"
import os
import rustcode

@rustcode.command("act")
def act(context, arg):
    names = [os.environ.get(f"GIT_CONFIG_KEY_{i}") for i in range(int(os.environ.get("GIT_CONFIG_COUNT", "0")))]
    required = [key for key in names if key in ('core.fsmonitor', 'core.hooksPath')]
    if os.name == "nt":
        info = os.environ.get("NoDefaultCurrentDirectoryInExePath")
    else:
        info = "1" if all(os.path.isabs(entry) for entry in os.environ["PATH"].split(os.pathsep)) else "0"
    rustcode.window.notify(f"env {info} {required}")

rustcode.run()
"#,
    );
    let mut host = temp.host();
    let mut effects = approve(&mut host, "p", &ctx());
    effects.extend(host.run_command("plugin.p.act", &ctx()));
    pump_until(&mut host, &ctx(), &mut effects, |_, e| notified(e, "env "));
    assert!(notified(&effects, "env 1 "), "{effects:?}");
    assert!(notified(&effects, "core.fsmonitor") && notified(&effects, "core.hooksPath"), "{effects:?}");
}

#[test]
fn a_plugin_that_never_reads_its_input_is_stopped_before_it_eats_the_memory() {
    if !have("python") {
        return;
    }
    let temp = Temp::new();
    temp.python(
        "",
        r#"
import json, sys, time
init = json.loads(sys.stdin.readline())
sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": init["id"], "result": {"events": ["save"]}}) + "\n")
sys.stdout.flush()
# 以後、標準入力を読まない(パイプがいっぱいになる)。
time.sleep(120)
"#,
    );
    let mut host = temp.host();
    approve(&mut host, "p", &ctx());
    // 1 MB の選択範囲を付けた保存のイベントを送り続ける。読まない相手に、溜め続けてはいけない。
    let big = "あ".repeat(400_000);
    let context = EditorContext { text: big.clone(), selection: big, line: 1, col: 1, ..Default::default() };
    let started = Instant::now();
    let mut sent = 0;
    while host.plugins[0].runtime_error.is_none() {
        host.emit(PluginEvent::Save, &context);
        sent += 1;
        std::thread::sleep(Duration::from_millis(2));
        assert!(started.elapsed() < WAIT && sent < 2_000, "読まない相手に送り続けている: {sent} 件");
    }
    let error = host.plugins[0].runtime_error.clone().unwrap();
    assert!(error.contains("Stopped"), "{error}");
    // 止めたあとは、何も受け付けない(UI は待たされない)。
    let after = Instant::now();
    host.emit(PluginEvent::Save, &context);
    assert!(after.elapsed() < Duration::from_secs(5));
}

#[cfg(windows)]
#[test]
fn python_manager_shortcut_is_not_a_process_runtime_executable() {
    let temp = tempfile::tempdir().unwrap();
    let plugin = temp.path().join("plugin");
    let manager = temp.path().join("AppData/Local/Python/bin");
    let direct = temp.path().join("runtime");
    for dir in [&plugin, &manager, &direct] {
        std::fs::create_dir_all(dir).unwrap();
    }
    for dir in [&manager, &direct] {
        std::fs::write(dir.join("python.exe"), b"ordinary fixture, not executed").unwrap();
    }
    std::fs::write(manager.join("python.exe.__target__"), b"metadata not read").unwrap();
    let search = std::env::join_paths([&manager, &direct]).unwrap();
    let err = resolve::program("python", &plugin, Some(&search)).unwrap_err();
    assert!(err.contains("Python launcher cannot be safely managed"), "{err}");
    let err = resolve::program(manager.join("python.exe").to_str().unwrap(), &plugin, Some(&search)).unwrap_err();
    assert!(err.contains("Python launcher cannot be safely managed"), "{err}");
    let search = std::env::join_paths([&direct, &manager]).unwrap();
    assert_eq!(resolve::program("python", &plugin, Some(&search)).unwrap(), direct.join("python.exe"));
    assert_eq!(resolve::program(direct.join("python.exe").to_str().unwrap(), &plugin, None).unwrap(), direct.join("python.exe"));
    let venv = temp.path().join("venv/Scripts");
    std::fs::create_dir_all(&venv).unwrap();
    std::fs::write(venv.join("python.exe"), b"ordinary fixture, not executed").unwrap();
    let search = std::env::join_paths([&venv, &manager]).unwrap();
    assert_eq!(resolve::program("python", &plugin, Some(&search)).unwrap(), venv.join("python.exe"));
}

#[cfg(windows)]
#[test]
fn actual_python_app_alias_is_refused_when_supplied() {
    // The native gate supplies a known existing OS alias; CI may have none.
    let Some(alias) = std::env::var_os("RUSTCODE_TEST_WINDOWS_PYTHON_ALIAS").map(PathBuf::from) else { return };
    let temp = tempfile::tempdir().unwrap();
    let search = std::env::join_paths([alias.parent().unwrap()]).unwrap();
    for name in ["python", alias.to_str().unwrap()] {
        let err = resolve::program(name, temp.path(), Some(&search)).unwrap_err();
        assert!(err.contains("Python launcher cannot be safely managed"), "{err}");
    }
}
