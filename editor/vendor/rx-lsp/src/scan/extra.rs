//! Language-specific delimiters and calls that don't use the first argument.
use super::{Flavor, Lang, Pattern, Scanner};
use Lang::*;

pub(super) fn cpp_constructor(name: &str) -> Option<&'static str> {
    // std::regex variable("...") and std::regex variable{"..."}
    let before = name.trim_end_matches(|c: char| c.is_alphanumeric() || c == '_');
    if before.is_empty() || !before.ends_with(char::is_whitespace) {
        return None;
    }
    let ty = before
        .trim_end()
        .rsplit(|c: char| !c.is_alphanumeric() && !matches!(c, ':' | '_'))
        .next()?;
    matches!(ty, "std::regex" | "std::wregex" | "regex" | "wregex").then_some("std::regex")
}

impl Scanner {
    // Advance only at tokens outside quotes and comments. A comma in a
    // nested call such as Regex.IsMatch(get(i,j), @"...") isn't a separator.
    pub(super) fn argument(&mut self, lang: Lang, prefix: &str, c: char) -> Option<&'static str> {
        let current = self.argument.take();
        for slot in &mut self.second {
            let Some((api, depth)) = slot else { continue };
            match c {
                '(' | '[' | '{' => *depth += 1,
                ')' | ']' | '}' if *depth == 0 => *slot = None,
                ')' | ']' | '}' => *depth -= 1,
                ',' if *depth == 0 => {
                    self.argument = Some(*api);
                    *slot = None
                }
                _ => {}
            }
        }
        if c == '(' || (lang == Cpp && c == '{') {
            if let Some(api) = super::call(lang, prefix) {
                if api == "regcomp" || api.starts_with("Regex.") || api.starts_with("string.") {
                    if let Some(slot) = self.second.iter_mut().find(|s| s.is_none()) {
                        *slot = Some((api, 0))
                    }
                } else {
                    self.argument = Some(api)
                }
            }
        }
        current
    }
}

pub(super) fn slash_allowed(prefix: &str) -> bool {
    let s = prefix.trim_end();
    s.is_empty()
        || s.ends_with([
            '=', '~', '(', '{', '[', ',', ':', '!', '?', ';', '>', '|', '&',
        ])
        || matches!(
            s.rsplit(|c: char| !c.is_alphanumeric() && c != '_').next(),
            Some("if" | "unless" | "return" | "when" | "case" | "while")
        )
}

pub(super) fn interpolated(lang: Lang, body: &str, quote: u8, raw: bool) -> bool {
    match lang {
        Ruby if quote != b'\'' => body.contains("#{"),
        Swift if quote == b'"' && raw => body.contains(r"\#("),
        Swift if quote == b'"' => {
            let mut bytes = body.bytes();
            while let Some(b) = bytes.next() {
                if b == b'\\' && bytes.next() == Some(b'(') {
                    return true;
                }
            }
            false
        }
        Php if quote == b'\'' => false,
        Php | Kotlin => body.match_indices('$').any(|(i, _)| {
            body[i + 1..].starts_with(|c: char| c == '{' || c == '_' || c.is_alphabetic())
        }),
        _ => false,
    }
}

