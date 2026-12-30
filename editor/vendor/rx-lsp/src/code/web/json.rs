//! JSON-family outlines and conservative separator diagnostics.
use crate::code::{
    lex::Lexer,
    model::{Builder, File, Kind, Tk},
};
use crate::scan::Lang;

/// Keys to list; more would neither be readable nor quick.
const KEYS: usize = 5000;
/// Data on one long line has no use for an outline either.
const COLUMN: usize = 2000;

pub fn parse(src: &str) -> File {
    let mut l = Lexer::new(src);
    loop {
        l.space();
        let Some(c) = l.peek() else { break };
        match c {
            _ if l.at("//") => l.line_comment(),
            _ if l.at("/*") => l.block_comment("/*", "*/", false),
            '"' => l.quoted("\"", "\"", true, false),
            // JSON5
            '\'' => l.quoted("'", "'", true, false),
            '0'..='9' => l.number(),
            _ if c.is_alphabetic() || c == '_' || c == '$' => {
                let start = l.pos;
                let end = |c: char| !c.is_alphanumeric() && c != '_' && c != '$';
                l.pos += l.rest().find(end).unwrap_or(l.rest().len());
                l.push(Tk::Str, start);
            }
            _ => l.op(&[]),
        }
    }
    let mut b = Builder::new(src, Lang::Json, l.out, &[]);
    let mut line = 0;
    let mut n = 0;
    for i in 0..b.len() {
        let start = b.start(i) as usize;
        if b.newline_before(i) {
            line = src[..start].rfind('\n').map_or(0, |n| n + 1);
        }
        if b.kind(i) != Some(Tk::Str) || !b.is(i + 1, ":") {
            continue;
        }
        if n >= KEYS || start - line > COLUMN {
            continue;
        }
        let text = b.text(i);
        let open = usize::from(text.starts_with(['"', '\'']));
        let close = usize::from(text.len() > 1 && text.ends_with(['"', '\'']));
        let at = (b.start(i) + open as u32, b.end(i) - close as u32);
        if at.0 >= at.1 {
            continue;
        }
        n += 1;
        let value = match b.text(i + 2) {
            "{" | "[" => b.close(i + 2).min(b.len() - 1),
            "" | "," | "}" | "]" => i + 1,
            _ => i + 2,
        };
        let full = (b.start(i), b.end(value));
        let brackets = b.any(i + 2, &["{", "["]);
        let head = b.end(if brackets { i } else { value });
        let id = b.declare_span(0, Kind::Key, at);
        let s = b.sym(id);
        s.full = full;
        s.head = (full.0, head);
    }
    if let Some((span, message)) = structure_problem(&b) {
        b.file.errors.push((span, message.into()));
    }
    b.finish()
}

