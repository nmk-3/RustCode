//! 定義(v2)、権限の承認、書き込み先の制限、依頼の権限確認のテスト。
use std::collections::BTreeSet;
use std::path::Path;
#[cfg(windows)]
use std::path::PathBuf;

use serde_json::{Value, json};

use super::api::{HostCall, HostError};
use super::contrib::{MenuContext, MenuLocation, UiEventKind, Widget};
#[cfg(windows)]
use super::guard::{PathGuard, within};
use super::manifest::{Manifest, RuntimeKind};
use super::permission::{Approval, Grant, Permission, PermissionStore};
use super::state::CallState;
use super::*;
use crate::paths::TempDir;

fn ctx() -> EditorContext {
    EditorContext { line: 1, col: 1, ..Default::default() }
}

const ACT: &str = "[[commands]]\nid='act'\ntitle='act'\n";

#[test]
fn manifest_v2_is_parsed_and_old_fields_still_work() {
    let manifest = Manifest::parse(
        r##"
        id = "full"
        name = "full"
        runtime = "process"
        command = ["python", "main.py"]
        permissions = ["process", "workspace.read", "workspace.write", "fs", "network", "clipboard"]

        [[settings]]
        key = "level"
        type = "number"
        title = "レベル"
        default = 3
        min = 1
        max = 5

        [[commands]]
        id = "a-b"
        title = "t"

        [[contributes.commands]]
        id = "c"
        title = "t"

        [[contributes.views]]
        id = "v"
        title = "画面"
        location = "panel"

        [[contributes.menus]]
        location = "explorer/context"
        command = "c"
        extensions = ["md"]

        [[contributes.snippets]]
        language = "rs"
        prefix = "p"
        body = "b"

        [[contributes.languages]]
        id = "x"
        name = "X"
        extensions = ["x"]
        line_comment = "#"
        icon = "rust"
        color = "#336699"

        [[contributes.keybindings]]
        command = "c"
        key = "Ctrl+Alt+9"
        "##,
    )
    .unwrap();
    assert_eq!(manifest.runtime, RuntimeKind::Process);
    assert_eq!(manifest.permissions.len(), 6);
    assert_eq!(manifest.commands.len(), 2);
    assert_eq!(manifest.commands[0].function, "a_b");
    assert_eq!(manifest.contributes.languages[0].icon, "rust");
    assert_eq!(manifest.contributes.languages[0].color, "#336699");

    let base = "id='x'\nname='x'\n";
    for bad in [
        "runtime='process'\ncommand=['a']",
        "runtime='process'\npermissions=['process']",
        "command=['a']",
        "permissions=['admin']",
        "runtime='wasm'",
        "[[contributes.menus]]\nlocation='editor/context'\ncommand='none'",
        "[[settings]]\nkey='k'\ntype='select'\ntitle='t'",
        "[[settings]]\nkey='k'\ntype='boolean'\ntitle='t'\ndefault=1",
        "[[contributes.views]]\nid='a b'\ntitle='t'",
        "[[contributes.languages]]\nid='l'\nname='L'\ncolor='red'",
        "[[contributes.languages]]\nid='l'\nname='L'\ncolor='#12345'",
    ] {
        assert!(Manifest::parse(&format!("{base}{bad}")).is_err(), "{bad}");
    }
}

#[test]
fn approvals_are_asked_again_when_anything_changes() {
    let temp = TempDir::with_plugins();
    let file = temp.data().join("p.json");
    let grant = Grant {
        folder: "f".into(),
        runtime: RuntimeKind::Process,
        command: vec!["python".into(), "a.py".into()],
        permissions: [Permission::Process].into(),
    };
    let mut store = PermissionStore::load(file.clone());
    assert_eq!(store.approval("x", &grant), Approval::Needed);
    store.grant("x", grant.clone()).unwrap();
    let mut store = PermissionStore::load(file.clone());
    assert_eq!(store.approval("x", &grant), Approval::Granted);
    let mut more = grant.clone();
    more.permissions.insert(Permission::Network);
    let mut command = grant.clone();
    command.command[1] = "b.py".into();
    let mut moved = grant.clone();
    moved.folder = "g".into();
    for changed in [more, command, moved] {
        assert_eq!(store.approval("x", &changed), Approval::Changed);
    }
    let none = Grant { permissions: BTreeSet::new(), ..grant.clone() };
    assert_eq!(store.approval("x", &none), Approval::NotRequired);
    store.revoke("x").unwrap();
    assert_eq!(PermissionStore::load(file.clone()).approval("x", &grant), Approval::Needed);
    std::fs::write(&file, "{ broken").unwrap();
    assert_eq!(PermissionStore::load(file).approval("x", &grant), Approval::Needed);
}

