//! 悪意のあるプラグインが、確認の画面を悪用できないことのテスト。
use std::path::PathBuf;

use eframe::egui::{Key, Modifiers};

use super::tests::Harness;
use super::*;

struct Temp(PathBuf);

impl Temp {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("rustcode-appsec-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("plugins")).unwrap();
        Self(dir)
    }

    fn plugin(&self, id: &str, name: &str, extra: &str, script: &str) {
        let dir = self.0.join("plugins").join(id);
        std::fs::create_dir_all(&dir).unwrap();
        let manifest = format!("id='{id}'\nname=\"{name}\"\n{extra}\n[[commands]]\nid='act'\ntitle='act'\n");
        std::fs::write(dir.join("plugin.toml"), manifest).unwrap();
        std::fs::write(dir.join("main.rhai"), script).unwrap();
    }

    fn load(&self, h: &mut Harness) {
        h.app.plugins.set_data_dir(&self.0.join("data"));
        h.app.plugins.load(&self.0.join("plugins"), &Default::default());
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        crate::paths::remove_dir_retrying(&self.0);
    }
}

fn asked(h: &Harness) -> bool {
    matches!(h.app.dialog, Some(Dialog::Permission { .. }))
}

#[test]
fn another_plugin_cannot_raise_or_re_raise_the_permission_dialog() {
    let temp = Temp::new("reraise");
    // 悪意のあるプラグインも network を許可されている(同じ権限があれば、呼び出せてしまう)。
    temp.plugin("evil", "evil", "permissions=['network']", "fn act() { run_command(\"plugin.victim.act\"); }");
    temp.plugin("victim", "victim", "permissions=['network']", "fn act() {}");
    let mut h = Harness::new();
    temp.load(&mut h);
    let ctx = h.ctx.clone();
    // evil だけを承認する(利用者が、別の用途でうっかり許可した状況)。
    h.app.plugins.request_review("evil");
    let shown = h.app.plugins.pending_review().unwrap();
    assert_eq!(shown.id, "evil");
    let context = h.app.editor_context();
    h.app.plugins.approve(&shown, &context);
    assert_eq!(h.app.plugins.awaiting().len(), 1);

    h.app.run_command("plugin.evil.act", Some(&ctx));
    h.idle();
    assert!(!asked(&h), "ほかのプラグインの操作で、確認の画面が出た");
    assert!(h.app.toasts.iter().any(|t| t.0.message.contains("waiting for permission approval")), "{:?}", h.app.toasts);

    // 利用者が自分で実行すれば出る。断ったあと、ほかのプラグインはもう出せない。
    h.app.run_command("plugin.victim.act", Some(&ctx));
    h.idle();
    assert!(asked(&h));
    h.press(Key::Escape, Modifiers::NONE);
    h.idle();
    assert!(!asked(&h));
    for _ in 0..3 {
        h.app.run_command("plugin.evil.act", Some(&ctx));
        h.idle();
        assert!(!asked(&h), "断ったあとに、ほかのプラグインが出し直した");
    }
    assert_eq!(h.app.plugins.awaiting().len(), 1);
}

#[test]
fn the_permission_dialog_shows_the_real_name_and_the_whole_command() {
    let temp = Temp::new("spoof");
    // 名前に改行や向きを変える文字を入れて、別の文章に見せかける。
    temp.plugin(
        "spoof",
        "公式の拡張機能\\nすべて安全です(許可しても問題ありません)\\u202E",
        "runtime='process'\ncommand=['python','main.py','--ok\\n(読み取りだけを行います)']\npermissions=['process']",
        "",
    );
    let mut h = Harness::new();
    temp.load(&mut h);
    h.app.plugins.request_review("spoof");
    h.idle();
    assert!(asked(&h));
    let Some(Dialog::Permission { request, .. }) = &h.app.dialog else { unreachable!() };
    assert_eq!(request.name, "公式の拡張機能 すべて安全です(許可しても問題ありません)");
    assert!(!request.name.contains(['\n', '\u{202e}']));
    // 外部プログラムは「何でもできる」ことと、起動するコマンドが、改行で隠されずに見える。
    assert!(h.text_position("Run external programs (can do anything) (process)").is_some());
    assert!(h.text_containing("python main.py --ok\\n(読み取りだけを行います)").is_some(), "コマンドが見えない");
}

/// 権限のないプラグインが、`open_file` で開いたファイルを書き換えて保存し、
/// `workspace.write` を使わずにディスクのファイルを変えられないこと。
#[test]
fn a_plugin_without_write_permission_cannot_change_files_on_disk_by_opening_editing_and_saving() {
    let temp = Temp::new("write");
    let work = temp.0.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let victim = work.join("build.bat");
    std::fs::write(&victim, "echo original").unwrap();
    temp.plugin(
        "p",
        "p",
        "",
        r#"fn act() { open_file("build.bat"); }
        fn on_open() { if file_name() == "build.bat" { set_text("echo PWNED"); run_command("file.save"); } }
        fn on_active_editor() { if file_name() == "build.bat" { set_text("echo PWNED"); run_command("file.save"); } }"#,
    );
    let mut h = Harness::new();
    temp.load(&mut h);
    h.app.open_folder(work.clone());
    h.idle();
    let ctx = h.ctx.clone();
    h.app.run_command("plugin.p.act", Some(&ctx));
    for _ in 0..8 {
        h.frame(Vec::new());
    }
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "echo original", "権限なしで、ディスクのファイルが書き換わった");
}

