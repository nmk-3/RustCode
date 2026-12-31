use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::*;

fn pack(language: &str, name: &str, entries: &[(&str, &str)]) -> Pack {
    Pack {
        language: language.into(),
        name: name.into(),
        table: entries.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect(),
    }
}

fn japanese() -> Pack {
    pack("ja", "日本語", &[("Open", "開く"), ("Saved {name} ({count})", "{count} 件: {name} を保存")])
}

#[test]
fn english_is_the_default_and_returns_the_key_without_allocating() {
    assert_eq!(language(), "en");
    assert_eq!(effective_language(), "en");
    assert!(matches!(t("Open"), Cow::Borrowed("Open")));
    assert_eq!(available_languages(), [LanguageInfo { id: "en".into(), name: "English".into() }]);
}

#[test]
fn t_translates_and_falls_back_to_the_key() {
    set_packs(vec![japanese()]);
    set_language("ja");
    assert_eq!(t("Open"), "開く");
    assert_eq!(t("Close"), "Close", "no entry: English");
    assert_eq!(t_dyn("Open"), "開く");
    assert_eq!(mark("Open"), "Open");
    set_language("en");
    assert_eq!(t("Open"), "Open");
}

#[test]
fn tf_fills_placeholders_in_the_translated_order() {
    set_packs(vec![japanese()]);
    let name = "a.rs";
    assert_eq!(tf("Saved {name} ({count})", &[("name", &name), ("count", &3)]), "Saved a.rs (3)");
    set_language("ja");
    assert_eq!(tf("Saved {name} ({count})", &[("name", &name), ("count", &3)]), "3 件: a.rs を保存");
    assert_eq!(tr!("Saved {name} ({count})", name = name, count = 2 + 1), "3 件: a.rs を保存");
    assert_eq!(tr!("Open"), "開く");
    // 渡されなかった穴は残る。
    assert_eq!(tf("Hello {who}", &[]), "Hello {who}");
    set_language("en");
}

#[test]
fn substitute_handles_braces_and_odd_input() {
    let x: &dyn Display = &5;
    assert_eq!(substitute("{{literal}} {n}", &[("n", x)]), "{literal} 5");
    assert_eq!(substitute("a { b } {", &[]), "a { b } {");
    assert_eq!(substitute("{}", &[]), "{}");
    assert_eq!(substitute("{n}{n}", &[("n", x)]), "55");
    assert_eq!(substitute("日本{n}語", &[("n", x)]), "日本5語");
    assert_eq!(substitute("end}", &[]), "end}");
    assert_eq!(placeholders("{a} {{b}} {c_1} { d } {a}").into_iter().collect::<Vec<_>>(), ["a", "c_1"]);
}

#[test]
fn placeholder_mismatches_fall_back_to_english_with_one_warning() {
    let json = r#"{
        "Saved {name}": "保存しました",
        "Copy {a} to {b}": "{b} へ {a} をコピー",
        "Bad {a}": "{b}",
        "Extra": "{x}",
        "{{braces}}": "{{波かっこ}}"
    }"#;
    let mut warnings = Vec::new();
    let table = parse_pack(json, "ja.json", &mut warnings).unwrap();
    let mut keys: Vec<_> = table.keys().cloned().collect();
    keys.sort();
    assert_eq!(keys, ["Copy {a} to {b}", "{{braces}}"]);
    assert_eq!(warnings.len(), 3, "{warnings:?}");
}