#[test]
fn a_plugin_with_permissions_runs_only_after_approval() {
    let temp = TempDir::with_plugins();
    temp.plugin(
        "p",
        &format!("permissions=['network']\n{ACT}"),
        "fn act() { notify(\"ran\") } fn on_startup() { notify(\"started\") }",
    );
    let mut host = temp.host();
    assert_eq!(host.awaiting().len(), 1);
    assert!(host.pending_review().is_none(), "読み込んだだけでは確認の画面を出さない");
    assert!(host.emit(PluginEvent::Startup, &ctx()).is_empty());
    assert_eq!(host.commands().len(), 1, "コマンドは一覧に出る");
    assert_eq!(host.run_command("plugin.p.act", &ctx()), [PluginEffect::RequestPermission("p".into())]);

    host.request_review("p");
    let shown = host.pending_review().unwrap();
    assert_eq!(shown.permissions, [Permission::Network]);
    assert_eq!(host.approve(&shown, &ctx()), [PluginEffect::Notify("started".into())]);
    assert_eq!(host.run_command("plugin.p.act", &ctx()), [PluginEffect::Notify("ran".into())]);
    assert!(temp.data().join("plugin-permissions.json").is_file());

    // 保存されているので、次の起動ではたずねない。
    let mut host = temp.host();
    assert!(host.awaiting().is_empty());
    host.revoke("p").unwrap();
    assert_eq!(host.run_command("plugin.p.act", &ctx()), [PluginEffect::RequestPermission("p".into())]);
    host.review_all();
    assert!(host.pending_review().is_none(), "取り消した直後は自動でたずねない");

    // 権限が増えたら、もう一度たずねる。
    let shown = {
        host.request_review("p");
        host.pending_review().unwrap()
    };
    host.approve(&shown, &ctx());
    temp.plugin("p", &format!("permissions=['network','clipboard']\n{ACT}"), "fn act() {}");
    host.load(&temp.plugins(), &BTreeSet::new());
    host.review_all();
    assert!(host.pending_review().unwrap().changed);
}

#[test]
fn permission_transactions_merge_and_do_not_revive_or_prune_other_grants() {
    let temp = TempDir::with_plugins();
    let file = temp.data().join("p.json");
    let grant = |folder: &str| Grant {
        folder: folder.into(), runtime: RuntimeKind::Rhai, command: Vec::new(),
        permissions: [Permission::Clipboard].into(),
    };
    let mut a = PermissionStore::load(file.clone());
    let mut b = PermissionStore::load(file.clone());
    a.grant("p", grant("p")).unwrap();
    b.grant("q", grant("q")).unwrap();
    a.revoke("p").unwrap();
    b.grant("r", grant("r")).unwrap(); // b's earlier snapshot still contained p
    a.retain_folders(&BTreeSet::new()).unwrap(); // q was seen, r wasn't
    let fresh = PermissionStore::load(file);
    assert_eq!(fresh.approval("p", &grant("p")), Approval::Needed);
    assert_eq!(fresh.approval("q", &grant("q")), Approval::Needed);
    assert_eq!(fresh.approval("r", &grant("r")), Approval::Granted);
}

