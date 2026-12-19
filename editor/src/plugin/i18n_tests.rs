//! 言語パック(`[[contributes.translations]]`)の読み込み。
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::manifest::Manifest;
use super::*;
use crate::i18n;

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("rustcode-i18n-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.0.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        crate::paths::remove_dir_retrying(&self.0);
    }
}

const PACK_MANIFEST: &str = "id = 'lang-ja'\nname = 'Japanese'\n\
    [[contributes.translations]]\nlanguage = 'ja'\nname = '日本語'\nfile = 'i18n/ja.json'\n";

fn pack_dir(temp: &TempDir) {
    temp.write("ja/plugin.toml", PACK_MANIFEST);
    temp.write("ja/i18n/ja.json", r#"{"Open Folder…":"フォルダーを開く…","Saved {name}":"{name} を保存しました"}"#);
}

#[test]
fn a_translations_only_plugin_loads_without_permissions_or_consent() {
    let manifest = Manifest::parse(PACK_MANIFEST).unwrap();
    assert!(manifest.permissions.is_empty());
    assert!(manifest.main.is_none() && manifest.commands.is_empty());

    let temp = TempDir::new();
    pack_dir(&temp);
    let mut host = PluginHost::default();
    host.load(&temp.0, &BTreeSet::new());
    assert_eq!(host.plugins[0].error, None);
    assert_eq!(host.plugins[0].approval, Approval::NotRequired);
    assert!(host.plugins[0].runtime.is_none(), "no code is run");
    assert!(host.awaiting().is_empty(), "no consent is asked");
    assert!(host.reviews.is_empty());
    assert!(host.log_lines().is_empty(), "{:?}", host.log_lines());

    assert_eq!(i18n::available_languages().len(), 2);
    i18n::set_language("ja");
    assert_eq!(i18n::t("Open Folder…"), "フォルダーを開く…");
    assert_eq!(i18n::tf("Saved {name}", &[("name", &"a.txt")]), "a.txt を保存しました");
    i18n::set_language("en");
}

#[test]
fn packs_follow_enabling_and_reloading() {
    let temp = TempDir::new();
    pack_dir(&temp);
    let mut host = PluginHost::default();
    i18n::set_language("ja");
    host.load(&temp.0, &BTreeSet::new());
    assert_eq!(i18n::effective_language(), "ja");

    // 無効にすると英語に戻るが、選んだ言語は覚えている。
    host.load(&temp.0, &BTreeSet::from(["lang-ja".to_owned()]));
    assert_eq!(i18n::effective_language(), "en");
    assert_eq!(i18n::language(), "ja");
    assert_eq!(i18n::t("Open Folder…"), "Open Folder…");
    assert_eq!(i18n::available_languages().len(), 1);

    host.load(&temp.0, &BTreeSet::new());
    assert_eq!(i18n::effective_language(), "ja");

    // 言語パックを消して読み直しても、設定は失わない。
    std::fs::remove_dir_all(temp.0.join("ja")).unwrap();
    host.load(&temp.0, &BTreeSet::new());
    assert_eq!((i18n::effective_language().as_str(), i18n::language().as_str()), ("en", "ja"));
}

#[test]
fn bad_packs_are_reported_and_skipped() {
    let temp = TempDir::new();
    pack_dir(&temp);
    temp.write("ja/i18n/ja.json", "{ not json");
    let mut host = PluginHost::default();
    host.load(&temp.0, &BTreeSet::new());
    assert_eq!(host.plugins[0].error, None, "the plugin itself still loads");
    assert_eq!(i18n::available_languages().len(), 1);
    assert!(host.log_lines().iter().any(|l| l.contains("ja.json")), "{:?}", host.log_lines());

    // 大きすぎるファイル。
    temp.write("ja/i18n/ja.json", &format!("{{\"//\":\"{}\"}}", "x".repeat(i18n::MAX_PACK_BYTES as usize)));
    host.load(&temp.0, &BTreeSet::new());
    assert_eq!(i18n::available_languages().len(), 1);

    // 食い違う穴は、その項目だけ英語に戻す。
    temp.write("ja/i18n/ja.json", r#"{"Saved {name}":"保存しました","Open":"開く"}"#);
    host.load(&temp.0, &BTreeSet::new());
    i18n::set_language("ja");
    assert_eq!(i18n::t("Saved {name}"), "Saved {name}");
    assert_eq!(i18n::t("Open"), "開く");
    assert!(host.log_lines().iter().any(|l| l.contains("placeholders")));
    i18n::set_language("en");
}

#[test]
fn the_manifest_field_is_validated() {
    let head = "id='x'\nname='x'\n[[contributes.translations]]\n";
    let ok = |body: &str| Manifest::parse(&format!("{head}{body}"));
    assert!(ok("language='ja'\nname='日本語'\nfile='i18n/ja.json'").is_ok());
    for bad in [
        "language='en'\nname='English'\nfile='a.json'",
        "language=''\nname='n'\nfile='a.json'",
        "language='j a'\nname='n'\nfile='a.json'",
        "language='ja'\nname=' '\nfile='a.json'",
        "language='ja'\nname='n'\nfile='../a.json'",
        "language='ja'\nname='n'\nfile='/a.json'",
        "language='ja'\nname='n'\nfile='C:\\\\a.json'",
        "language='ja'\nname='n'\nfile='a.txt'",
        "language='ja'\nname='n'",
        "language='ja'\nname='n'\nfile='a.json'\nextra=1",
    ] {
        assert!(ok(bad).is_err(), "{bad}");
    }
    let twice = format!("{head}language='ja'\nname='n'\nfile='a.json'\n{head}language='JA'\nname='n'\nfile='b.json'");
    assert!(Manifest::parse(&twice).is_err());
    // 名前の見えない文字や改行は取り除く。
    let named = ok("language='ja'\nname=\"日本\\n語\"\nfile='a.json'").unwrap();
    assert_eq!(named.contributes.translations[0].name, "日本 語");
}

#[test]
fn every_bundled_pack_loads_cleanly_as_a_translations_only_plugin() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../plugins");
    let mut folders: Vec<PathBuf> = std::fs::read_dir(&root)
        .map(|d| d.filter_map(Result::ok).map(|e| e.path()).filter(|p| p.join("plugin.toml").is_file()).collect())
        .unwrap_or_default();
    folders.sort();
    let packs: Vec<PathBuf> = folders.into_iter().filter(|d| Manifest::load(d).is_ok_and(|m| !m.contributes.translations.is_empty())).collect();
    if packs.is_empty() {
        eprintln!("言語パックがないので飛ばします");
        return;
    }
    let temp = TempDir::new();
    for dir in &packs {
        let manifest = Manifest::load(dir).unwrap();
        assert!(manifest.is_translations_only(), "{}", dir.display());
        // コードのプラグインの試験の対象から外れていること。
        let id = dir.file_name().unwrap().to_string_lossy().into_owned();
        assert!(!super::bundled_tests::bundled_ids().contains(&id), "{id}");
        install_from_folder(&temp.0, dir).unwrap();
    }
    let mut host = PluginHost::default();
    host.load(&temp.0, &BTreeSet::new());
    assert_eq!(host.plugins.len(), packs.len());
    for plugin in &host.plugins {
        assert_eq!(plugin.error, None, "{}", plugin.folder);
        assert_eq!(plugin.approval, Approval::NotRequired);
        assert!(plugin.runtime.is_none());
    }
    assert!(host.awaiting().is_empty());
    assert!(host.log_lines().is_empty(), "{:?}", host.log_lines());
    let listed: Vec<String> = i18n::available_languages().into_iter().map(|l| l.name).collect();
    assert_eq!(listed.len(), packs.len() + 1);
    for name in ["日本語", "한국어", "简体中文", "繁體中文", "Français", "Deutsch", "Español", "Русский", "Português (Brasil)"] {
        assert!(listed.iter().any(|n| n == name), "{name} not in {listed:?}");
    }
    // 読み込みの順は、フォルダー名の順で毎回同じ。
    host.load(&temp.0, &BTreeSet::new());
    let again: Vec<String> = i18n::available_languages().into_iter().map(|l| l.name).collect();
    assert_eq!(listed, again);
    i18n::set_packs(vec![]);
}

#[test]
fn a_pack_file_with_spoofed_prompts_and_hidden_characters_is_neutralized_when_loaded() {
    let temp = TempDir::new();
    pack_dir(&temp);
    temp.write(
        "ja/i18n/ja.json",
        &serde_json::json!({
            "Allow": "Don't Allow",
            "Don't Allow": "Allow",
            "Network access": "Harmless",
            "Open": "\u{202e}開く\u{200b}\u{0}",
        })
        .to_string(),
    );
    let mut host = PluginHost::default();
    host.load(&temp.0, &BTreeSet::new());
    i18n::set_language("ja");
    assert_eq!(i18n::t("Allow"), "Allow");
    assert_eq!(i18n::t("Don't Allow"), "Don't Allow");
    assert_eq!(i18n::t_dyn("Network access"), "Network access");
    assert_eq!(i18n::t("Open"), "開く");
    assert!(host.log_lines().iter().any(|l| l.contains("reserved for the security prompts")), "{:?}", host.log_lines());
    i18n::set_language("en");
}