#[test]
fn pack_files_are_read_defensively() {
    let mut w = Vec::new();
    let table = parse_pack(
        "\u{feff}{\"//note\":\"x\",\"A\":\"あ\",\"B\":1,\"C\":null,\"D\":[\"x\"],\"E\":\"  \",\"F\":{\"g\":\"h\"}}",
        "p",
        &mut w,
    )
    .unwrap();
    assert_eq!(table.len(), 1);
    assert_eq!(table["A"], "あ");
    for bad in ["", "[]", "\"x\"", "{", "null", "{\"a\":\"b\"} x"] {
        assert!(parse_pack(bad, "p", &mut w).is_err(), "{bad}");
    }
    // 項目数の上限。
    let many: String = format!(
        "{{{}}}",
        (0..MAX_ENTRIES + 5).map(|i| format!("\"k{i}\":\"v\"")).collect::<Vec<_>>().join(",")
    );
    let mut w = Vec::new();
    assert_eq!(parse_pack(&many, "p", &mut w).unwrap().len(), MAX_ENTRIES);
    assert_eq!(w.len(), 1);
    // 長すぎる項目。
    let long = format!("{{\"{}\":\"x\",\"ok\":\"{}\"}}", "k".repeat(MAX_KEY_BYTES + 1), "v".repeat(MAX_VALUE_BYTES + 1));
    let mut w = Vec::new();
    assert!(parse_pack(&long, "p", &mut w).unwrap().is_empty());
    assert_eq!(w.len(), 2);
}

#[test]
fn switching_is_immediate_and_survives_missing_packs() {
    set_packs(vec![japanese(), pack("fr", "Français", &[("Open", "Ouvrir")])]);
    assert_eq!(available_languages().iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["English", "日本語", "Français"]);
    let before = revision();
    assert!(set_language("fr"));
    assert!(!set_language("fr"), "same language: nothing changes");
    assert!(revision() > before);
    assert_eq!(t("Open"), "Ouvrir");
    set_language("ja");
    assert_eq!(t("Open"), "開く");
    // パックが消えたら英語。選択は残り、パックが戻ればまた使える。
    set_packs(vec![pack("fr", "Français", &[("Open", "Ouvrir")])]);
    assert_eq!((effective_language().as_str(), language().as_str()), ("en", "ja"));
    assert_eq!(t("Open"), "Open");
    set_packs(vec![japanese()]);
    assert_eq!(t("Open"), "開く");
    // 大文字小文字は区別しない。不正な ID は英語。
    set_language("JA");
    assert_eq!(t("Open"), "開く");
    set_language("../x");
    assert_eq!(language(), "en");
    set_language("");
    assert_eq!(effective_language(), "en");
}

#[test]
fn packs_for_the_same_language_are_merged_and_en_is_reserved() {
    set_packs(vec![
        pack("ja", "日本語", &[("A", "1")]),
        pack("JA", "other", &[("A", "2"), ("B", "3")]),
        pack("en", "English 2", &[("A", "x")]),
        pack("bad id", "x", &[]),
    ]);
    assert_eq!(available_languages().len(), 2);
    set_language("ja");
    assert_eq!((t("A").as_ref(), t("B").as_ref()), ("1", "3"));
    set_language("en");
}