#[test]
fn permission_write_failure_neither_starts_a_plugin_nor_hides_a_failed_revoke() {
    let temp = TempDir::with_plugins();
    temp.plugin("p", &format!("permissions=['clipboard']\n{ACT}"), "fn act() { notify(\"ran\") }");
    let mut host = temp.host();
    let lock = std::fs::File::options().read(true).write(true).create(true).truncate(false)
        .open(temp.data().join("plugin-permissions.json.lock")).unwrap();
    lock.try_lock().unwrap();
    host.request_review("p");
    let review = host.pending_review().unwrap();
    assert!(matches!(host.approve(&review, &ctx()).as_slice(), [PluginEffect::Notify(_)]));
    assert!(host.plugins[0].runtime.is_none());
    assert!(!temp.data().join(PERMISSIONS_FILE).exists());
    lock.unlock().unwrap();
    host.request_review("p");
    let review = host.pending_review().unwrap();
    host.approve(&review, &ctx());
    let mut other = temp.host();
    assert!(host.plugins[0].runtime.is_some());
    lock.try_lock().unwrap();
    assert!(host.revoke("p").is_err());
    assert!(host.plugins[0].runtime.is_none());
    host.load(&temp.plugins(), &BTreeSet::new());
    assert_eq!(host.plugins[0].approval, Approval::RevokePending);
    assert!(host.revoke("p").is_err(), "an unpersisted retry cannot succeed");
    lock.unlock().unwrap();
    host.revoke("p").unwrap();
    other.permission_check_due = Some(std::time::Instant::now());
    assert_eq!(other.run_command("plugin.p.act", &ctx()), [PluginEffect::RequestPermission("p".into())]);
    assert!(other.plugins[0].runtime.is_none());
    assert_eq!(temp.host().plugins[0].approval, Approval::Needed);
}

#[test]
fn failed_permission_retirement_prevents_install_and_template_publication() {
    let temp = TempDir::with_plugins();
    let source = TempDir::with_plugins();
    let src = source.plugin("sample", "", "fn act() {}");
    let deny = |_: &str| Err(std::io::Error::other("busy"));
    assert!(install_from_folder_checked(&temp.plugins(), &src, deny).is_err());
    assert!(create_template_checked(&temp.plugins(), "sample", TemplateKind::Command, deny).is_err());
    assert!(std::fs::read_dir(temp.plugins()).unwrap().next().is_none());
}

#[test]
fn reloaded_plugin_requires_a_new_review_even_with_the_same_permissions() {
    let temp = TempDir::with_plugins();
    temp.plugin("p", &format!("permissions=['clipboard']\n{ACT}"), "fn act() {}");
    let mut host = temp.host();
    host.request_review("p");
    let shown = host.pending_review().unwrap();
    host.load(&temp.plugins(), &BTreeSet::new());
    assert!(matches!(host.approve(&shown, &ctx()).as_slice(), [PluginEffect::Notify(_)]));
    assert!(host.plugins[0].runtime.is_none());
    assert!(!temp.data().join(PERMISSIONS_FILE).exists());
    host.request_review("p");
    let fresh = host.pending_review().unwrap();
    assert_ne!(fresh.instance, shown.instance);
    host.approve(&fresh, &ctx());
    assert!(host.plugins[0].runtime.is_some());
}

#[test]
fn approval_is_refused_when_the_manifest_changed_after_it_was_shown() {
    let temp = TempDir::with_plugins();
    temp.plugin("p", &format!("permissions=['network']\n{ACT}"), "fn act() {}");
    let mut host = temp.host();
    host.request_review("p");
    let shown = host.pending_review().unwrap();
    temp.plugin("p", &format!("permissions=['fs']\n{ACT}"), "fn act() {}");
    host.load(&temp.plugins(), &BTreeSet::new());
    host.approve(&shown, &ctx());
    assert_eq!(host.awaiting().len(), 1);
    assert!(!temp.data().join("plugin-permissions.json").exists());
}

fn minimal_calls() -> Vec<(&'static str, Value)> {
    let path = json!({ "path": "a" });
    vec![
        ("workspace.list", json!({})),
        ("workspace.findFiles", json!({ "pattern": "*" })),
        ("workspace.search", json!({ "query": "a" })),
        ("workspace.readFile", path.clone()),
        ("workspace.writeFile", json!({ "path": "a", "text": "" })),
        ("workspace.createDir", path.clone()),
        ("workspace.rename", json!({ "from": "a", "to": "b" })),
        ("workspace.delete", path.clone()),
        ("fs.readFile", path.clone()),
        ("fs.writeFile", json!({ "path": "a", "text": "" })),
        ("fs.list", path.clone()),
        ("fs.stat", path.clone()),
        ("fs.createDir", path.clone()),
        ("fs.rename", json!({ "from": "a", "to": "b" })),
        ("fs.delete", path),
        ("process.exec", json!({ "command": ["a"] })),
        ("process.spawn", json!({ "command": ["a"] })),
        ("process.write", json!({ "task": 1, "data": "" })),
        ("http.request", json!({ "url": "http://127.0.0.1:1/" })),
        ("clipboard.readText", Value::Null),
        ("clipboard.writeText", json!({ "text": "" })),
    ]
}

