//! 本文の構造: 行の位置、対応する括弧、固定表示する見出しの行、字下げの推定。
//!
//! 本文が変わるたびに全体を作り直すので、どれも 1 回の走査で済ませる。

/// 文字列やコメントの書き方。括弧を数えるときに中身を飛ばすために使う。
#[derive(Clone, Copy)]
pub struct Lang {
    line: &'static [&'static str],
    block: Option<(&'static str, &'static str)>,
    quotes: &'static [u8],
    /// 改行をまたげる引用符。
    multiline: &'static [u8],
    /// Delimiters whose contents do not interpret backslash escapes.
    raw_quotes: &'static [u8],
    /// `"""` と `'''`。
    triple: bool,
    rust: bool,
    /// 字下げでブロックを表す(Python など)。
    pub offside: bool,
}

impl Lang {
    const PLAIN: Lang = Lang {
        line: &[],
        block: None,
        quotes: b"",
        multiline: b"",
        raw_quotes: b"",
        triple: false,
        rust: false,
        offside: false,
    };

    /// Folding uses matched lexical braces or existing offside scopes, not
    /// arbitrary braces in plain text or Markdown prose.
    pub fn folding_supported(&self) -> bool {
        self.offside || self.block == Some(("/*", "*/"))
    }

    /// `key` は拡張子(なければファイル名)の小文字。
    pub fn for_key(key: &str) -> Self {
        const C_LIKE: Lang = Lang { line: &["//"], block: Some(("/*", "*/")), quotes: b"\"'", ..Lang::PLAIN };
        match key {
            "rs" | "rhai" => Lang { quotes: b"\"'", multiline: b"\"", rust: true, ..C_LIKE },
            "js" | "mjs" | "cjs" | "jsx" | "ts" | "tsx" | "mts" | "cts" => {
                Lang { quotes: b"\"'`", multiline: b"`", ..C_LIKE }
            }
            "go" => Lang { quotes: b"\"'`", multiline: b"`", raw_quotes: b"`", ..C_LIKE },
            "c" | "h" | "cpp" | "cc" | "cxx" | "hpp" | "cs" | "java" | "kt" | "kts" | "swift" | "php" | "dart"
            | "scala" | "groovy" | "proto" | "scss" | "less" | "json" | "jsonc" | "json5" => C_LIKE,
            "css" => Lang { line: &[], ..C_LIKE },
            "py" | "pyw" => Lang { line: &["#"], quotes: b"\"'", triple: true, offside: true, ..Lang::PLAIN },
            "yaml" | "yml" => Lang { line: &["#"], quotes: b"\"", offside: true, ..Lang::PLAIN },
            "sh" | "bash" | "zsh" | "toml" | "rb" | "pl" | "r" | "ps1" | "psm1" | "dockerfile" | "makefile" => {
                Lang { line: &["#"], quotes: b"\"'", ..Lang::PLAIN }
            }
            "sql" | "lua" | "hs" => Lang { line: &["--"], quotes: b"\"'", ..Lang::PLAIN },
            "html" | "htm" | "xml" | "svg" | "vue" | "svelte" | "xaml" | "md" | "markdown" => {
                Lang { block: Some(("<!--", "-->")), ..Lang::PLAIN }
            }
            _ => Lang::PLAIN,
        }
    }
}

/// 固定表示の対象になるブロック。行は 0 始まりで、`end` は閉じる行。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Scope {
    pub header: usize,
    pub end: usize,
}

#[derive(Default)]
pub struct Analysis {
    /// 各行の先頭の (バイト位置, 文字位置)。
    starts: Vec<(usize, usize)>,
    bytes: usize,
    chars: usize,
    /// (括弧の文字位置, 相手の文字位置)。前者の昇順。
    pairs: Vec<(usize, usize)>,
    /// 見出し行の昇順。
    pub scopes: Vec<Scope>,
}

/// 継続バイトを除けば、そのまま文字数になる。
fn count_chars(bytes: &[u8]) -> usize {
    bytes.iter().filter(|&&b| (b & 0xC0) != 0x80).count()
}