/// JSON, JSONC and JSON5 share one Lang value. Diagnose only errors in
/// their common object/array structure, allowing comments, trailing commas
/// and simple JSON5 keys and literals. An unsupported lexical spelling or
/// unfinished bracket structure withholds this pass rather than mistaking it
/// for an invalid value. No numeric conversion, duplicate-key policy, or
/// strict JSON-only validation is involved.
fn structure_problem(b: &Builder<'_>) -> Option<((u32, u32), &'static str)> {
    if b.len() > 32_768
        || b.src.len() > 256 * 1024
        || b.src.contains(['\u{2028}', '\u{2029}'])
        || !b.file.errors.is_empty()
        || !b.any(0, &["{", "["])
        || b.close(0) + 1 != b.len()
    {
        return None;
    }
    let quoted = |text: &str| {
        text.len() >= 2
            && (text.starts_with('"') && text.ends_with('"')
                || text.starts_with('\'') && text.ends_with('\''))
            && !text.chars().any(char::is_control)
            && text.as_bytes()[..text.len() - 1]
                .iter()
                .rev()
                .take_while(|&&b| b == b'\\')
                .count()
                % 2
                == 0
    };
    let ident = |text: &str| {
        let first = |c: u8| c.is_ascii_alphabetic() || matches!(c, b'_' | b'$');
        text.as_bytes().first().is_some_and(|&c| first(c))
            && text.bytes().all(|c| first(c) || c.is_ascii_digit())
    };
    let atom = |i| match b.kind(i) {
        Some(Tk::Str) => quoted(b.text(i)) || ident(b.text(i)),
        Some(Tk::Number) => true,
        _ => false,
    };
    let signed_atom = |i| {
        b.any(i, &["+", "-"])
            && b.end(i) == b.start(i + 1)
            && (b.kind(i + 1) == Some(Tk::Number) || b.any(i + 1, &["Infinity", "NaN"]))
    };
    // Lexical preflight applies to the entire candidate, including portions
    // following a would-be error. Leading/trailing decimal dots, escaped
    // identifier names and other unrecognized syntax are
    // outside this proof. Never report a separator error on such a document.
    if !(0..b.len()).all(|i| atom(i) || signed_atom(i) || b.any(i, &["{", "}", "[", "]", ":", ","]))
    {
        return None;
    }
    if b.file.comments.iter().any(|&(start, end)| {
        let raw = &b.src[start as usize..end as usize];
        raw.starts_with("/*") && !raw.ends_with("*/")
    }) {
        return None;
    }

    #[derive(Clone, Copy)]
    enum State {
        Key,
        Colon,
        ObjectValue,
        ObjectSeparator,
        ArrayValue,
        ArraySeparator,
    }

    let mut stack = vec![if b.is(0, "{") {
        State::Key
    } else {
        State::ArrayValue
    }];
    let mut i = 1;
    while let Some(state) = stack.last_mut() {
        if i >= b.len() {
            return None;
        }
        let text = b.text(i);
        let issue = |message| Some(((b.start(i), b.end(i)), message));
        match *state {
            State::Key if text == "}" => {
                stack.pop();
            }
            State::Key if b.kind(i) == Some(Tk::Str) => {
                *state = State::Colon;
            }
            State::Key => return issue("Expected an object key."),
            State::Colon if text == ":" => *state = State::ObjectValue,
            State::Colon => return issue("Expected ':' after the object key."),
            State::ArrayValue if text == "]" => {
                stack.pop();
            }
            State::ObjectValue | State::ArrayValue => {
                *state = if matches!(state, State::ObjectValue) {
                    State::ObjectSeparator
                } else {
                    State::ArraySeparator
                };
                if text == "{" {
                    stack.push(State::Key);
                } else if text == "[" {
                    stack.push(State::ArrayValue);
                } else if signed_atom(i) {
                    i += 1;
                } else if !atom(i) {
                    return issue("Expected a value.");
                } else if b.kind(i) == Some(Tk::Str)
                    && ident(text)
                    && !matches!(text, "true" | "false" | "null" | "Infinity" | "NaN")
                {
                    // Unquoted identifiers can be JSON5 property keys,
                    // but only the five exact literal spellings are
                    // legal value atoms in the JSON-family grammars.
                    return issue("Expected a JSON literal value.");
                }
            }
            State::ObjectSeparator if text == "}" => {
                stack.pop();
            }
            State::ArraySeparator if text == "]" => {
                stack.pop();
            }
            State::ObjectSeparator if text == "," => *state = State::Key,
            State::ArraySeparator if text == "," => *state = State::ArrayValue,
            State::ObjectSeparator | State::ArraySeparator => {
                return issue("Expected ',' between values.");
            }
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_json_family_structure_reports_exact_separators() {
        for (src, token, message) in [
            (r#"{"a" 1}"#, "1", "Expected ':' after the object key."),
            (
                r#"{"a": 1 "b":2}"#,
                r#""b""#,
                "Expected ',' between values.",
            ),
            ("[1 2]", "2", "Expected ',' between values."),
            ("{a: ,b:0}", ",", "Expected a value."),
            ("{a:}", "}", "Expected a value."),
            ("[[1], [2,,3]]", ",", "Expected a value."),
            ("{a:1,,b:2}", ",", "Expected an object key."),
            (
                "{a: undefined}",
                "undefined",
                "Expected a JSON literal value.",
            ),
            ("[true, foo]", "foo", "Expected a JSON literal value."),
            ("{a:TRUE}", "TRUE", "Expected a JSON literal value."),
            (
                r#"{"日本語": 1 "次":2}"#,
                r#""次""#,
                "Expected ',' between values.",
            ),
        ] {
            let file = parse(src);
            assert_eq!(file.errors.len(), 1, "{src:?}");
            let ((lo, hi), detail) = &file.errors[0];
            assert_eq!(&src[*lo as usize..*hi as usize], token);
            assert_eq!(detail, message);
        }
        for src in [
            "{}",
            "[]",
            "{a:'b', c:-1, d:+Infinity, e:NaN,}",
            "{undefined: 1, foo: 'foo', TRUE: true, bar: null, infinity: Infinity, False: false}",
            "[1, 2, /* inner */ 3,]",
            r#"{"a":[null,true,false], "a":2}"#,
            "{a:.5}",
            "{a:1.}",
            r#"{\u0061:1}"#,
            r#"{"x":"\"a\""}"#,
            "{élève: [1,2]}",
        ] {
            assert!(parse(src).errors.is_empty(), "{src:?}");
        }
    }
}