#[test]
fn every_privileged_call_is_refused_without_its_permission() {
    let temp = TempDir::with_plugins();
    temp.plugin("p", "", "");
    let mut host = temp.host();
    for (method, params) in minimal_calls() {
        let request = HostCall::parse(method, params).unwrap_or_else(|e| panic!("{e:?}"));
        assert!(request.permission().is_some(), "{method}");
        let error = host.request(0, &mut CallState::new(&ctx()), request).unwrap_err();
        assert_eq!(error.code, HostError::DENIED, "{method}: {}", error.message);
    }
    assert!(HostCall::parse("editor.getText", Value::Null).is_ok());
    assert!(HostCall::parse("editor.getText", json!({})).is_ok());
    assert!(HostCall::parse("no.such", Value::Null).is_err());
    assert!(HostCall::parse("editor.goto", json!({ "line": "x" })).is_err());
}

#[test]
fn a_plugin_cannot_use_a_more_privileged_plugin() {
    let temp = TempDir::with_plugins();
    temp.plugin("low", ACT, "fn act() { run_command(\"plugin.high.act\") }");
    temp.plugin("high", &format!("permissions=['process']\n{ACT}"), "fn act() {}");
    let mut host = temp.host();
    let effects = host.run_command("plugin.low.act", &ctx());
    assert!(matches!(&effects[..], [PluginEffect::Notify(m)] if m.contains("process")), "{effects:?}");
}

#[test]
fn plugins_cannot_edit_or_save_rustcode_data_and_other_plugins() {
    let temp = TempDir::with_plugins();
    temp.plugin("p", ACT, "fn act() { set_text(\"x\") }");
    temp.plugin("s", ACT, "fn act() { run_command(\"file.save\") }");
    temp.plugin("other", "", "");
    let mut host = temp.host();
    for protected in [
        temp.data().join("plugin-permissions.json"),
        temp.data().join("trusted-folders.json"),
        temp.plugins().join("other/main.rhai"),
        #[cfg(windows)]
        temp.0.join("DATA/settings.json"),
    ] {
        let context = EditorContext { file_path: Some(protected.clone()), ..ctx() };
        for id in ["plugin.p.act", "plugin.s.act"] {
            let effects = host.run_command(id, &context);
            assert!(matches!(&effects[..], [PluginEffect::Notify(m)] if m.contains("cannot change")), "{effects:?}");
        }
    }
    let own = EditorContext { file_path: Some(temp.plugins().join("p/main.rhai")), ..ctx() };
    assert_eq!(host.run_command("plugin.p.act", &own)[0], PluginEffect::SetText("x".into()));
}

#[cfg(windows)]
fn junction(link: &Path, target: &Path) -> bool {
    std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .is_ok_and(|o| o.status.success())
}

