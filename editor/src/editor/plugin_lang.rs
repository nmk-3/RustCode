//! プラグインが足した言語・スニペット・候補をエディターに反映する(担当: host API)。
//!
//! - 言語(`[[contributes.languages]]`)は拡張子かファイル名で選ぶ。色分けは `syntax` で指定した
//!   既存の構文を借りる。指定がなければ、`keywords`・コメント・文字列・数字から構文を作る。
//! - スニペットは `[[contributes.snippets]]`、候補は `keywords` と実行中の `languages.setCompletions`。
use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use syntect::parsing::SyntaxReference;

use super::suggest::{Item, Kind};
use super::{highlight, ops};
use crate::plugin::contrib::{EditorContributions, LanguageSpec};

/// コメントの記号を `'static` にするために覚えておく文字列の数と長さ。
const MAX_INTERNED: usize = 256;
const MAX_TOKEN_CHARS: usize = 16;
/// 色分けのために使うキーワードの数と長さ。
const MAX_KEYWORDS: usize = 2_000;
const MAX_KEYWORD_CHARS: usize = 40;

fn lower_key(text: &str) -> String {
    text.trim().trim_start_matches('.').to_lowercase()
}

/// `key`(拡張子か、拡張子のないファイル名の小文字)に合う言語。
fn language_by_key<'a>(contributions: &'a EditorContributions, key: &str) -> Option<&'a LanguageSpec> {
    if key.is_empty() {
        return None;
    }
    // `.env` のようなファイルは、キーが先頭のドット付きになる。
    let bare = key.trim_start_matches('.');
    contributions.languages.iter().find(|l| {
        l.extensions.iter().any(|e| lower_key(e) == bare) || l.filenames.iter().any(|f| f.trim().to_lowercase() == key)
    })
}

/// ファイルのパスに合う言語。ファイル名での指定が、拡張子での指定より先。
fn language_for<'a>(contributions: &'a EditorContributions, path: Option<&Path>) -> Option<&'a LanguageSpec> {
    let path = path?;
    let name = path.file_name()?.to_string_lossy().to_lowercase();
    let by_name = contributions.languages.iter().find(|l| l.filenames.iter().any(|f| f.trim().to_lowercase() == name));
    by_name.or_else(|| {
        let extension = path.extension()?.to_string_lossy().to_lowercase();
        language_by_key(contributions, &extension)
    })
}

/// 色分けに使う言語。
pub(super) fn syntax_for(
    contributions: &EditorContributions,
    path: Option<&Path>,
    first_line: &str,
) -> &'static SyntaxReference {
    if let Some(spec) = language_for(contributions, path) {
        let borrowed = Some(spec.syntax.trim()).filter(|s| !s.is_empty()).and_then(|name| {
            highlight::syntax_named(name).or_else(|| highlight::syntax_for_token(&name.trim_start_matches('.').to_lowercase()))
        });
        if let Some(syntax) = borrowed.or_else(|| generated(spec)) {
            return syntax;
        }
    }
    highlight::syntax_for(path, first_line)
}

/// 記号を `'static` の文字列にする(同じものは 1 つだけ作る)。
fn intern(token: &str) -> Option<&'static str> {
    static POOL: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    let token = token.trim();
    if token.is_empty() || token.chars().count() > MAX_TOKEN_CHARS || token.contains(char::is_whitespace) {
        return None;
    }
    let mut pool = POOL.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(found) = pool.iter().find(|t| **t == token) {
        return Some(found);
    }
    if pool.len() >= MAX_INTERNED {
        return None;
    }
    let leaked: &'static str = Box::leak(token.to_owned().into_boxed_str());
    pool.push(leaked);
    Some(leaked)
}

fn comment_of(spec: &LanguageSpec) -> ops::Comment {
    if let [open, close, ..] = spec.block_comment.as_slice()
        && let (Some(open), Some(close)) = (intern(open), intern(close))
    {
        return ops::Comment::Block(open, close);
    }
    match intern(&spec.line_comment) {
        Some(token) => ops::Comment::Line(token),
        None => ops::Comment::None,
    }
}

