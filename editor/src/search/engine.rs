//! ファイル内容の検索(UI に依存しない部分)。別スレッドで実行する。
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::document::{decode, read_regular};
use crate::i18n::t;

/// 表示する一致の上限。
pub const MAX_MATCHES: usize = 2000;
/// プレビューに含める一致より前の文字数と、全体の最大文字数。
const PREVIEW_BEFORE: usize = 24;
const PREVIEW_CHARS: usize = 160;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    /// 1 始まり。
    pub line: usize,
    /// 1 始まりの文字数。
    pub col: usize,
    pub preview: String,
    /// `preview` 内の一致部分(バイト範囲)。
    pub highlight: Range<usize>,
}

/// A left-trimmed preview beginning at a valid UTF-8 boundary, with space
/// for the match (or its leading part) and a trailing elision marker.
/// x_at measures character positions in the UI's unwrapped, styled galley.
pub(super) fn fit_preview_start(
    hit: &Match, width: f32, ellipsis_width: f32, x_at: impl Fn(usize) -> f32,
) -> (usize, bool) {
    let prefix = &hit.preview[..hit.highlight.start];
    let start = prefix.chars().count();
    if start == 0 { return (0, false); }
    let end = start + hit.preview[hit.highlight.clone()].chars().count();
    let match_start = x_at(start);
    let match_width = (x_at(end) - match_start).max(0.0);
    // Reserve the suffix marker when the preview continues past the match.
    // A match wider than the row gets the whole row instead of context.
    let suffix = if hit.highlight.end < hit.preview.len() { ellipsis_width } else { 0.0 };
    let budget = (width - match_width - suffix).max(0.0);
    if match_start <= budget { return (0, false); }
    for (index, (byte, _)) in prefix.char_indices().enumerate().skip(1) {
        if match_start - x_at(index) + ellipsis_width <= budget {
            return (byte, true);
        }
    }
    (hit.highlight.start, ellipsis_width <= budget)
}

#[derive(Debug)]
pub struct FileHit {
    pub path: PathBuf,
    pub matches: Vec<Match>,
}

#[derive(Debug)]
pub enum Msg {
    File(FileHit),
    Done { capped: bool },
}

pub struct Needle {
    case_sensitive: bool,
    text: String,
    folded: Vec<char>,
    /// 単語単位や正規表現の検索。Some のときはこちらで探す。
    pattern: Option<regex::Regex>,
    whole_word: bool,
    is_regex: bool,
}

/// 文字数が変わらない簡易的な小文字化(列番号がずれないようにする)。
pub(crate) fn fold(c: char) -> char {
    if c.is_ascii() { c.to_ascii_lowercase() } else { c.to_lowercase().next().unwrap_or(c) }
}

impl Needle {
    pub fn new(text: &str, case_sensitive: bool) -> Self {
        let folded: Vec<_> = text.chars().map(fold).collect();
        // The ASCII fast path must use the same fold as mixed lines (e.g. Kelvin sign -> k).
        let text = if !case_sensitive && !text.is_ascii() && folded.iter().all(char::is_ascii) {
            folded.iter().collect()
        } else {
            text.to_owned()
        };
        Self { case_sensitive, text, folded, pattern: None, whole_word: false, is_regex: false }
    }

    /// 単語単位・正規表現の指定を反映する。正規表現が不正なら理由を返す。
    pub fn with_options(text: &str, case_sensitive: bool, whole_word: bool, is_regex: bool) -> Result<Self, String> {
        let mut needle = Self::new(text, case_sensitive);
        needle.whole_word = whole_word;
        needle.is_regex = is_regex;
        if text.is_empty() || (!whole_word && !is_regex) {
            return Ok(needle);
        }
        let source = if is_regex { text.to_owned() } else { regex::escape(text) };
        let build = |source: &str| {
            regex::RegexBuilder::new(source).case_insensitive(!case_sensitive).build().map_err(|e| {
                // 説明の最後の行が、原因を 1 文で表している。
                let message = e.to_string();
                message.lines().last().map(|l| l.trim_start_matches("error: ").to_owned()).unwrap_or_else(|| t("Invalid regular expression").into_owned())
            })
        };
        let pattern = build(&source)?;
        needle.pattern = Some(pattern);
        Ok(needle)
    }