#[cfg(windows)]
#[test]
fn the_path_guard_resolves_links_and_spellings() {
    let temp = TempDir::with_plugins();
    let own = temp.plugin("own", "", "");
    let other = temp.plugin("other", "", "");
    let work = temp.0.join("work");
    std::fs::create_dir_all(work.join(".git/hooks")).unwrap();
    let folders = [own.clone(), other.clone()];
    let guard = PathGuard::new(&temp.data(), &temp.plugins(), &folders, &own);

    assert!(guard.writable(&work.join("新しい/a.txt")).is_ok());
    assert!(guard.writable(&own.join("cache.json")).is_ok());
    let mut refused = vec![
        temp.data(),
        temp.data().join("plugin-permissions.json"),
        temp.0.join("Data/x"),
        temp.0.join("data./x"),
        temp.0.join("data /x"),
        work.join("a.txt:stream"),
        work.join("../data/x"),
        work.join(".git/hooks/pre-commit"),
        work.join(".GIT/config"),
        other.join("main.rhai"),
        temp.plugins().join("new-plugin/plugin.toml"),
        PathBuf::from(r"\\localhost\c$\x"),
        PathBuf::from(r"\\?\UNC\localhost\c$\x"),
        PathBuf::from(r"\\.\pipe\x"),
        PathBuf::from("relative/x"),
    ];
    let links = [(work.join("to-data"), temp.data()), (work.join("to-other"), other.clone())];
    for (link, target) in &links {
        assert!(junction(link, target), "ジャンクションを作れません");
        refused.push(link.join("x.json"));
    }
    for path in &refused {
        assert!(guard.writable(path).is_err(), "{}", path.display());
    }
    // 守るものを中に含むフォルダーは消せない。
    assert!(guard.removable(&temp.0).is_err());
    assert!(guard.removable(&temp.plugins()).is_err());
    assert!(guard.removable(&work.join("新しい")).is_ok());

    let inside = within(&work, "a/b.txt").unwrap();
    assert!(inside.ends_with(r"work\a\b.txt"));
    for outside in ["../data/x", "to-data/x", r"C:\Windows\win.ini", r"\\server\share\x", r"\x"] {
        assert!(within(&work, outside).is_err(), "{outside}");
    }
    // ジャンクションは、中身を消さないように先に外す。
    for (link, _) in &links {
        std::fs::remove_dir(link).unwrap();
    }
}

#[test]
fn dialog_answers_reach_the_callback_and_stop_with_the_plugin() {
    let temp = TempDir::with_plugins();
    temp.plugin(
        "p",
        ACT,
        r#"fn act() { quick_pick("選ぶ", ["a", #{ label: "b", value: 2 }], "picked") }
           fn picked(result) { notify(`${result.ok} ${result.value}`) }"#,
    );
    let mut host = temp.host();
    assert!(host.run_command("plugin.p.act", &ctx()).is_empty());
    assert!(host.has_dialog());
    host.answer_dialog(json!(2));
    let delivery = host.next_delivery().unwrap();
    assert_eq!(host.deliver(delivery, &ctx()), [PluginEffect::Notify("true 2".into())]);
    assert!(host.next_delivery().is_none());

    // 一覧にない回答は、取り消しにする。
    host.run_command("plugin.p.act", &ctx());
    host.answer_dialog(json!("zzz"));
    let delivery = host.next_delivery().unwrap();
    assert_eq!(host.deliver(delivery, &ctx()), [PluginEffect::Notify("true ".into())]);

    host.run_command("plugin.p.act", &ctx());
    host.load(&temp.plugins(), &BTreeSet::new());
    assert!(!host.scan_retry_pending(), "reload unexpectedly deferred on the scan lease");
    assert_eq!(host.scan_error(), None, "reload failed");
    assert!(!host.has_dialog());
    assert!(host.next_delivery().is_none());
    assert_eq!(host.services.borrow().tasks.running(), 0);
}

