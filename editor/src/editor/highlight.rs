//! シンタックスハイライト(担当: editor エージェント)。
//!
//! 行ごとに「行末のパーサー状態」と色の並びを持ち、編集された行から状態が
//! 収束するところまでだけを再計算する。1 回の呼び出しは時間で打ち切れる。
use std::path::Path;
use std::rc::Rc;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use eframe::egui::epaint::text::{LayoutJob, TextFormat};
use eframe::egui::{Color32, FontId};
use syntect::highlighting::{HighlightIterator, HighlightState, Highlighter, Theme, ThemeSet};
use syntect::parsing::{ParseState, ScopeStack, SyntaxDefinition, SyntaxReference, SyntaxSet, SyntaxSetBuilder};
use two_face::theme::EmbeddedLazyThemeSet;

/// これより大きいテキストはハイライトしない。
pub const MAX_HIGHLIGHT_BYTES: usize = 1024 * 1024;
/// これより長い行は素のテキストとして扱う(圧縮された JS などで固まらないように)。
const MAX_LINE_BYTES: usize = 4000;

/// TOML や TypeScript なども含む構文の一式(bat が同梱しているもの)。
pub(crate) fn syntax_set() -> &'static SyntaxSet {
    static SET: OnceLock<SyntaxSet> = OnceLock::new();
    SET.get_or_init(two_face::syntax::extra_newlines)
}

/// The shared built-in color table. Each view retains its own fallback policy.
pub(crate) fn builtin_themes() -> &'static ThemeSet {
    static SET: OnceLock<ThemeSet> = OnceLock::new();
    SET.get_or_init(ThemeSet::load_defaults)
}

/// syntect の組み込み、なければ two-face の同梱テーマ(名前で指定する)。
fn theme(name: &str) -> Option<&'static Theme> {
    static EXTRA: OnceLock<EmbeddedLazyThemeSet> = OnceLock::new();
    let set = builtin_themes();
    set.themes.get(name).or_else(|| {
        let extra = EmbeddedLazyThemeSet::theme_names().iter().find(|n| n.as_name() == name);
        match extra {
            Some(&found) => Some(EXTRA.get_or_init(two_face::theme::extra).get(found)),
            None => set.themes.get("base16-ocean.dark"),
        }
    })
}

/// プラグインが定義した言語の構文(実行中に作る)。(名前, 構文の集合)。
/// 作った構文は破棄しない(数に上限がある)ので、`'static` で扱える。
fn custom_sets() -> &'static Mutex<Vec<(String, &'static SyntaxSet)>> {
    static SETS: OnceLock<Mutex<Vec<(String, &'static SyntaxSet)>>> = OnceLock::new();
    SETS.get_or_init(Mutex::default)
}

/// 作れる構文の数の上限。
const MAX_CUSTOM_SYNTAXES: usize = 64;

/// sublime-syntax の YAML から構文を作る。`name` が同じなら、前に作ったものを返す。
pub fn custom_syntax(name: &str, yaml: &str) -> Option<&'static SyntaxReference> {
    let mut sets = custom_sets().lock().unwrap_or_else(PoisonError::into_inner);
    let found = sets.iter().find(|(n, _)| n == name).map(|(_, set)| *set);
    let set = match found {
        Some(set) => set,
        None => {
            if sets.len() >= MAX_CUSTOM_SYNTAXES {
                return None;
            }
            let definition = SyntaxDefinition::load_from_str(yaml, true, Some(name)).ok()?;
            let mut builder = SyntaxSetBuilder::new();
            builder.add(definition);
            let set: &'static SyntaxSet = Box::leak(Box::new(builder.build()));
            sets.push((name.to_owned(), set));
            set
        }
    };
    set.syntaxes().first()
}

/// `syntax` を解析するのに使う構文の集合。
fn set_of(syntax: &SyntaxReference) -> &'static SyntaxSet {
    let sets = custom_sets().lock().unwrap_or_else(PoisonError::into_inner);
    sets.iter()
        .map(|(_, set)| *set)
        .find(|set| set.syntaxes().iter().any(|s| std::ptr::eq(s, syntax)))
        .unwrap_or_else(syntax_set)
}

/// 同梱の構文にない拡張子やファイル名を、近い構文に割り当てる(キー, 代わりの拡張子)。
pub(crate) const SUBSTITUTES: &[(&str, &str)] = &[
    ("mts", "ts"),
    ("cts", "ts"),
    ("mjs", "js"),
    ("cjs", "js"),
    ("rhai", "rs"),
    ("cargo.lock", "toml"),
    ("jsonc", "json"),
    ("json5", "json"),
    ("vcxproj", "xml"),
    ("props", "xml"),
    ("targets", "xml"),
    ("xaml", "xml"),
    ("plist", "xml"),
    ("csproj", "xml"),
    ("psm1", "ps1"),
    ("psd1", "ps1"),
    ("conf", "ini"),
    ("cfg", "ini"),
];

