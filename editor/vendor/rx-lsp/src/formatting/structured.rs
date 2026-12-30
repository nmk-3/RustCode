//! Formatting for structured data. No AST round-trip: literal spellings,
//! duplicate keys and member order must survive unchanged.
use super::{newline, Options};
use crate::scan::Lang;
use std::ops::Range;

#[path = "css.rs"]
mod css;
#[path = "html.rs"]
mod html;

const MAX_INPUT: usize = 1024 * 1024;
const MAX_OUTPUT: usize = MAX_INPUT;
const MAX_DEPTH: usize = 128;

pub(super) fn supported(lang: Lang) -> bool {
    matches!(lang, Lang::Json | Lang::Css | Lang::Html)
}

pub(super) fn format(lang: Lang, src: &str, options: &Options) -> Option<String> {
    if !supported(lang) {
        return None;
    }
    let indent = options.indent(1)?;
    let eol = newline(src)?;
    match lang {
        Lang::Json => format_json(src, &indent, eol),
        Lang::Css => css::format_css(src, &indent, eol),
        Lang::Html => html::format_html(src, eol, options),
        _ => None,
    }
}

/// CSS/HTML range proof: return the whole formatting result only for a
/// parser-confirmed qualified rule or ordinary/void start-tag span. The
/// caller must still establish exact equality of all bytes outside range.
pub(super) fn format_layout_range(
    lang: Lang,
    src: &str,
    options: &Options,
    eol: &str,
    requested: Range<usize>,
) -> Option<String> {
    let indent = options.indent(1)?;
    match lang {
        Lang::Css => css::format_css_range(src, &indent, eol, requested),
        Lang::Html => html::format_html_range(src, eol, options, requested),
        _ => None,
    }
}

fn whitespace(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n')
}

fn format_json(src: &str, indent: &str, eol: &str) -> Option<String> {
    parse_json(src, indent, eol, None).map(|(text, _)| text)
}

/// Capture only an exact object/array span while validating the entire
/// original document. The parent's indentation/depth is computed by the
/// normal JSON formatter, not guessed from selected text in isolation.
pub(super) fn format_json_range(
    src: &str,
    options: &Options,
    eol: &str,
    requested: Range<usize>,
) -> Option<String> {
    let indent = options.indent(1)?;
    let (text, captured) = parse_json(src, &indent, eol, Some(requested))?;
    Some(text.get(captured?)?.to_owned())
}

fn parse_json(
    src: &str,
    indent: &str,
    eol: &str,
    selection: Option<Range<usize>>,
) -> Option<(String, Option<Range<usize>>)> {
    if src.len() > MAX_INPUT
        || indent.is_empty()
        || indent.len() > 16
        || !(indent == "\t" || indent.bytes().all(|b| b == b' '))
        || !matches!(eol, "\n" | "\r\n")
    {
        return None;
    }
    let mut parser = Parser {
        src,
        pos: 0,
        out: String::with_capacity(src.len()),
        indent,
        eol,
        selection,
        captured: None,
    };
    parser.value(0)?;
    let trailing = parser.pos;
    parser.space();
    if parser.pos != src.len() {
        return None;
    }
    // Normalize trailing JSON whitespace but keep one final EOL if one was
    // present. LSP's explicit final-newline options are handled separately.
    if src[trailing..].contains(['\r', '\n']) {
        parser.push(eol)?;
    }
    Some((parser.out, parser.captured))
}