#[test]
fn views_menus_keybindings_and_widget_events() {
    let temp = TempDir::with_plugins();
    temp.plugin(
        "p",
        r#"
        [[commands]]
        id='act'
        title='実行'
        [[contributes.views]]
        id='side'
        title='一覧'
        [[contributes.menus]]
        location='explorer/context'
        command='act'
        extensions=['md']
        [[contributes.keybindings]]
        command='act'
        key='Ctrl+Alt+9'
        "#,
        r#"fn act() { let a = command_arg(); if a != () { notify(`${a.value}`) } }
           fn on_ui(e) {
               if e.kind == "open" {
                   set_view("side", [#{ type: "input", id: "name", command: "act" }, #{ type: "checkbox", id: "c" }]);
               } else {
                   notify(`${e.widget}=${view_values("side").c}`);
               }
           }"#,
    );
    let mut host = temp.host();
    assert_eq!(host.views().len(), 1);
    let key = host.views()[0].key;
    assert!(host.commands().iter().any(|c| c.id == format!("pluginview.{key}")));
    assert_eq!(host.keybindings(), [(crate::commands::parse_shortcut("Ctrl+Alt+9").unwrap(), "plugin.p.act".to_owned())]);
    assert_eq!(host.commands()[0].keybinding, "Ctrl+Alt+9");

    let menus = host.menus();
    let at = |name: &'static str| MenuContext { path: Some(Path::new(name)), ..Default::default() };
    assert_eq!(menus.items(MenuLocation::ExplorerContext, &at("a.MD")).len(), 1);
    assert!(menus.items(MenuLocation::ExplorerContext, &at("a.txt")).is_empty());
    assert!(menus.items(MenuLocation::EditorContext, &at("a.md")).is_empty());

    let open = host.open_view(key).unwrap();
    assert!(host.ui_event(open, &ctx()).is_empty());
    assert!(host.open_view(key).is_none());
    let state = host.view_state("p", "side");
    assert!(matches!(state.widgets[0], Widget::Input { .. }));

    let mut event = contrib::UiEvent {
        plugin: "p".into(),
        view: "side".into(),
        widget: "c".into(),
        kind: UiEventKind::Change,
        value: json!(true),
        command: None,
        arg: Value::Null,
    };
    assert_eq!(host.ui_event(event.clone(), &ctx()), [PluginEffect::Notify("c=true".into())]);
    event.widget = "name".into();
    event.value = json!("日本");
    event.command = Some("plugin.p.act".into());
    assert_eq!(host.ui_event(event, &ctx()), [PluginEffect::Notify("日本".into())]);
    assert_eq!(host.view_state("p", "side").values["name"], json!("日本"));
}

#[test]
fn status_items_views_and_decorations_disappear_with_the_plugin() {
    let temp = TempDir::with_plugins();
    temp.plugin("p", ACT, "fn act() { set_status(\"s\"); set_panel([#{ type: \"label\", text: 5 }]); }");
    let mut host = temp.host();
    host.run_command("plugin.p.act", &ctx());
    assert_eq!(host.status_items(), ["s"]);
    assert_eq!(host.view_state("p", "").widgets.len(), 1);
    host.load(&temp.plugins(), &["p".to_owned()].into());
    assert!(host.status_items().is_empty());
    assert!(host.view_state("p", "").widgets.is_empty());
}

#[test]
fn settings_are_validated_and_persisted() {
    let temp = TempDir::with_plugins();
    temp.plugin(
        "p",
        "[[settings]]\nkey='n'\ntype='number'\ntitle='n'\ndefault=2\nmax=9\n",
        "fn on_config(c) { notify(`${c.key}=${c.value}`) }",
    );
    let mut host = temp.host();
    assert_eq!(host.settings_sections()[0].settings[0].1, json!(2));
    assert!(host.set_setting("p", "n", json!(10), &ctx()).is_err());
    assert!(host.set_setting("p", "x", json!(1), &ctx()).is_err());
    assert_eq!(host.set_setting("p", "n", json!(5), &ctx()).unwrap(), [PluginEffect::Notify("n=5".into())]);
    assert_eq!(temp.host().settings_sections()[0].settings[0].1, json!(5));
}

#[test]
fn an_approved_process_plugin_reports_its_start_result() {
    let temp = TempDir::with_plugins();
    temp.plugin(
        "p",
        "runtime='process'\ncommand=['rustcode-no-such-program']\npermissions=['process']\n",
        "",
    );
    let mut host = temp.host();
    assert!(host.plugins[0].error.is_none(), "承認前は起動しない");
    host.request_review("p");
    let shown = host.pending_review().unwrap();
    assert_eq!(shown.command, ["rustcode-no-such-program"]);
    host.approve(&shown, &ctx());
    // 存在しないプログラムは、起動時か直後に失敗として現れる。
    for _ in 0..200 {
        if host.plugins[0].error.is_some() || host.plugins[0].runtime_error.is_some() {
            break;
        }
        if let Some(delivery) = host.next_delivery() {
            host.deliver(delivery, &ctx());
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(host.plugins[0].error.is_some() || host.plugins[0].runtime_error.is_some());
}

#[cfg(windows)]
#[test]
fn windows_native_clipboard_aliases_do_not_become_plugin_bindings_or_labels() {
    let temp = TempDir::with_plugins();
    temp.plugin(
        "p",
        r#"
        [[commands]]
        id='direct'
        title='Direct'
        keybinding='Ctrl+Insert'
        [[commands]]
        id='fallback'
        title='Fallback'
        [[contributes.keybindings]]
        command='fallback'
        key='Alt+Shift+Delete'
        [[contributes.keybindings]]
        command='fallback'
        key='Ctrl+Shift+Insert'
        [[contributes.keybindings]]
        command='fallback'
        key='Ctrl+Alt+9'
        "#,
        "fn direct() {} fn fallback() {}",
    );
    let host = temp.host();
    let available = crate::commands::parse_shortcut("Ctrl+Alt+9").unwrap();
    assert_eq!(host.keybindings(), [(available, "plugin.p.fallback".to_owned())]);
    let commands = host.commands();
    assert!(commands.iter().find(|c| c.id == "plugin.p.direct").unwrap().keybinding.is_empty());
    assert_eq!(commands.iter().find(|c| c.id == "plugin.p.fallback").unwrap().keybinding, "Ctrl+Alt+9");
}

#[test]
fn user_shortcut_reservations_keep_plugin_bindings_and_labels_consistent() {
    let temp = TempDir::with_plugins();
    temp.plugin("p", r#"
        [[commands]]
        id='act'
        title='Act'
        keybinding='Ctrl+Alt+9'
    "#, "fn act() {}");
    let mut host = temp.host();
    let key = crate::commands::parse_shortcut("Ctrl+Alt+9").unwrap();
    assert_eq!(host.keybindings().len(), 1);
    host.reserve_user_shortcuts(vec![key]);
    assert!(host.keybindings().is_empty());
    assert!(host.commands()[0].keybinding.is_empty());
    host.reserve_user_shortcuts(Vec::new());
    assert_eq!(host.keybindings().len(), 1);
    assert_eq!(host.commands()[0].keybinding, "Ctrl+Alt+9");
}


#[test]
fn blocked_plugin_settings_scan_is_reported_until_explicit_retry() {
    let temp = TempDir::with_plugins();
    temp.plugin("p", ACT, r#"fn act() { notify("ready"); }"#);
    let settings = temp.data().join(SETTINGS_FILE);
    // Simulate an ordinary unreadable/incomplete settings save in our
    // temporary fixture, never in user data.
    let incomplete = b"{";
    std::fs::write(&settings, incomplete).unwrap();
    let mut host = temp.host();
    assert!(host.plugins.is_empty());
    assert!(!host.scan_finished());
    assert!(host.scan_error().is_some_and(|error| error.contains(SETTINGS_FILE)));
    assert_eq!(std::fs::read(&settings).unwrap(), incomplete);
    // Reading the status, such as a toast and later the Extensions panel,
    // must not clear it or automatically replace the settings.
    assert!(host.scan_error().is_some());
    std::fs::write(&settings, "{}").unwrap();
    host.load(&temp.plugins(), &BTreeSet::new());
    assert!(host.scan_finished());
    assert!(host.scan_error().is_none());
    assert_eq!(host.run_command("plugin.p.act", &ctx()), [PluginEffect::Notify("ready".into())]);
}

#[test]
fn blocked_plugin_recovery_scan_keeps_record_and_reports_retry() {
    let temp = TempDir::with_plugins();
    temp.plugin("p", ACT, r#"fn act() { notify("ready"); }"#);
    // A directory at the recovery-record location represents a failed
    // ordinary read, not a valid journal. It must never be removed by Reload.
    let pending = temp.plugins().join(".rustcode-official-runtime").join("pending.json");
    std::fs::create_dir_all(&pending).unwrap();
    let mut host = temp.host();
    assert!(host.plugins.is_empty());
    assert!(!host.scan_finished());
    assert!(host.scan_error().is_some());
    assert!(pending.is_dir());
    // Explicit fixture repair; the host must recover only through its
    // original validated scan path on the next Reload.
    std::fs::remove_dir(&pending).unwrap();
    host.load(&temp.plugins(), &BTreeSet::new());
    assert!(host.scan_finished());
    assert!(host.scan_error().is_none());
    assert_eq!(host.run_command("plugin.p.act", &ctx()), [PluginEffect::Notify("ready".into())]);
}