fn substitute(key: &str) -> Option<&'static str> {
    SUBSTITUTES.iter().find(|(k, _)| *k == key).map(|&(_, v)| v)
}

/// ファイル名(なければ 1 行目の shebang など)から構文を選ぶ。
pub fn syntax_for(path: Option<&Path>, first_line: &str) -> &'static SyntaxReference {
    let set = syntax_set();
    let lower = |s: &std::ffi::OsStr| s.to_string_lossy().to_lowercase();
    let name = path.and_then(Path::file_name);
    let extension = path.and_then(Path::extension).map(lower);
    let by = |key: &str| set.find_syntax_by_extension(key);
    let found = name
        // "Makefile" のようにファイル名そのもので登録されている構文。
        .and_then(|n| by(&n.to_string_lossy()))
        .or_else(|| name.and_then(|n| substitute(&lower(n))).and_then(by))
        .or_else(|| extension.as_deref().and_then(by))
        .or_else(|| extension.as_deref().and_then(substitute).and_then(by))
        .or_else(|| set.find_syntax_by_first_line(first_line));
    found.unwrap_or_else(|| set.find_syntax_plain_text())
}

/// 言語名(Markdown のコードブロックの指定など)から構文を選ぶ。
/// 名前で構文を選ぶ。
pub fn syntax_named(name: &str) -> Option<&'static SyntaxReference> {
    syntax_set().find_syntax_by_name(name)
}

/// 選べる言語の名前(名前順)。
pub fn language_names() -> Vec<&'static str> {
    let mut names: Vec<&str> = syntax_set().syntaxes().iter().filter(|s| !s.hidden).map(|s| s.name.as_str()).collect();
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup();
    names
}

/// "rust"・"json"・"diff"・拡張子("rs")などから、選べる言語の名前にする。
pub fn language_of_token(token: &str) -> Option<String> {
    syntax_for_token(token.trim().trim_start_matches('.')).map(|s| s.name.clone())
}

pub fn syntax_for_token(token: &str) -> Option<&'static SyntaxReference> {
    let set = syntax_set();
    set.find_syntax_by_token(token).or_else(|| substitute(token).and_then(|e| set.find_syntax_by_extension(e)))
}

/// 行内の色の並び: (バイト数, 色)。
pub type Spans = Vec<(u32, Color32)>;

#[derive(Clone, PartialEq)]
struct State {
    parse: ParseState,
    highlight: HighlightState,
}

struct Line {
    /// 改行を含む。
    text: String,
    /// 行末の状態。未計算なら None。
    end: Option<Rc<State>>,
    spans: Spans,
}

pub struct HighlightCache {
    syntax: &'static SyntaxReference,
    theme_name: String,
    base: Color32,
    lines: Vec<Line>,
    /// これより前の行は正しい。
    dirty_from: usize,
    /// この行より前では、状態の一致を理由に計算を打ち切れない。
    must_until: usize,
    /// 色が変わるたびに増える。
    pub generation: u64,
}

impl HighlightCache {
    pub fn new(syntax: &'static SyntaxReference, theme_name: &str, base: Color32) -> Self {
        Self {
            syntax,
            theme_name: theme_name.to_owned(),
            base,
            lines: Vec::new(),
            dirty_from: 0,
            must_until: 0,
            generation: 0,
        }
    }

    pub fn matches(&self, syntax: &SyntaxReference, theme_name: &str, base: Color32) -> bool {
        self.syntax.name == syntax.name && self.theme_name == theme_name && self.base == base
    }

    /// テキストを差し替える。変わっていない行の結果は残す。
    pub fn set_text(&mut self, text: &str) {
        let new: Vec<&str> = text.split_inclusive('\n').collect();
        let (old_len, new_len) = (self.lines.len(), new.len());
        let limit = old_len.min(new_len);
        let mut prefix = 0;
        while prefix < limit && self.lines[prefix].text == new[prefix] {
            prefix += 1;
        }
        if prefix == old_len && prefix == new_len {
            return;
        }
        let mut suffix = 0;
        while suffix < limit - prefix && self.lines[old_len - 1 - suffix].text == new[new_len - 1 - suffix] {
            suffix += 1;
        }
        let shifted = if self.must_until > old_len - suffix {
            self.must_until + new_len - old_len
        } else {
            self.must_until.min(prefix)
        };
        self.must_until = shifted.max(new_len - suffix);
        self.dirty_from = self.dirty_from.min(prefix);
        self.lines.splice(
            prefix..old_len - suffix,
            new[prefix..new_len - suffix]
                .iter()
                .map(|&text| Line { text: text.to_owned(), end: None, spans: Spans::new() }),
        );
        self.generation += 1;
    }