// A PHP argument contains both the delimiters and trailing PCRE modifiers.
// A paired delimiter may enclose nested copies, e.g. '{x{1,4}}i'.
pub(super) fn php_pattern(mut p: Pattern<'_>) -> Pattern<'_> {
    let value = p.body.trim_start();
    let Some(i) = delimiter_end(value, true) else {
        p.flavor = Flavor::MissingDelimiter;
        return p;
    };
    p.start += p.body.len() - value.len() + 1;
    p.body = &value[1..i];
    p.flags = &value[i + 1..];
    if !p.flags.is_empty() {
        p.flags_start = p.start + i
    }
    p.verbose = p.flags.contains('x');
    p
}

// Ruby %r and PHP preg_* use paired or single-character delimiters.
pub(super) fn delimiter_end(value: &str, php: bool) -> Option<usize> {
    let open = *value.as_bytes().first()?;
    if !open.is_ascii_punctuation() || open == b'\\' {
        return None;
    }
    let end = match open {
        b'(' => b')',
        b'[' => b']',
        b'{' => b'}',
        b'<' => b'>',
        _ => open,
    };
    let mut bytes = value.bytes().enumerate().skip(1).peekable();
    let mut depth = 1;
    while let Some((i, b)) = bytes.next() {
        if b == b'\\' {
            // Two PHP source backslashes decode to one regex escape.
            if php {
                bytes.next_if(|&(_, next)| next == b'\\');
            }
            if let Some((_, b'\\')) = bytes.next() {
                if php {
                    bytes.next_if(|&(_, next)| next == b'\\');
                }
            }
        } else if b == end {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        } else if b == open {
            depth += 1
        }
    }
    None
}

// Limit shell analysis to literal, unquoted right-hand sides in [[ ... ]].
// Shell quoting would change regex semantics; expansions have no static value.
pub(super) fn bash<'a>(s: &'a str, mut emit: impl FnMut(Pattern<'a>)) {
    let mut condition = false;
    // Parentheses open around the current test, e.g. [[ ($x =~ a) ]].
    let mut groups = 0usize;
    let mut unclosed = false;
    let mut chars = s.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '#' if i == 0 || s[..i].ends_with(char::is_whitespace) => break,
            '\\' => {
                chars.next();
            }
            '\'' | '"' | '`' => {
                while let Some((_, b)) = chars.next() {
                    if b == c {
                        break;
                    }
                    if b == '\\' && c != '\'' {
                        chars.next();
                    }
                }
            }
            '[' if chars.next_if(|&(_, b)| b == '[').is_some() => {
                condition = true;
                groups = 0;
            }
            '(' if condition => groups += 1,
            ')' if condition => groups = groups.saturating_sub(1),
            ']' if chars.next_if(|&(_, b)| b == ']').is_some() => condition = false,
            '=' if condition
                && s[..i].ends_with(char::is_whitespace)
                && s[i..].starts_with("=~")
                && s[i + 2..].starts_with(char::is_whitespace) =>
            {
                chars.next();
                while chars.next_if(|&(_, b)| b.is_whitespace()).is_some() {}
                let Some(&(start, _)) = chars.peek() else {
                    break;
                };
                let (len, literal) = bash_operand(&s[start..], groups > 0, &mut unclosed);
                let end = start + len;
                while chars.next_if(|&(j, _)| j < end).is_some() {}
                let body = &s[start..end];
                if literal && !matches!(body, "" | "]]") {
                    emit(Pattern {
                        flavor: Flavor::PosixEre,
                        start,
                        body,
                        escaped: false,
                        verbose: false,
                        flags: "",
                        flags_start: 0,
                    })
                }
            }
            _ => {}
        }
    }
}

// Return the length of a =~ operand and whether it has a static value.
// Bash reads a parenthesized part up to its matching delimiter, so blanks
// inside it belong to the regex. Without one, stop at the first blank.
// Remember a failed search to avoid rescanning the rest of a long line.
fn bash_operand(s: &str, grouped: bool, unclosed: &mut bool) -> (usize, bool) {
    let mut literal = true;
    let mut depth = 0usize;
    let mut blank = None;
    let mut chars = s.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            c if c.is_whitespace() => {
                if depth == 0 || *unclosed {
                    return (i, literal);
                }
                let end = *blank.get_or_insert((i, literal));
                // A separate ]] closes the test, not the regex.
                let word = s[i + c.len_utf8()..].strip_prefix("]]");
                if word.is_some_and(|tail| {
                    tail.is_empty()
                        || tail.starts_with(|c: char| c.is_whitespace() || ";&|)".contains(c))
                }) {
                    return end;
                }
            }
            '\\' => {
                chars.next();
            }
            '(' => depth += 1,
            ')' if depth == 0 && grouped => return (i, literal),
            ')' => depth = depth.saturating_sub(1),
            '\'' | '"' | '`' => {
                literal = false;
                while let Some((_, b)) = chars.next() {
                    if b == c {
                        break;
                    }
                    if b == '\\' && c != '\'' {
                        chars.next();
                    }
                }
            }
            '$' if s[i + 1..].starts_with(|c: char| c.is_alphanumeric() || "_{(".contains(c)) => {
                literal = false
            }
            _ => {}
        }
    }
    *unclosed |= depth > 0;
    match blank {
        Some(end) if depth > 0 => end,
        _ => (s.len(), literal),
    }
}

// Lua's fourth string.find argument enables plain substring search.
// Skip nested calls in the starting index, including their own commas.
pub(super) fn lua_plain(args: &str) -> bool {
    let mut depth = 0;
    let mut chars = args.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' if depth == 0 => return false,
            ')' | ']' | '}' => depth -= 1,
            '"' | '\'' => {
                while let Some((_, b)) = chars.next() {
                    if b == c {
                        break;
                    }
                    if b == '\\' {
                        chars.next();
                    }
                }
            }
            ',' if depth == 0 => {
                return args[i + 1..]
                    .trim_start()
                    .strip_prefix("true")
                    .is_some_and(|s| {
                        let rest = s.trim_start();
                        rest.is_empty() || rest.starts_with(')') || rest.starts_with("--")
                    })
            }
            _ => {}
        }
    }
    false
}