    /// 行内の一致を (開始文字位置, 文字数) で返す。重なる一致は数えない。
    fn find(&self, line: &str, limit: usize, scratch: &mut Vec<char>, found: &mut Vec<(usize, usize)>, cancel: &AtomicBool) {
        found.clear();
        let len = self.folded.len();
        if len == 0 {
            return;
        }
        if let Some(pattern) = &self.pattern {
            let (mut byte, mut chars) = (0, 0);
            // 空の一致(`a*` など)は表示できないので数えない。
            for (i, m) in pattern.find_iter(line).enumerate() {
                if found.len() == limit || (i.is_multiple_of(4096) && cancel.load(Ordering::Relaxed)) {
                    break;
                }
                if m.is_empty() || self.whole_word && !crate::editor::whole_word_at(line, m.start(), m.end()) {
                    continue;
                }
                chars += line[byte..m.start()].chars().count();
                byte = m.start();
                found.push((chars, m.as_str().chars().count()));
            }
        } else if self.case_sensitive {
            let (mut byte, mut chars) = (0, 0);
            for (at, _) in line.match_indices(&self.text).take(limit) {
                chars += line[byte..at].chars().count();
                byte = at;
                found.push((chars, len));
            }
        } else if line.is_ascii() {
            if !self.text.is_ascii() {
                return;
            }
            let (hay, needle) = (line.as_bytes(), self.text.as_bytes());
            let mut at = 0;
            while at + needle.len() <= hay.len() && found.len() < limit {
                if at.is_multiple_of(4096) && cancel.load(Ordering::Relaxed) { break; }
                if hay[at..at + needle.len()].eq_ignore_ascii_case(needle) {
                    found.push((at, len));
                    at += needle.len();
                } else {
                    at += 1;
                }
            }
        } else {
            scratch.clear();
            scratch.extend(line.chars().map(fold));
            let hay = scratch.as_slice();
            let mut at = 0;
            while at + len <= hay.len() && found.len() < limit {
                if at.is_multiple_of(4096) && cancel.load(Ordering::Relaxed) { break; }
                if hay[at..at + len] == self.folded[..] {
                    found.push((at, len));
                    at += len;
                } else {
                    at += 1;
                }
            }
        }
    }
}


/// Exactly the workspace search engine's line-local and non-overlapping match
/// semantics, with bounded expansion and a before/after preview per match.
pub(super) fn replacement_text(
    text: &str, needle: &Needle, replacement: &str, limit: usize, cancel: &AtomicBool,
) -> Result<(String, Vec<super::replace::PreviewRow>), String> {
    const MAX: usize = crate::document::MAX_FILE_BYTES as usize;
    let normalized = needle.pattern.as_ref().filter(|_| needle.is_regex)
        .map(|regex| crate::editor::normalize_replacement(replacement, regex));
    let mut out = String::with_capacity(text.len());
    let mut rows = Vec::new();
    let mut scratch = Vec::new();
    let mut hits = Vec::new();
    let mut total_hits = 0usize;
    let mut line_start = 0;
    let append = |out: &mut String, s: &str| {
        if s.len() > MAX.saturating_sub(out.len()) {
            return Err(t("Replacement would create an unsupported or oversized file.").into_owned());
        }
        out.push_str(s);
        Ok(())
    };
    for (index, line) in text.split('\n').enumerate() {
        if cancel.load(Ordering::Relaxed) { return Err(t("Cancelled").into_owned()); }
        if index != 0 { append(&mut out, "\n")?; }
        needle.find(line, limit.saturating_sub(total_hits), &mut scratch, &mut hits, cancel);
        total_hits += hits.len();
        if total_hits >= limit { return Err(t("Too many results. Refine your search.").into_owned()); }
        if cancel.load(Ordering::Relaxed) { return Err(t("Cancelled").into_owned()); }
        let mut byte = 0;
        let mut chars = 0;
        for &(start, len) in &hits {
            if rows.len() >= limit { return Err(t("Too many results. Refine your search.").into_owned()); }
            let at = byte + line[byte..].char_indices().nth(start - chars).map_or(line.len() - byte, |(i, _)| i);
            let end = at + line[at..].char_indices().nth(len).map_or(line.len() - at, |(i, _)| i);
            append(&mut out, &line[byte..at])?;
            let mut expanded = String::new();
            let value = if let (Some(pattern), Some(normalized)) = (&needle.pattern, &normalized) {
                // Bound allocation BEFORE captures.expand (one group may be
                // referenced repeatedly, even when the template is short).
                if normalized.len().saturating_mul(end - at + 1) > MAX {
                    return Err(t("Replacement would create an unsupported or oversized file.").into_owned());
                }
                let caps = pattern.captures_at(line, at).ok_or_else(|| t("File changed during preview.").into_owned())?;
                if caps.get(0).is_none_or(|m| m.start() != at || m.end() != end) {
                    return Err(t("File changed during preview.").into_owned());
                }
                caps.expand(normalized, &mut expanded);
                expanded.as_str()
            } else { replacement };
            let target_start = out.len();
            append(&mut out, value)?;
            if &line[at..end] != value {
                let (before, _) = preview(line, at, start, len, (0, 0));
                let prefix = line[..at].char_indices().rev().nth(PREVIEW_BEFORE - 1).map_or(0, |(i, _)| i);
                let mut after = if prefix > 0 { String::from("…") } else { String::new() };
                let mut rest = line[prefix..at].chars().chain(value.chars()).chain(line[end..].chars());
                for c in rest.by_ref().take(PREVIEW_CHARS) {
                    after.push(match c { '\n' => '↵', '\t' => '⇥', c if c.is_control() => ' ', c => c });
                }
                if rest.next().is_some() { after.push('…'); }
                rows.push(super::replace::PreviewRow { line: index + 1, col: start + 1,
                    old_span: line_start + at..line_start + end, new_span: target_start..out.len(),
                    before: super::replace::visible_text(&before), after: super::replace::visible_text(&after),
                    selected: true });
            }
            byte = end;
            chars = start + len;
        }
        append(&mut out, &line[byte..])?;
        line_start += line.len() + 1;
    }
    Ok((out, rows))
}

