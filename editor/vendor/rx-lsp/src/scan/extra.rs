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

/// The scanner's checkpoints must rewind by this bound after a Bash edit:
/// the closing line can determine whether an earlier header is proven.
pub(crate) const BASH_HEREDOC_LOOKAHEAD_LINES: usize = 512;
const BASH_HEREDOC_LOOKAHEAD_BYTES: usize = 128 * 1024;
const BASH_HEREDOC_HEADERS: usize = 8;

fn bash_simple_word(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'/'))
        && !matches!(
            s,
            "if" | "then"
                | "elif"
                | "else"
                | "fi"
                | "case"
                | "esac"
                | "for"
                | "select"
                | "while"
                | "until"
                | "do"
                | "done"
                | "function"
                | "coproc"
                | "time"
                | "alias"
                | "unalias"
                | "shopt"
                | "eval"
                | "source"
                | "builtin"
                | "command"
                | "exec"
                | "enable"
                | "set"
        )
}

/// Accept only a preceding ordinary closed line as evidence that the next
/// line could start a top-level simple command. This is intentionally not a
/// second shell lexer. After an unsupported compound, expansion, redirect,
/// quote or continuation, leave further heredoc inference disabled. Actual
/// regex scanning is unaffected. A fake header within multiline input must
/// never hide a later real condition.
pub(super) fn bash_plain_line(s: &str) -> bool {
    let text = s.trim_start_matches([' ', '\t']);
    if text.is_empty() || text.starts_with('#') {
        return true;
    }
    let first = text.split_ascii_whitespace().next().unwrap_or("");
    if !bash_simple_word(first.split('=').next().unwrap_or("")) {
        return false;
    }
    let mut chars = text.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '#' if i == 0 || text[..i].ends_with(char::is_whitespace) => return true,
            '\'' | '"' => {
                let mut closed = false;
                for (_, b) in chars.by_ref() {
                    if b == c {
                        closed = true;
                        break;
                    }
                    // Double-quoted expansion and escaped delimiters are
                    // not proof of a closed literal in this narrow scanner.
                    if c == '"' && matches!(b, '$' | '`' | '\\') {
                        return false;
                    }
                }
                if !closed {
                    return false;
                }
            }
            c if c.is_ascii_alphanumeric()
                || matches!(
                    c,
                    ' ' | '\t' | '_' | '-' | '.' | '/' | '=' | ':' | ',' | '+' | '%' | '~'
                ) => {}
            _ => return false,
        }
    }
    true
}

/// A complete top-level simple command followed only by one or more
/// ordinary << or <<- redirects, with exact literal ASCII delimiters.
/// Require all bodies to terminate within shared fixed lookahead limits.
/// Quoted delimiters are verbatim data; unquoted bodies are opaque only
/// if they contain no potentially evaluated or continued text. Unsupported
/// headers, missing/over-budget delimiters, CR lines and ambiguous
/// expansions leave the existing scan in place, never suppressing a range.
pub(super) fn bash_heredoc_lines(header: &str, following: &str) -> Option<usize> {
    let mut rest = header.trim_start_matches([' ', '\t']);
    let name_end = rest.find([' ', '\t'])?;
    if !bash_simple_word(&rest[..name_end]) {
        return None;
    }
    rest = rest[name_end..].trim_start_matches([' ', '\t']);
    if !rest.starts_with("<<") {
        return None;
    }
    // Bash source uses LF here; refuse to reinterpret CR or CRLF.
    let mut tail = following.strip_prefix('\n')?;
    let mut bytes = BASH_HEREDOC_LOOKAHEAD_BYTES;
    let mut lines = 0;
    for _ in 0..BASH_HEREDOC_HEADERS {
        rest = rest.strip_prefix("<<")?;
        let indent = rest.starts_with('-');
        rest = rest[usize::from(indent)..].trim_start_matches([' ', '\t']);
        let quote = rest
            .as_bytes()
            .first()
            .copied()
            .filter(|b| matches!(b, b'\'' | b'"'));
        let mut word = rest;
        if quote.is_some() {
            word = &word[1..];
        }
        let n = word
            .bytes()
            .take_while(|&b| b.is_ascii_alphanumeric() || b == b'_')
            .count();
        if n == 0 || n > 64 {
            return None;
        }
        let delimiter = &word[..n];
        rest = &word[n..];
        if let Some(q) = quote {
            if rest.as_bytes().first() != Some(&q) {
                return None;
            }
            rest = &rest[1..];
        }
        // A delimiter can otherwise concatenate adjacent word fragments.
        if !rest.is_empty() && !rest.starts_with([' ', '\t']) {
            return None;
        }
        rest = rest.trim_start_matches([' ', '\t']);
        loop {
            if tail.is_empty() || lines == BASH_HEREDOC_LOOKAHEAD_LINES || bytes == 0 {
                return None;
            }
            let limit = tail.len().min(bytes);
            let n = tail.as_bytes()[..limit]
                .iter()
                .position(|&b| b == b'\n')
                .or_else(|| (limit == tail.len()).then_some(limit))?;
            let line = &tail[..n];
            let advance = n + usize::from(n < tail.len());
            if advance > bytes || line.contains('\r') {
                return None;
            }
            bytes -= advance;
            lines += 1;
            tail = &tail[advance..];
            let marker = if indent {
                line.trim_start_matches('\t')
            } else {
                line
            };
            if marker == delimiter {
                break;
            }
            if quote.is_none() && line.contains(['$', '`', '\\']) {
                return None;
            }
        }
        if rest.is_empty() || rest.starts_with('#') {
            return Some(lines);
        }
        if !rest.starts_with("<<") {
            return None;
        }
    }
    None
}

