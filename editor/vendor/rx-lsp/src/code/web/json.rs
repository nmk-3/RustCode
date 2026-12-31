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
pub(in crate::code) const MISSING_COMMA_MESSAGE: &str = "Expected ',' between values.";

/// Keep a JSON5 decimal, including leading/trailing decimal points, or
/// hexadecimal value together. Malformed numeric suffixes remain a single
/// token so the structural pass can diagnose them without guessing a dialect.
fn number(l: &mut Lexer<'_>) {
    let start = l.pos;
    let hex = l.at("0x") || l.at("0X");
    let mut dot = false;
    loop {
        let c = l.byte(0);
        if c.is_ascii_alphanumeric() || c == b'_' {
            l.pos += 1;
            if !hex && matches!(c, b'e' | b'E') && matches!(l.byte(0), b'+' | b'-') {
                l.pos += 1;
            }
        } else if c == b'.' && !dot && !hex {
            dot = true;
            l.pos += 1;
        } else {
            break;
        }
    }
    l.push(Tk::Number, start);
}

/// A common numeric value under the permissive JSON5 grammar. No floating
/// conversion is necessary (large finite lexical numbers are still valid).
fn valid_number(text: &str) -> bool {
    if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        return !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit());
    }
    let bytes = text.as_bytes();
    let mut i = 0;
    while bytes.get(i).is_some_and(u8::is_ascii_digit) {
        i += 1;
    }
    let whole = i;
    if whole > 1 && bytes[0] == b'0' {
        return false;
    }
    let mut fraction = 0;
    if bytes.get(i) == Some(&b'.') {
        i += 1;
        let start = i;
        while bytes.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        fraction = i - start;
    }
    if whole == 0 && fraction == 0 {
        return false;
    }
    if matches!(bytes.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(bytes.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        let start = i;
        while bytes.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        if i == start {
            return false;
        }
    }
    i == bytes.len()
}

/// Numeric tokens that are still prefixes of valid JSON5 numbers. Used
/// only at the unfinished EOF of a root, never in a completed container
/// or after a separator/comment has terminated the token.
fn incomplete_number(text: &str) -> bool {
    if matches!(text, "0x" | "0X") {
        return true;
    }
    if text.starts_with("0x") || text.starts_with("0X") {
        return false;
    }
    let Some((base, exponent)) = text.split_once(['e', 'E']) else {
        return false;
    };
    valid_number(base) && matches!(exponent, "" | "+" | "-")
}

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
            '0'..='9' => number(&mut l),
            '.' if l.byte(1).is_ascii_digit() => number(&mut l),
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
/// their common single-root value and object/array structure, allowing
/// comments, trailing commas and simple JSON5 keys and literals. An
/// unsupported lexical spelling or unfinished bracket structure withholds
/// this pass rather than mistaking it for an invalid value. No numeric
/// conversion, duplicate-key policy, or strict JSON-only validation is involved.
fn structure_problem(b: &Builder<'_>) -> Option<((u32, u32), &'static str)> {
    if b.len() == 0
        || b.len() > 32_768
        || b.src.len() > 256 * 1024
        || b.src.contains(['\u{2028}', '\u{2029}'])
        || !b.file.errors.is_empty()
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
    // following a would-be error. Escaped identifier names and other
    // unrecognized syntax are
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
        RootValue,
        RootEnd,
        Key,
        Colon,
        ObjectValue,
        ObjectSeparator,
        ArrayValue,
        ArraySeparator,
    }

    // The root is a single value, which can itself be a scalar or
    // a container. Its parent frame remains after a container closes.
    let mut stack = vec![State::RootValue];
    let mut i = 0;
    while let Some(state) = stack.last_mut() {
        if i >= b.len() {
            return None;
        }
        let text = b.text(i);
        let issue = |message| Some(((b.start(i), b.end(i)), message));
        match *state {
            State::RootEnd => {
                // Highlight the first extra token (or a complete signed
                // atom) without guessing what the author intended.
                let end = if signed_atom(i) {
                    b.end(i + 1)
                } else {
                    b.end(i)
                };
                return Some((
                    (b.start(i), end),
                    "Expected end of document after the root value.",
                ));
            }
            // A single unfinished keyword is common while editing a blank
            // root. Preserve the prior incomplete-input behavior for proper
            // prefixes of ordinary JSON/JSON5 literals. A complete unknown
            // literal, or an invalid value in a completed container, is not
            // granted this exception.
            State::RootValue
                if b.len() == 1
                    && b.end(i) as usize == b.src.len()
                    && ident(text)
                    && ["true", "false", "null", "Infinity", "NaN"]
                        .iter()
                        .any(|word| text != *word && word.starts_with(text)) =>
            {
                return None;
            }
            State::RootValue
                if (b.len() == 1
                    && b.end(i) as usize == b.src.len()
                    && b.kind(i) == Some(Tk::Number)
                    && incomplete_number(text))
                    || (b.len() == 2
                        && signed_atom(i)
                        && b.end(i + 1) as usize == b.src.len()
                        && b.kind(i + 1) == Some(Tk::Number)
                        && incomplete_number(b.text(i + 1))) =>
            {
                return None;
            }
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
            State::RootValue | State::ObjectValue | State::ArrayValue => {
                *state = match *state {
                    State::RootValue => State::RootEnd,
                    State::ObjectValue => State::ObjectSeparator,
                    _ => State::ArraySeparator,
                };
                if text == "{" {
                    stack.push(State::Key);
                } else if text == "[" {
                    stack.push(State::ArrayValue);
                } else if signed_atom(i) {
                    if b.kind(i + 1) == Some(Tk::Number) && !valid_number(b.text(i + 1)) {
                        return Some(((b.start(i), b.end(i + 1)), "Invalid JSON numeric literal."));
                    }
                    i += 1;
                } else if b.kind(i) == Some(Tk::Number) && !valid_number(text) {
                    return issue("Invalid JSON numeric literal.");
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
                return issue(MISSING_COMMA_MESSAGE);
            }
        }
        i += 1;
    }
    None
}