struct Parser<'a> {
    src: &'a str,
    pos: usize,
    out: String,
    indent: &'a str,
    eol: &'a str,
    selection: Option<Range<usize>>,
    captured: Option<Range<usize>>,
}

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.src.as_bytes().get(self.pos).copied()
    }

    fn take(&mut self, b: u8) -> bool {
        if self.peek() == Some(b) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn space(&mut self) {
        while self.peek().is_some_and(whitespace) {
            self.pos += 1;
        }
    }

    fn push(&mut self, text: &str) -> Option<()> {
        if text.len() > MAX_OUTPUT.saturating_sub(self.out.len()) {
            return None;
        }
        self.out.push_str(text);
        Some(())
    }

    fn newline(&mut self, depth: usize) -> Option<()> {
        self.push(self.eol)?;
        for _ in 0..depth {
            self.push(self.indent)?;
        }
        Some(())
    }

    fn value(&mut self, depth: usize) -> Option<()> {
        self.space();
        match self.peek()? {
            b'{' | b'[' => self.container(depth),
            b'"' => self.string(),
            b'-' | b'0'..=b'9' => self.number(),
            b't' => self.literal("true"),
            b'f' => self.literal("false"),
            b'n' => self.literal("null"),
            _ => None,
        }
    }

    fn literal(&mut self, word: &str) -> Option<()> {
        if !self.src[self.pos..].starts_with(word) {
            return None;
        }
        self.pos += word.len();
        self.push(word)
    }

    fn container(&mut self, depth: usize) -> Option<()> {
        if depth >= MAX_DEPTH {
            return None;
        }
        let start = self.pos;
        let output_start = self.out.len();
        let object = self.take(b'{');
        let close = if object {
            self.push("{")?;
            b'}'
        } else {
            if !self.take(b'[') {
                return None;
            }
            self.push("[")?;
            b']'
        };
        self.space();
        if !self.take(close) {
            loop {
                self.newline(depth + 1)?;
                if object {
                    self.string()?;
                    self.space();
                    if !self.take(b':') {
                        return None;
                    }
                    self.push(": ")?;
                }
                self.value(depth + 1)?;
                self.space();
                if self.take(close) {
                    break;
                }
                if !self.take(b',') {
                    return None;
                }
                self.push(",")?;
                self.space();
            }
            self.newline(depth)?;
        }
        self.push(if object { "}" } else { "]" })?;
        if self
            .selection
            .as_ref()
            .is_some_and(|range| range.start == start && range.end == self.pos)
        {
            self.captured = Some(output_start..self.out.len());
        }
        Some(())
    }

    fn string(&mut self) -> Option<()> {
        let start = self.pos;
        if !self.take(b'"') {
            return None;
        }
        loop {
            let b = self.peek()?;
            self.pos += 1;
            match b {
                b'"' => {
                    let src = self.src;
                    return self.push(&src[start..self.pos]);
                }
                0..=0x1f => return None,
                b'\\' => {
                    let escaped = self.peek()?;
                    self.pos += 1;
                    match escaped {
                        b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => {}
                        // Preserve the exact four hexadecimal digits. The
                        // JSON grammar permits even unpaired surrogate
                        // escapes; no conversion into a scalar or replacement
                        // character is needed to reformat surrounding space.
                        b'u' => self.hex4()?,
                        _ => return None,
                    }
                }
                _ => {}
            }
        }
    }

    fn hex4(&mut self) -> Option<()> {
        for _ in 0..4 {
            if !self.peek()?.is_ascii_hexdigit() {
                return None;
            }
            self.pos += 1;
        }
        Some(())
    }

    fn digits(&mut self) -> Option<()> {
        let start = self.pos;
        while self.peek().is_some_and(|b| b.is_ascii_digit()) {
            self.pos += 1;
        }
        (self.pos != start).then_some(())
    }

    fn number(&mut self) -> Option<()> {
        let start = self.pos;
        self.take(b'-');
        if !self.take(b'0') {
            if !matches!(self.peek(), Some(b'1'..=b'9')) {
                return None;
            }
            self.digits()?;
        }
        if self.take(b'.') {
            self.digits()?;
        }
        if self.take(b'e') || self.take(b'E') {
            if !self.take(b'+') {
                self.take(b'-');
            }
            self.digits()?;
        }
        let src = self.src;
        self.push(&src[start..self.pos])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pretty(input: &str) -> Option<String> {
        format_json(input, "  ", "\n")
    }

    #[test]
    fn preserves_exact_values_duplicate_keys_and_order() {
        let input =
            r#"{ "a":-0, "a":1.230E+12345,"😀":["\uD83D\uDE00","a\/b",true,false,null,{},[]] }"#;
        let output = pretty(input).unwrap();
        let expected = "{\n  \"a\": -0,\n  \"a\": 1.230E+12345,\n  \"😀\": [\n    \"\\uD83D\\uDE00\",\n    \"a\\/b\",\n    true,\n    false,\n    null,\n    {},\n    []\n  ]\n}";
        assert_eq!(output, expected);
        assert_eq!(pretty(&output).unwrap(), output);
    }

    #[test]
    fn primitive_and_empty_roots() {
        for input in [
            "{}",
            "[]",
            "null",
            "true",
            "false",
            "42",
            "1e99999",
            "\"😀\"",
            "\"\\uD800\"",
            "\"\\uDC00\"",
            "\"\\uD800\\u0041\"",
        ] {
            assert_eq!(pretty(input).as_deref(), Some(input));
        }
    }

    #[test]
    fn preserves_line_endings_and_final_newline_presence() {
        let input = "[1,\r\n2]\r\n\t";
        let output = format_json(input, "\t", "\r\n").unwrap();
        assert_eq!(output, "[\r\n\t1,\r\n\t2\r\n]\r\n");
        assert_eq!(format_json(&output, "\t", "\r\n").unwrap(), output);
        assert_eq!(pretty("[1,2]  ").unwrap(), "[\n  1,\n  2\n]");
    }

    #[test]
    fn malformed_json_and_non_json_are_refused() {
        for input in [
            "",
            " ",
            "[]x",
            "null true",
            "{x:1}",
            "{\"x\":1,}",
            "[1,]",
            "[,]",
            "[1 2]",
            "{\"x\" 1}",
            "{\"x\":}",
            "/*comment*/{}",
            "//comment\n{}",
            "{'x':3}",
            "[NaN]",
            "[Infinity]",
            "01",
            "-01",
            ".2",
            "1.",
            "1e",
            "1e+",
            "-",
            "+1",
            "\"unclosed",
            "\"bad\nstring\"",
            "\"\\x41\"",
            "\"\\u00xz\"",
            "\u{feff}{}",
            "\u{a0}{}",
        ] {
            assert!(pretty(input).is_none(), "{input:?}");
        }
    }

    #[test]
    fn limits_depth_size_and_amplification() {
        let allowed = format!("{}0{}", "[".repeat(MAX_DEPTH), "]".repeat(MAX_DEPTH));
        assert!(pretty(&allowed).is_some());
        let denied = format!(
            "{}0{}",
            "[".repeat(MAX_DEPTH + 1),
            "]".repeat(MAX_DEPTH + 1)
        );
        assert!(pretty(&denied).is_none());
        let oversized = format!("\"{}\"", "x".repeat(MAX_INPUT));
        assert!(pretty(&oversized).is_none());
        // Small, legal input whose requested indentation would make a large
        // edit. Refuse the whole document; never send partial output.
        let wide = format!(
            "{}{}0{}",
            "[".repeat(127),
            "0,".repeat(2048),
            "]".repeat(127)
        );
        assert!(wide.len() < MAX_INPUT);
        assert!(format_json(&wide, "                ", "\r\n").is_none());
        assert!(format_json("{}", "", "\n").is_none());
        assert!(format_json("{}", "x", "\n").is_none());
        assert!(format_json("{}", " ", "x").is_none());
    }
}