impl Analysis {
    pub fn new(text: &str, lang: Lang) -> Self {
        let mut starts = vec![(0, 0)];
        let (mut byte, mut chars) = (0, 0);
        for line in text.split_inclusive('\n') {
            byte += line.len();
            chars += count_chars(line.as_bytes());
            if line.ends_with('\n') {
                starts.push((byte, chars));
            }
        }
        let mut analysis = Self { starts, bytes: text.len(), chars, pairs: Vec::new(), scopes: Vec::new() };
        let mut scopes = Vec::new();
        let mut python_headers = Vec::new();
        let pairs = scan_brackets(text, lang, |open, close| {
            if !lang.offside && let Some(scope) = analysis.brace_scope(text, open, close) {
                scopes.push(scope);
            }
        }, |at| python_headers.push(analysis.line_of(at)));
        analysis.pairs = pairs;
        analysis.scopes = if lang.offside {
            analysis.indent_scopes(text, lang.triple.then_some(python_headers.as_slice()))
        } else {
            outermost_per_line(scopes)
        };
        analysis
    }

    pub fn line_count(&self) -> usize {
        self.starts.len()
    }

    /// 文字位置がある行(0 始まり)。
    pub fn line_of(&self, index: usize) -> usize {
        self.starts.partition_point(|s| s.1 <= index).saturating_sub(1)
    }

    /// 行の先頭の文字位置。行がなければ末尾。
    pub fn line_start(&self, line: usize) -> usize {
        self.starts.get(line).map_or(self.chars, |s| s.1)
    }

    /// 改行を除いた行の内容。
    pub fn line<'a>(&self, text: &'a str, line: usize) -> &'a str {
        let Some(&(start, _)) = self.starts.get(line) else { return "" };
        let end = self.starts.get(line + 1).map_or(self.bytes, |s| s.0 - 1);
        text.get(start..end).unwrap_or("")
    }

    /// 文字位置をバイト位置にする。
    pub fn byte_of(&self, text: &str, index: usize) -> usize {
        let line = self.line_of(index);
        let (byte, chars) = self.starts[line];
        text.get(byte..)
            .and_then(|rest| rest.char_indices().nth(index - chars))
            .map_or(text.len(), |(b, _)| byte + b)
    }

    /// 1 始まりの (行, 列)。
    pub fn line_col(&self, index: usize) -> (usize, usize) {
        let index = index.min(self.chars);
        let line = self.line_of(index);
        (line + 1, index - self.starts[line].1 + 1)
    }

    fn partner(&self, index: usize) -> Option<usize> {
        let i = self.pairs.binary_search_by_key(&index, |p| p.0).ok()?;
        Some(self.pairs[i].1)
    }

    /// キャレットの直後か直前にある括弧と、その相手。
    pub fn bracket_at(&self, caret: usize) -> Option<(usize, usize)> {
        [Some(caret), caret.checked_sub(1)]
            .into_iter()
            .flatten()
            .find_map(|at| Some((at, self.partner(at)?)))
    }

    /// キャレットを囲む一番内側の括弧の (開き, 閉じ)。
    pub fn enclosing(&self, caret: usize) -> Option<(usize, usize)> {
        let before = self.pairs.partition_point(|p| p.0 < caret);
        self.pairs[..before]
            .iter()
            .rev()
            .find(|&&(open, close)| open < close && close >= caret)
            .copied()
    }

    fn brace_scope(&self, text: &str, open: usize, close: usize) -> Option<Scope> {
        let (open, end) = (self.line_of(open), self.line_of(close));
        // 開き括弧だけの行は、その前の行を見出しにする。
        let mut header = open;
        if self.line(text, open).trim_start().starts_with('{') {
            header = (0..open).rev().find(|&l| !self.line(text, l).trim().is_empty()).unwrap_or(open);
        }
        (end > header + 1).then_some(Scope { header, end })
    }

    fn indent_scopes(&self, text: &str, python_headers: Option<&[usize]>) -> Vec<Scope> {
        let mut scopes = Vec::new();
        let mut python_headers = python_headers.map(|headers| headers.iter().copied().peekable());
        // (見出し行, 字下げ幅)。
        let mut open: Vec<(usize, usize)> = Vec::new();
        let mut last = 0;
        let close = |open: &mut Vec<(usize, usize)>, scopes: &mut Vec<Scope>, width: usize, last: usize| {
            while let Some(&(header, at)) = open.last() {
                if at < width {
                    break;
                }
                open.pop();
                if last > header {
                    scopes.push(Scope { header, end: last + 1 });
                }
            }
        };
        for line in 0..self.line_count() {
            let content = self.line(text, line);
            if content.trim().is_empty() {
                continue;
            }
            let width = indent_width(content, 4);
            close(&mut open, &mut scopes, width, last);
            let header = if let Some(headers) = &mut python_headers {
                // The Python lexical pass already ignored quoted '#' and
                // colons in strings/comments, including multiline strings.
                headers.next_if_eq(&line).is_some()
            } else {
                // Preserve the existing indentation heuristic for YAML.
                content.split('#').next().unwrap_or("").trim_end().ends_with(':')
            };
            if header {
                open.push((line, width));
            }
            last = line;
        }
        close(&mut open, &mut scopes, 0, last);
        outermost_per_line(scopes)
    }
}

