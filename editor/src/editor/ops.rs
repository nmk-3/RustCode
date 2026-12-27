//! テキスト編集の純粋な処理。位置はすべて文字インデックス。
use std::path::Path;

/// 字下げの書き方。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Indent {
    pub size: usize,
    pub spaces: bool,
}

impl Indent {
    pub fn unit(self) -> String {
        if self.spaces { " ".repeat(self.size) } else { "\t".to_owned() }
    }
}

/// 選択範囲。`anchor` が固定側、`head` がキャレット。
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Sel {
    pub anchor: usize,
    pub head: usize,
}

impl Sel {
    pub fn new(anchor: usize, head: usize) -> Self {
        Self { anchor, head }
    }

    pub fn caret(at: usize) -> Self {
        Self::new(at, at)
    }

    pub fn min(self) -> usize {
        self.anchor.min(self.head)
    }

    pub fn max(self) -> usize {
        self.anchor.max(self.head)
    }

    pub fn is_empty(self) -> bool {
        self.anchor == self.head
    }

    /// UTF-8 uses at most four bytes per scalar. If both endpoints are below
    /// this guaranteed character-count bound, avoid walking the document.
    pub fn clamp_text(self, text: &str) -> Self {
        if self.max() <= text.len().div_ceil(4) {
            self
        } else {
            self.clamp(text.chars().count())
        }
    }
    pub fn clamp(self, len: usize) -> Self {
        Self::new(self.anchor.min(len), self.head.min(len))
    }
}

/// 編集後のテキストと選択範囲。
#[derive(Debug, PartialEq)]
pub struct Edit {
    pub text: String,
    pub sel: Sel,
}

pub fn byte_of(text: &str, index: usize) -> usize {
    text.char_indices().nth(index).map_or(text.len(), |(b, _)| b)
}

/// 文字位置の範囲を借りる。端を越えた位置は本文の末尾にそろえる。
pub fn slice(text: &str, start: usize, end: usize) -> &str {
    let rest = &text[byte_of(text, start)..];
    &rest[..byte_of(rest, end.saturating_sub(start))]
}

/// 1 始まりの (行, 列)。
pub fn line_col(text: &str, index: usize) -> (usize, usize) {
    let before = &text[..byte_of(text, index)];
    let line = before.bytes().filter(|&b| b == b'\n').count() + 1;
    let col = before.rsplit('\n').next().unwrap_or("").chars().count() + 1;
    (line, col)
}

/// 1 始まりの (行, 列) の文字インデックス。範囲外は端に丸める。
pub fn index_of_line_col(text: &str, line: usize, col: usize) -> usize {
    let mut start = 0;
    let mut lines = text.split('\n').peekable();
    let mut number = 1;
    while let Some(current) = lines.next() {
        let len = current.chars().count();
        if number >= line.max(1) || lines.peek().is_none() {
            return start + col.saturating_sub(1).min(len);
        }
        start += len + 1;
        number += 1;
    }
    start
}

pub fn replace_selection(text: &str, sel: Sel, insert: &str) -> Edit {
    let (a, b) = (byte_of(text, sel.min()), byte_of(text, sel.max()));
    let mut out = String::with_capacity(text.len() - (b - a) + insert.len());
    out.push_str(&text[..a]);
    out.push_str(insert);
    out.push_str(&text[b..]);
    Edit { text: out, sel: Sel::caret(sel.min() + insert.chars().count()) }
}

/// `at` 文字目から `delete` 文字を `insert` に置き換える。昇順で重ならないこと。
pub(super) struct Patch {
    pub(super) at: usize,
    pub(super) delete: usize,
    pub(super) insert: String,
}

pub(super) fn apply_patches(text: &str, sel: Sel, patches: &[Patch]) -> Edit {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    let mut pos = 0;
    for patch in patches {
        out.extend(chars.by_ref().take(patch.at - pos));
        out.push_str(&patch.insert);
        for _ in 0..patch.delete {
            chars.next();
        }
        pos = patch.at + patch.delete;
    }
    out.extend(chars);

    // `sticky` は選択の開始位置: ちょうどその位置への挿入では動かさない。
    let map = |p: usize, sticky: bool| {
        let (mut added, mut removed) = (0, 0);
        for patch in patches {
            let inserted = patch.insert.chars().count();
            if patch.at + patch.delete <= p {
                if sticky && patch.delete == 0 && patch.at == p {
                    break;
                }
                added += inserted;
                removed += patch.delete;
            } else if patch.at < p {
                return patch.at + added - removed + (p - patch.at).min(inserted);
            } else {
                break;
            }
        }
        p + added - removed
    };
    let start = map(sel.min(), !sel.is_empty());
    let end = map(sel.max(), false);
    let sel = if sel.anchor <= sel.head { Sel::new(start, end) } else { Sel::new(end, start) };
    Edit { text: out, sel }
}

