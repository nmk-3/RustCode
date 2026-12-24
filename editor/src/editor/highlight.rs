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

/// Use the editor's cached, contrast-adjusted palette for Light Modern. Other
/// diff palettes retain their original built-in-only lookup and fallback.
pub(crate) fn diff_syntax_theme(name: &str, dark: bool) -> Option<&'static Theme> {
    if name == crate::theme::READABLE_LIGHT_SYNTAX {
        return theme(name);
    }
    let themes = &builtin_themes().themes;
    let fallback = if dark { "base16-ocean.dark" } else { "InspiredGitHub" };
    themes.get(name).or_else(|| themes.get(fallback))
}

/// The shared built-in color table. Each view retains its own fallback policy.
pub(crate) fn builtin_themes() -> &'static ThemeSet {
    static SET: OnceLock<ThemeSet> = OnceLock::new();
    SET.get_or_init(ThemeSet::load_defaults)
}

/// syntect の組み込み、なければ two-face の同梱テーマ(名前で指定する)。
fn theme(name: &str) -> Option<&'static Theme> {
    // Correct the built-in Light Modern palette once, rather than recomputing
    // contrast on every span. The original named theme remains available to plugins.
    if name == crate::theme::READABLE_LIGHT_SYNTAX {
        static READABLE: OnceLock<Option<Theme>> = OnceLock::new();
        return READABLE.get_or_init(|| {
            let mut palette = theme("OneHalfLight")?.clone();
            // Also protect text on the slightly darker active editor line.
            let background = Color32::from_gray(245);
            let default = palette.settings.foreground;
            for item in &mut palette.scopes {
                if let Some(color) = &mut item.style.foreground
                    && Some(*color) != default
                {
                    let readable = crate::theme::ensure_contrast(
                        Color32::from_rgb(color.r, color.g, color.b), background, 4.5,
                    );
                    color.r = readable.r();
                    color.g = readable.g();
                    color.b = readable.b();
                }
            }
            Some(palette)
        }).as_ref();
    }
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
type Span = (u32, Color32);

#[derive(Clone, PartialEq)]
struct State {
    parse: ParseState,
    highlight: HighlightState,
}

struct Line {
    /// The byte offset in the single cached text buffer.
    start: usize,
    /// 行末の状態。未計算なら None。
    end: Option<Rc<State>>,
    /// Exact-size retained spans, without unused Vec capacity.
    spans: Box<[Span]>,
}