/// 同じ行から始まるブロックは、いちばん長いものだけを残す。
fn outermost_per_line(mut scopes: Vec<Scope>) -> Vec<Scope> {
    scopes.sort_unstable_by_key(|s| (s.header, std::cmp::Reverse(s.end)));
    scopes.dedup_by_key(|s| s.header);
    scopes
}

/// 先頭の行 `top` で画面の上に固定する見出し行。
pub fn sticky_lines(scopes: &[Scope], top: usize, max: usize) -> Vec<usize> {
    let mut out: Vec<usize> = Vec::new();
    for scope in scopes {
        // 固定表示の下に最初に見える行。
        let target = top + out.len();
        if out.len() == max || scope.header >= target {
            break;
        }
        if scope.end > target {
            out.push(scope.header);
        }
    }
    out
}

const NONE: usize = usize::MAX;

/// 文字列とコメントの中を除いて、括弧を文字位置の順に集める(相手のないものは除く)。
fn scan_brackets(
    text: &str, lang: Lang, mut brace: impl FnMut(usize, usize),
    mut python_header: impl FnMut(usize),
) -> Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut out: Vec<(usize, usize)> = Vec::new();
    // (開き括弧, `out` の番号)。
    let mut stack: Vec<(u8, usize)> = Vec::new();
    // `i` はバイト位置、`at` は文字位置。
    let (mut i, mut at) = (0, 0);
    let find = |from: usize, needle: &[u8]| {
        bytes[from..].windows(needle.len()).position(|w| w == needle).map(|p| from + p + needle.len())
    };
    // ほかのバイトは読み飛ばすだけでよい。
    let mut relevant = [false; 256];
    let starts = lang.line.iter().chain(lang.block.iter().map(|b| &b.0)).filter_map(|t| t.bytes().next());
    for b in b"()[]{}".iter().copied().chain(lang.quotes.iter().copied()).chain(starts) {
        relevant[usize::from(b)] = true;
    }
    relevant[usize::from(b'r')] |= lang.rust;
    let python_offside = lang.offside && lang.triple;
    relevant[usize::from(b':')] |= python_offside;
    while i < bytes.len() {
        let c = bytes[i];
        if !relevant[usize::from(c)] {
            at += usize::from((c & 0xC0) != 0x80);
            i += 1;
            continue;
        }
        let rest = &bytes[i..];
        let skip_to = if lang.line.iter().any(|t| rest.starts_with(t.as_bytes())) {
            Some(rest.iter().position(|&b| b == b'\n').map_or(bytes.len(), |p| i + p))
        } else if let Some((open, close)) = lang.block.filter(|b| rest.starts_with(b.0.as_bytes())) {
            Some(if lang.rust {
                rust_comment_end(bytes, i + open.len())
            } else {
                find(i + open.len(), close.as_bytes()).unwrap_or(bytes.len())
            })
        } else if lang.rust && c == b'r' && starts_raw_string(bytes, i) {
            let hashes = rest[1..].iter().take_while(|&&b| b == b'#').count();
            let mut end = vec![b'"'];
            end.resize(1 + hashes, b'#');
            Some(find(i + 2 + hashes, &end).unwrap_or(bytes.len()))
        } else if lang.quotes.contains(&c) {
            if lang.triple && rest.starts_with(&[c, c, c]) {
                Some(python_triple_end(bytes, i))
            } else if lang.rust && c == b'\'' {
                // 'a' は文字、'a はライフタイム。
                Some(i + char_literal_len(&text[i..]).unwrap_or(1))
            } else if lang.raw_quotes.contains(&c) {
                // Go backticks delimit raw text; a preceding backslash
                // never escapes the closing backtick. JS/TS remain escaped.
                Some(find(i + 1, &[c]).unwrap_or(bytes.len()))
            } else {
                Some(string_end(bytes, i, lang.multiline.contains(&c)))
            }
        } else {
            None
        };
        if let Some(end) = skip_to {
            let end = end.clamp(i + 1, bytes.len());
            at += count_chars(&bytes[i..end]);
            i = end;
            continue;
        }
        match c {
            b':' if python_offside && python_header_colon(&bytes[i + 1..]) => python_header(at),
            b'(' | b'[' | b'{' => {
                stack.push((c, out.len()));
                out.push((at, NONE));
            }
            b')' | b']' | b'}' => {
                let open = match c {
                    b')' => b'(',
                    b']' => b'[',
                    _ => b'{',
                };
                // 閉じ忘れがあっても、外側の対応は崩さない。
                if let Some(found) = stack.iter().rposition(|s| s.0 == open) {
                    let index = stack[found].1;
                    let start = out[index].0;
                    out[index].1 = at;
                    out.push((at, start));
                    if c == b'}' { brace(start, at); }
                    stack.truncate(found);
                }
            }
            _ => {}
        }
        at += usize::from((c & 0xC0) != 0x80);
        i += 1;
    }
    out.retain(|&(_, partner)| partner != NONE);
    out.shrink_to_fit();
    out
}

