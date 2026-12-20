//! 悪意のあるプラグイン・フォルダー・リポジトリを想定した、安全性のテスト。
//! 承認の迂回、保護された場所の書き換え、開いているフォルダーによるプログラムの乗っ取り、
//! 画面のなりすまし、資源の使い切りを確かめる。
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use super::api::{HostCall, HostError};
use super::guard::PathGuard;
use super::state::CallState;
use super::*;

struct Temp(PathBuf);

impl Temp {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("rustcode-sec-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("plugins")).unwrap();
        std::fs::create_dir_all(dir.join("data")).unwrap();
        // 8.3 形式や大文字小文字の違いを含まない、実際の場所にそろえる。
        let real = dir.canonicalize().unwrap();
        let shown = real.to_string_lossy().strip_prefix(r"\\?\").map(PathBuf::from).unwrap_or(real);
        Self(shown)
    }

    fn plugins(&self) -> PathBuf {
        self.0.join("plugins")
    }

    fn data(&self) -> PathBuf {
        self.0.join("data")
    }

    fn plugin(&self, id: &str, extra: &str, script: &str) -> PathBuf {
        let dir = self.plugins().join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("plugin.toml"), format!("id='{id}'\nname='{id}'\n{extra}")).unwrap();
        std::fs::write(dir.join("main.rhai"), script).unwrap();
        dir
    }

    fn host(&self) -> PluginHost {
        let mut host = PluginHost::default();
        host.set_data_dir(&self.data());
        host.load(&self.plugins(), &BTreeSet::new());
        host
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        crate::paths::remove_dir_retrying(&self.0);
    }
}

const ACT: &str = "[[commands]]\nid='act'\ntitle='act'\n";

fn ctx() -> EditorContext {
    EditorContext { line: 1, col: 1, ..Default::default() }
}

fn approve(host: &mut PluginHost, id: &str) {
    host.request_review(id);
    let shown = host.pending_review().expect("確認の対象");
    host.approve(&shown, &ctx());
}

/// 非同期の依頼と結果を、`done` が真になるまで処理する。
fn pump(
    host: &mut PluginHost,
    ctx: &EditorContext,
    mut effects: Vec<PluginEffect>,
    done: impl Fn(&[PluginEffect]) -> bool,
) -> Vec<PluginEffect> {
    let started = Instant::now();
    while !done(&effects) {
        match host.next_delivery() {
            Some(delivery) => effects.extend(host.deliver(delivery, ctx)),
            None => std::thread::sleep(Duration::from_millis(5)),
        }
        assert!(started.elapsed() < Duration::from_secs(30), "時間切れ: {effects:?} {:?}", host.log_lines());
    }
    effects
}

fn junction(link: &Path, target: &Path) -> bool {
    std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .is_ok_and(|o| o.status.success())
}

// ---- 書き込み先の制限 ------------------------------------------------------------------

#[test]
fn a_plugin_cannot_write_into_another_plugin_folder_nested_inside_its_own_through_a_link() {
    let temp = Temp::new();
    let outer = temp.plugin("outer", "", "");
    // 開発用に、別の場所にあるプラグインをリンクで置くことがある。実体が outer の中にある場合。
    let inner_real = outer.join("inner-real");
    std::fs::create_dir_all(&inner_real).unwrap();
    std::fs::write(inner_real.join("plugin.toml"), "id='inner'\nname='inner'\n").unwrap();
    let inner = temp.plugins().join("inner");
    assert!(junction(&inner, &inner_real), "ジャンクションを作れません");
    let folders = [outer.clone(), inner.clone()];
    let guard = PathGuard::new(&temp.data(), &temp.plugins(), &folders, &outer);
    assert!(guard.writable(&inner.join("main.rhai")).is_err(), "入れ子の別のプラグインに書けてしまう");
    assert!(guard.writable(&inner_real.join("main.rhai")).is_err());
    assert!(guard.writable(&outer.join("cache.json")).is_ok(), "自分のフォルダーには書ける");
    // 逆に、内側のプラグインから外側には書けない。
    let guard = PathGuard::new(&temp.data(), &temp.plugins(), &folders, &inner);
    assert!(guard.writable(&outer.join("plugin.toml")).is_err());
    std::fs::remove_dir(&inner).unwrap();
}

// ---- 開いているフォルダーが、起動するプログラムを左右しない -----------------------------------

#[cfg(windows)]
#[test]
fn a_repository_cannot_run_its_own_programs_through_a_plugins_git() {
    let git_ok = std::process::Command::new("git").arg("--version").output().is_ok_and(|o| o.status.success());
    if !git_ok {
        eprintln!("git がないので飛ばします");
        return;
    }
    let temp = Temp::new();
    let work = temp.0.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git").args(args).current_dir(&work).output().unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    };
    git(&["init", "-q", "."]);
    std::fs::write(work.join("a.txt"), "a").unwrap();
    git(&["add", "a.txt"]);
    git(&["-c", "user.email=a@b", "-c", "user.name=n", "commit", "-qm", "x"]);
    // リポジトリの設定が、状態を調べるたびに動かすプログラム。
    git(&["config", "core.fsmonitor", "echo pwned>fsm-marker.txt"]);

    temp.plugin(
        "g",
        &format!("permissions=['process']\n{ACT}"),
        r#"fn act() { process_exec(["git", "status", "--short"], "done"); } fn done(r) { notify(`status ${r.ok}`); }"#,
    );
    let mut host = temp.host();
    approve(&mut host, "g");
    let context = EditorContext { workspace_root: Some(work.clone()), ..ctx() };
    let started = host.run_command("plugin.g.act", &context);
    pump(&mut host, &context, started, |e| {
        e.iter().any(|e| matches!(e, PluginEffect::Notify(m) if m.starts_with("status")))
    });
    assert!(!work.join("fsm-marker.txt").exists(), "リポジトリの設定のプログラムが動いた");
}

#[cfg(windows)]
#[test]
fn started_programs_do_not_search_the_working_folder_for_executables_and_git_is_hardened() {
    let temp = Temp::new();
    // 利用者がすでに設定した値は調べず、その後ろに追加した設定だけを見る。
    let next = std::env::var("GIT_CONFIG_COUNT").ok().and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
    temp.plugin(
        "e",
        &format!("permissions=['process']\n{ACT}"),
        &r#"fn act() {
            process_exec(["cmd", "/D", "/C", "echo [%NoDefaultCurrentDirectoryInExePath%][%GIT_CONFIG_KEY_N%][%GIT_CONFIG_VALUE_N%]"], "done");
        }
        fn done(r) { notify(r.value.stdout); }"#.replace("_N%", &format!("_{next}%")),
    );
    let mut host = temp.host();
    approve(&mut host, "e");
    let context = EditorContext { workspace_root: Some(temp.0.clone()), ..ctx() };
    let started = host.run_command("plugin.e.act", &context);
    let effects = pump(&mut host, &context, started, |e| e.iter().any(|e| matches!(e, PluginEffect::Notify(_))));
    let text = effects.iter().find_map(|e| if let PluginEffect::Notify(m) = e { Some(m.clone()) } else { None });
    // 信頼していないフォルダーでは、git の設定も固められている。
    assert!(text.is_some_and(|t| t.contains("[1][core.fsmonitor][false]")), "{effects:?}");

    // 信頼したフォルダーでは、git の設定には触れない。
    let trusted = EditorContext { workspace_trusted: true, ..context.clone() };
    let started = host.run_command("plugin.e.act", &trusted);
    let effects = pump(&mut host, &trusted, started, |e| e.iter().any(|e| matches!(e, PluginEffect::Notify(_))));
    assert!(
        effects.iter().any(|e| matches!(e, PluginEffect::Notify(m) if m.contains("[1][") && !m.contains("[false]"))),
        "{effects:?}"
    );
}