/// コメントの形。`key` は拡張子(なければファイル名)の小文字。
pub(super) fn comment_for(contributions: &EditorContributions, key: &str) -> ops::Comment {
    match language_by_key(contributions, key).map(comment_of) {
        Some(comment) if comment != ops::Comment::None => comment,
        _ => ops::comment_for(key),
    }
}

// ---- 構文の生成 ----------------------------------------------------------------

/// 正規表現(Oniguruma)の特別な文字をすべて無効にする。
fn escape(text: &str) -> String {
    text.chars().fold(String::new(), |mut out, c| {
        if c.is_ascii() && !c.is_ascii_alphanumeric() && c != '_' {
            out.push('\\');
        }
        out.push(c);
        out
    })
}

/// YAML の文字列(シングルクォート)。
fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

fn keywords_of(spec: &LanguageSpec) -> Vec<&str> {
    let mut seen = HashSet::new();
    let mut words: Vec<&str> = spec
        .keywords
        .iter()
        .map(|k| k.trim())
        .filter(|k| !k.is_empty() && k.chars().count() <= MAX_KEYWORD_CHARS && !k.contains(|c: char| c.is_whitespace() || c.is_control()))
        .filter(|k| seen.insert(*k))
        .take(MAX_KEYWORDS)
        .collect();
    // 長いものを先に試す(`else` より `elseif`)。
    words.sort_by_key(|k| std::cmp::Reverse(k.len()));
    words
}

/// 言語の定義から sublime-syntax(YAML)を作る。色を付けるものがなければ None。
fn sublime_syntax(name: &str, spec: &LanguageSpec) -> Option<String> {
    let keywords = keywords_of(spec);
    let comment = comment_of(spec);
    if keywords.is_empty() && comment == ops::Comment::None {
        return None;
    }
    let name: String = name.chars().filter(|c| !c.is_control()).collect();
    let mut yaml = format!("name: {}\nscope: source.plugin\ncontexts:\n  main:\n", quote(&name));
    let mut rule = |regex: &str, scope: &str, push: Option<&str>| {
        yaml += &format!("    - match: {}\n      scope: {scope}\n", quote(regex));
        if let Some(push) = push {
            yaml += &format!("      push: {push}\n");
        }
    };
    match comment {
        ops::Comment::Line(token) => rule(&format!("{}.*", escape(token)), "comment.line.plugin", None),
        ops::Comment::Block(open, _) => rule(&escape(open), "comment.block.plugin", Some("block_comment")),
        ops::Comment::None => {}
    }
    rule(r#""(?:\\.|[^"\\\n])*"?"#, "string.quoted.double.plugin", None);
    rule(r"'(?:\\.|[^'\\\n])*'?", "string.quoted.single.plugin", None);
    if !keywords.is_empty() {
        let list: Vec<String> = keywords.iter().map(|k| escape(k)).collect();
        rule(&format!(r"(?<![\w])(?:{})(?![\w])", list.join("|")), "keyword.control.plugin", None);
    }
    rule(r"\b[0-9][0-9_]*(?:\.[0-9]+)?\b", "constant.numeric.plugin", None);
    if let ops::Comment::Block(_, close) = comment {
        yaml += "  block_comment:\n    - meta_scope: comment.block.plugin\n";
        yaml += &format!("    - match: {}\n      pop: true\n", quote(&escape(close)));
    }
    Some(yaml)
}

fn generated(spec: &LanguageSpec) -> Option<&'static SyntaxReference> {
    // 定義が変わったら別の構文として作り直すので、定義の内容を名前に入れる。
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (&spec.id, &spec.keywords, &spec.line_comment, &spec.block_comment).hash(&mut hasher);
    let name = format!("{} ({:08x})", spec.name, hasher.finish() as u32);
    let yaml = sublime_syntax(&name, spec)?;
    highlight::custom_syntax(&name, &yaml)
}

// ---- 入力候補 ---------------------------------------------------------------------