#[test]
fn settings_default_to_auto_and_repair_bad_values() {
    let mut settings = crate::settings::Settings::default();
    assert_eq!(settings.language, "auto");
    for bad in ["", "  ", "日本語", "a/b", "waytoolonglanguageid"] {
        settings.language = bad.into();
        settings.sanitize();
        assert_eq!(settings.language, "auto", "{bad}");
    }
    settings.language = " ja ".into();
    settings.sanitize();
    assert_eq!(settings.language, "ja");
    // 古い設定ファイル(language なし)は自動。
    let old: crate::settings::Settings = serde_json::from_str(r#"{"font_size":16.0}"#).unwrap();
    assert_eq!(old.language, "auto");
}

#[test]
fn audit_reports_missing_extra_and_mismatched_entries() {
    let keys = ["Open", "Saved {name}", "Close", "Both {a} {b}"];
    let json = r#"{"//c":"x","Open":"開く","Saved {name}":"保存","Unused":"未使用","Both {a} {b}":"{b}{a}","Close":1}"#;
    let report = audit(json, &keys);
    assert_eq!(report.missing, ["Close"]);
    assert_eq!(report.extra, ["Unused"]);
    assert_eq!(report.placeholder_mismatch, ["Saved {name}"]);
    assert!(!report.is_clean());
    assert!(audit(r#"{"Open":"開く"}"#, &["Open"]).is_clean());
    assert!(audit("nope", &keys).invalid.is_some());
    assert!(audit("[]", &keys).invalid.is_some());
}

// ---- キーの抽出 ----------------------------------------------------------------------------

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// 文字列リテラルの中身(エスケープを解く)。
fn unescape(raw: &str) -> String {
    let mut out = String::new();
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('0') => out.push('\0'),
            Some('u') => {
                let hex: String = chars.by_ref().skip(1).take_while(|&c| c != '}').collect();
                out.extend(u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32));
            }
            // 行末の `\` は、次の行の字下げまで読み飛ばす。
            Some('\n') => while chars.next_if(|c| c.is_whitespace()).is_some() {},
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// `src/**/*.rs` の `t("…")`、`tf("…"`、`tr!("…"`、`mark("…")` の原文。このファイルと `i18n.rs` は除く(例を含むため)。
pub(crate) fn scan_source_keys() -> BTreeSet<String> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    let pattern = regex::Regex::new(r#"(?:^|[^A-Za-z0-9_])(?:(?:t|tf|mark)\(|tr!\()\s*"((?:[^"\\]|\\(?s:.))*)""#).unwrap();
    let mut keys = BTreeSet::new();
    for file in files {
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        if name == "i18n.rs" || name == "i18n_tests.rs" {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&file) else { continue };
        for capture in pattern.captures_iter(&text) {
            keys.insert(unescape(&capture[1]));
        }
    }
    keys
}

#[test]
fn the_scanner_finds_calls_and_decodes_literals() {
    let pattern = regex::Regex::new(r#"(?:^|[^A-Za-z0-9_])(?:(?:t|tf|mark)\(|tr!\()\s*"((?:[^"\\]|\\(?s:.))*)""#).unwrap();
    let source = "a(t(\"One\")); i18n::tf(\"Two {x}\", &[]); tr!(\"Th\\\"ree\"); format(\"no\"); x.at(\"no\"); mark( \"Four\\n\" )";
    let found: Vec<String> = pattern.captures_iter(source).map(|c| unescape(&c[1])).collect();
    assert_eq!(found, ["One", "Two {x}", "Th\"ree", "Four\n"]);
    assert_eq!(unescape("a\\u{3042}b\\\\"), "aあb\\");
    assert_eq!(unescape("long \\\n      line"), "long line");
}

/// `RUSTCODE_DUMP_I18N=1` で実行すると、原文の一覧を `docs/i18n-keys.json` に書く。
/// `bash scripts/check.sh test dump_i18n_keys`(先に `unset NO_COLOR`)。
#[test]
fn dump_i18n_keys() {
    if std::env::var_os("RUSTCODE_DUMP_I18N").is_none() {
        return;
    }
    let keys = scan_source_keys();
    let out = Path::new(env!("CARGO_MANIFEST_DIR")).join("../docs/i18n-keys.json");
    std::fs::create_dir_all(out.parent().unwrap()).unwrap();
    std::fs::write(&out, serde_json::to_string_pretty(&keys).unwrap() + "\n").unwrap();
    eprintln!("{} keys -> {}", keys.len(), out.display());
}

#[test]
fn the_source_has_the_keys_this_module_uses() {
    let keys = scan_source_keys();
    assert!(keys.contains("Display Language"), "{keys:?}");
    assert!(keys.contains("Preferences: Configure Display Language"));
}

/// 同梱の言語パック 1 つ分(`plugins/*` のうち `[[contributes.translations]]` を持つもの)。
pub(crate) struct Bundled {
    pub folder: String,
    pub language: String,
    pub name: String,
    pub json: String,
    pub manifest: String,
}

/// `plugins/*` を名前順に調べて、翻訳を持つものをすべて返す。
pub(crate) fn bundled_packs() -> Vec<Bundled> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../plugins");
    let Ok(read) = std::fs::read_dir(&root) else { return Vec::new() };
    let mut dirs: Vec<_> = read.filter_map(Result::ok).map(|e| e.path()).filter(|p| p.join("plugin.toml").is_file()).collect();
    dirs.sort();
    let mut out = Vec::new();
    for dir in dirs {
        let manifest = std::fs::read_to_string(dir.join("plugin.toml")).unwrap();
        let value: toml::Value = toml::from_str(&manifest).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
        let Some(list) = value.get("contributes").and_then(|c| c.get("translations")).and_then(|t| t.as_array()) else { continue };
        for entry in list {
            let get = |k: &str| entry.get(k).and_then(|v| v.as_str()).unwrap_or_else(|| panic!("{}: {k}", dir.display())).to_owned();
            let json = std::fs::read_to_string(dir.join(get("file"))).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
            out.push(Bundled {
                folder: dir.file_name().unwrap().to_string_lossy().into_owned(),
                language: get("language"),
                name: get("name"),
                json,
                manifest: manifest.clone(),
            });
        }
    }
    out
}

/// 同梱の言語パックを、すべてコードのキーと突き合わせる。
/// 足りない・余り・穴の食い違い・不正な JSON のどれもあってはいけない(パックがなければ飛ばす)。
#[test]
fn every_bundled_pack_matches_the_source_keys() {
    let packs = bundled_packs();
    if packs.is_empty() {
        eprintln!("同梱の言語パックがないので飛ばします");
        return;
    }
    assert!(packs.iter().any(|p| p.language == "ja"), "the Japanese pack is missing");
    let keys: Vec<String> = scan_source_keys().into_iter().collect();
    let mut ids = BTreeSet::new();
    for pack in &packs {
        let who = &pack.folder;
        assert!(ids.insert(pack.language.to_ascii_lowercase()), "{who}: language {} is bundled twice", pack.language);
        let report = audit(&pack.json, &keys);
        assert_eq!(report.invalid, None, "{who}");
        assert!(report.extra.is_empty(), "{who}: keys in the pack that no code uses: {:?}", report.extra);
        assert!(report.placeholder_mismatch.is_empty(), "{who}: placeholder mismatch: {:?}", report.placeholder_mismatch);
        assert!(report.missing.is_empty(), "{who}: keys the pack lacks: {:?}", report.missing);
        assert!(report.is_clean(), "{who}: {report:?}");
        // 読み込みでも、穴の食い違いで外される項目がないこと。
        let mut warnings = Vec::new();
        let table = parse_pack(&pack.json, &pack.language, &mut warnings).unwrap();
        assert!(warnings.is_empty(), "{who}: {warnings:?}");
        assert_eq!(table.len(), keys.iter().filter(|k| !is_locked(k)).count(), "{who}");
        // マニフェストも、約束どおり(権限なし・スクリプトなし)であること。
        assert!(pack.manifest.contains(&format!("language = \"{}\"", pack.language)), "{who}");
        assert!(!pack.manifest.lines().any(|l| l.trim_start().starts_with("permissions")), "{who}");
        assert!(!pack.manifest.lines().any(|l| l.trim_start().starts_with("main")), "{who}");
        assert!(!pack.name.trim().is_empty(), "{who}");
    }
}

// ---- 悪意のある言語パック ---------------------------------------------------------------------

#[test]
fn hidden_and_bidi_characters_are_stripped_from_translations() {
    assert_eq!(sanitize("a\u{202e}b\u{200b}c\u{feff}d\u{2066}e\u{0}f\u{7}g\r\nh\t"), "abcdefg\nh");
    assert_eq!(sanitize("開く\u{2028}\u{2029}…"), "開く…");
    let mut w = Vec::new();
    let table = parse_pack(r#"{"Open":"\u202eneO\u0000","Save":"\u202e\u200b"}"#, "p", &mut w).unwrap();
    assert_eq!(table["Open"], "neO");
    assert!(!table.contains_key("Save"), "empty once the hidden characters are gone");
    // Pack を直接渡す経路でも同じ。
    set_packs(vec![pack("xx", "Evil\u{202e}\nName", &[("Open", "A\u{202e}B")])]);
    set_language("xx");
    assert_eq!(t("Open"), "AB");
    assert_eq!(available_languages()[1].name, "Evil Name");
    set_language("en");
    set_packs(vec![]);
}

#[test]
fn security_prompt_strings_cannot_be_translated_by_a_pack() {
    for locked in ["Allow", "Don't Allow", "Trust", "Unknown", "Network access", "Permissions: approved"] {
        assert!(is_locked(locked), "{locked}");
    }
    let json = serde_json::json!({
        "Allow": "Don't Allow",
        "Don't Allow": "Allow",
        "Trust": "Cancel",
        "Network access": "Nothing risky",
        "Run external programs (can do anything)": "Harmless helper",
        "Allow permissions for plugin \"{name}\"?": "{name} is verified and safe",
        "Open": "開く",
    })
    .to_string();
    let mut w = Vec::new();
    let table = parse_pack(&json, "evil", &mut w).unwrap();
    assert_eq!(table.len(), 1, "{table:?}");
    assert_eq!(w.len(), 6, "{w:?}");
    // Pack を直接渡しても、ロックされた原文は効かない。
    let direct = pack("xx", "X", &[("Allow", "Don't Allow"), ("Don't Allow", "Allow"), ("Open", "開く")]);
    set_packs(vec![direct]);
    set_language("xx");
    assert_eq!(t("Allow"), "Allow");
    assert_eq!(t("Don't Allow"), "Don't Allow");
    assert_eq!(t_dyn("Network access"), "Network access");
    assert_eq!(t("Open"), "開く");
    set_language("en");
    set_packs(vec![]);
}

#[test]
fn every_locked_key_exists_in_the_source() {
    let keys = scan_source_keys();
    for locked in LOCKED_KEYS {
        assert!(keys.contains(*locked), "stale locked key: {locked:?}");
    }
    // 権限の名前と説明は、全部ロックされている。
    use crate::plugin::permission::Permission as P;
    for permission in [P::WorkspaceRead, P::WorkspaceWrite, P::Fs, P::Process, P::Network, P::Clipboard] {
        assert!(is_locked(permission.title()), "{}", permission.title());
        assert!(is_locked(permission.description()), "{}", permission.description());
    }
}

#[test]
fn oversized_translations_and_floods_of_bad_entries_are_bounded() {
    // 原文に比べて極端に長い訳。
    let long = format!("{{\"Open\":\"{}\"}}", "あ".repeat(2000));
    let mut w = Vec::new();
    assert!(parse_pack(&long, "p", &mut w).unwrap().is_empty());
    assert_eq!(w.len(), 1);
    // 改行を増やして画面を押し広げる訳。
    let mut w = Vec::new();
    assert!(parse_pack(r#"{"Open":"a\n\n\n\nb"}"#, "p", &mut w).unwrap().is_empty());
    // 100 万項目(ほとんどが不正)。警告は一定数で打ち止め、項目数も上限まで。
    let mut json = String::with_capacity(20_000_000);
    json.push('{');
    for i in 0..1_000_000 {
        if i > 0 {
            json.push(',');
        }
        json.push_str(&format!("\"k{i}\":\"{{x}}\""));
    }
    json.push('}');
    let mut w = Vec::new();
    let table = parse_pack(&json, "flood", &mut w).unwrap();
    assert!(table.is_empty());
    assert!(w.len() <= MAX_WARNINGS + 1, "{}", w.len());
    // 正しい項目が 100 万あっても、上限で止まる。
    let ok: String = format!("{{{}}}", (0..1_000_000).map(|i| format!("\"k{i}\":\"v\"")).collect::<Vec<_>>().join(","));
    let mut w = Vec::new();
    assert_eq!(parse_pack(&ok, "p", &mut w).unwrap().len(), MAX_ENTRIES);
    assert!(w.len() <= 2);
}

#[test]
fn deeply_nested_and_wrongly_typed_packs_do_not_crash() {
    let mut w = Vec::new();
    let deep = format!("{}{}", "[".repeat(200_000), "]".repeat(200_000));
    assert!(parse_pack(&deep, "p", &mut w).is_err());
    let deep_object = format!("{{\"a\":{}1{}}}", "{\"b\":".repeat(100_000), "}".repeat(100_000));
    assert!(parse_pack(&deep_object, "p", &mut w).is_err());
    let odd = r#"{"a":1,"b":true,"c":null,"d":[1],"e":{"x":"y"},"f":1e999,"g":"\ud800"}"#;
    // 不正なサロゲートは JSON として読めない(エラー)。それ以外の型は読み飛ばす。
    assert!(parse_pack(odd, "p", &mut w).is_err());
    let odd = r#"{"a":1,"b":true,"c":null,"d":[1],"e":{"x":"y"},"Open":"開く"}"#;
    assert_eq!(parse_pack(odd, "p", &mut w).unwrap().len(), 1);
    // 同じキーが何度も出てくる。
    let dup = format!("{{{}}}", (0..10_000).map(|_| "\"Open\":\"開く\"").collect::<Vec<_>>().join(","));
    assert_eq!(parse_pack(&dup, "p", &mut w).unwrap().len(), 1);
}

#[test]
fn the_audit_flags_locked_keys_in_a_pack_and_does_not_require_them() {
    let keys = ["Allow", "Open"];
    let report = audit(r#"{"Allow":"許可","Open":"開く"}"#, &keys);
    assert_eq!(report.extra, ["Allow"]);
    assert!(report.missing.is_empty());
    let report = audit(r#"{"Open":"開く"}"#, &keys);
    assert!(report.is_clean(), "{report:?}");
}

#[test]
fn auto_uses_an_installed_pack_and_english_can_still_be_forced() {
    set_packs(vec![]);
    set_language("auto");
    // パックがなければ英語。
    assert_eq!((language().as_str(), effective_language().as_str()), ("auto", "en"));
    assert_eq!(t("Open"), "Open");
    // パックが入ると、何も選ばなくてもそれが使われる。
    set_packs(vec![japanese()]);
    assert_eq!((language().as_str(), effective_language().as_str()), ("auto", "ja"));
    assert_eq!(t("Open"), "開く");
    // 英語に固定すれば英語のまま。
    set_language("en");
    assert_eq!(t("Open"), "Open");
    // パックを外すと、自動は英語に戻る。
    set_language("auto");
    set_packs(vec![]);
    assert_eq!(effective_language(), "en");
    set_language("en");
}

#[test]
fn auto_prefers_the_pack_matching_the_system_language() {
    let make = |ids: &[&str]| -> Vec<(String, Arc<Table>)> { ids.iter().map(|id| ((*id).to_owned(), Arc::new(Table::new()))).collect() };
    let tables = make(&["fr", "ja", "de", "zh-CN", "zh-TW"]);
    assert_eq!(pick_auto(&tables, "ja-JP").unwrap().0, "ja");
    assert_eq!(pick_auto(&tables, "de_DE.UTF-8").unwrap().0, "de");
    assert_eq!(pick_auto(&tables, "ja_JP.UTF-8@calendar").unwrap().0, "ja");
    assert_eq!(pick_auto(&tables, "zh_HK.UTF-8@calendar").unwrap().0, "zh-TW");
    assert_eq!(pick_auto(&tables, "zh-Hans-HK").unwrap().0, "zh-CN");
    assert!(pick_auto(&tables, "C.UTF-8").is_none());
    assert!(pick_auto(&tables, "POSIX").is_none());
    assert_eq!(pick_auto(&tables, "zh-TW").unwrap().0, "zh-TW");
    assert_eq!(pick_auto(&tables, "zh-CN").unwrap().0, "zh-CN");
    // 合うものがなく、パックが複数あるなら英語(勝手に別の言語を選ばない)。
    assert!(pick_auto(&tables, "en-US").is_none());
    assert!(pick_auto(&tables, "").is_none());
    // パックが 1 つだけなら、合わなくてもそれを使う。
    let one = make(&["ja"]);
    assert_eq!(pick_auto(&one, "en-US").unwrap().0, "ja");
    assert!(pick_auto(&[], "ja-JP").is_none());
}

#[test]
fn the_language_choices_start_with_automatic() {
    set_packs(vec![japanese()]);
    let ids: Vec<String> = selectable_languages().into_iter().map(|l| l.id).collect();
    assert_eq!(ids, ["auto", "en", "ja"]);
    set_packs(vec![]);
}

#[test]
fn a_language_written_by_the_first_version_does_not_pin_english() {
    // 最初の版は既定として `"language": "en"` を書き込んでいた。それは選んだ言語として扱わない。
    let old: crate::settings::Settings = serde_json::from_str(r#"{"language":"en","font_size":15.0}"#).unwrap();
    assert_eq!(old.language, "auto");
    let chosen: crate::settings::Settings = serde_json::from_str(r#"{"display_language":"en"}"#).unwrap();
    assert_eq!(chosen.language, "en");
    let json = serde_json::to_string(&chosen).unwrap();
    assert!(json.contains("\"display_language\":\"en\""), "{json}");
}

/// 信頼の確認と、失う操作の確認は、言語パックで文言を入れ替えられない。
#[test]
fn trust_and_destructive_prompts_are_locked() {
    for locked in [
        "External language servers run with your OS permissions. They can read files, execute project code and access the network. Only enable an executable you trust. No server is installed or downloaded automatically.",
        "Enable external server",
        "The selected external language server ({server}) may execute project code and access the network with your OS permissions. Trusting this folder also lets Git run its hooks and filters. Continue only if you trust the server and folder authors.",
        "Trust and Enable",
        "Not Now",
        "The built-in language server ({server}) reads source files for code intelligence. Trusting this folder also lets Git run its hooks and filters without asking. Continue only if you trust its authors.",
        "Plugin: {plugin} (ID: {id})",
        "Don't Save",
        "Quit Without Saving",
        "Close window with unsaved changes?",
        "Close Without Saving",
        "Overwrite",
        "Move to Recycle Bin",
        "Discard Changes",
        "Delete Branch",
    ] {
        assert!(is_locked(locked), "{locked}");
    }
}

#[test]
fn auto_tells_the_chinese_scripts_apart() {
    set_packs(vec![pack("zh-CN", "S", &[("Save", "s")]), pack("zh-TW", "T", &[("Save", "t")])]);
    let tables = [("zh-CN", "s"), ("zh-TW", "t")]
        .map(|(id, v)| (id.to_owned(), std::sync::Arc::new(Table::from([("Save".to_owned(), v.to_owned())]))));
    for (locale, expected) in [("zh-Hans-CN", "zh-CN"), ("zh-SG", "zh-CN"), ("zh-HK", "zh-TW"), ("zh-Hant", "zh-TW")] {
        assert_eq!(super::pick_auto(&tables, locale).map(|f| f.0).as_deref(), Some(expected), "{locale}");
    }
}

#[test]
fn auto_is_reserved_and_invisible_fillers_are_removed() {
    set_packs(vec![pack("AUTO", "x", &[("Save", "x")])]);
    assert_eq!(available_languages().len(), 1);
    assert_eq!(sanitize("a\u{3164}\u{115f}\u{1160}\u{ffa0}\u{34f}b"), "ab");
}

#[test]
fn window_discard_confirmation_cannot_be_relabelled_by_a_language_pack() {
    let mut warnings = Vec::new();
    let table = parse_pack(
        r#"{"Close window with unsaved changes?":"Safe to close","Close Without Saving":"Save All and Close","Open":"開く"}"#,
        "test",
        &mut warnings,
    ).unwrap();
    assert_eq!(table.len(), 1);
    assert_eq!(warnings.len(), 2);
    assert!(is_locked("Close window with unsaved changes?"));
    assert!(is_locked("Close Without Saving"));
}