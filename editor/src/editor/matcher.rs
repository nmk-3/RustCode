//! 検索と置換の一致判定(大文字小文字、単語単位、正規表現)。
use regex::{Captures, Regex, RegexBuilder};

use super::line_ops::whole_word_at;

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Options {
    pub match_case: bool,
    pub whole_word: bool,
    pub regex: bool,
}

pub struct Matcher {
    regex: Regex,
    options: Options,
}

impl Matcher {
    /// 検索語が空なら Ok(None)。正規表現が正しくなければ Err。
    pub fn new(query: &str, options: &Options) -> Result<Option<Self>, String> {
        if query.is_empty() {
            return Ok(None);
        }
        let pattern = if options.regex { query.to_owned() } else { regex::escape(query) };
        let regex = RegexBuilder::new(&pattern)
            .case_insensitive(!options.match_case)
            .multi_line(true)
            .build()
            .map_err(|e| e.to_string().lines().last().unwrap_or_default().to_owned())?;
        Ok(Some(Self { regex, options: options.clone() }))
    }

    /// 長さ 0 の一致は数えない。単語単位なら、前後が単語の続きでないこと。
    fn accepts(&self, text: &str, start: usize, end: usize) -> bool {
        if start == end {
            return false;
        }
        if !self.options.whole_word {
            return true;
        }
        whole_word_at(text, start, end)
    }

    /// 重ならない一致箇所を文字インデックスの (開始, 終了) で返す。
    pub fn find_all(&self, text: &str) -> Vec<(usize, usize)> {
        let (mut byte, mut chars) = (0, 0);
        self.regex
            .find_iter(text)
            .filter(|m| self.accepts(text, m.start(), m.end()))
            .map(|m| {
                chars += text[byte..m.start()].chars().count();
                let start = chars;
                chars += m.as_str().chars().count();
                byte = m.end();
                (start, chars)
            })
            .collect()
    }

    fn expand(&self, captures: &Captures, replacement: &str, out: &mut String) {
        if self.options.regex {
            captures.expand(replacement, out);
        } else {
            out.push_str(replacement);
        }
    }

    /// バイト位置 `at` で始まる一致を置き換える文字列。
    pub fn replacement_at(&self, text: &str, at: usize, replacement: &str) -> Option<String> {
        let captures = self.regex.captures_at(text, at)?;
        let found = captures.get(0)?;
        if found.start() != at || !self.accepts(text, found.start(), found.end()) {
            return None;
        }
        if !self.options.regex {
            return Some(replacement.to_owned());
        }
        let mut out = String::new();
        captures.expand(&normalize(replacement, &self.regex), &mut out);
        Some(out)
    }

    /// すべての一致を置き換える。一致がなければ None。
    pub fn replace_all(&self, text: &str, replacement: &str) -> Option<String> {
        let normalized = self.options.regex.then(|| normalize(replacement, &self.regex));
        let replacement = normalized.as_deref().unwrap_or(replacement);
        // A missing match (including whole-word rejections) needs no copy of the document.
        let mut output = None;
        let mut last = 0;
        for captures in self.regex.captures_iter(text) {
            let Some(found) = captures.get(0) else { continue };
            if !self.accepts(text, found.start(), found.end()) {
                continue;
            }
            let out = output.get_or_insert_with(|| String::with_capacity(text.len()));
            out.push_str(&text[last..found.start()]);
            self.expand(&captures, replacement, out);
            last = found.end();
        }
        let mut out = output?;
        out.push_str(&text[last..]);
        Some(out)
    }
}