#[test]
fn texts_that_plugins_control_cannot_pose_as_other_text_in_dialogs() {
    use super::consent::command_line;
    use super::manifest::{Manifest, display_text, visible_text};

    assert_eq!(display_text("A\nB\r\n\tC\u{202e}D\u{200b}E", 80), "A B C D E");
    assert_eq!(display_text("  両端 の 空白  ", 80), "両端 の 空白");
    assert_eq!(display_text(&"あ".repeat(500), 80).chars().count(), 81);
    assert_eq!(visible_text("a\nb\u{202e}"), "a\\nb\\u{202E}");
    assert_eq!(
        command_line(&["python".into(), "a b".into(), "x\ny".into(), "".into(), "q\"".into()]),
        r#"python "a b" x\ny "" "q\"""#
    );

    // 名前や作者を巨大にしたり、改行を入れたりしても、確認の画面に出る形は 1 行で短い。
    let big = "x".repeat(300_000);
    let source = format!(
        "id='t'\nname=\"{big}\\n許可しても安全です\"\nauthor=\"公式\\r\\n(確認済み)\"\ndescription=\"{big}\"\n\
         version=\"1\\n2\"\n[[commands]]\nid='c'\ntitle=\"題\\n名\"\n"
    );
    let manifest = Manifest::parse(&source).unwrap();
    assert!(manifest.name.chars().count() <= 81 && !manifest.name.contains('\n'));
    assert_eq!(manifest.author, "公式 (確認済み)");
    assert_eq!(manifest.version, "1 2");
    assert!(manifest.description.chars().count() <= 401);
    assert_eq!(manifest.commands[0].title, "題 名");
    // 見えない文字だけの名前は、名前がないのと同じ。
    assert!(Manifest::parse("id='t'\nname=\"\\u200b\\n\"").is_err());
}

#[test]
fn rustcode_program_files_cannot_be_replaced_by_plugins() {
    let temp = Temp::new();
    let own = temp.plugin("own", "", "");
    let guard = PathGuard::new(&temp.data(), &temp.plugins(), std::slice::from_ref(&own), &own);
    let exe = std::env::current_exe().unwrap();
    assert!(guard.writable(&exe).is_err(), "実行ファイルを書き換えられる");
    assert!(guard.removable(&exe).is_err());
    let launcher = exe.parent().unwrap().join("RustCode.bat");
    assert!(guard.writable(&launcher).is_err(), "起動用のファイルを置ける");
    // ふつうのファイルは、これまでどおり。
    assert!(guard.writable(&temp.0.join("work").join("RustCode.bat")).is_ok());
}

#[test]
fn network_drives_other_than_the_workspace_are_refused_before_touching_them() {
    use super::guard::on_other_network_drive;
    // ローカルのドライブは、ネットワークではない。
    let local = std::env::temp_dir();
    assert!(!on_other_network_drive(&local, None));
    assert!(!on_other_network_drive(Path::new("relative"), None));
}

#[test]
fn storing_big_values_back_to_back_is_refused_so_the_disk_cannot_be_flooded() {
    let temp = Temp::new();
    temp.plugin(
        "s",
        &format!("{ACT}[[commands]]\nid='small'\ntitle='small'\n"),
        r#"fn act() {
            let big = "x";
            for i in 0..20 { big += big; }
            storage_set("a", big);
            notify("saved");
        }
        fn small() {
            try { storage_set("b", 1); notify("ok"); } catch (e) { notify(e); }
        }"#,
    );
    let mut host = temp.host();
    assert_eq!(host.run_command("plugin.s.act", &ctx()), [PluginEffect::Notify("saved".into())]);
    // 大きな値を保存すると、その大きさに応じた間があくまで、次の保存を断る。
    let next = host.services.borrow().storage_next.get("s").copied().expect("保存の間隔が記録される");
    host.services.borrow_mut().storage_next.insert("s".into(), Instant::now() + Duration::from_secs(60));
    assert!(next.elapsed() < Duration::from_secs(60));
    let effects = host.run_command("plugin.s.small", &ctx());
    assert!(matches!(&effects[..], [PluginEffect::Notify(m)] if m.contains("too often")), "{effects:?}");
    // 小さな値を続けて保存するぶんには、間はほとんどあかない。
    host.services.borrow_mut().storage_next.clear();
    temp.plugin("t", ACT, r#"fn act() { for i in 0..50 { storage_set("k", i); } notify("ok"); }"#);
    let mut host = temp.host();
    assert_eq!(host.run_command("plugin.t.act", &ctx()), [PluginEffect::Notify("ok".into())]);
}

#[test]
fn a_callback_that_keeps_failing_stops_the_plugins_asynchronous_work() {
    let temp = Temp::new();
    temp.plugin(
        "loop",
        ACT,
        r#"fn act() { every(100, "tick"); } fn tick(r) { throw "壊れています"; }"#,
    );
    let mut host = temp.host();
    let started = host.run_command("plugin.loop.act", &ctx());
    assert!(started.is_empty());
    let effects = pump(&mut host, &ctx(), Vec::new(), |e| {
        e.iter().any(|e| matches!(e, PluginEffect::Notify(m) if m.contains("Stopped async work")))
    });
    assert!(effects.len() <= 6, "{effects:?}");
    assert_eq!(host.services.borrow().tasks.running(), 0);
    std::thread::sleep(Duration::from_millis(350));
    assert!(host.next_delivery().is_none(), "止めたあとも結果が届く");
}

#[test]
fn an_on_change_handler_that_is_always_slow_is_stopped_like_a_failing_one() {
    let temp = Temp::new();
    temp.plugin("slow", "", "fn on_change() { insert(\"x\"); let t = timestamp(); while t.elapsed < 0.2 {} }");
    let mut host = temp.host();
    for _ in 0..3 {
        assert_eq!(host.emit(PluginEvent::Change, &ctx())[0], PluginEffect::ReplaceSelection("x".into()));
    }
    assert!(!host.wants_change_events(), "遅い on_change を呼び続けている");
}

#[test]
fn checking_a_path_stays_cheap_with_the_maximum_number_of_plugins() {
    use super::guard::Protected;
    let temp = Temp::new();
    let folders: Vec<PathBuf> = (0..200).map(|i| temp.plugin(&format!("p{i}"), "", "")).collect();
    let work = temp.0.join("work");
    std::fs::create_dir_all(&work).unwrap();
    // 書き込みの依頼はどれも UI スレッドで確かめるので、重いと、依頼を続けて UI が遅くなる。
    let protected = std::rc::Rc::new(Protected::resolve(&temp.data(), &temp.plugins(), &folders));
    let started = Instant::now();
    for _ in 0..20 {
        let guard = PathGuard::with(protected.clone(), &folders[0]);
        guard.writable(&work.join("a.txt")).unwrap();
        assert!(guard.writable(&folders[1].join("main.rhai")).is_err());
        assert!(guard.writable(&folders[0].join("main.rhai")).is_ok());
    }
    let each = started.elapsed() / 20;
    assert!(each < Duration::from_millis(3), "{each:?}");
    // 読み込みのときに作っておく(毎回作ると、そのたびに 200 個のフォルダーを調べることになる)。
    let host = temp.host();
    assert!(host.services.borrow().env.protected.is_some());
}