    pub fn is_complete(&self) -> bool {
        self.dirty_from >= self.lines.len()
    }

    /// `deadline` まで(ただし最低 `min_lines` 行は)再計算を進める。
    pub fn advance(&mut self, deadline: Instant, min_lines: usize) {
        if self.is_complete() {
            return;
        }
        let Some(theme) = theme(&self.theme_name) else {
            self.dirty_from = self.lines.len();
            return;
        };
        let highlighter = Highlighter::new(theme);
        let set = set_of(self.syntax);
        let default_foreground = theme.settings.foreground;
        let initial = || State {
            parse: ParseState::new(self.syntax),
            highlight: HighlightState::new(&highlighter, ScopeStack::new()),
        };
        let mut i = self.dirty_from;
        let mut done = 0;
        while i < self.lines.len() {
            if done >= min_lines && Instant::now() >= deadline {
                break;
            }
            let previous = i.checked_sub(1).and_then(|p| self.lines[p].end.clone());
            let mut state = previous.as_deref().cloned().unwrap_or_else(initial);
            let line = &self.lines[i].text;
            let mut spans = Spans::new();
            if line.len() <= MAX_LINE_BYTES
                && let Ok(ops) = state.parse.parse_line(line, set)
            {
                for (style, piece) in HighlightIterator::new(&mut state.highlight, &ops, line, &highlighter) {
                    let c = style.foreground;
                    // テーマ既定の前景色はエディターの文字色に置き換える。
                    let color = if default_foreground == Some(c) {
                        self.base
                    } else {
                        Color32::from_rgb(c.r, c.g, c.b)
                    };
                    push_span(&mut spans, piece, color);
                }
            }
            // 状態が同じなら共有してメモリを節約する。
            let end = match previous {
                Some(p) if *p == state => p,
                _ => Rc::new(state),
            };
            let line = &mut self.lines[i];
            let converged = i + 1 >= self.must_until && line.end.as_ref() == Some(&end);
            line.end = Some(end);
            line.spans = spans;
            i += 1;
            done += 1;
            if converged {
                // 以降の計算済みの行はそのまま使える。
                while i < self.lines.len() && self.lines[i].end.is_some() {
                    i += 1;
                }
            }
        }
        self.dirty_from = i;
        if i < self.lines.len() {
            self.must_until = self.must_until.max(i + 1);
        }
        if done > 0 {
            self.generation += 1;
        }
    }

    /// `index` 行目の (改行を含む本文, 色の並び)。
    pub fn line(&self, index: usize) -> Option<(&str, &Spans)> {
        self.lines.get(index).map(|l| (l.text.as_str(), &l.spans))
    }

    /// (行のバイト数, 色の並び)。色の並びが空なら未計算。
    pub fn lines(&self) -> impl Iterator<Item = (usize, &Spans)> {
        self.lines.iter().map(|l| (l.text.len(), &l.spans))
    }
}

/// 色を付けた `code` の描画内容(Markdown のコードブロックなど、編集しない短い本文用)。
pub fn code_job(token: &str, code: &str, theme_name: &str, base: Color32, font: FontId) -> LayoutJob {
    let syntax = syntax_for_token(token).unwrap_or_else(|| syntax_set().find_syntax_plain_text());
    let format = |color| TextFormat { font_id: font.clone(), color, ..Default::default() };
    let mut job = LayoutJob::default();
    if code.len() > MAX_HIGHLIGHT_BYTES / 8 || syntax.name == "Plain Text" {
        job.append(code, 0.0, format(base));
        return job;
    }
    let mut cache = HighlightCache::new(syntax, theme_name, base);
    cache.set_text(code);
    cache.advance(Instant::now() + Duration::from_millis(30), 200);
    for (text, spans) in cache.lines.iter().map(|l| (&l.text, &l.spans)) {
        let mut at = 0;
        for &(len, color) in spans {
            let end = at + len as usize;
            job.append(text.get(at..end).unwrap_or(""), 0.0, format(color));
            at = end;
        }
        // 時間内に色を付けられなかった行。
        job.append(text.get(at..).unwrap_or(""), 0.0, format(base));
    }
    job
}