/// 選択範囲にかかる行: (行頭の文字インデックス, 改行を除く内容)。
pub(super) fn covered_lines(text: &str, sel: Sel) -> Vec<(usize, &str)> {
    let mut start = 0;
    let mut out = Vec::new();
    for line in text.split('\n') {
        if start > sel.max() || (!sel.is_empty() && start == sel.max() && start > sel.min()) {
            break;
        }
        let len = line.chars().count();
        if start + len >= sel.min() {
            out.push((start, line));
        }
        start += len + 1;
    }
    out
}

pub(super) fn leading_whitespace(line: &str) -> &str {
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

/// Tab キー。複数行の選択は字下げ、それ以外は次のタブ位置まで挿入する。
pub fn indent(text: &str, sel: Sel, ind: Indent) -> Edit {
    let unit = ind.unit();
    let (a, b) = (byte_of(text, sel.min()), byte_of(text, sel.max()));
    if !text[a..b].contains('\n') {
        if !ind.spaces {
            return replace_selection(text, sel, &unit);
        }
        let line = text[..a].rsplit('\n').next().unwrap_or("");
        let column = line.chars().fold(0, |c, ch| {
            if ch == '\t' { c + ind.size - c % ind.size } else { c + 1 }
        });
        return replace_selection(text, sel, &" ".repeat(ind.size - column % ind.size));
    }
    let patches: Vec<Patch> = covered_lines(text, sel)
        .into_iter()
        .filter(|(_, line)| !line.is_empty())
        .map(|(at, _)| Patch { at, delete: 0, insert: unit.clone() })
        .collect();
    apply_patches(text, sel, &patches)
}

/// Shift+Tab。戻せる字下げがなければ None。
pub fn outdent(text: &str, sel: Sel, ind: Indent) -> Option<Edit> {
    let patches: Vec<Patch> = covered_lines(text, sel)
        .into_iter()
        .filter_map(|(at, line)| {
            let delete = if line.starts_with('\t') {
                1
            } else {
                line.chars().take(ind.size).take_while(|&c| c == ' ').count()
            };
            (delete > 0).then(|| Patch { at, delete, insert: String::new() })
        })
        .collect();
    (!patches.is_empty()).then(|| apply_patches(text, sel, &patches))
}

fn closer_of(open: char) -> Option<char> {
    Some(match open {
        '(' => ')',
        '[' => ']',
        '{' => '}',
        '"' => '"',
        '\'' => '\'',
        '`' => '`',
        _ => return None,
    })
}

/// Enter キー(自動字下げ)。
pub fn newline(text: &str, sel: Sel, ind: Indent, python: bool) -> Edit {
    let unit = ind.unit();
    let (a, b) = (byte_of(text, sel.min()), byte_of(text, sel.max()));
    let line = text[..a].rsplit('\n').next().unwrap_or("");
    let base = leading_whitespace(line);
    let last = line.trim_end().chars().last();
    let opens = matches!(last, Some('{' | '[' | '(')) || (python && last == Some(':'));
    let mut insert = format!("\n{base}");
    if opens {
        insert.push_str(&unit);
    }
    let mut edit = replace_selection(text, sel, &insert);
    let next = text[b..].chars().next();
    if opens && last.and_then(closer_of).is_some_and(|c| next == Some(c)) {
        // `{|}` で Enter: 閉じ括弧はさらに次の行へ。
        edit.text.insert_str(a + insert.len(), &format!("\n{base}"));
    }
    edit
}

/// 言語ごとの入力補助の違い。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Comment {
    #[default]
    None,
    Line(&'static str),
    Block(&'static str, &'static str),
}

/// 拡張子(なければファイル名)を小文字で返す。
pub fn file_key(path: Option<&Path>) -> String {
    path.and_then(|p| p.extension().or_else(|| p.file_name()))
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

/// コメントの形ごとの、対応している拡張子(小文字)かファイル名。
const SLASH_KEYS: &[&str] = &[
    "rs", "js", "mjs", "cjs", "jsx", "ts", "tsx", "mts", "cts", "c", "h", "cpp", "cc", "cxx", "hpp", "cs", "java", "go", "rhai", "kt",
    "kts", "swift", "php", "scss", "less", "json", "jsonc", "json5", "dart", "scala", "groovy", "proto",
];
const HASH_KEYS: &[&str] = &[
    "py", "pyw", "sh", "bash", "zsh", "toml", "yaml", "yml", "rb", "pl", "r", "ps1", "psm1", "psd1", "makefile", "dockerfile",
    "gitignore", ".gitignore", ".env", "env", "conf", "cfg",
];
const DASH_KEYS: &[&str] = &["sql", "lua", "hs"];
const SEMICOLON_KEYS: &[&str] = &["ini", "lisp", "clj", "el", "asm"];
const PERCENT_KEYS: &[&str] = &["tex", "erl"];
const REM_KEYS: &[&str] = &["bat", "cmd"];
const HTML_KEYS: &[&str] = &["html", "htm", "xml", "svg", "md", "markdown", "vue", "svelte", "xaml", "csproj", "vcxproj", "props", "targets", "plist"];
const CSS_KEYS: &[&str] = &["css"];

/// コメントの形を決める拡張子とファイル名の、すべての一覧。
#[cfg(test)]
pub(crate) fn comment_keys() -> impl Iterator<Item = &'static str> {
    [SLASH_KEYS, HASH_KEYS, DASH_KEYS, SEMICOLON_KEYS, PERCENT_KEYS, REM_KEYS, HTML_KEYS, CSS_KEYS]
        .into_iter()
        .flatten()
        .copied()
}

pub fn comment_for(key: &str) -> Comment {
    let has = |keys: &[&str]| keys.contains(&key);
    if has(SLASH_KEYS) {
        Comment::Line("//")
    } else if has(HASH_KEYS) {
        Comment::Line("#")
    } else if has(DASH_KEYS) {
        Comment::Line("--")
    } else if has(SEMICOLON_KEYS) {
        Comment::Line(";")
    } else if has(PERCENT_KEYS) {
        Comment::Line("%")
    } else if has(REM_KEYS) {
        Comment::Line("REM")
    } else if has(HTML_KEYS) {
        Comment::Block("<!--", "-->")
    } else if has(CSS_KEYS) {
        Comment::Block("/*", "*/")
    } else {
        Comment::None
    }
}

/// 選択行のコメントを切り替える。対象がなければ None。
pub fn toggle_comment(text: &str, sel: Sel, style: Comment) -> Option<Edit> {
    let lines = covered_lines(text, sel);
    let patches = match style {
        Comment::None => return None,
        Comment::Line(token) => line_comment(&lines, token),
        Comment::Block(open, close) => block_comment(&lines, open, close),
    };
    (!patches.is_empty()).then(|| apply_patches(text, sel, &patches))
}

fn line_comment(lines: &[(usize, &str)], token: &str) -> Vec<Patch> {
    let blank = lines.iter().all(|(_, l)| l.trim().is_empty());
    let targets: Vec<(usize, &str)> =
        lines.iter().copied().filter(|(_, l)| blank || !l.trim().is_empty()).collect();
    let width = token.chars().count();
    // 全角空白などは字下げに数えない(数え方を削除位置とそろえる)。
    let commented = |line: &str| {
        if token != "REM" { return line.starts_with(token); }
        line.get(..token.len()).is_some_and(|prefix| prefix.eq_ignore_ascii_case(token))
            && line[token.len()..].chars().next().is_none_or(char::is_whitespace)
    };
    if !blank && targets.iter().all(|(_, l)| commented(&l[leading_whitespace(l).len()..])) {
        targets
            .iter()
            .map(|&(start, line)| {
                let indent = leading_whitespace(line);
                let space = line[indent.len() + token.len()..].starts_with(' ');
                Patch { at: start + indent.len(), delete: width + usize::from(space), insert: String::new() }
            })
            .collect()
    } else {
        // 字下げは ASCII なのでバイト数と文字数が同じ。
        let column = targets.iter().map(|(_, l)| leading_whitespace(l).len()).min().unwrap_or(0);
        targets
            .iter()
            .map(|&(start, _)| Patch { at: start + column, delete: 0, insert: format!("{token} ") })
            .collect()
    }
}

fn block_comment(lines: &[(usize, &str)], open: &str, close: &str) -> Vec<Patch> {
    let mut filled = lines.iter().filter(|(_, l)| !l.trim().is_empty());
    let Some(&(first_at, first)) = filled.next() else { return Vec::new() };
    let &(last_at, last) = filled.next_back().unwrap_or(&(first_at, first));
    let head = first_at + leading_whitespace(first).len();
    let tail = last_at + last.trim_end().chars().count();
    let body = &first[leading_whitespace(first).len()..];
    if body.starts_with(open) && last.trim_end().ends_with(close) {
        // 位置と削除の長さは文字数で数える(記号が ASCII とは限らない)。
        let open_len = open.chars().count() + usize::from(body[open.len()..].starts_with(' '));
        let before = last.trim_end().strip_suffix(close).unwrap_or("");
        let close_len = close.chars().count() + usize::from(before.ends_with(' '));
        let close_at = tail.saturating_sub(close_len);
        // "<!---->" のように重なる場合は何もしない。
        if close_at < head + open_len {
            return Vec::new();
        }
        vec![
            Patch { at: head, delete: open_len, insert: String::new() },
            Patch { at: close_at, delete: close_len, insert: String::new() },
        ]
    } else {
        vec![
            Patch { at: head, delete: 0, insert: format!("{open} ") },
            Patch { at: tail, delete: 0, insert: format!(" {close}") },
        ]
    }
}

/// `close` に対応する開き括弧がある行の字下げ(文字列内かは考慮しない)。
fn opener_indent(before: &str, close: char) -> Option<&str> {
    let open = match close {
        ')' => '(',
        ']' => '[',
        '}' => '{',
        _ => return None,
    };
    let mut depth = 0usize;
    for (byte, ch) in before.char_indices().rev().take(100_000) {
        if ch == close {
            depth += 1;
        } else if ch == open {
            if depth == 0 {
                let start = before[..byte].rfind('\n').map_or(0, |i| i + 1);
                return Some(leading_whitespace(&before[start..]));
            }
            depth -= 1;
        }
    }
    None
}

/// 括弧や引用符の 1 文字入力。特別な処理が不要なら None。
pub fn type_char(text: &str, sel: Sel, ch: char, key: &str) -> Option<Edit> {
    let quote = matches!(ch, '"' | '\'' | '`');
    let allowed = match ch {
        // Rust のライフタイムや英文のアポストロフィを邪魔しない。
        '\'' => !matches!(comment_for(key), Comment::None | Comment::Block(..)) && !matches!(key, "rs" | "lisp"),
        '`' => matches!(key, "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "rhai" | "md" | "markdown" | "go"),
        _ => true,
    };
    let (a, b) = (byte_of(text, sel.min()), byte_of(text, sel.max()));
    let pair = closer_of(ch).filter(|_| allowed);
    if !sel.is_empty() {
        // 選択範囲を囲む。
        let close = pair?;
        let mut out = text.to_owned();
        out.insert(b, close);
        out.insert(a, ch);
        return Some(Edit { text: out, sel: Sel::new(sel.anchor + 1, sel.head + 1) });
    }
    let prev = text[..a].chars().next_back();
    let next = text[b..].chars().next();
    let is_closer = quote || matches!(ch, ')' | ']' | '}');
    if is_closer && next == Some(ch) && !(quote && prev == Some('\\')) {
        return Some(Edit { text: text.to_owned(), sel: Sel::caret(sel.head + 1) });
    }
    if let Some(close) = pair {
        let free_after = next.is_none_or(|c| c.is_whitespace() || ")]}>,;:.".contains(c));
        let free_before =
            !quote || prev.is_none_or(|c| !(c.is_alphanumeric() || c == '_' || c == '\\' || c == ch));
        if !(free_after && free_before) {
            return None;
        }
        let mut edit = replace_selection(text, sel, &format!("{ch}{close}"));
        edit.sel = Sel::caret(sel.head + 1);
        return Some(edit);
    }
    // 行頭の閉じ括弧は、対応する行の字下げに合わせる。
    let line_start = text[..a].rfind('\n').map_or(0, |i| i + 1);
    let line = &text[line_start..a];
    if line.is_empty() || !line.trim().is_empty() {
        return None;
    }
    let target = opener_indent(&text[..line_start], ch)?;
    if target == line {
        return None;
    }
    let start = sel.head - line.chars().count();
    Some(replace_selection(text, Sel::new(start, sel.head), &format!("{target}{ch}")))
}

/// 対の括弧の同時削除と、字下げ 1 段分の削除。通常の削除でよければ None。
pub fn backspace(text: &str, sel: Sel, ind: Indent) -> Option<Edit> {
    if !sel.is_empty() || sel.head == 0 {
        return None;
    }
    let at = byte_of(text, sel.head);
    let prev = text[..at].chars().next_back()?;
    if closer_of(prev).is_some_and(|c| text[at..].starts_with(c)) {
        return Some(replace_selection(text, Sel::new(sel.head - 1, sel.head + 1), ""));
    }
    let line = text[..at].rsplit('\n').next().unwrap_or("");
    if !ind.spaces || line.is_empty() || !line.bytes().all(|b| b == b' ') {
        return None;
    }
    let count = (line.len() - 1) % ind.size + 1;
    (count > 1).then(|| replace_selection(text, Sel::new(sel.head - count, sel.head), ""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_clamp_text_matches_full_character_count() {
        for text in ["", "a", "ascii text", "日本語", "🙂🙂", "a💡é日本語", "aa\u{0301}👩‍💻"] {
            let length = text.chars().count();
            for anchor in (0..=text.len() + 2).chain([usize::MAX]) {
                for head in (0..=text.len() + 2).chain([usize::MAX]) {
                    let selection = Sel::new(anchor, head);
                    assert_eq!(selection.clamp_text(text), selection.clamp(length));
                }
            }
        }
    }
    const SPACES: Indent = Indent { size: 4, spaces: true };
    const TABS: Indent = Indent { size: 4, spaces: false };

    /// `|` をキャレット、`^` を固定側とした記法を読む。
    fn parse(marked: &str) -> (String, Sel) {
        let mut text = String::new();
        let (mut anchor, mut head, mut n) = (None, 0, 0);
        for c in marked.chars() {
            match c {
                '|' => head = n,
                '^' => anchor = Some(n),
                _ => {
                    text.push(c);
                    n += 1;
                }
            }
        }
        (text, Sel::new(anchor.unwrap_or(head), head))
    }

    fn expect(edit: Edit, marked: &str) {
        let (text, sel) = parse(marked);
        assert_eq!(edit, Edit { text, sel });
    }

    #[test]
    fn line_and_column_count_characters() {
        let text = "あい\nうえお\n";
        assert_eq!(line_col(text, 5), (2, 3));
        assert_eq!(index_of_line_col(text, 2, 3), 5);
        assert_eq!(index_of_line_col(text, 2, 99), 6);
        assert_eq!(index_of_line_col(text, 99, 1), 7);
        assert_eq!(index_of_line_col("", 1, 1), 0);
    }

    #[test]
    fn indent_and_outdent() {
        let (t, s) = parse("あ|x");
        expect(indent(&t, s, SPACES), "あ   |x");
        let (t, s) = parse("^a\n\nb|\n");
        expect(indent(&t, s, SPACES), "^    a\n\n    b|\n");
        let (t, s) = parse("    ^a\n      b|");
        expect(outdent(&t, s, SPACES).unwrap(), "^a\n  b|");
        let (t, s) = parse("^a\nb\n|c");
        expect(indent(&t, s, TABS), "^\ta\n\tb\n|c");
        let (t, s) = parse("a|");
        assert!(outdent(&t, s, SPACES).is_none());
    }

    #[test]
    fn enter_keeps_and_adds_indentation() {
        let (t, s) = parse("    foo {|}");
        expect(newline(&t, s, SPACES, false), "    foo {\n        |\n    }");
        let (t, s) = parse("  日本|語");
        expect(newline(&t, s, SPACES, false), "  日本\n  |語");
        let (t, s) = parse("if x:|");
        expect(newline(&t, s, SPACES, true), "if x:\n    |");
        expect(newline(&t, s, SPACES, false), "if x:\n|");
    }

    #[test]
    fn brackets_and_quotes_are_paired() {
        let (t, s) = parse("a = |");
        expect(type_char(&t, s, '(', "rs").unwrap(), "a = (|)");
        expect(type_char(&t, s, '"', "rs").unwrap(), "a = \"|\"");
        assert!(type_char(&t, s, '\'', "rs").is_none());
        let (t, s) = parse("(|)");
        expect(type_char(&t, s, ')', "rs").unwrap(), "()|");
        let (t, s) = parse("don|");
        assert!(type_char(&t, s, '\'', "py").is_none());
        let (t, s) = parse("x|y");
        assert!(type_char(&t, s, '(', "rs").is_none());
        let (t, s) = parse("^日本|");
        expect(type_char(&t, s, '[', "rs").unwrap(), "[^日本|]");
        let (t, s) = parse("fn f() {\n    x\n    |");
        expect(type_char(&t, s, '}', "rs").unwrap(), "fn f() {\n    x\n}|");
    }

    #[test]
    fn backspace_removes_pairs_and_indent() {
        let (t, s) = parse("a(|)");
        expect(backspace(&t, s, SPACES).unwrap(), "a|");
        let (t, s) = parse("        |x");
        expect(backspace(&t, s, SPACES).unwrap(), "    |x");
        let (t, s) = parse("ab|");
        assert!(backspace(&t, s, SPACES).is_none());
    }

    #[test]
    fn comments_toggle_both_ways() {
        let (t, s) = parse("^    a\n\n        b|");
        let on = toggle_comment(&t, s, Comment::Line("//")).unwrap();
        assert_eq!(on.text, "    // a\n\n    //     b");
        let off = toggle_comment(&on.text, on.sel, Comment::Line("//")).unwrap();
        assert_eq!(off.text, t);
        let (t, s) = parse("  <p>あ</p>|");
        let on = toggle_comment(&t, s, comment_for("html")).unwrap();
        assert_eq!(on.text, "  <!-- <p>あ</p> -->");
        let off = toggle_comment(&on.text, on.sel, comment_for("html")).unwrap();
        assert_eq!(off.text, t);
        assert!(toggle_comment("a", Sel::default(), Comment::None).is_none());
        let (t, s) = parse("|");
        expect(toggle_comment(&t, s, Comment::Line("#")).unwrap(), "# |");
    }

    /// 全角空白は字下げではない。`trim_start` と数え方がずれると落ちたり本文を削ったりする。
    #[test]
    fn comments_after_full_width_space_do_not_panic_or_eat_text() {
        for (text, style) in [
            ("\u{3000}// あ", Comment::Line("//")),
            ("\u{3000}REM a", Comment::Line("REM")),
            ("\u{3000}<!-- a -->", comment_for("html")),
        ] {
            let on = toggle_comment(text, Sel::default(), style).unwrap();
            assert!(on.text.contains(text), "{text:?} -> {:?}", on.text);
            let off = toggle_comment(&on.text, on.sel, style).unwrap();
            assert_eq!(off.text, text);
        }
    }

}

#[cfg(test)]
mod block_comment_tests {
    use super::*;

    #[test]
    fn multibyte_block_comment_marks_are_removed_exactly() {
        for text in ["「 abc 」", "「abc」", "  「 あ 」\nx"] {
            let out = toggle_comment(text, Sel::caret(0), Comment::Block("「", "」")).unwrap();
            let expected = if text.starts_with(' ') { "  あ\nx" } else { "abc" };
            assert_eq!(out.text, expected, "{text:?}");
        }
    }
}

#[cfg(test)]
#[test]
fn mapped_alias_comments_and_batch_case() {
    for key in ["mts", "cts"] { assert_eq!(comment_for(key), Comment::Line("//")); }
    assert_eq!(comment_for("psd1"), Comment::Line("#"));
    for key in ["vcxproj", "props", "targets", "plist"] {
        assert_eq!(comment_for(key), Comment::Block("<!--", "-->"));
    }
    assert_eq!(toggle_comment("  rem echo hi", Sel::caret(0), Comment::Line("REM")).unwrap().text, "  echo hi");
    assert_eq!(toggle_comment("REMarker", Sel::caret(0), Comment::Line("REM")).unwrap().text, "REM REMarker");
}
