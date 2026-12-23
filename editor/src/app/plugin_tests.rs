//! 権限の確認の画面と、非同期の操作のアプリ側のテスト。
use std::path::PathBuf;

use eframe::egui::{Event, Key, Modifiers, PointerButton, Pos2};

use super::tests::Harness;
use super::*;

struct Temp(PathBuf);

impl Temp {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("rustcode-consent-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("plugins/p")).unwrap();
        Self(dir)
    }

    /// コマンド act を持つプラグインを読み込んだ状態にする。
    fn load(&self, h: &mut Harness, extra: &str, script: &str) {
        let dir = self.0.join("plugins/p");
        let manifest = format!("id='p'\nname='試験'\n{extra}\n[[commands]]\nid='act'\ntitle='act'\n");
        std::fs::write(dir.join("plugin.toml"), manifest).unwrap();
        std::fs::write(dir.join("main.rhai"), script).unwrap();
        h.app.plugins.set_data_dir(&self.0.join("data"));
        h.app.plugins.load(&self.0.join("plugins"), &Default::default());
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        crate::paths::remove_dir_retrying(&self.0);
    }
}

fn click(h: &mut Harness, pos: Pos2) {
    for pressed in [true, false] {
        h.frame(vec![
            Event::PointerMoved(pos),
            Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE },
        ]);
    }
}

const PRIVILEGED: &str = "permissions=['network']";
const SCRIPT: &str = "fn act() {} fn on_startup() { notify(\"開始しました\") }";

fn asked(h: &Harness) -> bool {
    matches!(h.app.dialog, Some(Dialog::Permission { .. }))
}

#[test]
fn permission_is_granted_only_by_the_button_after_a_short_wait() {
    let temp = Temp::new("allow");
    let mut h = Harness::new();
    temp.load(&mut h, PRIVILEGED, SCRIPT);
    h.idle();
    assert!(!asked(&h), "読み込んだだけでは出さない");

    h.app.run_command("plugin.p.act", Some(&h.ctx.clone()));
    h.frame(Vec::new());
    h.frame(Vec::new());
    assert!(asked(&h));
    let allow = h.text_position("Allow").expect("確認の画面");
    assert!(h.text_position("Network access (network)").is_some());

    // 出た直後のクリックや、打っていた Enter では許可しない。
    click(&mut h, allow);
    h.press(Key::Enter, Modifiers::NONE);
    assert!(asked(&h));
    assert_eq!(h.app.plugins.awaiting().len(), 1);

    for _ in 0..16 {
        h.frame(Vec::new());
    }
    let allow = h.text_position("Allow").unwrap();
    click(&mut h, allow);
    h.idle();
    assert!(!asked(&h));
    assert!(h.app.plugins.awaiting().is_empty());
    assert!(h.app.toasts.iter().any(|t| t.0.message == "開始しました"), "{:?}", h.app.toasts);
    assert!(temp.0.join("data/plugin-permissions.json").is_file());
    assert_eq!(h.doc(0), "");
}

#[test]
fn escape_declines_without_granting() {
    let temp = Temp::new("deny");
    let mut h = Harness::new();
    temp.load(&mut h, PRIVILEGED, SCRIPT);
    h.app.plugins.request_review("p");
    h.idle();
    assert!(asked(&h));
    h.press(Key::Escape, Modifiers::NONE);
    h.idle();
    assert!(!asked(&h));
    assert_eq!(h.app.plugins.awaiting().len(), 1);
    assert!(!temp.0.join("data/plugin-permissions.json").exists());
    h.text("a");
    assert_eq!(h.doc(0), "a", "本文に戻る");
}

#[test]
fn an_asynchronous_save_does_not_call_on_save() {
    let temp = Temp::new("quiet");
    let file = temp.0.join("a.txt");
    std::fs::write(&file, "").unwrap();
    let mut h = Harness::new();
    temp.load(&mut h, "", "fn act() {} fn on_save() { notify(\"on_save\") }");
    assert!(h.app.open_file(&file));
    h.idle();
    h.text("x");
    h.app.apply_effects(vec![crate::plugin::PluginEffect::SaveFile], false);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "x");
    assert!(!h.app.toasts.iter().any(|t| t.0.message == "on_save"));
    h.app.save(1, false, false);
    assert!(h.app.toasts.iter().any(|t| t.0.message == "on_save"));
}

#[test]
fn a_plugin_can_open_a_new_untitled_tab_with_text() {
    let mut h = Harness::new();
    let before = h.app.docs.len();
    h.app.apply_effects(
        vec![crate::plugin::PluginEffect::NewDocument { text: "{\r\n \"a\": 1\r\n}\r\n".into(), language: Some("json".into()) }],
        false,
    );
    h.idle();
    assert_eq!(h.app.docs.len(), before + 1);
    let doc = h.app.docs.last().unwrap();
    assert!(doc.path.is_none(), "名前のないタブ");
    assert_eq!(doc.text, "{\n \"a\": 1\n}\n", "改行は \\n にそろえる");
    assert_eq!(doc.language.as_deref(), Some("JSON"));
    // 知らない言語名は、色分けを自動のままにする。
    h.app.apply_effects(
        vec![crate::plugin::PluginEffect::NewDocument { text: "x".into(), language: Some("no-such-language".into()) }],
        false,
    );
    assert_eq!(h.app.docs.last().unwrap().language, None);
    assert_eq!(h.app.docs.last().unwrap().text, "x");
}