/// Complete only the common JSON/JSONC/JSON5 literal values. The bounded
/// prefix proof deliberately has no schema, key guesses or numeric inference.
pub(super) fn completion(
    file: &File,
    src: &str,
    offset: u32,
) -> Option<super::ContextCompletion<'static>> {
    if src.len() > 256 * 1024
        || file.tokens.len() > 32_768
        || !src.is_char_boundary(offset as usize)
        || src.contains(['\u{2028}', '\u{2029}'])
        || file.comments.iter().any(|&(lo, hi)| {
            let raw = &src[lo as usize..hi as usize];
            lo <= offset
                && (offset < hi || offset == hi && (raw.starts_with("//") || !raw.ends_with("*/")))
        })
    {
        return None;
    }

    // A literal word may already exist to the cursor's right. Keep the
    // entire exact token span for InsertReplaceEdit; never consume delimiters.
    let mut n = file.tokens.partition_point(|t| t.start < offset);
    let mut current = None;
    for i in [n.checked_sub(1), Some(n)].into_iter().flatten() {
        let Some(tok) = file.tokens.get(i) else {
            continue;
        };
        if tok.start <= offset
            && offset <= tok.end
            && tok.kind == Tk::Str
            && file.text(src, i).bytes().all(|c| c.is_ascii_alphabetic())
        {
            current = Some((tok.start, tok.end));
            n = i;
            break;
        }
        if tok.start < offset && offset < tok.end {
            return None;
        }
    }
    let (start, end) = current.unwrap_or((offset, offset));
    let prefix = src.get(start as usize..offset as usize)?;
    let candidates: Vec<_> = ["true", "false", "null"]
        .into_iter()
        .filter(|s| s.starts_with(prefix))
        .collect();
    if candidates.is_empty() {
        return None;
    }
    let text = |i| file.text(src, i);
    let literal_string = |s: &str| {
        s.len() >= 2
            && (s.starts_with('"') && s.ends_with('"') || s.starts_with('\'') && s.ends_with('\''))
            && !s[1..s.len() - 1]
                .chars()
                .any(|c| c.is_control() || c == '\\' || s.starts_with(c))
    };
    let key = |s: &str| {
        literal_string(s)
            || s.as_bytes()
                .first()
                .is_some_and(|c| c.is_ascii_alphabetic() || matches!(c, b'_' | b'$'))
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'$'))
    };
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum State {
        RootValue,
        RootEnd,
        Key,
        Colon,
        ObjectValue,
        ObjectSeparator,
        ArrayValue,
        ArraySeparator,
    }
    let mut stack = vec![State::RootValue];
    let mut i = 0;
    while i < n {
        let state = stack.last_mut()?;
        let s = text(i);
        match *state {
            State::Key if s == "}" => {
                stack.pop();
            }
            State::Key if key(s) => *state = State::Colon,
            State::Colon if s == ":" => *state = State::ObjectValue,
            State::ArrayValue if s == "]" => {
                stack.pop();
            }
            State::RootValue | State::ObjectValue | State::ArrayValue => {
                *state = match *state {
                    State::RootValue => State::RootEnd,
                    State::ObjectValue => State::ObjectSeparator,
                    _ => State::ArraySeparator,
                };
                match s {
                    "{" => stack.push(State::Key),
                    "[" => stack.push(State::ArrayValue),
                    "true" | "false" | "null" | "Infinity" | "NaN" => {}
                    "+" | "-"
                        if i + 1 < n
                            && file.tokens[i].end == file.tokens[i + 1].start
                            && (matches!(text(i + 1), "Infinity" | "NaN")
                                || file.tokens[i + 1].kind == Tk::Number
                                    && valid_number(text(i + 1))) =>
                    {
                        i += 1;
                    }
                    _ if file.tokens[i].kind == Tk::Number && valid_number(s)
                        || literal_string(s) => {}
                    _ => return None,
                }
            }
            State::ObjectSeparator if s == "}" => {
                stack.pop();
            }
            State::ArraySeparator if s == "]" => {
                stack.pop();
            }
            State::ObjectSeparator if s == "," => *state = State::Key,
            State::ArraySeparator if s == "," => *state = State::ArrayValue,
            _ => return None,
        }
        if stack.len() > 128 {
            return None;
        }
        i += 1;
    }
    // Do not mistake an identifier for a key or suggest a literal after an
    // already complete value. For an exact suffix, require the next token
    // to be a separator/end that can actually follow this value.
    let next = n + usize::from(current.is_some());
    let separator = text(next);
    let permitted = match stack.last()? {
        State::RootValue => separator.is_empty(),
        State::ObjectValue => matches!(separator, "" | "," | "}"),
        State::ArrayValue => matches!(separator, "" | "," | "]"),
        _ => false,
    };
    permitted.then_some(super::ContextCompletion {
        start,
        end,
        candidates,
        kind: 14,
        detail: None,
    })
}