/// The ordinary [[ token following an exact leading echo/printf command
/// and only closed simple arguments is a command argument, not a Bash
/// conditional opener. Do not approximate shell command parsing after
/// separators, substitutions, unknown commands or unproven earlier lines.
/// Bound the prefix check per token to avoid quadratic long-line scanning.
fn bash_proven_plain_argument(prefix: &str) -> bool {
    prefix.len() <= 256
        && prefix.ends_with([' ', '\t'])
        && matches!(
            prefix.split_ascii_whitespace().next(),
            Some("echo" | "printf")
        )
        && bash_plain_line(prefix)
}

/// Only this exact, ordinary conditional can be resumed after a proven
/// multiline quote. No trailing commands, substitutions, nested tests,
/// shell quoting, or dynamic regex values are inferred here.
pub(super) fn bash_direct_condition(s: &str) -> bool {
    let mut words = s.split([' ', '\t']).filter(|w| !w.is_empty());
    if words.next() != Some("[[") {
        return false;
    }
    let Some(left) = words.next() else {
        return false;
    };
    let plain = left
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'));
    let variable = left.strip_prefix('$').is_some_and(|name| {
        name.bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    });
    if !(plain || variable) || words.next() != Some("=~") {
        return false;
    }
    let Some(pattern) = words.next() else {
        return false;
    };
    // A terminal dollar can be an anchor. Other dollar spellings and
    // shell-significant operators are not part of this narrow proof.
    let literal = pattern.strip_suffix('$').unwrap_or(pattern);
    literal.bytes().all(|b| {
        b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'_' | b'-' | b'.' | b'^' | b'[' | b']' | b':' | b'+' | b'*' | b'?' | b'/' | b'='
            )
    }) && words.next() == Some("]]")
        && words.next().is_none_or(|word| word.starts_with('#'))
}

/// Return zero for a completely opaque closing line, or the byte offset
/// within the suffix of the next exact direct conditional. Only a separated
/// comment or semicolon/&& with a single literal test is understood.
fn bash_quote_suffix(suffix: &str) -> Option<usize> {
    let tail = suffix.trim_start_matches([' ', '\t']);
    if tail.is_empty() || (tail.len() < suffix.len() && tail.starts_with('#')) {
        return Some(0);
    }
    let after = tail.strip_prefix(';').or_else(|| tail.strip_prefix("&&"))?;
    if !after.starts_with([' ', '\t']) {
        return None;
    }
    let condition = after.trim_start_matches([' ', '\t']);
    bash_direct_condition(condition).then_some(suffix.len() - condition.len())
}

/// Prove a complete multiline single-quoted argument, or a double-quoted
/// one containing no expansions or escapes, after the same narrow
/// leading echo/printf prefix already used for the argument correction.
/// A closed marker must be inside the existing heredoc lookahead budget.
/// Reuse its skip count; when an exact real condition follows the closing
/// quote, instead retain that line and its byte resume offset.
pub(super) fn bash_quoted_prose(header: &str, following: &str) -> Option<(usize, usize)> {
    if header.len() >= BASH_HEREDOC_LOOKAHEAD_BYTES
        || !matches!(
            header.split_ascii_whitespace().next(),
            Some("echo" | "printf")
        )
    {
        return None;
    }
    let mut chars = header.char_indices();
    let quote = loop {
        let (at, c) = chars.next()?;
        if at > 256 || (c == '#' && (at == 0 || header[..at].ends_with(char::is_whitespace))) {
            return None;
        }
        if !matches!(c, '\'' | '"') {
            continue;
        }
        if !bash_proven_plain_argument(&header[..at]) {
            return None;
        }
        let mut closed = false;
        for (_, b) in chars.by_ref() {
            if b == c {
                closed = true;
                break;
            }
            if c == '"' && matches!(b, '$' | '`' | '\\') {
                return None;
            }
        }
        if !closed {
            break c;
        }
    };
    let mut tail = following.strip_prefix('\n')?;
    let mut bytes = BASH_HEREDOC_LOOKAHEAD_BYTES.checked_sub(header.len() + 1)?;
    for lines in 1..=BASH_HEREDOC_LOOKAHEAD_LINES {
        if tail.is_empty() || bytes == 0 {
            return None;
        }
        let limit = tail.len().min(bytes);
        let n = tail.as_bytes()[..limit]
            .iter()
            .position(|&b| b == b'\n')
            .or_else(|| (limit == tail.len()).then_some(limit))?;
        let line = &tail[..n];
        let advance = n + usize::from(n < tail.len());
        if advance > bytes || line.contains('\r') {
            return None;
        }
        bytes -= advance;
        tail = &tail[advance..];
        let close = line.find(quote);
        let prose = &line[..close.unwrap_or(line.len())];
        if quote == '"' && prose.contains(['$', '`', '\\']) {
            return None;
        }
        if let Some(close) = close {
            let suffix = &line[close + 1..];
            let resume = bash_quote_suffix(suffix)?;
            return if resume == 0 {
                Some((lines, 0))
            } else {
                Some((lines - 1, close + 1 + resume))
            };
        }
    }
    None
}

// Limit shell analysis to literal, unquoted right-hand sides in [[ ... ]].
// Shell quoting would change regex semantics; expansions have no static value.
pub(super) fn bash<'a>(s: &'a str, plain_context: bool, mut emit: impl FnMut(Pattern<'a>)) {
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
                condition = !(plain_context && bash_proven_plain_argument(&s[..i]));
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