/// Compute the indentation once per matching line, never beyond its last match.
fn leading_indent(line: &str, until: usize) -> (usize, usize) {
    line.chars().take(until).take_while(|c| c.is_whitespace())
        .fold((0, 0), |(chars, bytes), c| (chars + 1, bytes + c.len_utf8()))
}

/// 一致の周辺を切り出して、(プレビュー, 一致部分のバイト範囲) を返す。
/// `start` 文字目は `start_byte` バイト目。長い行でも行頭から数え直さないように両方を受け取る。
fn preview(line: &str, start_byte: usize, start: usize, len: usize, (indent, indent_byte): (usize, usize)) -> (String, Range<usize>) {
    let indent = indent.min(start);
    let (from, from_byte) = if start - indent > PREVIEW_BEFORE {
        let back = line[..start_byte].char_indices().rev().nth(PREVIEW_BEFORE - 1);
        (start - PREVIEW_BEFORE, back.map_or(0, |(i, _)| i))
    } else {
        (indent, indent_byte.min(start_byte))
    };
    let mut text = if from > indent { String::from("…") } else { String::new() };
    let (mut hl_start, mut hl_end) = (None, None);
    let mut rest = line[from_byte..].chars();
    for (i, c) in rest.by_ref().take(PREVIEW_CHARS).enumerate() {
        if from + i == start {
            hl_start = Some(text.len());
        }
        if from + i == start + len {
            hl_end = Some(text.len());
        }
        text.push(if c.is_control() { ' ' } else { c });
    }
    let end = text.len();
    if rest.next().is_some() {
        text.push('…');
    }
    let hl_start = hl_start.unwrap_or(end);
    (text, hl_start..hl_end.unwrap_or(end).max(hl_start))
}

/// テキスト全体を行ごとに検索する。改行はエディターと同じく "\n" で区切る。
pub fn search_text(text: &str, needle: &Needle, limit: usize, cancel: &AtomicBool) -> Vec<Match> {
    let mut matches = Vec::new();
    let mut scratch = Vec::new(); // Reused within this file only.
    let mut hits = Vec::new();
    for (index, line) in text.split('\n').enumerate() {
        if matches.len() >= limit || (index % 512 == 0 && cancel.load(Ordering::Relaxed)) {
            break;
        }
        let line = line.strip_suffix('\r').unwrap_or(line);
        // 一致は前から順に並ぶので、バイト位置は前の一致から進めていく。
        let (mut byte, mut chars) = (0, 0);
        needle.find(line, limit - matches.len(), &mut scratch, &mut hits, cancel);
        let Some(&(last_start, _)) = hits.last() else { continue };
        let indent = leading_indent(line, last_start);
        for &(start, len) in &hits {
            byte += line[byte..].char_indices().nth(start - chars).map_or(line.len() - byte, |(i, _)| i);
            chars = start;
            let (preview, highlight) = preview(line, byte, start, len, indent);
            matches.push(Match { line: index + 1, col: start + 1, preview, highlight });
        }
    }
    matches
}