fn push_span(spans: &mut Spans, piece: &str, color: Color32) {
    let len = piece.len() as u32;
    match spans.last_mut() {
        // 空白は色が見えないので直前にまとめ、区間の数を減らす。
        Some(last) if last.1 == color || piece.trim().is_empty() => last.0 += len,
        _ => spans.push((len, color)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const THEME: &str = "base16-ocean.dark";

    fn cache() -> HighlightCache {
        let syntax = syntax_for(Some(Path::new("a.rs")), "");
        HighlightCache::new(syntax, THEME, Color32::WHITE)
    }

    fn finish(cache: &mut HighlightCache) {
        cache.advance(Instant::now() + Duration::from_secs(30), usize::MAX);
    }

    fn colors(cache: &HighlightCache) -> Vec<Spans> {
        cache.lines().map(|(_, s)| s.clone()).collect()
    }

    #[test]
    fn incremental_matches_full_highlight() {
        let versions = [
            "fn a() {}\nlet x = 1;\nlet y = \"日本語\";\n// end\nfn b() {}\n",
            // ブロックコメントを開くと後続の行の色が変わる。
            "fn a() {}\n/* let x = 1;\nlet y = \"日本語\";\n// end\nfn b() {}\n",
            "fn a() {}\n/* let x = 1; */\nlet y = \"日本語\";\n// end\nfn b() {}\n",
            "fn a() {}\nlet y = \"日本語\";\n// end\nfn b() {}\n",
            "\nfn a() {}\nlet y = \"\n\n// end\nfn b() {}",
            "",
            "struct S;\n",
        ];
        let mut incremental = cache();
        for text in versions {
            incremental.set_text(text);
            finish(&mut incremental);
            let mut full = cache();
            full.set_text(text);
            finish(&mut full);
            assert_eq!(colors(&incremental), colors(&full), "{text:?}");
        }
    }

    #[test]
    fn interrupted_highlight_still_converges() {
        let mut text: String = (0..40).map(|i| format!("let v{i} = \"s\"; // c\n")).collect();
        let mut incremental = cache();
        incremental.set_text(&text);
        incremental.advance(Instant::now(), 10);
        assert!(!incremental.is_complete());
        for (at, insert) in [("let v3 ", "/* "), ("let v30", "*/ "), ("let v1 ", "\n\n")] {
            text = text.replace(at, &format!("{insert}{at}"));
            incremental.set_text(&text);
            incremental.advance(Instant::now(), 7);
        }
        while !incremental.is_complete() {
            incremental.advance(Instant::now(), 5);
        }
        let mut full = cache();
        full.set_text(&text);
        finish(&mut full);
        assert_eq!(colors(&incremental), colors(&full));
    }

    #[test]
    fn spans_cover_every_line() {
        let mut c = cache();
        c.set_text("fn main() {\n    println!(\"こんにちは\");\n}\n");
        finish(&mut c);
        for (len, spans) in c.lines() {
            assert_eq!(spans.iter().map(|s| s.0 as usize).sum::<usize>(), len);
        }
    }

    #[test]
    fn chooses_syntax_by_extension() {
        let name = |p: &str| syntax_for(Some(Path::new(p)), "").name.as_str();
        assert_eq!(name("a.rs"), "Rust");
        assert_eq!(name("a.ts"), "TypeScript");
        assert_eq!(name("a.tsx"), "TypeScriptReact");
        assert!(name("a.mjs").starts_with("JavaScript"));
        assert_eq!(name("a.rhai"), "Rust");
        assert_eq!(name("Cargo.toml"), "TOML");
        assert_eq!(name("Cargo.lock"), "TOML");
        assert_eq!(name("Dockerfile"), "Dockerfile");
        assert_eq!(name("a.md"), "Markdown");
        assert_eq!(name("a.py"), "Python");
        assert_eq!(name("a.unknown-ext"), "Plain Text");
        assert_eq!(syntax_for(None, "").name, "Plain Text");
        assert_eq!(syntax_for_token("rust").map(|s| s.name.as_str()), Some("Rust"));
    }

    #[test]
    fn bundled_themes_can_be_named() {
        for name in ["base16-ocean.dark", "InspiredGitHub", "Dracula", "Nord", "Monokai Extended", "OneHalfDark"] {
            assert!(theme(name).is_some_and(|t| t.name.is_some()), "{name}");
        }
        assert!(!std::ptr::eq(theme("Dracula").unwrap(), theme("base16-ocean.dark").unwrap()));
    }
}