/// A colon outside quotes/comments ends a simple Python suite header when
/// only horizontal whitespace or a real line comment remains.
fn python_header_colon(tail: &[u8]) -> bool {
    matches!(tail.iter().copied().find(|&b| !matches!(b, b' ' | b'\t' | b'\r' | b'\x0c')),
        None | Some(b'\n' | b'#'))
}

/// Rust block comments can nest. Other languages retain their own termination rules.
fn rust_comment_end(bytes: &[u8], mut i: usize) -> usize {
    let mut depth = 1usize;
    while i + 1 < bytes.len() {
        match (bytes[i], bytes[i + 1]) {
            (b'/', b'*') => { depth += 1; i += 2; }
            (b'*', b'/') => {
                depth -= 1;
                i += 2;
                if depth == 0 { return i; }
            }
            _ => i += 1,
        }
    }
    bytes.len()
}

fn starts_raw_string(bytes: &[u8], i: usize) -> bool {
    let ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80;
    // br"..." の b は許す。
    let mut before = bytes[..i].iter().rev();
    let mut prev = before.next();
    if prev == Some(&b'b') {
        prev = before.next();
    }
    if prev.is_some_and(|&b| ident(b)) {
        return false;
    }
    bytes[i + 1..].iter().find(|&&b| b != b'#') == Some(&b'"')
}

/// `'x'` や `'\n'` の長さ(バイト)。文字リテラルでなければ None。
fn char_literal_len(rest: &str) -> Option<usize> {
    let mut chars = rest.char_indices().skip(1);
    let (_, first) = chars.next()?;
    if first == '\\' {
        chars.next()?;
        return chars.take(10).find(|c| c.1 == '\'').map(|c| c.0 + 1);
    }
    let (end, close) = chars.next()?;
    (close == '\'' && first != '\n').then_some(end + 1)
}

/// Python triple-quoted strings end at three unescaped matching quotes.
/// Skipping backslash pairs also preserves even/odd backslash parity.
fn python_triple_end(bytes: &[u8], start: usize) -> usize {
    let quote = bytes[start];
    let mut i = start + 3;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
        } else if bytes[i..].starts_with(&[quote, quote, quote]) {
            return i + 3;
        } else {
            i += 1;
        }
    }
    bytes.len()
}

fn string_end(bytes: &[u8], start: usize, multiline: bool) -> usize {
    let quote = bytes[start];
    let mut i = start + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 1,
            b if b == quote => return i + 1,
            b'\n' if !multiline => return i,
            _ => {}
        }
        i += 1;
    }
    bytes.len()
}

/// 行頭の空白の表示幅(桁数)。
pub fn indent_width(line: &str, tab_size: usize) -> usize {
    let mut width = 0;
    for b in line.bytes() {
        match b {
            b' ' => width += 1,
            b'\t' => width += tab_size - width % tab_size,
            _ => break,
        }
    }
    width
}