/// 検索やファイルの一覧に含めないフォルダー(.gitignore がなくても除く)。
pub fn is_generated(path: &Path) -> bool {
    let Some(name) = path.file_name() else { return false };
    let is = |other: &str| if cfg!(windows) { name.eq_ignore_ascii_case(other) } else { name == other };
    (is(".git") || (cfg!(target_os = "macos") && name.eq_ignore_ascii_case(".git")))
        || is("node_modules")
        // Rust のビルド出力。
        || (is("target") && path.parent().is_some_and(|p| p.join("Cargo.toml").is_file()))
}

/// `root` 以下を検索して、結果をファイルごとに `send` する。
/// `send` が false を返すか `cancel` が立ったら中断する。
pub fn run(root: &Path, needle: &Needle, cancel: &AtomicBool, mut send: impl FnMut(Msg) -> bool) {
    let walker = ignore::WalkBuilder::new(root)
        .hidden(false)
        .require_git(false)
        .filter_entry(|e| !is_generated(e.path()))
        .sort_by_file_path(|a, b| a.cmp(b))
        .build();
    let mut total = 0;
    for entry in walker {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let Ok(entry) = entry else { continue };
        if !entry.file_type().is_some_and(|t| t.is_file()) { continue; }
        let Ok(bytes) = read_regular(entry.path(), || cancel.load(Ordering::Relaxed)) else { continue };
        let Some((text, _)) = decode(&bytes) else { continue };
        // 上限ちょうどと超過を区別するために、1 件多く探す。
        let mut matches = search_text(&text, needle, MAX_MATCHES - total + 1, cancel);
        let capped = total + matches.len() > MAX_MATCHES;
        matches.truncate(MAX_MATCHES - total);
        total += matches.len();
        if !matches.is_empty() && !send(Msg::File(FileHit { path: entry.into_path(), matches })) {
            return;
        }
        if capped {
            send(Msg::Done { capped: true });
            return;
        }
    }
    if !cancel.load(Ordering::Relaxed) {
        send(Msg::Done { capped: false });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use encoding_rs::SHIFT_JIS;

    fn find(text: &str, query: &str, case: bool) -> Vec<(usize, usize)> {
        search_text(text, &Needle::new(query, case), 100, &AtomicBool::new(false))
            .into_iter()
            .map(|m| (m.line, m.col))
            .collect()
    }

    #[test]
    fn whole_word_matches_punctuation_edges_like_editor() {
        for (query, text, expected) in [
            ("C++", "C++ AC++ C++X", vec![(1, 1), (1, 10)]),
            (".env", ".env x.env .environment", vec![(1, 1), (1, 7)]),
            ("foo()", "foo(); xfoo()", vec![(1, 1)]),
        ] {
            let needle = Needle::with_options(query, true, true, false).unwrap();
            let found: Vec<_> = search_text(text, &needle, 10, &AtomicBool::new(false))
                .into_iter().map(|m| (m.line, m.col)).collect();
            assert_eq!(found, expected, "{query}");
        }
    }

    #[test]
    fn line_hits_reuse_the_buffer_without_retaining_previous_matches() {
        let cancel = AtomicBool::new(false);
        let mut folded = Vec::new();
        let mut hits = Vec::new();
        for (needle, line, expected) in [
            (Needle::new("foo", true), "foo foo foo", vec![(0, 3), (4, 3)]),
            (Needle::new("foo", false), "FOO foo Foo", vec![(0, 3), (4, 3)]),
            (Needle::new("foo", false), "日本FOO foo", vec![(2, 3), (6, 3)]),
            (Needle::with_options("f.o", false, false, true).unwrap(), "日本FOO foo", vec![(2, 3), (6, 3)]),
        ] {
            needle.find(line, 2, &mut folded, &mut hits, &cancel);
            assert_eq!(hits, expected);
            let allocation = (hits.as_ptr(), hits.capacity());
            needle.find("no match", 2, &mut folded, &mut hits, &cancel);
            assert!(hits.is_empty());
            needle.find(line, 1, &mut folded, &mut hits, &cancel);
            assert_eq!(hits, expected[..1]);
            assert_eq!((hits.as_ptr(), hits.capacity()), allocation);
        }
    }

    #[test]
    fn columns_count_characters_not_bytes() {
        assert_eq!(find("abc\r\n日本語のFoo foo\n", "foo", false), [(2, 5), (2, 9)]);
        assert_eq!(find("日本語のFoo foo", "foo", true), [(1, 9)]);
        assert_eq!(find("あいうあい", "あい", false), [(1, 1), (1, 4)]);
        assert_eq!(find("ÄÖ äö", "äö", false), [(1, 1), (1, 4)]);
        assert_eq!(find("abc", "日本", false), []);
        assert_eq!(find("abc", "", false), []);
    }

    #[test]
    fn folded_ascii_queries_match_both_ascii_and_mixed_lines() {
        let text = "xKk\nxKk日\nKK";
        assert_eq!(find(text, "K", false), [(1, 2), (1, 3), (2, 2), (2, 3), (3, 1), (3, 2)]);
        assert_eq!(find(text, "K", true), [(3, 1)]);
        assert_eq!(find("kK\nKk日", "Kk", false), [(1, 1), (2, 1)]);
    }

    #[test]
    fn a_match_in_multibyte_indentation_is_not_trimmed() {
        let text = "　　x　x";
        let hits = search_text(text, &Needle::new("　", true), 10, &AtomicBool::new(false));
        assert_eq!(hits.iter().map(|m| m.col).collect::<Vec<_>>(), [1, 2, 4]);
        for hit in hits {
            assert_eq!(&hit.preview[hit.highlight], "　");
        }
    }

    #[test]
    fn whole_word_and_regex_report_character_columns() {
        let search = |text: &str, query: &str, case, word, regex| -> Vec<(usize, usize)> {
            let needle = Needle::with_options(query, case, word, regex).unwrap();
            search_text(text, &needle, 100, &AtomicBool::new(false)).into_iter().map(|m| (m.line, m.col)).collect()
        };
        assert_eq!(search("cat concat cat.", "cat", false, true, false), [(1, 1), (1, 12)]);
        assert_eq!(search("あ Cat", "cat", true, true, false), []);
        assert_eq!(search("日本語 a12 b345\nx9", r"[a-z]\d+", false, false, true), [(1, 5), (1, 9), (2, 1)]);
        // 単語単位でも、記号は文字どおりに扱う。
        assert_eq!(search("a.b axb", "a.b", false, true, false), [(1, 1)]);
        assert_eq!(search("bbb", "a*", false, false, true), []);
        assert!(Needle::with_options("(", false, false, true).is_err());
        assert_eq!(search("x (y) z", "(y", false, false, false), [(1, 3)]);
    }

    #[test]
    fn preview_highlights_the_match_in_long_lines() {
        let line = format!("    {}目印{}", "あ".repeat(100), "い".repeat(300));
        let m = &search_text(&line, &Needle::new("目印", true), 10, &AtomicBool::new(false))[0];
        assert_eq!(&m.preview[m.highlight.clone()], "目印");
        assert!(m.preview.starts_with('…') && m.preview.ends_with('…'));
        assert!(m.preview.chars().count() <= PREVIEW_CHARS + 2);
        assert_eq!(m.col, 105);
        // 字下げは表示しない。
        let (text, hl) = preview("\t  let x = 1;", 7, 7, 1, (3, 3));
        assert_eq!((text.as_str(), &text[hl]), ("let x = 1;", "x"));
    }

    #[test]
    fn narrow_preview_prioritizes_the_match_at_valid_utf8_boundaries() {
        let line = format!("{}目印suffix", "あ".repeat(80));
        let hits = search_text(&line, &Needle::new("目印", true), 10, &AtomicBool::new(false));
        let hit = &hits[0];
        let x_at = |n| hit.preview.chars().take(n).map(|c| if c.is_ascii() { 6.0 } else { 12.0 }).sum::<f32>();
        let (from, ellipsis) = fit_preview_start(hit, 140.0, 12.0, x_at);
        assert!(ellipsis && from > 0 && from < hit.highlight.start);
        assert!(hit.preview.is_char_boundary(from));
        let skipped = hit.preview[..from].chars().count();
        let end = hit.preview[..hit.highlight.end].chars().count();
        assert!(x_at(end) - x_at(skipped) + 24.0 <= 140.0);
        assert_eq!(fit_preview_start(hit, 36.0, 12.0, x_at), (hit.highlight.start, false));
        assert_eq!(fit_preview_start(hit, 1000.0, 12.0, x_at), (0, false));
        // Search navigation still uses the original document column.
        assert_eq!(hit.col, 81);
    }

    #[test]
    fn matches_far_into_a_huge_line_do_not_rescan_it() {
        let line = format!("{}{}", "い".repeat(1_000_000), "目印".repeat(MAX_MATCHES));
        let start = std::time::Instant::now();
        let matches = search_text(&line, &Needle::new("目印", true), MAX_MATCHES, &AtomicBool::new(false));
        // 一致ごとに行頭から数え直すと、ここで何十秒もかかる。
        assert!(start.elapsed() < std::time::Duration::from_secs(5), "{:?}", start.elapsed());
        let last = matches.last().unwrap();
        assert_eq!(last.col, 1_000_000 + 2 * (MAX_MATCHES - 1) + 1);
        assert_eq!(&last.preview[last.highlight.clone()], "目印");
        assert!(last.preview.starts_with('…'));
    }

    #[test]
    fn walks_respecting_gitignore_and_reads_shift_jis() {
        let dir = std::env::temp_dir().join(format!("rustcode-search-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("target")).unwrap();
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::write(dir.join(".gitignore"), "target/\n").unwrap();
        std::fs::write(dir.join(".git").join("config"), "検索語").unwrap();
        std::fs::write(dir.join("target").join("out.txt"), "検索語").unwrap();
        std::fs::write(dir.join("binary.bin"), b"\0\xE6\xA4\x9C").unwrap();
        std::fs::write(dir.join("sjis.txt"), SHIFT_JIS.encode("一行目\r\nこれは検索語です\r\n").0).unwrap();
        std::fs::write(dir.join("utf8.txt"), "\u{feff}検索語").unwrap();

        let mut hits = Vec::new();
        let mut done = None;
        run(&dir, &Needle::new("検索語", false), &AtomicBool::new(false), |msg| {
            match msg {
                Msg::File(f) => hits.push((
                    f.path.file_name().unwrap().to_string_lossy().into_owned(),
                    f.matches[0].line,
                    f.matches[0].col,
                )),
                Msg::Done { capped } => done = Some(capped),
            }
            true
        });
        assert_eq!(hits, [("sjis.txt".into(), 2, 4), ("utf8.txt".into(), 1, 1)]);
        assert_eq!(done, Some(false));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn results_are_capped_and_cancel_stops() {
        let dir = std::env::temp_dir().join(format!("rustcode-search-cap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), "x\n".repeat(MAX_MATCHES + 5)).unwrap();
        let (mut count, mut capped) = (0, false);
        run(&dir, &Needle::new("x", true), &AtomicBool::new(false), |msg| {
            match msg {
                Msg::File(f) => count += f.matches.len(),
                Msg::Done { capped: c } => capped = c,
            }
            true
        });
        assert_eq!((count, capped), (MAX_MATCHES, true));

        let mut messages = 0;
        run(&dir, &Needle::new("x", true), &AtomicBool::new(true), |_| {
            messages += 1;
            true
        });
        assert_eq!(messages, 0);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(test)]
mod option_tests {
    use super::*;

    #[test]
    fn unbalanced_brackets_are_errors_and_a_bom_means_utf8() {
        assert!(Needle::with_options("foo)(bar", false, true, true).is_err());
        assert!(Needle::with_options("foo|bar", false, true, true).is_ok());
        assert!(decode(b"\xEF\xBB\xBF\x82\xa0").is_none());
    }
}

#[cfg(test)]
mod replacement_tests {
    use super::*;
    #[test]
    fn workspace_regex_replacement_matches_search_and_expands_groups() {
        let text = "日本 a12 b345\ncat concat cat\n";
        let needle = Needle::with_options(r"([a-z])(\d+)", true, false, true).unwrap();
        let (new, rows) = replacement_text(text, &needle, "$2-$1", 2001, &AtomicBool::new(false)).unwrap();
        assert_eq!(new, "日本 12-a 345-b\ncat concat cat\n");
        assert_eq!(rows.len(), 2);
        assert!(rows[0].before.contains("a12") && rows[0].after.contains("12-a"));
        let needle = Needle::with_options("cat", true, true, false).unwrap();
        let (new, rows) = replacement_text(text, &needle, "$1", 2001, &AtomicBool::new(false)).unwrap();
        assert_eq!(new, "日本 a12 b345\n$1 concat $1\n");
        assert_eq!(rows.len(), 2);
    }

    #[test]
    fn workspace_replacement_caps_regex_expansion_and_match_count() {
        let needle = Needle::with_options("(.+)", true, false, true).unwrap();
        let text = "a".repeat(1024 * 1024);
        assert!(replacement_text(&text, &needle, &"$1".repeat(100), 2001, &AtomicBool::new(false)).is_err());
        let needle = Needle::new("a", true);
        assert!(replacement_text("aaaa", &needle, "b", 4, &AtomicBool::new(false)).is_err());
    }
}