/// Suggest an observed property name from the preceding, directly adjacent
/// object in the same array. This is deliberately not JSON Schema. The
/// narrower strict-JSON proof both rejects unsupported dialect constructs
/// and confirms the containing object/key positions before any suggestion.
pub(super) fn key_completion<'a>(
    file: &File,
    src: &'a str,
    offset: u32,
) -> Option<super::ContextCompletion<'a>> {
    const BYTES: usize = 64 * 1024;
    const TOKENS: usize = 8192;
    if src.len() > BYTES
        || file.tokens.len() > TOKENS
        || !src.is_char_boundary(offset as usize)
        || src.contains(['\u{2028}', '\u{2029}'])
    {
        return None;
    }
    let n = file
        .tokens
        .partition_point(|t| t.start < offset)
        .checked_sub(1)?;
    let tok = file.tokens[n];
    if tok.kind != Tk::Str
        || !(tok.start < offset && offset < tok.end)
        || file.text(src, n + 1) != ":"
    {
        return None;
    }
    let plain_key = |i: usize| {
        let text = file.text(src, i);
        let body = text.strip_prefix('"')?.strip_suffix('"')?;
        (!body
            .chars()
            .any(|c| c.is_control() || matches!(c, '"' | '\\')))
        .then_some(body)
    };
    plain_key(n)?;
    let mate = |i: usize| {
        let m = *file.mate.get(i)?;
        (m != crate::code::model::NONE).then_some(m as usize)
    };
    let mut i = n;
    let object = loop {
        i = i.checked_sub(1)?;
        match file.text(src, i) {
            "}" | "]" => i = mate(i)?.min(i),
            "{" => break i,
            "[" => return None,
            _ => {}
        }
    };
    let object_end = mate(object)?;
    if file.text(src, object_end) != "}" || object_end <= n {
        return None;
    }
    // Require an immediately preceding *object*, not another element type
    // or a non-adjacent object elsewhere in the document.
    let split = object.checked_sub(1)?;
    if file.text(src, split) != "," {
        return None;
    }
    let sibling_end = split.checked_sub(1)?;
    if file.text(src, sibling_end) != "}" {
        return None;
    }
    let sibling = mate(sibling_end)?;
    if sibling >= sibling_end || file.text(src, sibling) != "{" {
        return None;
    }
    // Prove the actual containing array of both object literals. Skip
    // complete previous sibling values, but never cross an object opener.
    let mut i = sibling;
    let array = loop {
        i = i.checked_sub(1)?;
        match file.text(src, i) {
            "}" | "]" => i = mate(i)?.min(i),
            "[" => break i,
            "{" => return None,
            _ => {}
        }
    };
    if mate(array)? <= object_end {
        return None;
    }
    // Only an explicit quoted key in adjacent array objects triggers this
    // bounded strict parse. No retained DOM, dialect assumption or schema.
    serde_json::from_str::<serde_json::Value>(src).ok()?;
    // Strict JSON was checked above. Walk only immediate keys, skipping
    // paired nested values. Keep names exact and reject escaped/duplicate
    // object keys rather than decode or infer their meaning.
    let keys = |open: usize, close: usize| -> Option<Vec<(usize, &'a str)>> {
        let mut out = Vec::new();
        let mut used = std::collections::HashSet::new();
        let mut i = open + 1;
        while i < close {
            if file.tokens.get(i)?.kind != Tk::Str || file.text(src, i + 1) != ":" {
                return None;
            }
            let name = plain_key(i)?;
            if !used.insert(name) || out.len() >= 128 {
                return None;
            }
            out.push((i, name));
            i += 2;
            if matches!(file.text(src, i), "{" | "[") {
                i = mate(i)? + 1;
            } else {
                // The lexer represents a leading minus as a separate token.
                if file.text(src, i) == "-" {
                    i += 1;
                }
                i += 1;
            }
            if i == close {
                break;
            }
            if file.text(src, i) != "," {
                return None;
            }
            i += 1;
        }
        (i == close).then_some(out)
    };
    let current = keys(object, object_end)?;
    if !current.iter().any(|&(i, _)| i == n) {
        return None;
    }
    let observed = keys(sibling, sibling_end)?;
    let start = tok.start + 1;
    let end = tok.end - 1;
    let prefix = src.get(start as usize..offset as usize)?;
    let candidates = observed
        .into_iter()
        .filter_map(|(_, name)| {
            (!name.is_empty()
                && name.starts_with(prefix)
                && !current.iter().any(|&(i, old)| i != n && old == name))
            .then_some(name)
        })
        .collect();
    Some(super::ContextCompletion {
        start,
        end,
        candidates,
        kind: 10,
        detail: Some("Observed in preceding array object; not a schema"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_root_requires_exactly_one_complete_value() {
        for src in [
            "null",
            "true",
            "false",
            "0",
            "-0",
            "-123.45",
            "1e+1000",
            r#""hello""#,
            r#""🌱日本語""#,
            r#""escaped \" quote""#,
            "{}",
            "[]",
            r#"{"nested":[1,true,null]}"#,
            "+Infinity",
            "-Infinity",
            "NaN",
            "-NaN",
            "+0xA",
            "-0Xf",
            ".5",
            "-.5",
            "1.",
            "1.e-3",
            "'single'",
            "/* prefix */ true // suffix",
            "{a:1,}",
            "[1,2,]",
        ] {
            assert!(parse(src).errors.is_empty(), "{src:?}");
        }
        for (src, span, message) in [
            ("01", "01", "Invalid JSON numeric literal."),
            ("-0b10", "-0b10", "Invalid JSON numeric literal."),
            ("0x ", "0x", "Invalid JSON numeric literal."),
            ("+001.5", "+001.5", "Invalid JSON numeric literal."),
            ("1e+ ", "1e+", "Invalid JSON numeric literal."),
            ("-1e ", "-1e", "Invalid JSON numeric literal."),
            (
                "1e+ /* terminated */",
                "1e+",
                "Invalid JSON numeric literal.",
            ),
            ("1_000", "1_000", "Invalid JSON numeric literal."),
            ("undefined", "undefined", "Expected a JSON literal value."),
            ("foo", "foo", "Expected a JSON literal value."),
            ("TRUE", "TRUE", "Expected a JSON literal value."),
            ("tru ", "tru", "Expected a JSON literal value."),
            (
                "true false",
                "false",
                "Expected end of document after the root value.",
            ),
            (
                "null,",
                ",",
                "Expected end of document after the root value.",
            ),
            (
                "[1] [2]",
                "[",
                "Expected end of document after the root value.",
            ),
            (
                "{} null",
                "null",
                "Expected end of document after the root value.",
            ),
            (
                r#""🌱" "next""#,
                r#""next""#,
                "Expected end of document after the root value.",
            ),
            (
                "1 -2",
                "-2",
                "Expected end of document after the root value.",
            ),
            ("1,2", ",", "Expected end of document after the root value."),
            (
                "// prefix\ntrue /* comment */ false",
                "false",
                "Expected end of document after the root value.",
            ),
            (",", ",", "Expected a value."),
        ] {
            let f = parse(src);
            assert_eq!(f.errors.len(), 1, "{src:?}: {:?}", f.errors);
            let ((lo, hi), detail) = &f.errors[0];
            assert_eq!(&src[*lo as usize..*hi as usize], span, "{src}");
            assert_eq!(detail, message, "{src}");
            if src == "[1] [2]" {
                assert_eq!(*lo, 4);
            }
        }
        // Preserve conservative refusals for incomplete or unsupported
        // spellings, including escaped identifier names.
        for src in [
            "",
            "  ",
            "// just a comment",
            "/* unfinished",
            "true /* unfinished",
            "tru",
            "fal",
            "nul",
            "Infinit",
            "Na",
            "0x",
            "0X",
            "-0x",
            "1e",
            "1e+",
            "-1e-",
            "1.e",
            r#""unfinished"#,
            "-",
            "+.",
            r#"\u0061"#,
            r#"{} \u0061"#,
            "{élève:1}",
            "\u{2028}true",
            r#""line\"#,
            "true 🌱",
        ] {
            assert!(parse(src).errors.is_empty(), "{src:?}");
        }
        // Existing bracket diagnostics must not be replaced by a second,
        // misleading root/value error when the next structure is unfinished.
        for src in ["[1", "{} [", "{a:"] {
            let f = parse(src);
            assert_eq!(f.errors.len(), 1, "{src}: {:?}", f.errors);
            assert!(f.errors[0].1.contains("閉じられていません"), "{src}");
        }
        assert!(parse(&format!("{}true false", " ".repeat(256 * 1024)))
            .errors
            .is_empty());
        assert!(parse(&format!("[{}0] true", "0,".repeat(16_384)))
            .errors
            .is_empty());
    }

    #[test]
    fn json_numbers_do_not_require_strict_json_spelling() {
        for src in [
            "[0, 1, -0, -123.45, 1e+1000, 1.e-3, .5, +.5, -0xA, 0Xf, 1.]",
            "{a: 0.01, b: +Infinity, c: -NaN, d: 2e-3}",
        ] {
            assert!(parse(src).errors.is_empty(), "{src}");
        }
        for (src, span) in [
            ("[01]", "01"),
            ("[-001.5]", "-001.5"),
            ("[+0b10]", "+0b10"),
            ("[0x]", "0x"),
            ("[123abc]", "123abc"),
            ("[1_000]", "1_000"),
            ("[1e+]", "1e+"),
            ("[1.e]", "1.e"),
        ] {
            let file = parse(src);
            assert_eq!(file.errors.len(), 1, "{src}: {:?}", file.errors);
            let ((start, end), message) = &file.errors[0];
            assert_eq!(&src[*start as usize..*end as usize], span);
            assert_eq!(message, "Invalid JSON numeric literal.");
        }
        let f = parse("[.5 1.]");
        assert_eq!(f.errors[0].1, "Expected ',' between values.");
    }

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
