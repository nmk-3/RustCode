//! Bounded, deliberately conservative document formatting.
//!
//! Unsupported or ambiguous syntax gets no edit rather than a guess. The
//! programming-language formatter is a layout normalizer, not a compiler's
//! full grammar-aware pretty-printer.
use crate::scan::Lang;

mod code;
mod structured;

const MAX_BYTES: usize = 1024 * 1024;
const MAX_DEPTH: usize = 128;

#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub tab_size: usize,
    pub insert_spaces: bool,
    pub trim_trailing_whitespace: bool,
    pub insert_final_newline: bool,
    pub trim_final_newlines: bool,
}

impl Options {
    fn valid(&self) -> bool {
        (1..=16).contains(&self.tab_size)
    }

    fn indent(&self, depth: usize) -> Option<String> {
        if !self.valid() || depth > MAX_DEPTH {
            return None;
        }
        Some(if self.insert_spaces {
            " ".repeat(self.tab_size * depth)
        } else {
            "\t".repeat(depth)
        })
    }
}

/// Do not normalize mixed line endings or a bare carriage return. This also
/// ensures postprocessing cannot split a CRLF pair or rewrite it as LF.
fn newline(src: &str) -> Option<&'static str> {
    let mut bytes = src.as_bytes().iter().peekable();
    let mut seen = None;
    while let Some(b) = bytes.next() {
        let eol = match b {
            b'\n' => "\n",
            b'\r' => {
                if bytes.next() != Some(&b'\n') {
                    return None;
                }
                "\r\n"
            }
            _ => continue,
        };
        if seen.is_some_and(|old| old != eol) {
            return None;
        }
        seen = Some(eol);
    }
    Some(seen.unwrap_or("\n"))
}

pub fn supported(lang: Lang) -> bool {
    code::supported(lang) || structured::supported(lang)
}

/// A complete replacement text, or no safe formatting for this document.
/// In particular a refusal is not permission to trim user text anyway.
pub fn format(lang: Lang, src: &str, options: &Options) -> Option<String> {
    if !options.valid() || src.len() > MAX_BYTES || !supported(lang) {
        return None;
    }
    let eol = newline(src)?;
    let result = if structured::supported(lang) {
        structured::format(lang, src, options)?
    } else {
        code::format(lang, src, options)?
    };
    finish_format(result, eol, options)
}

fn finish_format(mut result: String, eol: &str, options: &Options) -> Option<String> {
    if result.len() > MAX_BYTES || newline(&result)? != eol && result.contains('\n') {
        return None;
    }
    if options.trim_trailing_whitespace {
        let mut trimmed = String::with_capacity(result.len());
        for (i, line) in result.split(eol).enumerate() {
            if i != 0 {
                trimmed.push_str(eol);
            }
            trimmed.push_str(line.trim_end_matches([' ', '\t']));
        }
        result = trimmed;
    }
    if options.trim_final_newlines {
        // Retain the presence of one final newline but not extra blank lines.
        while result.ends_with(eol) && result[..result.len() - eol.len()].ends_with(eol) {
            result.truncate(result.len() - eol.len());
        }
    }
    if options.insert_final_newline && !result.ends_with(eol) {
        result.push_str(eol);
    }
    (result.len() <= MAX_BYTES).then_some(result)
}

/// Programming-language range normalization preserves physical lines;
/// strict JSON admits exact selected object/array subtrees; CSS/HTML admit
/// exact rules/start tags only when the whole proven result changes no
/// bytes outside the selection.
pub fn range_supported(lang: Lang) -> bool {
    supported(lang)
}