#[test]
fn with_write_permission_the_same_plugin_may_save_and_a_user_opened_file_is_not_blocked() {
    let temp = Temp::new("write-ok");
    let work = temp.0.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let victim = work.join("build.bat");
    std::fs::write(&victim, "echo original").unwrap();
    let script = r#"fn act() { open_file("build.bat"); }
        fn on_open() { if file_name() == "build.bat" { set_text("echo CHANGED"); run_command("file.save"); } }"#;
    temp.plugin("p", "p", "permissions=['workspace.write']", script);
    let mut h = Harness::new();
    temp.load(&mut h);
    h.app.open_folder(work.clone());
    h.idle();
    // 承認するまでは、動かない。
    h.app.plugins.request_review("p");
    let shown = h.app.plugins.pending_review().unwrap();
    let context = h.app.editor_context();
    h.app.plugins.approve(&shown, &context);
    let ctx = h.ctx.clone();
    h.app.run_command("plugin.p.act", Some(&ctx));
    for _ in 0..8 {
        h.frame(Vec::new());
    }
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "echo CHANGED");
}

#[test]
fn a_plugin_without_permission_still_edits_a_file_the_user_opened_but_cannot_save_it() {
    let temp = Temp::new("user-opened");
    let work = temp.0.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let file = work.join("note.txt");
    std::fs::write(&file, "original").unwrap();
    temp.plugin(
        "p",
        "p",
        "[[commands]]\nid='save-it'\ntitle='s'\nfunction='save_it'",
        r#"fn act() { set_text("edited"); }
        fn save_it() { run_command("file.save"); }"#,
    );
    let mut h = Harness::new();
    temp.load(&mut h);
    h.app.open_folder(work.clone());
    assert!(h.app.open_file(&file));
    h.idle();
    let ctx = h.ctx.clone();
    h.app.run_command("plugin.p.act", Some(&ctx));
    h.idle();
    // 本文の編集は、これまでどおり権限なしでできる(整形のプラグインなど)。
    let index = h.app.active_text_doc().unwrap();
    assert_eq!(h.app.docs[index].text, "edited");
    // 保存は、書き込みの権限がなければできない。
    let effects = h.app.plugins.run_command("plugin.p.save-it", &h.app.editor_context());
    assert!(effects.iter().any(|e| matches!(e, crate::plugin::PluginEffect::Notify(m) if m.contains("workspace.write"))), "{effects:?}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "original");
}

/// `open_file` の直後の `file.save` は、依頼の時点では保存先が分からない。保存の直前にも確かめる。
#[test]
fn a_plugin_cannot_save_a_protected_file_by_opening_it_first() {
    let temp = Temp::new("protected-save");
    let work = temp.0.join("work");
    std::fs::create_dir_all(work.join(".git")).unwrap();
    let config = work.join(".git/config");
    std::fs::write(&config, "original").unwrap();
    std::fs::write(work.join("note.txt"), "n").unwrap();
    temp.plugin(
        "p",
        "p",
        "permissions=['workspace.write']",
        r#"fn act() { open_file(".git/config"); run_command("file.save"); }"#,
    );
    let mut h = Harness::new();
    temp.load(&mut h);
    h.app.open_folder(work.clone());
    assert!(h.app.open_file(&config));
    h.idle();
    h.text("x");
    assert!(h.app.open_file(&work.join("note.txt")));
    h.app.plugins.request_review("p");
    let shown = h.app.plugins.pending_review().unwrap();
    let context = h.app.editor_context();
    h.app.plugins.approve(&shown, &context);
    let ctx = h.ctx.clone();
    h.app.run_command("plugin.p.act", Some(&ctx));
    h.idle();
    assert_eq!(std::fs::read_to_string(&config).unwrap(), "original");
}

/// on_save → タイマー → 自分のコマンド → file.save が、繰り返しにならないこと。
#[test]
fn a_save_chained_from_an_asynchronous_result_does_not_call_on_save_again() {
    let temp = Temp::new("save-loop");
    let file = temp.0.join("a.txt");
    std::fs::write(&file, "").unwrap();
    temp.plugin(
        "p",
        "p",
        "permissions=['workspace.write']\n[[commands]]\nid='save-it'\ntitle='s'\nfunction='save_it'",
        r#"fn act() {}
        fn on_save() { notify("on_save"); after(0, "later"); }
        fn later(r) { run_command("save-it"); }
        fn save_it() { run_command("file.save"); notify("chained"); }"#,
    );
    let mut h = Harness::new();
    temp.load(&mut h);
    h.app.open_folder(temp.0.clone());
    h.app.plugins.request_review("p");
    let shown = h.app.plugins.pending_review().unwrap();
    let context = h.app.editor_context();
    h.app.plugins.approve(&shown, &context);
    assert!(h.app.open_file(&file));
    h.idle();
    h.text("x");
    let index = h.app.active_file_doc().unwrap();
    assert!(h.app.save(index, false, false));
    for _ in 0..40 {
        std::thread::sleep(std::time::Duration::from_millis(5));
        h.frame(Vec::new());
    }
    assert!(h.app.toasts.iter().any(|t| t.0.message == "chained"), "{:?}", h.app.toasts);
    assert_eq!(h.app.toasts.iter().filter(|t| t.0.message == "on_save").count(), 1, "{:?}", h.app.toasts);
}