/// VS Code と同じ書き方(`$1abc`、`$&`、`\n`、`\t`)を regex クレートの書式にする。
pub(crate) fn normalize(replacement: &str, regex: &Regex) -> String {
    let names: std::collections::HashSet<_> = regex.capture_names().flatten().collect();
    let exists = |name: &str| name.parse::<usize>().map_or_else(
        |_| names.contains(name),
        |index| index < regex.captures_len(),
    );
    let mut out = String::with_capacity(replacement.len());
    let mut chars = replacement.chars().peekable();
    let mut brace_remaining = true;
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    // `$` は後で展開の記号として扱う。
                    if other == '$' {
                        out.push_str("$$");
                    } else {
                        out.push(other);
                    }
                }
                None => out.push('\\'),
            },
            '$' => match chars.peek() {
                Some('&') => {
                    chars.next();
                    out.push_str("${0}");
                }
                Some('$') => {
                    chars.next();
                    out.push_str("$$");
                }
                Some(d) if d.is_ascii_digit() => {
                    let mut number = String::new();
                    while let Some(d) = chars.next_if(char::is_ascii_digit) {
                        number.push(d);
                    }
                    if exists(&number) {
                        out.push_str("${");
                        out.push_str(&number);
                        out.push('}');
                    } else {
                        out.push_str("$$");
                        out.push_str(&number);
                    }
                }
                Some('{') if brace_remaining => {
                    let mut look = chars.clone();
                    look.next();
                    let name: String = look.by_ref().take_while(|&c| c != '}').collect();
                    if chars.clone().nth(name.chars().count() + 1) == Some('}') {
                        chars = look;
                        if exists(&name) {
                            out.push_str("${");
                            out.push_str(&name);
                            out.push('}');
                        } else {
                            out.push_str("$${");
                            out.push_str(&name.replace('$', "$$"));
                            out.push('}');
                        }
                    } else {
                        brace_remaining = false;
                        out.push_str("$$");
                    }
                }
                Some(c) if c.is_ascii_alphanumeric() || *c == '_' => {
                    let mut name = String::new();
                    while let Some(c) = chars.next_if(|c| c.is_ascii_alphanumeric() || *c == '_') {
                        name.push(c);
                    }
                    if exists(&name) {
                        out.push_str("${");
                        out.push_str(&name);
                        out.push('}');
                    } else {
                        out.push_str("$$");
                        out.push_str(&name);
                    }
                }
                _ => out.push('$'),
            },
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matcher(query: &str, match_case: bool, whole_word: bool, regex: bool) -> Matcher {
        Matcher::new(query, &Options { match_case, whole_word, regex }).unwrap().unwrap()
    }

    #[test]
    fn matches_use_char_indices() {
        let text = "日本語ABC日本abc";
        assert_eq!(matcher("abc", false, false, false).find_all(text), [(3, 6), (8, 11)]);
        assert_eq!(matcher("abc", true, false, false).find_all(text), [(8, 11)]);
        assert_eq!(matcher("日本", true, false, false).find_all(text), [(0, 2), (6, 8)]);
        assert_eq!(
            matcher("日本", true, false, false).replace_all(text, "$1").unwrap(),
            "$1語ABC$1abc"
        );
        assert!(Matcher::new("", &Options::default()).unwrap().is_none());
    }

    #[test]
    fn replace_all_preserves_rejected_matches_and_empty_result() {
        let m = matcher("cat", true, true, false);
        assert_eq!(m.replace_all("a file without a match", ""), None);
        assert_eq!(m.replace_all("cats bobcat", ""), None);
        assert_eq!(m.replace_all("cats cat bobcat", "$1"), Some("cats $1 bobcat".into()));
        assert_eq!(m.replace_all("cat", ""), Some(String::new()));
        assert_eq!(matcher("^", true, false, true).replace_all("nonempty", "x"), None);
    }

    #[test]
    fn whole_word_checks_both_sides() {
        let text = "cat concat cat_x (cat) cat";
        assert_eq!(matcher("cat", false, true, false).find_all(text), [(0, 3), (18, 21), (23, 26)]);
        // 記号で始まる検索語は、前が文字でもよい。
        assert_eq!(matcher("(a", false, true, false).find_all("f(a) f(ab)"), [(1, 3)]);
    }

    #[test]
    fn unknown_capture_refs_are_literal_but_known_optional_groups_expand() {
        let m = matcher(r"(?P<word>a)(b)?", true, false, true);
        let replacement = r"Hello ${missing} $HOME/bin $9 ${9} $word ${word} $2 $1x $$ $&";
        let expected = "Hello ${missing} $HOME/bin $9 ${9} a a  ax $ a";
        assert_eq!(m.replace_all("a", replacement).as_deref(), Some(expected));
        assert_eq!(m.replacement_at("a", 0, replacement).as_deref(), Some(expected));
        assert_eq!(m.replace_all("a", "${word").as_deref(), Some("${word"));
    }

    #[test]
    fn regex_captures_and_errors() {
        let text = "let a = 1;\nlet b = 2;\n";
        let m = matcher(r"^let (\w) = (\d)", true, false, true);
        assert_eq!(m.find_all(text), [(0, 9), (11, 20)]);
        assert_eq!(m.replace_all(text, r"$2x: $1\t$&").unwrap(), "1x: a\tlet a = 1;\n2x: b\tlet b = 2;\n");
        assert_eq!(m.replacement_at(text, 11, "$1$$").unwrap(), "b$");
        assert_eq!(m.replacement_at(text, 1, "x"), None);
        assert!(matcher("a*", true, false, true).find_all("bbb").is_empty());
        assert!(Matcher::new("(", &Options { regex: true, ..Default::default() }).is_err());
    }
}