/// Return a replacement for precisely the requested original byte range.
/// Analyze the complete synchronized document first so indentation and
/// tokenization retain context. Never relocate a change across an endpoint.
pub fn format_range(
    lang: Lang,
    src: &str,
    options: &Options,
    requested: std::ops::Range<usize>,
) -> Option<String> {
    if !range_supported(lang)
        || !options.valid()
        || src.len() > MAX_BYTES
        || options.insert_final_newline
        || options.trim_final_newlines
        || requested.start >= requested.end
        || requested.end > src.len()
        || !src.is_char_boundary(requested.start)
        || !src.is_char_boundary(requested.end)
    {
        return None;
    }
    let eol = newline(src)?;
    // Defend the byte-oriented API too: no selection can bisect CRLF.
    if eol == "\r\n"
        && [requested.start, requested.end].iter().any(|&at| {
            at > 0
                && src.as_bytes().get(at - 1) == Some(&b'\r')
                && src.as_bytes().get(at) == Some(&b'\n')
        })
    {
        return None;
    }
    if lang == Lang::Json {
        // The strict parser validates the entire source and captures only
        // the requested object/array in its actual recursive nesting
        // context. No surrounding whitespace or line endings are changed.
        let replacement = structured::format_json_range(src, options, eol, requested.clone())?;
        if replacement == src[requested.clone()]
            || src
                .len()
                .checked_sub(requested.len())?
                .checked_add(replacement.len())?
                > MAX_BYTES
        {
            return None;
        }
        return Some(replacement);
    }
    if matches!(lang, Lang::Css | Lang::Html) {
        let formatted = finish_format(
            structured::format_layout_range(lang, src, options, eol, requested.clone())?,
            eol,
            options,
        )?;
        let prefix = &src[..requested.start];
        let suffix = &src[requested.end..];
        let end = formatted.len().checked_sub(suffix.len())?;
        // No matching prefix/suffix overlap and no edit to any unselected
        // byte. The returned replacement plus the original surrounding
        // bytes is exactly the already-proven whole-document output.
        if prefix.len() > end || !formatted.starts_with(prefix) || !formatted.ends_with(suffix) {
            return None;
        }
        let replacement = formatted.get(prefix.len()..end)?;
        return (replacement != &src[requested]).then(|| replacement.to_owned());
    }
    let formatted = format(lang, src, options)?;
    if formatted == src {
        return None;
    }
    let mut old_lines = src.split(eol);
    let mut new_lines = formatted.split(eol);
    let mut line_start = 0usize;
    let mut cursor = requested.start;
    let mut replacement = String::with_capacity(requested.len());
    loop {
        let (old, new) = match (old_lines.next(), new_lines.next()) {
            (Some(old), Some(new)) => (old, new),
            (None, None) => break,
            _ => return None, // no physical line insertion/deletion
        };
        let line_end = line_start.checked_add(old.len())?;
        // A range ending at the next line's column zero doesn't select
        // any of that line's body. Selecting just a line break is a no-op.
        if line_start < requested.end && requested.start < line_end && old != new {
            let prefix = old
                .chars()
                .zip(new.chars())
                .take_while(|(a, b)| a == b)
                .map(|(c, _)| c.len_utf8())
                .sum::<usize>();
            let suffix = old[prefix..]
                .chars()
                .rev()
                .zip(new[prefix..].chars().rev())
                .take_while(|(a, b)| a == b)
                .map(|(c, _)| c.len_utf8())
                .sum::<usize>();
            let start = line_start.checked_add(prefix)?;
            let end = line_end.checked_sub(suffix)?;
            // Even an insertion at the exclusive range end is refused.
            // A partial selected line is all-or-nothing: do not clip a
            // formatter's change or silently rewrite an unselected byte.
            if start < requested.start
                || end > requested.end
                || start == requested.end
                || start < cursor
            {
                return None;
            }
            replacement.push_str(&src[cursor..start]);
            replacement.push_str(&new[prefix..new.len() - suffix]);
            cursor = end;
            if replacement.len() > MAX_BYTES {
                return None;
            }
        }
        line_start = line_end.checked_add(eol.len())?;
    }
    replacement.push_str(&src[cursor..requested.end]);
    if replacement == src[requested.clone()]
        || src
            .len()
            .checked_sub(requested.len())?
            .checked_add(replacement.len())?
            > MAX_BYTES
    {
        return None;
    }
    Some(replacement)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_range_keeps_other_lines_and_rejects_outside_changes() {
        let options = Options {
            tab_size: 2,
            insert_spaces: true,
            trim_trailing_whitespace: false,
            insert_final_newline: false,
            trim_final_newlines: false,
        };
        let source = "fn f(){\nlet a=1;\nlet b=2;\n}\n";
        let start = source.find("let a").unwrap();
        let end = source.find("let b").unwrap();
        assert_eq!(
            format_range(Lang::Rust, source, &options, start..end).as_deref(),
            Some("  let a = 1;\n")
        );
        assert!(format_range(Lang::Rust, source, &options, start + 1..end).is_none());
        assert!(format_range(Lang::Rust, source, &options, start..start).is_none());
        let one = "let a=1; let b = 2;";
        let eq = one.find('=').unwrap();
        assert_eq!(
            format_range(Lang::Rust, one, &options, eq..eq + 2).as_deref(),
            Some(" = 1")
        );
        assert!(format_range(Lang::Rust, one, &options, eq + 1..eq + 2).is_none());
        assert_eq!(
            format_range(Lang::Json, "{\"a\":1}", &options, 0..7).as_deref(),
            Some("{\n  \"a\": 1\n}")
        );
        assert!(format_range(
            Lang::Rust,
            source,
            &Options {
                insert_final_newline: true,
                ..options
            },
            start..end
        )
        .is_none());
    }

    #[test]
    fn json_range_formats_exact_nested_container_at_actual_depth() {
        let options = Options {
            tab_size: 2,
            insert_spaces: true,
            trim_trailing_whitespace: false,
            insert_final_newline: false,
            trim_final_newlines: false,
        };
        let selected = r#"{"x":1,"x":[-0,1.230E+12345,"\uD800","a\/b","😀"]}"#;
        let src = format!(r#"{{"before":0, "target":{selected},"after":2}}"#);
        let start = src.find(selected).unwrap();
        let end = start + selected.len();
        let replacement = format_range(Lang::Json, &src, &options, start..end).unwrap();
        assert_eq!(
            replacement,
            "{\n    \"x\": 1,\n    \"x\": [\n      -0,\n      1.230E+12345,\n      \"\\uD800\",\n      \"a\\/b\",\n      \"😀\"\n    ]\n  }"
        );
        let hybrid = format!("{}{replacement}{}", &src[..start], &src[end..]);
        assert_eq!(&hybrid[..start], &src[..start]);
        assert_eq!(&hybrid[start + replacement.len()..], &src[end..]);
        assert_eq!(
            format(Lang::Json, &hybrid, &options),
            format(Lang::Json, &src, &options)
        );
        assert!(format_range(
            Lang::Json,
            &hybrid,
            &options,
            start..start + replacement.len()
        )
        .is_none());

        let src = "{\"a\":[1,2],\r\n\"b\":3}";
        let start = src.find('[').unwrap();
        let end = src.find(']').unwrap() + 1;
        let tabs = Options {
            insert_spaces: false,
            ..options
        };
        assert_eq!(
            format_range(Lang::Json, src, &tabs, start..end).as_deref(),
            Some("[\r\n\t\t1,\r\n\t\t2\r\n\t]")
        );
    }

    #[test]
    fn json_range_refuses_partial_invalid_or_oversize_selection() {
        let options = Options {
            tab_size: 2,
            insert_spaces: true,
            trim_trailing_whitespace: true,
            insert_final_newline: false,
            trim_final_newlines: false,
        };
        let src = r#"{"a": [1,2], "str":"[1,2]", "key":"😀"}"#;
        let start = src.find('[').unwrap();
        let end = src.find(']').unwrap() + 1;
        assert!(format_range(Lang::Json, src, &options, start..end).is_some());
        for range in [
            start - 1..end, // preceding space
            start..end + 1, // trailing comma
            start + 1..end,
            start..end - 1,
            start + 1..start + 2,                                 // scalar
            src.rfind('[').unwrap()..src.rfind(']').unwrap() + 1, // inside string
            1..4,                                                 // key
            src.find('😀').unwrap() + 1..src.len(),               // partial UTF-8 scalar
        ] {
            assert!(
                format_range(Lang::Json, src, &options, range.clone()).is_none(),
                "{range:?}"
            );
        }
        for src in [
            "{\"a\":[1,2],}",
            "{\"a\":[1,2]}x",
            "{\"a\":[1,2],\r\n\"b\":3\n}",
            "{\"a\":[1,2],\"b\":NaN}",
        ] {
            let start = src.find('[').unwrap();
            let end = src.find(']').unwrap() + 1;
            assert!(
                format_range(Lang::Json, src, &options, start..end).is_none(),
                "{src:?}"
            );
        }
        for options in [
            Options {
                insert_final_newline: true,
                ..options
            },
            Options {
                trim_final_newlines: true,
                ..options
            },
            Options {
                tab_size: 0,
                ..options
            },
        ] {
            assert!(format_range(Lang::Json, "[1,2]", &options, 0..5).is_none());
        }
        for src in ["{}", "[]", "true", "42", "\"x\""] {
            assert!(format_range(Lang::Json, src, &options, 0..src.len()).is_none());
        }
        let big = format!("[1,2]{}", " ".repeat(MAX_BYTES - 5));
        assert!(format_range(Lang::Json, &big, &options, 0..5).is_none());
        assert!(format_range(Lang::Html, "<p>ok</p>", &options, 0..9).is_none());
        assert_eq!(
            format_range(Lang::Css, "p{color:red}", &options, 0..12).as_deref(),
            Some("p {\n  color: red\n}")
        );
    }

    #[test]
    fn css_range_requires_one_exact_rule_and_proven_unchanged_surrounding() {
        let options = Options {
            tab_size: 2,
            insert_spaces: true,
            trim_trailing_whitespace: false,
            insert_final_newline: false,
            trim_final_newlines: false,
        };
        let selected = r#"main .card{margin:calc(1px + 2px);content:"a  b"}"#;
        let src = format!("a {{\n  color: red\n}}\n\n{selected}\n");
        let start = src.find(selected).unwrap();
        let end = start + selected.len();
        let replacement = format_range(Lang::Css, &src, &options, start..end).unwrap();
        assert_eq!(
            replacement,
            "main .card {\n  margin: calc(1px + 2px);\n  content: \"a  b\"\n}"
        );
        let hybrid = format!("{}{replacement}{}", &src[..start], &src[end..]);
        assert_eq!(
            format(Lang::Css, &src, &options).as_deref(),
            Some(hybrid.as_str())
        );
        assert_eq!(&hybrid[..start], &src[..start]);
        assert_eq!(&hybrid[start + replacement.len()..], &src[end..]);
        for range in [
            start - 1..end,
            start..end + 1,
            start + 1..end,
            start..end - 1,
            0..src.len(),
            start + 5..end,
        ] {
            assert!(
                format_range(Lang::Css, &src, &options, range.clone()).is_none(),
                "{range:?}"
            );
        }
        for other in ["a{color:red}", "a{--x: 1}", "/* comment */ a{color:red}"] {
            let src = format!("{other}\n\n{selected}\n");
            let start = src.find(selected).unwrap();
            assert!(
                format_range(Lang::Css, &src, &options, start..start + selected.len()).is_none()
            );
        }
        assert_eq!(
            format_range(Lang::Css, "a{color:red\r\n}", &options, 0..15).as_deref(),
            None
        ); // end past source
        let crlf = "a{color:red\r\n}";
        assert_eq!(
            format_range(Lang::Css, crlf, &options, 0..crlf.len()).as_deref(),
            Some("a {\r\n  color: red\r\n}")
        );
    }

    #[test]
    fn html_range_requires_exact_start_tag_and_proven_unchanged_surrounding() {
        let options = Options {
            tab_size: 2,
            insert_spaces: true,
            trim_trailing_whitespace: false,
            insert_final_newline: false,
            trim_final_newlines: false,
        };
        let selected = "<p  title = 'a  b'>";
        let src = format!(
            "<div id=\"a\">{selected}text &amp; more</p><script>const s=\"x  y\";</script></div>"
        );
        let start = src.find(selected).unwrap();
        let end = start + selected.len();
        let replacement = format_range(Lang::Html, &src, &options, start..end).unwrap();
        assert_eq!(replacement, "<p title='a  b'>");
        let hybrid = format!("{}{replacement}{}", &src[..start], &src[end..]);
        assert_eq!(
            format(Lang::Html, &src, &options).as_deref(),
            Some(hybrid.as_str())
        );
        assert_eq!(&hybrid[..start], &src[..start]);
        assert_eq!(&hybrid[start + replacement.len()..], &src[end..]);
        for range in [
            start - 1..end,
            start..end + 1,
            start + 1..end,
            start..end - 1,
            0..src.len(),
            start + 3..end,
        ] {
            assert!(
                format_range(Lang::Html, &src, &options, range.clone()).is_none(),
                "{range:?}"
            );
        }
        let opaque = "<script  type = 'text/javascript'>let x=1;</script>";
        let opaque_end = opaque.find('>').unwrap() + 1;
        assert!(format_range(Lang::Html, opaque, &options, 0..opaque_end).is_none());
        let void = "<img  src = 'a' />";
        assert_eq!(
            format_range(Lang::Html, void, &options, 0..void.len()).as_deref(),
            Some("<img src='a' />")
        );
        for src in [
            format!("<div  id = 'a'>{selected}text</p></div>"),
            format!("<div>{selected}text</div>"),
            format!("<div>{selected}text</p>\r\n\n</div>"),
        ] {
            let start = src.find(selected).unwrap();
            assert!(
                format_range(Lang::Html, &src, &options, start..start + selected.len()).is_none(),
                "{src}"
            );
        }
        assert!(format_range(
            Lang::Html,
            &src,
            &Options {
                insert_final_newline: true,
                ..options
            },
            start..end
        )
        .is_none());
    }

    #[test]
    fn options_never_override_a_refusal() {
        let options = Options {
            tab_size: 4,
            insert_spaces: true,
            trim_trailing_whitespace: true,
            insert_final_newline: true,
            trim_final_newlines: true,
        };
        assert!(format(Lang::Bash, "foo=1  ", &options).is_none());
        assert!(format(Lang::Rust, "#![allow(dead_code)]  ", &options).is_none());
        assert!(format(Lang::Json, "{}\r\n\n", &options).is_none());
        assert_eq!(
            format(Lang::Rust, "let x=1; \r\n\r\n", &options).as_deref(),
            Some("let x = 1;\r\n")
        );
        assert_eq!(
            format(Lang::Rust, "let x=1; ", &options).as_deref(),
            Some("let x = 1;\n")
        );
        assert!(format(
            Lang::Rust,
            "let x=1;",
            &Options {
                tab_size: 0,
                ..options
            }
        )
        .is_none());
    }
}
