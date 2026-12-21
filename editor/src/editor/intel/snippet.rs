//! LSP のスニペット(`$0`、`${1:name}`)の展開。穴は移動できないので、最初の 1 つだけを選択する。

pub struct Expanded {
    pub text: String,
    /// 展開後に選択する範囲(`text` の中の文字位置)。
    pub select: (usize, usize),
}

/// `indent` は 2 行目以降の先頭に足す字下げ。
pub fn expand(source: &str, indent: &str) -> Expanded {
    let mut out = Writer { text: String::new(), length: 0, indent, stops: Vec::new() };
    let chars: Vec<char> = source.chars().collect();
    parse(&chars, &mut 0, &mut out, 0);
    // $1 があればそこ、なければ $0、どちらもなければ末尾。
    let select = out
        .stops
        .iter()
        .filter(|s| s.0 != 0)
        .min_by_key(|s| s.0)
        .or_else(|| out.stops.iter().find(|s| s.0 == 0))
        .map_or((out.length, out.length), |s| (s.1, s.2));
    Expanded { text: out.text, select }
}

struct Writer<'a> {
    text: String,
    length: usize,
    indent: &'a str,
    /// (番号, 開始, 終了)。
    stops: Vec<(u32, usize, usize)>,
}

impl Writer<'_> {
    fn push(&mut self, c: char) {
        self.text.push(c);
        self.length += 1;
        if c == '\n' {
            self.text.push_str(self.indent);
            self.length += self.indent.chars().count();
        }
    }
}

/// `depth` が 0 より大きいときは、対応する `}` まで読む。
fn parse(chars: &[char], at: &mut usize, out: &mut Writer, depth: usize) {
    while let Some(&c) = chars.get(*at) {
        *at += 1;
        match c {
            '\\' if matches!(chars.get(*at), Some('$' | '}' | '\\')) => {
                out.push(chars[*at]);
                *at += 1;
            }
            '}' if depth > 0 => return,
            '$' => placeholder(chars, at, out, depth),
            _ => out.push(c),
        }
    }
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

fn placeholder(chars: &[char], at: &mut usize, out: &mut Writer, depth: usize) {
    let start = out.length;
    if let Some(stop) = number(chars, at) {
        out.stops.push((stop, start, start));
        return;
    }
    // 変数($TM_FILENAME など)は空にする。
    if name(chars, at) {
        return;
    }
    if chars.get(*at) != Some(&'{') {
        out.push('$');
        return;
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
                parse(chars, at, out, depth + 1);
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
                    out.push(c);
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
                            out.push(chars[*at]);
                        }
                        *at += 1;
                    }
                    '|' => break,
                    ',' => first = false,
                    _ if first => out.push(c),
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
        out.stops.push((stop, start, out.length));
    }
}

#[cfg(test)]
mod regression_tests {
    use super::*;

    #[test]
    fn deep_nesting_keeps_braces_balanced() {
        let source = "${1:${2:${3:${4:${5:${6:${7:${8:${9:X}}}}}}}}}";
        let text = expand(source, "").text;
        assert_eq!(text, "X");
    }

    #[test]
    fn choices_can_contain_escaped_separators() {
        assert_eq!(expand("${1|a\\|b,c|}", "").text, "a|b");
        assert_eq!(expand("${1|a\\,b,c|}", "").text, "a,b");
    }
}