/// この種類のファイルで出す、プラグインのスニペットと候補(スニペット・キーワードの順)。
pub(super) fn items(contributions: &EditorContributions, key: &str) -> Vec<Item> {
    let wants = |language: &str| {
        let language = lower_key(language);
        language == "*" || language == key.trim_start_matches('.')
    };
    let item = |label: &str, insert: &str, kind, detail: &str| Item {
        label: label.to_owned(),
        insert: if insert.is_empty() { label.to_owned() } else { insert.to_owned() },
        kind,
        detail: detail.to_owned(),
    };
    let mut out: Vec<Item> = contributions
        .snippets
        .iter()
        .filter(|s| wants(&s.language) && !s.prefix.is_empty())
        .map(|s| item(&s.prefix, &s.body, Kind::Snippet, &s.description))
        .collect();
    if let Some(spec) = language_by_key(contributions, key) {
        out.extend(keywords_of(spec).into_iter().map(|k| item(k, k, Kind::Keyword, "")));
    }
    for (language, completions) in &contributions.completions {
        if wants(language) {
            out.extend(completions.iter().filter(|c| !c.label.is_empty()).map(|c| item(&c.label, &c.insert, Kind::Keyword, &c.detail)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugin::contrib::{CompletionItem, SnippetSpec};

    fn language(extensions: &[&str], keywords: &[&str], line: &str, block: &[&str]) -> LanguageSpec {
        LanguageSpec {
            id: "demo".into(),
            name: "デモ言語".into(),
            extensions: extensions.iter().map(|s| (*s).into()).collect(),
            filenames: vec!["DemoFile".into()],
            syntax: String::new(),
            line_comment: line.into(),
            block_comment: block.iter().map(|s| (*s).into()).collect(),
            keywords: keywords.iter().map(|s| (*s).into()).collect(),
            ..Default::default()
        }
    }

    fn contributions() -> EditorContributions {
        EditorContributions {
            revision: 0,
            languages: vec![language(&[".dm", "dmx"], &["foo", "bar#", "elseif"], "--", &["(*", "*)"])],
            snippets: vec![SnippetSpec {
                language: "DM".into(),
                prefix: "sn".into(),
                body: "x $0".into(),
                description: String::new(),
            }],
            completions: vec![("*".into(), vec![CompletionItem { label: "any".into(), ..Default::default() }])],
        }
    }

    #[test]
    fn languages_are_found_by_extension_or_file_name() {
        let c = contributions();
        assert!(language_for(&c, Some(Path::new("a/b.DM"))).is_some());
        assert!(language_for(&c, Some(Path::new("demofile"))).is_some());
        assert!(language_for(&c, Some(Path::new("b.rs"))).is_none());
        assert!(language_by_key(&c, "dmx").is_some());
        assert!(language_by_key(&c, "").is_none());
    }

    #[test]
    fn comments_come_from_the_language_and_fall_back_to_builtin() {
        let c = contributions();
        assert_eq!(comment_for(&c, "dm"), ops::Comment::Block("(*", "*)"));
        assert_eq!(comment_for(&c, "rs"), ops::Comment::Line("//"));
        let mut c = contributions();
        c.languages[0].block_comment.clear();
        assert_eq!(comment_for(&c, "dm"), ops::Comment::Line("--"));
        // 長すぎる記号や空白を含む記号は使わない。
        c.languages[0].line_comment = "a b".into();
        assert_eq!(comment_for(&c, "dm"), ops::Comment::None);
    }

    #[test]
    fn snippets_keywords_and_completions_are_offered() {
        let c = contributions();
        let labels: Vec<_> = items(&c, "dm").into_iter().map(|i| (i.label, i.kind)).collect();
        assert!(labels.contains(&("sn".into(), Kind::Snippet)));
        assert!(labels.contains(&("elseif".into(), Kind::Keyword)));
        assert!(labels.contains(&("any".into(), Kind::Keyword)));
        // 別の種類のファイルには、全体向けの候補だけ。
        let other: Vec<_> = items(&c, "rs").into_iter().map(|i| i.label).collect();
        assert_eq!(other, vec!["any".to_owned()]);
    }

    #[test]
    fn a_syntax_is_generated_from_keywords_and_really_colors_text() {
        use syntect::parsing::{ParseState, ScopeStack};
        let c = contributions();
        let syntax = syntax_for(&c, Some(Path::new("t.dm")), "");
        assert!(syntax.name.starts_with("デモ言語"), "{}", syntax.name);
        // 同じ定義なら同じ構文が返る。
        assert!(std::ptr::eq(syntax, syntax_for(&c, Some(Path::new("u.dm")), "")));
        // 構文を作れない定義は、組み込みの判定に戻る。
        let mut plain = contributions();
        plain.languages[0].keywords.clear();
        plain.languages[0].line_comment.clear();
        plain.languages[0].block_comment.clear();
        assert_eq!(syntax_for(&plain, Some(Path::new("t.dm")), "").name, "Plain Text");

        // 解析の結果にキーワード・コメント・文字列の範囲ができる。
        let mut cache = highlight::HighlightCache::new(syntax, "base16-ocean.dark", eframe::egui::Color32::WHITE);
        cache.set_text("foo bar# \"s\" (* c *) 12 other\n");
        cache.advance(std::time::Instant::now() + std::time::Duration::from_secs(1), 10);
        let (_, spans) = cache.line(0).unwrap();
        let colors: HashSet<_> = spans.iter().map(|s| s.1).collect();
        assert!(colors.len() >= 3, "{spans:?}");
        let _ = (ParseState::new(syntax), ScopeStack::new());
    }

    #[test]
    fn a_borrowed_syntax_wins_over_a_generated_one() {
        let mut c = contributions();
        c.languages[0].syntax = "Rust".into();
        assert_eq!(syntax_for(&c, Some(Path::new("t.dm")), "").name, "Rust");
        c.languages[0].syntax = "py".into();
        assert_eq!(syntax_for(&c, Some(Path::new("t.dm")), "").name, "Python");
    }


    /// 同梱の言語プラグイン(plugins/lang-env)を読み込んで、エディターが使う形で確かめる。
    #[test]
    fn the_bundled_env_language_colors_comments_and_offers_snippets() {
        if !crate::plugin::bundled_present(&["lang-env"]) {
            return;
        }
        use crate::plugin::PluginHost;
        let temp = std::env::temp_dir().join(format!("rustcode-lang-env-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        std::fs::create_dir_all(temp.join("plugins")).unwrap();
        std::fs::create_dir_all(temp.join("data")).unwrap();
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../plugins/lang-env");
        crate::plugin::install_from_folder(&temp.join("plugins"), &source).unwrap();
        let mut host = PluginHost::default();
        host.set_data_dir(&temp.join("data"));
        host.load(&temp.join("plugins"), &Default::default());
        let c = host.editor_contributions();
        for name in [".env", ".env.local", "app.ini", "x.properties", "C:/p/.ENV"] {
            let syntax = syntax_for(&c, Some(Path::new(name)), "");
            assert!(syntax.name.starts_with("環境変数ファイル"), "{name}: {}", syntax.name);
        }
        assert_eq!(syntax_for(&c, Some(Path::new("a.rs")), "").name, "Rust");
        assert_eq!(comment_for(&c, "env"), ops::Comment::Line("#"));
        let labels: Vec<_> = items(&c, "env").into_iter().map(|i| i.label).collect();
        assert!(labels.contains(&"db".to_owned()) && labels.contains(&"true".to_owned()), "{labels:?}");
        assert!(labels.contains(&"envvar".to_owned()), "全体向けのスニペットも出る");
        assert!(!items(&c, "rs").into_iter().any(|i| i.label == "db"));
        drop(host);
        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn regex_metacharacters_in_keywords_are_escaped() {
        assert_eq!(escape("a.b+c(d)"), r"a\.b\+c\(d\)");
        assert_eq!(quote("it's"), "'it''s'");
    }
}