/// ファイルの内容から字下げの書き方を推定する: (空白を使う, 1 段の幅)。
/// 字下げした行がなければ None。幅が分からなければ 2 つ目が None(設定に従う)。
pub fn detect_indent(text: &str) -> Option<(bool, Option<usize>)> {
    let (mut tabs, mut spaces) = (0usize, 0usize);
    // 空白の字下げが前の行から何桁増えたかの回数。
    let mut steps = [0usize; 9];
    let mut previous = 0;
    for line in text.lines().take(3000) {
        if line.trim().is_empty() {
            continue;
        }
        if line.starts_with('\t') {
            tabs += 1;
            continue;
        }
        let width = line.len() - line.trim_start_matches(' ').len();
        // "* " で続くコメントのような 1 桁のずれは数えない。
        if width >= 2 {
            spaces += 1;
        }
        if width > previous && (2..=8).contains(&(width - previous)) {
            steps[width - previous] += 1;
        }
        previous = width;
    }
    if tabs == 0 && spaces == 0 {
        return None;
    }
    if tabs > spaces {
        return Some((false, None));
    }
    let size = (2..=8).rev().max_by_key(|&n| steps[n]).filter(|&n| steps[n] > 0);
    Some((true, size))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn analyze(key: &str, text: &str) -> Analysis {
        Analysis::new(text, Lang::for_key(key))
    }

    fn at(text: &str, needle: &str) -> usize {
        text[..text.find(needle).unwrap()].chars().count()
    }

    #[test]
    fn bracket_scope_and_partner_positions_survive_single_pass_collection() {
        let source = "fn run()\n{\n  [('\u{96ea}', 1)]\n}\n";
        let analysis = Analysis::new(source, Lang::for_key("rs"));
        let chars: Vec<char> = source.chars().collect();
        let mut matched = 0;
        for (i, &c) in chars.iter().enumerate() {
            let Some(p) = analysis.partner(i) else { continue; };
            assert_eq!(analysis.partner(p), Some(i));
            assert!(matches!((c, chars[p]), ('(',')') | (')','(') | ('[',']') | (']','[') | ('{','}') | ('}','{')));
            matched += 1;
        }
        assert_eq!(matched, 8);
        assert_eq!(analysis.scopes, vec![Scope { header: 0, end: 3 }]);
        let mismatch = Analysis::new("a([)xx", Lang::for_key("rs"));
        assert_eq!(mismatch.pairs, vec![(1,3), (3,1)]);
    }

    #[test]
    fn brackets_skip_strings_and_comments() {
        let text = "f(\"日本)\", ')', 'a: &'static str, r#\"}\"#) // )\n/* ) */ x";
        let a = analyze("rs", text);
        let close = at(text, ") // ");
        assert_eq!(a.bracket_at(1), Some((1, close)));
        assert_eq!(a.bracket_at(close + 1), Some((close, 1)));
        assert_eq!(a.enclosing(4), Some((1, close)));
        assert_eq!(a.enclosing(close + 1), None);
        assert_eq!(analyze("rs", "( ] ) }").bracket_at(0), Some((0, 4)));
        let python = "x = \"\"\"(\n\"\"\" + (1) # )";
        assert_eq!(analyze("py", python).bracket_at(at(python, "(1)")), Some((at(python, "(1)"), at(python, ") #"))));
    }

    #[test]
    fn python_folding_uses_real_colons_after_quoted_hashes() {
        for header in [
            r##"if "#" in value:"##,
            r#"if 'a\' # b' in value: # real comment"#,
            r#"if "日本#語" in value:   # real comment"#,
            "if True: # ordinary comment",
        ] {
            let text = format!("{header}\n    pass\noutside = 1\n");
            assert_eq!(analyze("py", &text).scopes, [Scope { header: 0, end: 2 }], "{text:?}");
        }
        // A colon inside a triple-quoted value is not a header.
        let text = "text = \"\"\"heading\n    not a header: # literal\n        inside\n\"\"\"\nif \"#\":\n    pass\noutside = 1\n";
        assert_eq!(analyze("py", text).scopes, [Scope { header: 4, end: 6 }]);
        // YAML's existing offside rule is unchanged.
        let yaml = "root:\n    nested: # comment\n        key: value\nafter: value\n";
        assert_eq!(analyze("yaml", yaml).scopes, [
            Scope { header: 0, end: 3 }, Scope { header: 1, end: 3 },
        ]);
    }

    #[test]
    fn python_triple_quotes_keep_escaped_delimiters_inside_the_string() {
        // Cover odd backslash parity with both quotes and the raw-string
        // prefix (which also permits escaped quotes), plus even parity at
        // the real closing delimiter.
        for (prefix, quote) in [("", "\"\"\""), ("", "'''"), ("r", "\"\"\"")] {
            let text = format!("text = {prefix}{quote}escaped \\{quote} (hidden)\nends \\\\{quote}\nif True:\n    call(1)\noutside = 1\n");
            let a = analyze("py", &text);
            assert_eq!(a.partner(at(&text, "(hidden)")), None, "{text:?}");
            let open = at(&text, "(1)");
            assert_eq!(a.partner(open), Some(open + 2), "{text:?}");
            assert_eq!(a.scopes, [Scope { header: 2, end: 4 }], "{text:?}");
        }
    }

    #[test]
    fn go_raw_strings_do_not_escape_the_closing_backtick() {
        let text = "func f() {\n    _ = `日本 (\\`\n    call(1)\n}\n";
        let a = analyze("go", text);
        let hidden = at(text, "(\\`");
        let open = at(text, "(1)");
        assert_eq!(a.partner(hidden), None);
        assert_eq!(a.partner(open), Some(open + 2));
        assert_eq!(a.scopes, [Scope { header: 0, end: 3 }]);
        let multiline = "func f() {\n    _ = `first {\nsecond \\`\n    call(1)\n}\n";
        let a = analyze("go", multiline);
        let open = at(multiline, "(1)");
        assert_eq!(a.partner(open), Some(open + 2));
        assert_eq!(a.scopes, [Scope { header: 0, end: 4 }]);
    }

    #[test]
    fn javascript_template_and_go_interpreted_strings_keep_escaping() {
        let js = "function f() {\n const s = `escaped \\` )`;\n g(2);\n}\n";
        for key in ["js", "ts"] {
            let a = analyze(key, js);
            assert_eq!(a.partner(at(js, ")`")), None);
            let open = at(js, "(2)");
            assert_eq!(a.partner(open), Some(open + 2));
        }
        let go = "func f() {\n _ = \"escaped \\\" (\"\n g(2)\n}\n";
        let a = analyze("go", go);
        assert_eq!(a.partner(at(go, "(\"")), None);
        let open = at(go, "(2)");
        assert_eq!(a.partner(open), Some(open + 2));
    }

    #[test]
    fn nested_rust_comments_do_not_close_the_outer_bracket() {
        let text = "( /* outer /* inner */ ) 日本 */ )";
        let first_close = at(text, ") 日本");
        let last_close = text.chars().count() - 1;
        assert_eq!(analyze("rs", text).bracket_at(0), Some((0, last_close)));
        assert_eq!(analyze("c", text).bracket_at(0), Some((0, first_close)));
        assert!(analyze("rs", "( /* /* */ )").bracket_at(0).is_none());
    }

    #[test]
    fn line_index_uses_char_positions() {
        let text = "あい\nうえお\n";
        let a = analyze("txt", text);
        assert_eq!((a.line_count(), a.line_of(5), a.line_start(1)), (3, 1, 3));
        assert_eq!(a.line(text, 1), "うえお");
        assert_eq!(a.line(text, 2), "");
        assert_eq!(a.line_col(5), (2, 3));
        assert_eq!(a.byte_of(text, 4), 10);
        assert_eq!(a.byte_of(text, 99), text.len());
        assert_eq!(analyze("txt", "").line_col(0), (1, 1));
    }

    #[test]
    fn sticky_headers_follow_nesting() {
        let text = "impl A {\n    fn f()\n    {\n        a;\n        b;\n    }\n}\n\nfn g() {\n    c;\n}\n";
        let a = analyze("rs", text);
        assert_eq!(a.scopes.iter().map(|s| s.header).collect::<Vec<_>>(), [0, 1, 8]);
        assert_eq!(sticky_lines(&a.scopes, 0, 5), Vec::<usize>::new());
        assert_eq!(sticky_lines(&a.scopes, 2, 5), [0, 1]);
        assert_eq!(sticky_lines(&a.scopes, 2, 1), [0]);
        assert_eq!(sticky_lines(&a.scopes, 7, 5), Vec::<usize>::new());
        assert_eq!(sticky_lines(&a.scopes, 9, 5), [8]);
        let python = "class A:\n    def f(self):\n        x\n        y\n\nz = 1\n";
        let a = analyze("py", python);
        assert_eq!(a.scopes, [Scope { header: 0, end: 4 }, Scope { header: 1, end: 4 }]);
    }

    #[test]
    fn indentation_is_detected() {
        assert_eq!(detect_indent("a\n\tb\n"), Some((false, None)));
        assert_eq!(detect_indent("a\n  b\n    c\n  d\n"), Some((true, Some(2))));
        assert_eq!(detect_indent("/**\n * x\n */\n"), None);
        assert_eq!(detect_indent(""), None);
    }
}