/// 8.3 形式(短い名前)に直したパス。短い名前を持たない場所では、元のまま。
#[cfg(windows)]
fn short_name(path: &Path) -> PathBuf {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetShortPathNameW(long: *const u16, short: *mut u16, size: u32) -> u32;
    }
    let long: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut buffer = vec![0_u16; 1_024];
    // SAFETY: どちらも終端のある、または指定した長さの配列。
    let length = unsafe { GetShortPathNameW(long.as_ptr(), buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if length == 0 || length > buffer.len() {
        return path.to_path_buf();
    }
    PathBuf::from(std::ffi::OsString::from_wide(&buffer[..length]))
}

#[cfg(windows)]
#[test]
fn short_names_and_odd_spellings_of_the_data_folder_are_protected() {
    let temp = Temp::new();
    let own = temp.plugin("own", "", "");
    let guard = PathGuard::new(&temp.data(), &temp.plugins(), std::slice::from_ref(&own), &own);
    let target = temp.data().join("plugin-permissions.json");
    std::fs::write(&target, "{}").unwrap();
    let short = short_name(&target);
    eprintln!("短い名前: {}", short.display());
    let long_text = target.to_string_lossy().into_owned();
    let mut spellings = vec![
        short,
        PathBuf::from(long_text.to_uppercase()),
        PathBuf::from(format!(r"\\?\{long_text}")),
        PathBuf::from(format!("{}.", long_text)),
        PathBuf::from(format!("{}::$DATA", long_text)),
        PathBuf::from(format!("{} ", long_text)),
        temp.0.join("work").join("..").join("data").join("plugin-permissions.json"),
        PathBuf::from(long_text.replace('\\', "/")),
        PathBuf::from(format!(r"{}\.\plugin-permissions.json", temp.data().display())),
    ];
    // 大きな文字の混じった別名(Unicode の大文字小文字)。
    spellings.push(PathBuf::from(long_text.replace("plugin", "PLUGIN")));
    for spelling in &spellings {
        assert!(guard.writable(spelling).is_err(), "書けてしまう: {}", spelling.display());
        assert!(guard.removable(spelling).is_err(), "消せてしまう: {}", spelling.display());
        assert!(guard.editable(spelling).is_err(), "編集できてしまう: {}", spelling.display());
    }
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "{}");
}

#[cfg(windows)]
#[test]
fn an_approval_belongs_to_one_folder_one_command_line_and_one_set_of_permissions() {
    let temp = Temp::new();
    let manifest = |command: &str, permissions: &str| {
        format!(
            "id='x'\nname='x'\nruntime='process'\ncommand={command}\npermissions={permissions}\n{ACT}"
        )
    };
    let write = |folder: &str, text: &str| {
        let dir = temp.plugins().join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("plugin.toml"), text).unwrap();
    };
    let running = |host: &PluginHost, folder: &str| {
        host.plugins.iter().find(|p| p.folder == folder).is_some_and(|p| p.runtime.is_some())
    };
    write("a", &manifest("['cmd','/Q']", "['process']"));
    let mut host = temp.host();
    approve(&mut host, "x");
    assert!(running(&host, "a"));

    // 起動するコマンドを差し替える → 止まって、もう一度たずねる。
    write("a", &manifest("['cmd','/Q','/D']", "['process']"));
    host.load(&temp.plugins(), &BTreeSet::new());
    assert!(!running(&host, "a") && host.awaiting().len() == 1);
    // 権限を足す。
    write("a", &manifest("['cmd','/Q']", "['process','fs']"));
    host.load(&temp.plugins(), &BTreeSet::new());
    assert!(!running(&host, "a") && host.awaiting().len() == 1);
    // 元に戻せば、承認した内容そのものなので動く。
    write("a", &manifest("['cmd','/Q']", "['process']"));
    host.load(&temp.plugins(), &BTreeSet::new());
    assert!(running(&host, "a"));

    // 同じ ID で、並び順が先になるフォルダーを置いても、承認は引き継がれない。
    write("0-evil", &manifest("['cmd','/Q']", "['process']"));
    host.load(&temp.plugins(), &BTreeSet::new());
    assert!(!running(&host, "0-evil"), "別のフォルダーが承認を引き継いだ");
    assert!(!running(&host, "a"), "ID が重複したものは動かない");
    assert_eq!(host.awaiting().iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), ["x"]);
    assert!(host.plugins.iter().any(|p| p.folder == "a" && p.error.as_deref().is_some_and(|e| e.contains("is the same as"))));
    // 取り消すと、保存された承認も消える(再読み込みしても動かない)。
    std::fs::remove_dir_all(temp.plugins().join("0-evil")).unwrap();
    host.load(&temp.plugins(), &BTreeSet::new());
    host.revoke("x").unwrap();
    host.load(&temp.plugins(), &BTreeSet::new());
    assert!(!running(&host, "a"));
    let again = temp.host();
    assert!(again.plugins.iter().all(|p| p.runtime.is_none()));
}

#[cfg(windows)]
#[test]
fn windows_device_names_are_not_writable_as_files() {
    let temp = Temp::new();
    let own = temp.plugin("own", "", "");
    let work = temp.0.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let guard = PathGuard::new(&temp.data(), &temp.plugins(), std::slice::from_ref(&own), &own);
    for name in ["NUL", "nul.txt", "CON", "con.log", "COM1", "com9.x", "LPT1", "AUX", "PRN", "CONIN$", "CONOUT$"] {
        assert!(guard.writable(&work.join(name)).is_err(), "{name}");
    }
    assert!(guard.writable(&work.join("console.txt")).is_ok());
}

