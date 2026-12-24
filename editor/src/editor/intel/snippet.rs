//! LSP のスニペット(`$0`、`${1:name}`)の展開。穴は移動できないので、最初の 1 つだけを選択する。

const MAX_SNIPPET_BYTES: usize = 1024 * 1024;

pub struct Expanded {
    pub text: String,
    /// 展開後に選択する範囲(`text` の中の文字位置)。
    pub select: (usize, usize),
}

/// `indent` は 2 行目以降の先頭に足す字下げ。
pub fn expand(source: &str, indent: &str) -> Option<Expanded> {
    expand_with_limit(source, indent, MAX_SNIPPET_BYTES)
}

// Budget both the parser input and the actual UTF-8 output, including auto-indentation.
// Reject the entire completion rather than inserting partial text or applying its extra edits.
fn expand_with_limit(source: &str, indent: &str, limit: usize) -> Option<Expanded> {
    if source.len() > limit {
        return None;
    }
    let mut out = Writer { text: String::new(), length: 0, indent, indent_chars: None, limit, best_stop: None };
    let chars: Vec<char> = source.chars().collect();
    parse(&chars, &mut 0, &mut out, 0)?;
    let select = out.best_stop.map_or((out.length, out.length), |(_, start, end)| (start, end));
    Some(Expanded { text: out.text, select })
}

struct Writer<'a> {
    text: String,
    length: usize,
    indent: &'a str,
    indent_chars: Option<usize>,
    limit: usize,
    best_stop: Option<(u32, usize, usize)>,
}

impl Writer<'_> {
    // The first smallest positive stop wins, falling back to the first $0.
    fn stop(&mut self, number: u32, start: usize) {
        if self.best_stop.is_none_or(|(best, _, _)| number != 0 && (best == 0 || number < best)) {
            self.best_stop = Some((number, start, self.length));
        }
    }

    fn push(&mut self, c: char) -> Option<()> {
        let newline = c == '\n';
        let added = c.len_utf8().checked_add(if newline { self.indent.len() } else { 0 })?;
        if added > self.limit - self.text.len() {
            return None;
        }
        self.text.push(c);
        self.length += 1;
        if newline {
            self.text.push_str(self.indent);
            self.length += *self.indent_chars.get_or_insert_with(|| self.indent.chars().count());
        }
        Some(())
    }
}

/// `depth` が 0 より大きいときは、対応する `}` まで読む。
fn parse(chars: &[char], at: &mut usize, out: &mut Writer, depth: usize) -> Option<()> {
    while let Some(&c) = chars.get(*at) {
        *at += 1;
        match c {
            '\\' if matches!(chars.get(*at), Some('$' | '}' | '\\')) => {
                out.push(chars[*at])?;
                *at += 1;
            }
            '}' if depth > 0 => return Some(()),
            '$' => placeholder(chars, at, out, depth)?,
            _ => out.push(c)?,
        }
    }
    Some(())
}

fn number(chars: &[char], at: &mut usize) -> Option<u32> {
    let mut value: Option<u32> = None;
    while let Some(digit) = chars.get(*at).and_then(|c| c.to_digit(10)) {
        value = Some(value.unwrap_or(0).saturating_mul(10).saturating_add(digit));
        *at += 1;
    }
    value
}

fn name(chars: &[char], at: &mut usize) -> bool {
    let start = *at;
    while chars.get(*at).is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_') {
        *at += 1;
    }
    *at > start
}

fn placeholder(chars: &[char], at: &mut usize, out: &mut Writer, depth: usize) -> Option<()> {
    let start = out.length;
    if let Some(stop) = number(chars, at) {
        out.stop(stop, start);
        return Some(());
    }
    // 変数($TM_FILENAME など)は空にする。
    if name(chars, at) {
        return Some(());
    }
    if chars.get(*at) != Some(&'{') {
        out.push('$')?;
        return Some(());
    }
    *at += 1;
    let stop = number(chars, at);
    if stop.is_none() {
        name(chars, at);
    }
    match chars.get(*at) {
        Some(':') => {
            *at += 1;
            // 深すぎる入れ子は、そのまま文字として読む。
            if depth < 8 {
                parse(chars, at, out, depth + 1)?;
            } else {
                let mut open = 0;
                while let Some(&c) = chars.get(*at) {
                    *at += 1;
                    match c {
                        '}' if open == 0 => break,
                        '}' => open -= 1,
                        '{' => open += 1,
                        _ => {}
                    }
                    out.push(c)?;
                }
            }
        }
        Some('|') => {
            // 選択肢は最初のものを入れる。
            *at += 1;
            let mut first = true;
            while let Some(&c) = chars.get(*at) {
                *at += 1;
                match c {
                    '\\' if matches!(chars.get(*at), Some(',' | '|' | '\\')) => {
                        if first {
                            out.push(chars[*at])?;
                        }
                        *at += 1;
                    }
                    '|' => break,
                    ',' => first = false,
                    _ if first => out.push(c)?,
                    _ => {}
                }
            }
            if chars.get(*at) == Some(&'}') {
                *at += 1;
            }
        }
        Some('}') => *at += 1,
        _ => {
            // 解釈できない形は読み飛ばす。
            while chars.get(*at).is_some_and(|&c| c != '}') {
                *at += 1;
            }
            *at += 1;
        }
    }
    if let Some(stop) = stop {
        out.stop(stop, start);
    }
    Some(())
}

#[cfg(test)]
mod regression_tests {
    use super::*;

    #[test]
    fn deep_nesting_keeps_braces_balanced() {
        let source = "${1:${2:${3:${4:${5:${6:${7:${8:${9:X}}}}}}}}}";
        let text = expand(source, "").unwrap().text;
        assert_eq!(text, "X");
    }

    #[test]
    fn budget_counts_utf8_and_inserted_indent() {
        assert_eq!(expand_with_limit("字\n", "  ", 6).unwrap().text, "字\n  ");
        assert!(expand_with_limit("字\n", "  ", 5).is_none());
        assert!(expand_with_limit("$0", "", 1).is_none());
        assert_eq!(expand("\n$0", "　").unwrap().select, (2, 2));
        assert_eq!(expand("$0${2:a}${1:名前}$1$0", "").unwrap().select, (1, 3));
    }

    #[test]
    fn choices_can_contain_escaped_separators() {
        assert_eq!(expand("${1|a\\|b,c|}", "").unwrap().text, "a|b");
        assert_eq!(expand("${1|a\\,b,c|}", "").unwrap().text, "a,b");
    }
}