pub struct HighlightCache {
    syntax: &'static SyntaxReference,
    theme_name: String,
    base: Color32,
    /// One contiguous snapshot for exact line comparison and rendering.
    text: String,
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
            text: String::new(),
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
        if self.text == text {
            return;
        }
        let old_len = self.lines.len();
        let new_len = text.split_inclusive('\n').count();
        let limit = old_len.min(new_len);
        // Compare exact lines without materializing a temporary slice per line.
        let (prefix, prefix_bytes) = self.text.split_inclusive('\n')
            .zip(text.split_inclusive('\n'))
            .take_while(|(old, new)| old == new)
            .fold((0, 0), |(lines, bytes), (_, line)| (lines + 1, bytes + line.len()));
        let (suffix, suffix_bytes) = self.text.split_inclusive('\n').rev()
            .zip(text.split_inclusive('\n').rev())
            .take(limit - prefix)
            .take_while(|(old, new)| old == new)
            .fold((0, 0), |(lines, bytes), (_, line)| (lines + 1, bytes + line.len()));
        let old_suffix_start = self.text.len() - suffix_bytes;
        let new_suffix_start = text.len() - suffix_bytes;
        let shifted = if self.must_until > old_len - suffix {
            self.must_until + new_len - old_len
        } else {
            self.must_until.min(prefix)
        };
        self.must_until = shifted.max(new_len - suffix);
        self.dirty_from = self.dirty_from.min(prefix);
        if old_len == 0 {
            self.lines.reserve_exact(new_len);
        }
        self.lines.splice(
            prefix..old_len - suffix,
            text[prefix_bytes..new_suffix_start].split_inclusive('\n')
                .scan(prefix_bytes, |start, line| {
                    let entry = Line { start: *start, end: None, spans: Box::default() };
                    *start += line.len();
                    Some(entry)
                }),
        );
        // The preserved suffix is byte-for-byte identical, but its offsets can move.
        for line in &mut self.lines[new_len - suffix..] {
            line.start = new_suffix_start + (line.start - old_suffix_start);
        }
        debug_assert_eq!(self.lines.len(), new_len);
        // Only copy the replaced portion; preserve the unchanged prefix in place.
        self.text.replace_range(prefix_bytes..old_suffix_start, &text[prefix_bytes..new_suffix_start]);
        debug_assert_eq!(self.text, text);
        // Do not retain a large deleted document merely to avoid a future allocation.
        if self.text.capacity() > text.len().saturating_mul(2).max(4096) {
            self.text.shrink_to_fit();
        }
        if self.lines.capacity() > new_len.saturating_mul(2).max(64) {
            self.lines.shrink_to_fit();
        }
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
        // Reuse the temporary span builder across lines; retained spans are compact.
        let mut spans = Vec::new();
        while i < self.lines.len() {
            if done >= min_lines && Instant::now() >= deadline {
                break;
            }
            let previous = i.checked_sub(1).and_then(|p| self.lines[p].end.clone());
            let mut state = previous.as_deref().cloned().unwrap_or_else(initial);
            let line = self.line_text(i);
            spans.clear();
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
            line.spans = spans.as_slice().into();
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

    fn line_text(&self, index: usize) -> &str {
        let start = self.lines[index].start;
        let end = self.lines.get(index + 1).map_or(self.text.len(), |line| line.start);
        &self.text[start..end]
    }

    /// `index` 行目の (改行を含む本文, 色の並び)。
    pub fn line(&self, index: usize) -> Option<(&str, &[Span])> {
        self.lines.get(index).map(|line| (self.line_text(index), line.spans.as_ref()))
    }

    /// (行のバイト数, 色の並び)。色の並びが空なら未計算。
    pub fn lines(&self) -> impl Iterator<Item = (usize, &[Span])> {
        self.lines.iter().enumerate().map(|(index, line)| (self.line_text(index).len(), line.spans.as_ref()))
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
    for (text, spans) in (0..cache.lines.len()).filter_map(|index| cache.line(index)) {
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

fn push_span(spans: &mut Vec<Span>, piece: &str, color: Color32) {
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

    fn colors(cache: &HighlightCache) -> Vec<Vec<Span>> {
        cache.lines().map(|(_, s)| s.to_vec()).collect()
    }

    #[test]
    fn compact_highlight_storage_is_smaller_and_releases_deleted_lines() {
        use std::mem::size_of;
        let text = "// comment\n".repeat(20_000);
        let mut c = cache();
        c.set_text(&text);
        finish(&mut c);
        let span_bytes = c.lines.iter().map(|line| line.spans.len() * size_of::<Span>()).sum::<usize>();
        // Lower bound for the old String + Rc<State> + Vec<Span> per-line storage:
        // excludes allocator overhead, Vec spare capacity and shared parser states.
        let old_min = c.lines.len() * size_of::<(String, Option<Rc<State>>, Vec<Span>)>() + text.len() + span_bytes;
        let current = c.lines.capacity() * size_of::<Line>() + c.text.capacity() + span_bytes;
        eprintln!("highlight payload: old lower bound {old_min} bytes, compact {current} bytes, {} lines", c.lines.len());
        assert!(current < old_min);
        assert_eq!(c.line(0).unwrap().0, "// comment\n");
        let generation = c.generation;
        c.set_text(&text);
        assert_eq!(c.generation, generation);
        c.set_text("日本語\n");
        finish(&mut c);
        assert_eq!(c.line(0).unwrap().0, "日本語\n");
        assert!(c.lines.capacity() <= 64 && c.text.capacity() <= 4096);
        let mut fresh = cache();
        fresh.set_text("日本語\n");
        finish(&mut fresh);
        assert_eq!(colors(&c), colors(&fresh));
    }

    #[test]
    fn contiguous_highlight_offsets_follow_unicode_and_trailing_newline_edits() {
        let mut c = cache();
        for text in [
            "", "\n", "\n\n", "日本\n\n末尾", "日本\n追加\n\n末尾",
            "先頭\n日本\n追加\n\n末尾", "先頭\n日本\n末尾", "先頭\n日本\n末尾\n",
            "日本\n末尾\n", "日本\n末尾", "", "fn main() {}\n",
        ] {
            c.set_text(text);
            c.advance(Instant::now(), 1);
            for (index, line) in text.split_inclusive('\n').enumerate() {
                assert_eq!(c.line(index).unwrap().0, line);
            }
            assert_eq!(c.lines().map(|(len, _)| len).sum::<usize>(), text.len());
            assert!(c.line(text.split_inclusive('\n').count()).is_none());
            finish(&mut c);
            let mut fresh = cache();
            fresh.set_text(text);
            finish(&mut fresh);
            assert_eq!(colors(&c), colors(&fresh), "{text:?}");
        }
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
    fn light_modern_code_colors_are_readable_without_altering_plugin_themes() {
        let builtin = crate::theme::Theme::builtin().into_iter().find(|t| t.name == "Light Modern").unwrap();
        let mut custom = builtin.clone();
        custom.name = "My light theme".to_owned();
        assert_eq!(custom.syntax_key(), "OneHalfLight");
        assert_ne!(builtin.syntax_key(), custom.syntax_key());
        assert!(std::ptr::eq(theme(builtin.syntax_key()).unwrap(), theme(builtin.syntax_key()).unwrap()));
        let syntax = syntax_for(Some(Path::new("contrast.rs")), "");
        let mut old = HighlightCache::new(syntax, custom.syntax_key(), builtin.text);
        let mut corrected = HighlightCache::new(syntax, builtin.syntax_key(), builtin.text);
        let text = "fn main() { let message = \"日本語\"; }\n// readable comment\n";
        old.set_text(text);
        corrected.set_text(text);
        finish(&mut old);
        finish(&mut corrected);
        assert!(corrected.matches(syntax, builtin.syntax_key(), builtin.text));
        assert!(!corrected.matches(syntax, custom.syntax_key(), builtin.text));
        assert!(old.lines().flat_map(|(_, spans)| spans).any(|&(_, color)| {
            crate::theme::contrast(color, builtin.editor_bg) < 4.5
        }));
        let backgrounds = [builtin.editor_bg, builtin.line_highlight, builtin.layer(crate::theme::Layer::Raised)];
        for (_, spans) in corrected.lines() {
            assert!(!spans.is_empty());
            for &(_, color) in spans {
                for background in backgrounds {
                    assert!(crate::theme::contrast(color, background) >= 4.5, "{color:?} on {background:?}");
                }
            }
        }
        // The same internal key is used by Markdown code blocks.
        let job = code_job("rust", text, builtin.syntax_key(), builtin.text, FontId::monospace(14.0));
        assert_eq!(job.text, text);
        assert!(job.sections.iter().all(|s| crate::theme::contrast(s.format.color, builtin.editor_bg) >= 4.5));
    }

    #[test]
    fn bundled_themes_can_be_named() {
        for name in ["base16-ocean.dark", "InspiredGitHub", "Dracula", "Nord", "Monokai Extended", "OneHalfDark"] {
            assert!(theme(name).is_some_and(|t| t.name.is_some()), "{name}");
        }
        assert!(!std::ptr::eq(theme("Dracula").unwrap(), theme("base16-ocean.dark").unwrap()));
    }
}