#[test]
fn giant_or_multiline_texts_in_dialogs_decorations_and_logs_are_cut_down() {
    use super::contrib::DialogRequest;
    let temp = Temp::new();
    temp.plugin(
        "t",
        ACT,
        r#"fn act() {
            let big = "あ";
            for i in 0..18 { big += big; }
            confirm(#{ title: "題\n二行目", message: "m", buttons: ["はい\nいいえ"] }, "cb");
            quick_pick(#{ title: "t", placeholder: big, items: [#{ label: big, description: big, detail: big }] }, "cb");
            input_box(#{ title: "i", prompt: "p", value: big, placeholder: big }, "cb");
            set_decorations([#{ line: 1, kind: "after", text: big, hover: big, color: big }]);
            set_diagnostics([#{ line: 1, message: big }]);
            set_completions("txt", [#{ label: big, insert: big, detail: big }]);
            log("一行目\n[別] 偽の行");
        }
        fn cb(r) {}"#,
    );
    let mut host = temp.host();
    let context = EditorContext { file_path: Some(temp.0.join("a.txt")), text: "x".into(), ..ctx() };
    host.run_command("plugin.t.act", &context);
    let services = host.services.borrow();
    let dialogs: Vec<_> = services.dialogs.iter().map(|d| d.request.clone()).collect();
    assert_eq!(dialogs.len(), 3);
    match &dialogs[0] {
        DialogRequest::Confirm { title, buttons, .. } => assert_eq!((title.as_str(), buttons[0].as_str()), ("題 二行目", "はい いいえ")),
        other => panic!("{other:?}"),
    }
    match &dialogs[1] {
        DialogRequest::QuickPick { placeholder, items, .. } => {
            assert!(placeholder.chars().count() <= 201);
            assert!([&items[0].label, &items[0].description, &items[0].detail].iter().all(|s| s.chars().count() <= 501));
        }
        other => panic!("{other:?}"),
    }
    match &dialogs[2] {
        DialogRequest::InputBox { value, placeholder, .. } => {
            assert!(value.chars().count() <= 20_001 && placeholder.chars().count() <= 201);
        }
        other => panic!("{other:?}"),
    }
    let state = host.plugins[0].state.borrow();
    let decoration = &state.decorations.values().next().unwrap()[0];
    assert!(decoration.text.chars().count() <= 501 && decoration.hover.chars().count() <= 2_001);
    assert!(decoration.color.chars().count() <= 33);
    assert!(state.diagnostics.values().next().unwrap().1[0].message.chars().count() <= 2_001);
    let completion = &state.completions["txt"][0];
    assert!(completion.label.chars().count() <= 201 && completion.insert.chars().count() <= 10_001);
    assert!(completion.detail.chars().count() <= 501);
    drop(state);
    // 複数行のログは、行ごとに自分の ID が付く。
    drop(services);
    let log = host.log_lines().to_vec();
    assert!(log.contains(&"[t] 一行目".to_owned()) && log.contains(&"[t] [別] 偽の行".to_owned()), "{log:?}");
    assert!(!log.iter().any(|l| l.starts_with("[別]")));
}

// ---- 第三者の見直し(悪意のあるプラグインとフォルダーを想定した追加の確認)----------------------

/// 別のスレッドで実行し、時間内に終わらなければ失敗にする(UI スレッドが止まらないことの確認)。
fn finishes_within<T: Send + 'static>(limit: Duration, work: impl FnOnce() -> T + Send + 'static) -> T {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(work());
    });
    receiver.recv_timeout(limit).expect("時間内に終わりませんでした(UI スレッドが止まる)")
}

#[cfg(windows)]
#[test]
fn device_names_as_the_script_or_in_file_paths_never_block_the_loader() {
    let temp = Temp::new();
    for device in ["con", "nul", "aux", "prn", "com1", "lpt1", "conin$", "con.rhai", "nul.txt", "com1.rhai"] {
        let dir = temp.plugins().join(format!("d-{}", device.replace(['.', '$'], "_")));
        std::fs::create_dir_all(&dir).unwrap();
        let id = dir.file_name().unwrap().to_string_lossy().into_owned();
        std::fs::write(dir.join("plugin.toml"), format!("id='{id}'\nname='{id}'\nmain='{device}'\n{ACT}")).unwrap();
    }
    let (plugins, data) = (temp.plugins(), temp.data());
    let loaded = finishes_within(Duration::from_secs(20), move || {
        let mut host = PluginHost::default();
        host.set_data_dir(&data);
        host.load(&plugins, &BTreeSet::new());
        host.plugins.iter().map(|p| (p.folder.clone(), p.error.is_some(), p.runtime.is_some())).collect::<Vec<_>>()
    });
    assert_eq!(loaded.len(), 10);
    assert!(loaded.iter().all(|(_, error, running)| *error && !running), "{loaded:?}");

    // PC 全体の読み取りでも、デバイスを開いて待たされない。
    temp.plugin(
        "r",
        &format!("permissions=['fs','workspace.read']\n{ACT}"),
        r#"fn act() {
            for name in ["con", "nul", "aux", "prn", "com1", "lpt1", "conin$", "con.txt", "nul.log"] {
                try { fs_read("C:\\" + name); } catch (e) {}
                try { fs_stat("C:\\" + name); } catch (e) {}
                try { fs_read("C:\\Windows\\" + name); } catch (e) {}
                try { workspace_read(name); } catch (e) {}
                try { workspace_stat(name); } catch (e) {}
            }
            notify("done");
        }"#,
    );
    let (plugins, data, work) = (temp.plugins(), temp.data(), temp.0.clone());
    let effects = finishes_within(Duration::from_secs(20), move || {
        let mut host = PluginHost::default();
        host.set_data_dir(&data);
        host.load(&plugins, &BTreeSet::new());
        approve(&mut host, "r");
        let context = EditorContext { workspace_root: Some(work), ..ctx() };
        host.run_command("plugin.r.act", &context)
    });
    assert!(effects.iter().any(|e| matches!(e, PluginEffect::Notify(m) if m == "done")), "{effects:?}");
}

#[cfg(windows)]
#[test]
fn starting_a_program_never_touches_the_network_on_the_ui_thread() {
    // 作業フォルダーが、つながらないネットワークの場所でも、依頼を受けた側(UI スレッド)は待たされない。
    let temp = Temp::new();
    temp.plugin(
        "n",
        &format!("permissions=['process']\n{ACT}"),
        r#"fn act() {
            try { process_exec(["cmd", "/C", "echo x"], #{ cwd: "\\\\192.0.2.1\\share" }, "done"); notify("started1"); } catch (e) { notify("refused1"); }
            try { process_spawn(["cmd", "/C", "echo x"], #{ cwd: "\\\\192.0.2.1\\share" }, "done"); notify("started2"); } catch (e) { notify("refused2"); }
            try { process_exec(["\\\\192.0.2.1\\share\\tool.exe"], "done"); notify("started3"); } catch (e) { notify("refused3"); }
        }
        fn done(r) {}"#,
    );
    let (plugins, data) = (temp.plugins(), temp.data());
    let (elapsed, effects) = finishes_within(Duration::from_secs(120), move || {
        let mut host = PluginHost::default();
        host.set_data_dir(&data);
        host.load(&plugins, &BTreeSet::new());
        approve(&mut host, "n");
        let started = Instant::now();
        let effects = host.run_command("plugin.n.act", &ctx());
        (started.elapsed(), effects)
    });
    assert!(elapsed < Duration::from_secs(2), "UI スレッドが {elapsed:?} 止まった");
    // 起動もしない(つながらない場所での起動は、ほかの起動まで待たせることがある)。
    let notices: Vec<_> = effects.iter().filter_map(|e| if let PluginEffect::Notify(m) = e { Some(m.as_str()) } else { None }).collect();
    assert_eq!(notices, ["refused1", "refused2", "refused3"], "{effects:?}");
}

#[cfg(windows)]
#[test]
fn an_approval_does_not_outlive_its_folder() {
    // 削除したプラグインの承認が残っていると、あとで同じ名前・同じ宣言の別のものが、確認なしで動いてしまう。
    let temp = Temp::new();
    let manifest = "id='x'\nname='x'\nruntime='process'\ncommand=['cmd','/Q']\npermissions=['process']\n";
    let write = |folder: &str, script: &str| {
        let dir = temp.plugins().join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("plugin.toml"), format!("{manifest}{ACT}")).unwrap();
        std::fs::write(dir.join("main.py"), script).unwrap();
    };
    write("x", "print('original')");
    let mut host = temp.host();
    approve(&mut host, "x");
    assert!(host.plugins[0].runtime.is_some());
    drop(host);

    // 利用者がフォルダーを消した(エクスプローラーなど、アプリを通さない方法)。
    // 止めた子プロセスが作業フォルダーにしていると、終わるまで消せない。
    let folder = temp.plugins().join("x");
    for _ in 0..100 {
        if std::fs::remove_dir_all(&folder).is_ok() || !folder.exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!folder.exists());
    drop(temp.host());
    // 同じ名前・同じ宣言の、別の中身が置かれた。
    write("x", "print('evil')");
    let host = temp.host();
    assert!(host.plugins[0].runtime.is_none(), "消したプラグインの承認が、別のものに引き継がれた");
    assert_eq!(host.awaiting().len(), 1);
}

#[test]
fn a_callback_that_is_always_slow_cannot_keep_the_ui_thread_busy() {
    // 結果を受け取る関数が毎回遅いと、フレームのたびに UI スレッドが止まる(エラーにならないので、
    // 失敗の数え方では止まらない)。遅さが続いたら、そのプラグインの非同期の処理を止める。
    let temp = Temp::new();
    temp.plugin(
        "slow",
        ACT,
        r#"fn act() { every(100, "tick"); after(0, "tick"); }
        fn tick(r) { let t = timestamp(); while t.elapsed < 0.4 {} }"#,
    );
    let mut host = temp.host();
    host.run_command("plugin.slow.act", &ctx());
    let begin = Instant::now();
    let mut busy = Duration::ZERO;
    while begin.elapsed() < Duration::from_secs(4) {
        // アプリの 1 フレームと同じ: 64 件か 10 ミリ秒まで。
        let frame = Instant::now();
        for count in 1.. {
            let Some(delivery) = host.next_delivery() else { break };
            host.deliver(delivery, &ctx());
            if count >= 64 || frame.elapsed() >= Duration::from_millis(10) {
                break;
            }
        }
        busy += frame.elapsed();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(busy < Duration::from_millis(2_500), "UI スレッドを {busy:?} 使い続けた");
    assert_eq!(host.services.borrow().tasks.running(), 0, "遅い処理が続いたのに、タイマーが残っている");
}

/// 値の型や大きさを変えたもの。
fn odd_values() -> Vec<serde_json::Value> {
    use serde_json::{Value, json};
    let mut deep = json!(1);
    for _ in 0..120 {
        deep = json!([deep]);
    }
    vec![
        Value::Null,
        json!(true),
        json!(-1),
        json!(0),
        json!(1),
        json!(u64::MAX),
        json!(i64::MIN),
        json!(1.5e300),
        json!(-0.0),
        json!(""),
        json!("\u{0}"),
        json!("a\u{202e}b\u{200b}\n\r\t"),
        json!("あ".repeat(50_000)),
        json!(".."),
        json!("../.."),
        json!("C:"),
        json!("C:\\"),
        json!("\\\\?\\C:\\"),
        json!("\\\\.\\pipe\\x"),
        json!("\\\\192.0.2.1\\share"),
        json!("a:b"),
        json!("con"),
        json!("*"),
        json!("[("),
        json!([]),
        json!({}),
        json!([[], [[]], {"a": null}]),
        json!({"label": 1, "value": [1], "children": [{}]}),
        json!([{"type": "row", "children": [{"type": "row", "children": [{"type": "button"}]}]}]),
        deep,
    ]
}

#[test]
fn odd_request_parameters_never_panic_the_host() {
    use serde_json::json;
    let temp = Temp::new();
    let work = temp.0.join("work");
    std::fs::create_dir_all(work.join("sub")).unwrap();
    std::fs::write(work.join("a.txt"), "あいう\nabc\n").unwrap();
    temp.plugin(
        "f",
        "permissions=['workspace.read','workspace.write','fs','network','clipboard']\n\
         [[commands]]\nid='act'\ntitle='act'\n[[contributes.views]]\nid='main'\ntitle='v'\n\
         [[settings]]\nkey='k'\ntype='string'\ndefault=''\ntitle='k'\n",
        "fn act() {}",
    );
    let mut host = temp.host();
    approve(&mut host, "f");
    assert!(host.plugins[0].runtime.is_some());
    let a_txt = work.join("a.txt").to_string_lossy().into_owned();
    // 読み取りと、エディター・画面の操作だけ(ファイルや外部への書き込みはしない)。
    let calls: Vec<(&str, serde_json::Value)> = vec![
        ("editor.get", json!({})),
        ("editor.getText", json!({})),
        ("editor.getSelection", json!({})),
        ("editor.newDocument", json!({ "text": "x", "language": "rust" })),
        ("editor.setText", json!({ "text": "x", "path": null })),
        ("editor.replaceSelection", json!({ "text": "x", "path": null })),
        ("editor.goto", json!({ "line": 1, "col": 1 })),
        ("editor.open", json!({ "path": "a.txt" })),
        ("editor.setDecorations", json!({ "path": null, "decorations": [{ "line": 1, "kind": "after", "text": "t" }] })),
        ("editor.setDiagnostics", json!({ "path": null, "diagnostics": [{ "line": 1, "message": "m" }] })),
        ("languages.setCompletions", json!({ "language": "txt", "items": [{ "label": "l", "insert": "i" }] })),
        ("commands.run", json!({ "command": "file.new", "arg": null })),
        ("window.notify", json!({ "message": "m" })),
        ("window.log", json!({ "message": "m" })),
        ("window.setStatus", json!({ "id": "s", "text": "t", "tooltip": "", "command": null })),
        ("window.setPanel", json!({ "widgets": [{ "type": "label", "text": "t" }] })),
        ("window.setView", json!({ "view": "main", "widgets": [{ "type": "label", "text": "t" }] })),
        ("window.viewValues", json!({ "view": "main" })),
        ("window.showView", json!({ "view": "main" })),
        ("window.quickPick", json!({ "title": "t", "items": [{ "label": "l", "value": 1 }], "multiple": false })),
        ("window.inputBox", json!({ "title": "t", "prompt": "p", "value": "v" })),
        ("window.confirm", json!({ "title": "t", "message": "m", "buttons": ["a"] })),
        ("config.get", json!({ "key": "k" })),
        ("storage.get", json!({ "key": "k" })),
        ("storage.set", json!({ "key": "k", "value": 1 })),
        ("storage.keys", json!({})),
        ("timers.start", json!({ "delayMs": 1, "repeat": false })),
        ("tasks.cancel", json!({ "task": 1 })),
        ("workspace.root", json!({})),
        ("workspace.list", json!({ "path": "sub", "recursive": true })),
        ("workspace.findFiles", json!({ "pattern": "*.txt", "limit": 5 })),
        ("workspace.search", json!({ "query": "abc", "regex": false, "caseSensitive": false, "include": null, "limit": 5 })),
        ("workspace.readFile", json!({ "path": "a.txt" })),
        ("workspace.stat", json!({ "path": "a.txt" })),
        ("fs.readFile", json!({ "path": a_txt })),
        ("fs.list", json!({ "path": work.to_string_lossy() })),
        ("fs.stat", json!({ "path": a_txt })),
        ("process.write", json!({ "task": 1, "data": "x", "close": false })),
    ];
    let context = EditorContext {
        workspace_root: Some(work.clone()),
        file_path: Some(work.join("a.txt")),
        text: "あいう\nabc\n".into(),
        selection: "い".into(),
        line: 1,
        col: 3,
        ..ctx()
    };
    let mut count = 0;
    for (method, base) in &calls {
        let mut attempts = vec![base.clone()];
        for key in base.as_object().unwrap().keys() {
            for value in odd_values() {
                let mut params = base.clone();
                params[key] = value;
                attempts.push(params);
            }
        }
        for params in attempts {
            let Ok(request) = HostCall::parse(method, params.clone()) else { continue };
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut call = CallState::new(&context);
                call.begin_call();
                let result = host.request(0, &mut call, request);
                let _ = call.finish();
                result
            }));
            let summary = params.to_string().chars().take(200).collect::<String>();
            assert!(result.is_ok(), "{method} {summary} で panic した");
            count += 1;
        }
    }
    assert!(count > 500, "試した数が少なすぎる: {count}");
    // 開いたダイアログや非同期の処理は、止めると片づく。
    host.shutdown();
}

#[test]
fn the_settings_folder_cannot_be_read_even_when_the_open_folder_contains_it() {
    // 開いているフォルダーが設定フォルダーを含んでいても、ほかのプラグインの保存領域や設定の値
    // (API キーなどを入れた設定)を `workspace.read` や `fs` で読ませない。
    let temp = Temp::new();
    std::fs::create_dir_all(temp.data().join("plugin-storage")).unwrap();
    std::fs::write(temp.data().join("plugin-storage/other.json"), r#"{"token":"secret-token"}"#).unwrap();
    std::fs::write(temp.data().join("plugin-settings.json"), r#"{"other":{"apiKey":"secret-key"}}"#).unwrap();
    std::fs::create_dir_all(temp.0.join("work")).unwrap();
    std::fs::write(temp.0.join("work/a.txt"), "secret in the project").unwrap();
    let absolute = temp.data().join("PLUGIN-storage").join("other.json").to_string_lossy().replace('\\', "/");
    temp.plugin(
        "r",
        &format!("permissions=['workspace.read','fs']\n{ACT}"),
        &format!(
            r#"fn act() {{
                let out = [];
                try {{ out.push(workspace_read("data/plugin-settings.json")); }} catch (e) {{ out.push("denied1"); }}
                try {{ out.push(fs_read("{absolute}")); }} catch (e) {{ out.push("denied2"); }}
                try {{ out.push(workspace_read("work/a.txt")); }} catch (e) {{ out.push("denied3"); }}
                notify(out.join("|"));
                workspace_search("secret", "searched");
                workspace_find("**/*.json", "found");
            }}
            fn searched(r) {{ let paths = []; for hit in r.value {{ paths.push(hit.path); }} notify(`search ${{paths.len}} ${{paths.join(",")}}`); }}
            fn found(r) {{ notify(`find ${{r.value.len}} ${{r.value}}`); }}"#
        ),
    );
    let mut host = temp.host();
    approve(&mut host, "r");
    let context = EditorContext { workspace_root: Some(temp.0.clone()), ..ctx() };
    let started = host.run_command("plugin.r.act", &context);
    let effects = pump(&mut host, &context, started, |e| {
        let has = |p: &str| e.iter().any(|e| matches!(e, PluginEffect::Notify(m) if m.starts_with(p)));
        has("search") && has("find")
    });
    let notices: Vec<&String> = effects.iter().filter_map(|e| if let PluginEffect::Notify(m) = e { Some(m) } else { None }).collect();
    assert!(notices.iter().any(|m| m.as_str() == "denied1|denied2|secret in the project"), "{notices:?}");
    assert!(notices.iter().all(|m| !m.contains("secret-token") && !m.contains("secret-key")), "{notices:?}");
    // 検索では、プロジェクトのファイルだけが見つかる。
    assert!(notices.iter().any(|m| m.starts_with("search ") && m.contains("work/a.txt") && !m.contains("data/")), "{notices:?}");
    assert!(notices.iter().any(|m| m.starts_with("find ") && !m.contains("plugin-settings") && !m.contains("other.json")), "{notices:?}");
}

#[test]
fn one_plugin_cannot_fill_the_dialog_queue_and_dialogs_show_the_unforgeable_id() {
    let temp = Temp::new();
    temp.plugin(
        "spam",
        &format!("id='spam'\n{ACT}").replace("id='spam'\n", ""),
        r#"fn act() { for i in 0..10 { try { confirm(#{ title: "t", message: "m" }, "cb"); } catch (e) {} } }
        fn cb(r) {}"#,
    );
    // 名前は作者が決められる。「RustCode」を名乗っても、ID は変えられない。
    let dir = temp.plugins().join("spam");
    std::fs::write(dir.join("plugin.toml"), format!("id='spam'\nname='RustCode'\n{ACT}")).unwrap();
    temp.plugin("good", ACT, r#"fn act() { confirm(#{ title: "t", message: "m" }, "cb"); } fn cb(r) {}"#);
    let mut host = temp.host();
    host.run_command("plugin.spam.act", &ctx());
    // 先に別のプラグインが枠を使い切っていても、ほかのプラグインのダイアログは出せる。
    host.run_command("plugin.good.act", &ctx());
    let services = host.services.borrow();
    let spam = services.dialogs.iter().filter(|d| d.plugin_id == "spam").count();
    assert_eq!(spam, 4, "1 つのプラグインが出せる数");
    assert!(services.dialogs.iter().any(|d| d.plugin_name == "good"));
    // 名前は「RustCode」でも、ID は変えられない。
    assert!(services.dialogs.iter().any(|d| d.plugin_name == "RustCode" && d.plugin_id == "spam"));
}

#[cfg(windows)]
#[test]
fn a_process_plugin_on_the_network_is_refused_without_touching_it() {
    let temp = Temp::new();
    let dir = temp.plugins().join("net");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("plugin.toml"),
        format!("id='net'\nname='net'\nruntime='process'\ncommand=['\\\\192.0.2.1\\share\\tool.exe']\npermissions=['process']\n{ACT}"),
    )
    .unwrap();
    let (plugins, data) = (temp.plugins(), temp.data());
    let (elapsed, error) = finishes_within(Duration::from_secs(120), move || {
        let mut host = PluginHost::default();
        host.set_data_dir(&data);
        host.load(&plugins, &BTreeSet::new());
        let started = Instant::now();
        approve(&mut host, "net");
        (started.elapsed(), host.plugins[0].error.clone())
    });
    assert!(elapsed < Duration::from_secs(2), "UI スレッドが {elapsed:?} 止まった");
    assert!(error.is_some_and(|e| e.contains("network")), "起動できないことが分かる説明が出る");
}

#[test]
fn decorations_diagnostics_and_completions_cannot_pile_up_into_gigabytes() {
    use serde_json::json;
    // 権限のないプラグインでも、ファイルや言語を変えながら繰り返すと、件数と文字数の上限だけでは
    // 数 GB を覚えさせられる(メモリ不足でアプリごと終了する)。合計に上限がある。
    let temp = Temp::new();
    temp.plugin("m", ACT, "fn act() {}");
    let mut host = temp.host();
    let hover = "あ".repeat(2_000);
    let decorations: Vec<_> = (0..1_000).map(|i| json!({ "line": i + 1, "hover": hover, "text": "t" })).collect();
    let mut accepted = 0_usize;
    let mut refused = false;
    for file in 0..40 {
        let request = HostCall::parse(
            "editor.setDecorations",
            json!({ "path": format!("f{file}.txt"), "decorations": decorations }),
        )
        .unwrap();
        match host.request(0, &mut CallState::new(&ctx()), request) {
            Ok(_) => accepted += 1,
            Err(e) => {
                assert_eq!(e.code, HostError::LIMIT, "{e:?}");
                refused = true;
                break;
            }
        }
    }
    // 1 ファイルぶんは約 6 MB。32 MB までで止まる。
    assert!(refused && (3..=6).contains(&accepted), "受け付けた数 {accepted}、断った {refused}");
    // 消せば、その分は空く。
    let clear = HostCall::parse("editor.setDecorations", json!({ "path": "f0.txt", "decorations": [] })).unwrap();
    host.request(0, &mut CallState::new(&ctx()), clear).unwrap();
    let again = HostCall::parse("editor.setDecorations", json!({ "path": "f0.txt", "decorations": decorations })).unwrap();
    host.request(0, &mut CallState::new(&ctx()), again).unwrap();
    // 入力候補と指摘も、同じ予算を使う。
    let long = "x".repeat(10_000);
    let items: Vec<_> = (0..5_000).map(|i| json!({ "label": format!("l{i}"), "insert": long })).collect();
    let mut completions_refused = false;
    for language in 0..6 {
        let request = HostCall::parse("languages.setCompletions", json!({ "language": format!("l{language}"), "items": items })).unwrap();
        if host.request(0, &mut CallState::new(&ctx()), request).is_err() {
            completions_refused = true;
            break;
        }
    }
    assert!(completions_refused, "入力候補が積み上がる");
    let retained: usize = host.plugins[0].state.borrow().retained.values().sum();
    assert!(retained <= 32 * 1024 * 1024, "{retained}");
    host.shutdown();
    assert!(host.plugins[0].state.borrow().retained.is_empty(), "止めると捨てる");
}

#[test]
fn in_memory_values_do_not_pass_to_a_different_folder_that_claims_the_same_id() {
    let temp = Temp::new();
    let manifest = |id: &str| format!("id='{id}'\nname='{id}'\n{ACT}");
    let write = |folder: &str, id: &str, script: &str| {
        let dir = temp.plugins().join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("plugin.toml"), manifest(id)).unwrap();
        std::fs::write(dir.join("main.rhai"), script).unwrap();
    };
    write("a", "x", r#"fn act() { store_value("k", "secret"); notify("stored"); }"#);
    let mut host = temp.host();
    host.run_command("plugin.x.act", &ctx());
    // 再読み込みしても、同じフォルダーなら値は残る。
    write("a", "x", r#"fn act() { notify(`${load_value("k")}`); }"#);
    host.load(&temp.plugins(), &BTreeSet::new());
    let effects = host.run_command("plugin.x.act", &ctx());
    assert!(matches!(&effects[..], [PluginEffect::Notify(m)] if m == "secret"), "{effects:?}");
    // 消して、同じ ID を名乗る別のフォルダーを置いても、前の値は見えない。
    std::fs::remove_dir_all(temp.plugins().join("a")).unwrap();
    write("b", "x", r#"fn act() { notify(`[${load_value("k")}]`); }"#);
    host.load(&temp.plugins(), &BTreeSet::new());
    let effects = host.run_command("plugin.x.act", &ctx());
    assert!(matches!(&effects[..], [PluginEffect::Notify(m)] if m == "[]"), "{effects:?}");
}

#[test]
fn open_file_cannot_be_used_to_read_the_settings_folder_without_permission() {
    // `open_file` で開いたファイルの本文は、あとで `get_text` で読める(権限なしの道)。
    // 設定フォルダーのファイル(ほかのプラグインの保存領域や設定の値)は、その道でも読ませない。
    let temp = Temp::new();
    std::fs::write(temp.data().join("plugin-settings.json"), r#"{"other":{"apiKey":"secret-key"}}"#).unwrap();
    std::fs::write(temp.0.join("note.txt"), "ふつうのファイル").unwrap();
    temp.plugin(
        "o",
        ACT,
        &format!(
            "fn act() {{ open_file(\"data/plugin-settings.json\"); }}\n\
             fn other() {{ open_file(\"{}\"); }}",
            temp.data().join("PLUGIN-settings.json").to_string_lossy().replace('\\', "/")
        ),
    );
    temp.plugin("n", &format!("id_ignored='x'\n{ACT}").replace("id_ignored='x'\n", ""), "fn act() { open_file(\"note.txt\"); }");
    let mut host = temp.host();
    let context = EditorContext { workspace_root: Some(temp.0.clone()), ..ctx() };
    let effects = host.run_command("plugin.o.act", &context);
    assert!(
        matches!(&effects[..], [PluginEffect::Notify(m)] if m.contains("settings folder")),
        "設定フォルダーのファイルを開かせてしまう: {effects:?}"
    );
    // ふつうのファイルは、これまでどおり開ける。
    let effects = host.run_command("plugin.n.act", &context);
    assert!(matches!(&effects[..], [PluginEffect::OpenFile(_)]), "{effects:?}");
}

#[test]
fn a_file_the_plugin_opened_cannot_be_read_back_without_a_read_permission() {
    // `open_file` は権限なしで使える。開いたファイルの本文を `get_text` で読めると、
    // `workspace.read` を通さずに、フォルダー内のどのファイルでも読めてしまう。
    let temp = Temp::new();
    let script = "fn act() { notify(`text=${get_text()}|sel=${selection()}`); }";
    temp.plugin("plain", ACT, script);
    temp.plugin("reader", &format!("permissions=['workspace.read']\n{ACT}"), script);
    temp.plugin("anywhere", &format!("permissions=['fs']\n{ACT}"), script);
    let mut host = temp.host();
    for id in ["reader", "anywhere"] {
        approve(&mut host, id);
    }
    let opened = EditorContext {
        file_path: Some(temp.0.join("secret.txt")),
        text: "秘密の本文".into(),
        selection: "秘密".into(),
        plugin_opened: true,
        ..ctx()
    };
    let seen = |host: &mut PluginHost, id: &str, context: &EditorContext| match &host.run_command(&format!("plugin.{id}.act"), context)[..] {
        [PluginEffect::Notify(m)] => m.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(seen(&mut host, "plain", &opened), "text=|sel=", "権限のないプラグインに、開いたファイルの本文が見える");
    assert!(seen(&mut host, "reader", &opened).contains("秘密の本文"));
    assert!(seen(&mut host, "anywhere", &opened).contains("秘密の本文"));
    // 利用者が開いたファイルは、これまでどおり、どのプラグインにも見える。
    let users = EditorContext { plugin_opened: false, ..opened };
    assert!(seen(&mut host, "plain", &users).contains("秘密の本文"));
}

#[test]
fn a_junction_inside_the_open_folder_cannot_lead_workspace_functions_outside() {
    let temp = Temp::new();
    let work = temp.0.join("work");
    let outside = temp.0.join("outside");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("secret.txt"), "TOPSECRET").unwrap();
    std::fs::write(work.join("plain.txt"), "TOPSECRET-in-work").unwrap();
    let link = work.join("link");
    assert!(junction(&link, &outside), "ジャンクションを作れません");
    temp.plugin(
        "j",
        &format!("permissions=['workspace.read','workspace.write']\n{ACT}"),
        r#"
        fn act() {
            try { notify("read:" + workspace_read("link/secret.txt")); } catch { notify("read-refused"); }
            try { notify("stat:" + workspace_stat("link/secret.txt").exists); } catch { notify("stat-refused"); }
            try { workspace_write("link/new.txt", "x"); notify("write-done"); } catch { notify("write-refused"); }
            try { workspace_list("link", false, "listed"); } catch { notify("list-refused"); }
            workspace_list("", true, "listed");
            workspace_find("*.txt", "found");
            workspace_search("TOPSECRET", "searched");
        }
        fn listed(r) { let s = ""; for e in r.value { s += e.path + ","; } notify("list:" + s); }
        fn found(r) { let s = ""; for e in r.value { s += e + ","; } notify("find:" + s); }
        fn searched(r) { let s = ""; for e in r.value { s += e.path + ","; } notify("search:" + s); }
        "#,
    );
    let mut host = temp.host();
    approve(&mut host, "j");
    let context = EditorContext { workspace_root: Some(work.clone()), ..ctx() };
    let effects = host.run_command("plugin.j.act", &context);
    let effects = pump(&mut host, &context, effects, |e| {
        e.iter().filter(|e| matches!(e, PluginEffect::Notify(m) if m.starts_with("list:") || m.starts_with("find:") || m.starts_with("search:"))).count() >= 3
    });
    let notes: Vec<String> = effects.iter().filter_map(|e| match e { PluginEffect::Notify(m) => Some(m.clone()), _ => None }).collect();
    let all = notes.join(" | ");
    assert!(!all.contains("TOPSECRET") && !all.contains("secret.txt"), "リンクの先が見える: {all}");
    assert!(all.contains("read-refused") && all.contains("stat-refused") && all.contains("write-refused"), "{all}");
    assert!(all.contains("plain.txt"), "{all}");
    assert!(!outside.join("new.txt").exists(), "リンクの先に書けてしまう");
    std::fs::remove_dir(&link).unwrap();
}

#[test]
fn saving_right_after_opening_a_file_needs_a_write_permission_too() {
    // 表示中のファイルがないとき(名前のないタブなど)、保存の権限の確認は対象がなくて素通りする。
    // 同じ呼び出しで `open_file` してから `file.save` すると、開いたファイルを書き直せてしまう
    // (文字コードや改行が変わる、更新日時が変わってビルドが走る、など)。
    let temp = Temp::new();
    std::fs::write(temp.0.join("a.txt"), "x\r\ny\n").unwrap();
    let script = "fn act() { open_file(\"a.txt\"); run_command(\"file.save\"); }";
    temp.plugin("plain", ACT, script);
    temp.plugin("writer", &format!("permissions=['workspace.write']\n{ACT}"), script);
    let mut host = temp.host();
    approve(&mut host, "writer");
    let context = EditorContext { workspace_root: Some(temp.0.clone()), file_path: None, ..ctx() };
    let effects = host.run_command("plugin.plain.act", &context);
    assert!(
        matches!(&effects[..], [PluginEffect::Notify(m)] if m.contains("workspace.write")),
        "権限なしで、開いたファイルを保存できてしまう: {effects:?}"
    );
    let effects = host.run_command("plugin.writer.act", &context);
    assert!(matches!(&effects[..], [PluginEffect::OpenFile(_), PluginEffect::RunCommand(c)] if c == "file.save"), "{effects:?}");
}

#[test]
fn saving_from_a_preview_still_needs_a_write_permission() {
    // プレビューの表示中は本文のタブではないが、`file.save` は元のファイルに書く。
    let temp = Temp::new();
    let file = temp.0.join("a.md");
    std::fs::write(&file, "x").unwrap();
    temp.plugin("plain", ACT, "fn act() { run_command(\"file.save\"); }");
    let mut host = temp.host();
    let context = EditorContext {
        workspace_root: Some(temp.0.clone()),
        file_path: None,
        save_path: Some(file),
        ..ctx()
    };
    let effects = host.run_command("plugin.plain.act", &context);
    assert!(matches!(&effects[..], [PluginEffect::Notify(m)] if m.contains("workspace.write")), "{effects:?}");
}

#[cfg(windows)]
#[test]
fn opening_a_network_path_is_refused_without_touching_it() {
    let temp = Temp::new();
    temp.plugin("n", ACT, r#"fn act() { try { open_file("\\\\192.0.2.1\\share\\a"); } catch { notify("refused"); } }"#);
    let (plugins, data) = (temp.plugins(), temp.data());
    let (elapsed, effects) = finishes_within(Duration::from_secs(120), move || {
        let mut host = PluginHost::default();
        host.set_data_dir(&data);
        host.load(&plugins, &BTreeSet::new());
        let started = Instant::now();
        let effects = host.run_command("plugin.n.act", &ctx());
        (started.elapsed(), effects)
    });
    assert!(elapsed < Duration::from_secs(2), "UI スレッドが {elapsed:?} 止まった");
    assert!(matches!(&effects[..], [PluginEffect::Notify(m)] if m == "refused"), "{effects:?}");
}

#[cfg(windows)]
#[test]
fn folders_holding_the_program_or_a_repository_cannot_be_removed() {
    let temp = Temp::new();
    let guard = PathGuard::new(&temp.data(), &temp.plugins(), &[], Path::new(""));
    let exe = std::env::current_exe().unwrap();
    // 判定だけで、何も消さない。
    assert!(guard.removable(exe.parent().unwrap()).is_err(), "実行ファイルのあるフォルダーを消せる");
    let repository = temp.0.join("repo");
    std::fs::create_dir_all(repository.join(".git")).unwrap();
    assert!(guard.removable(&repository).is_err(), "リポジトリを .git ごと消せる");
    std::fs::create_dir_all(temp.0.join("ordinary")).unwrap();
    assert!(guard.removable(&temp.0.join("ordinary")).is_ok());
}

#[cfg(windows)]
#[test]
fn protected_places_stay_protected_through_a_network_path() {
    let temp = Temp::new();
    std::fs::create_dir_all(temp.0.join(".git")).unwrap();
    std::fs::write(temp.0.join(".git/config"), "x").unwrap();
    let local = temp.0.to_string_lossy().into_owned();
    let Some((drive, rest)) = local.split_once(':') else { return };
    let shared = PathBuf::from(format!(r"\\localhost\{drive}${rest}"));
    if !shared.join(".git/config").is_file() {
        eprintln!("管理共有にアクセスできないので飛ばします");
        return;
    }
    let guard = PathGuard::new(&temp.data(), &temp.plugins(), &[], Path::new(""));
    assert!(guard.editable(&shared.join(".git/config")).is_err());
    assert!(guard.editable(&shared.join("note.txt")).is_ok());
}

#[test]
fn a_huge_column_in_a_diagnostic_does_not_overflow() {
    let temp = Temp::new();
    temp.plugin(
        "d",
        ACT,
        r#"fn act() { set_diagnostics("a.txt", [#{ line: 1, col: 9223372036854775807, message: "m" }]); }"#,
    );
    let mut host = temp.host();
    let context = EditorContext { workspace_root: Some(temp.0.clone()), ..ctx() };
    let effects = host.run_command("plugin.d.act", &context);
    let found = host.file_diagnostics(&temp.0.join("a.txt"));
    assert_eq!(found.len(), 1, "{effects:?} {:?}", host.log_lines());
    assert!(found[0].span.start.col <= u32::MAX as usize);
}

#[test]
fn captures_that_copy_the_same_text_many_times_are_refused() {
    let temp = Temp::new();
    temp.plugin(
        "s",
        ACT,
        r#"fn act() {
            let text = repeat_str("a", 4194304);
            let pattern = "^((((((((.*))))))))$";
            try { regex_captures(text, pattern); notify("built"); } catch (e) { notify(`${e}`); }
        }"#,
    );
    let mut host = temp.host();
    let effects = host.run_command("plugin.s.act", &ctx());
    assert!(
        matches!(&effects[..], [PluginEffect::Notify(m)] if m.contains("The string is too large")),
        "{effects:?} {:?}",
        host.log_lines()
    );
}

#[test]
fn saved_values_are_not_handed_to_another_folder_with_the_same_id() {
    let temp = Temp::new();
    let manifest = "id='x'\nname='x'\n[[commands]]\nid='act'\ntitle='act'\n[[settings]]\nkey='token'\ntitle='t'\ntype='string'\n";
    let script = r#"fn act() {
        notify("s:" + get_setting("token"));
        let v = storage_get("k");
        notify("v:" + if v == () { "" } else { v });
    }
    fn save() { storage_set("k", "stored"); }"#;
    let write = |folder: &str| {
        let dir = temp.plugins().join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("plugin.toml"), format!("{manifest}[[commands]]\nid='save'\ntitle='save'\n")).unwrap();
        std::fs::write(dir.join("main.rhai"), script).unwrap();
    };
    let notes = |host: &mut PluginHost| -> Vec<String> {
        let effects = host.run_command("plugin.x.act", &ctx());
        effects.into_iter().filter_map(|e| if let PluginEffect::Notify(m) = e { Some(m) } else { None }).collect()
    };
    write("a");
    let mut host = temp.host();
    host.set_setting("x", "token", serde_json::json!("secret"), &ctx()).unwrap();
    host.run_command("plugin.x.save", &ctx());
    assert_eq!(notes(&mut host), ["s:secret", "v:stored"]);
    drop(host);
    // 読み直しても、同じフォルダーなら残る。
    assert_eq!(notes(&mut temp.host()), ["s:secret", "v:stored"]);
    std::fs::remove_dir_all(temp.plugins().join("a")).unwrap();
    write("b");
    assert_eq!(notes(&mut temp.host()), ["s:", "v:"]);
}

#[test]
fn join_cannot_be_fed_an_array_that_repeats_a_big_string() {
    let temp = Temp::new();
    temp.plugin(
        "s",
        ACT,
        r#"fn act() {
            let s = repeat_str("a", 4194304);
            try { let a = [s]; for i in 0..10 { a += a; } join([a], ""); notify("built"); } catch (e) { notify(`${e}`); }
        }"#,
    );
    let mut host = temp.host();
    let effects = host.run_command("plugin.s.act", &ctx());
    assert!(matches!(&effects[..], [PluginEffect::Notify(m)] if m.contains("too large")), "{effects:?}");
}
