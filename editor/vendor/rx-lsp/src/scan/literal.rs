//! Read a single string or slash literal without allocating its payload.
use super::{close, extra, literal_prefix, regex_close, Lang, Scanner};
use Lang::*;

pub(super) enum Token {
    Other,
    Partial,
    Value(Literal),
}

pub(super) struct Literal {
    pub start: usize,
    pub body_end: usize,
    pub end: usize,
    pub raw: bool,
    pub quote: u8,
}

fn verbatim_end(s: &str) -> Option<usize> {
    let mut bytes = s.bytes().enumerate().peekable();
    while let Some((i, b)) = bytes.next() {
        if b == b'"' && bytes.next_if(|&(_, ch)| ch == b'"').is_none() {
            return Some(i);
        }
    }
    None
}

// A checkpoint stores only a short terminator, not a copy of the line.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Block {
    Fixed(&'static str),
    Hashes(usize),
    Verbatim,
    Lua(usize),
    Named([u8; 16], u8),
}
impl Block {
    fn named(name: &str) -> Option<Self> {
        let mut buf = [0; 16];
        buf.get_mut(..name.len())?.copy_from_slice(name.as_bytes());
        Some(Self::Named(buf, name.len() as u8))
    }
    pub(super) fn heredoc(rest: &str) -> Option<Self> {
        let tag = rest.strip_prefix("<<<")?.trim().trim_matches(['\'', '"']);
        if tag.is_empty() || !tag.chars().all(|c| c.is_alphanumeric() || c == '_') {
            return None;
        }
        Self::named(tag)
    }
    pub(super) fn lua(rest: &str) -> Option<usize> {
        let suffix = rest.strip_prefix('[')?;
        let n = suffix.bytes().take_while(|b| *b == b'=').count();
        suffix[n..].starts_with('[').then_some(n)
    }
    // Return the byte position and length of the closing delimiter.
    pub(super) fn end(self, lang: Lang, s: &str) -> Option<(usize, usize)> {
        match self {
            Self::Hashes(n) => Some((close(s, b'"', true, n)?, 1 + n)),
            Self::Verbatim => Some((verbatim_end(s)?, 1)),
            Self::Lua(n) => {
                let (i, _) = s.match_indices(']').find(|(i, _)| {
                    let tail = &s[i + 1..];
                    tail.bytes().take_while(|b| *b == b'=').count() == n
                        && tail[n..].starts_with(']')
                })?;
                Some((i, n + 2))
            }
            Self::Named(bytes, n) => {
                let name = std::str::from_utf8(&bytes[..n as usize]).ok()?;
                if lang == Php {
                    let rest = s.trim_start();
                    let tail = rest.strip_prefix(name)?;
                    (!tail.starts_with(|c: char| c == '_' || c.is_alphanumeric()))
                        .then_some((s.len() - rest.len(), name.len()))
                } else {
                    let (i, _) = s.match_indices(')').find(|(i, _)| {
                        s[i + 1..]
                            .strip_prefix(name)
                            .is_some_and(|t| t.starts_with('"'))
                    })?;
                    Some((i, name.len() + 2))
                }
            }
            Self::Fixed(end) => {
                if matches!(lang, Go | Kotlin | CSharp) {
                    return Some((s.find(end)?, end.len()));
                }
                let mut chars = s.char_indices();
                while let Some((i, c)) = chars.next() {
                    if c == '\\' {
                        chars.next();
                    } else if s[i..].starts_with(end) {
                        return Some((i, end.len()));
                    }
                }
                None
            }
        }
    }
}

/// Ruby heredoc recognition needs evidence from following lines to avoid
/// mistaking ordinary append/shift expressions for an unterminated heredoc.
/// Keep the work bounded per header line. The document rewinds this many
/// lines after Ruby edits so cached checkpoints never hide changed evidence.
pub(crate) const RUBY_HEREDOC_LOOKAHEAD_LINES: usize = 512;
const RUBY_HEREDOC_LOOKAHEAD_BYTES: usize = 128 * 1024;

pub(super) struct RubyHeredocs<'a> {
    tail: &'a str,
    bytes: usize,
    lines: usize,
    pub(super) skipped: usize,
}

impl<'a> RubyHeredocs<'a> {
    pub(super) fn new(following: &'a str) -> Self {
        let tail = following
            .strip_prefix("\r\n")
            .or_else(|| following.strip_prefix(['\r', '\n']))
            .unwrap_or("");
        Self {
            tail,
            bytes: RUBY_HEREDOC_LOOKAHEAD_BYTES,
            lines: RUBY_HEREDOC_LOOKAHEAD_LINES,
            skipped: 0,
        }
    }

    /// Find an exact terminator, allowing leading spaces/tabs only in
    /// indented forms. Each header consumes a shared bounded search budget;
    /// subsequent headers on the same line start after the previous body.
    fn seek(&mut self, name: &str, indent: bool, definite: bool) -> bool {
        // Most ambiguous <<word spellings are shifts/appends. First use
        // the standard library's fast substring search for a possible
        // whole-line marker, rather than walking hundreds of lines for
        // every such token. Bound the ambiguous search more tightly than
        // definite expression-start heredocs.
        let mut ambiguous_bytes = self.bytes.min(2 * 1024);
        if !definite {
            let mut limit = self.tail.len().min(ambiguous_bytes);
            while !self.tail.is_char_boundary(limit) {
                limit -= 1;
            }
            let window = &self.tail[..limit];
            // No allocation proportional to a long delimiter: it cannot
            // fit in the bounded evidence window in that case.
            if name.len() > limit {
                return false;
            }
            let mut needle = format!("\n{name}");
            let mut possible = window.starts_with(name) || window.contains(&needle);
            if !possible {
                needle.replace_range(..1, "\r");
                possible = window.contains(&needle);
            }
            if indent && !possible {
                needle.replace_range(..1, " ");
                possible = window.contains(&needle);
                if !possible {
                    needle.replace_range(..1, "\t");
                    possible = window.contains(&needle);
                }
            }
            if !possible {
                // Account for the probe when a header line has several
                // ambiguous tokens; do not rescan unlimited suffix bytes.
                self.bytes -= limit;
                return false;
            }
        }
        let mut tail = self.tail;
        let mut count = 0;
        while !tail.is_empty() && self.lines > 0 && self.bytes > 0 {
            let limit = tail.len().min(self.bytes).min(if definite {
                usize::MAX
            } else {
                ambiguous_bytes
            });
            let n = tail.as_bytes()[..limit]
                .iter()
                .position(|&c| matches!(c, b'\r' | b'\n'));
            let Some(n) = n.or_else(|| (limit == tail.len()).then_some(limit)) else {
                self.bytes -= limit;
                return false;
            };
            let line = &tail[..n];
            let next = if tail[n..].starts_with("\r\n") {
                n + 2
            } else if n < tail.len() {
                n + 1
            } else {
                n
            };
            if next > self.bytes || !definite && next > ambiguous_bytes {
                self.bytes -= limit;
                return false;
            }
            self.bytes -= next;
            if !definite {
                ambiguous_bytes -= next;
            }
            self.lines -= 1;
            count += 1;
            tail = &tail[next..];
            let line = if indent {
                line.trim_start_matches([' ', '\t'])
            } else {
                line
            };
            if line == name {
                self.tail = tail;
                self.skipped += count;
                return true;
            }
        }
        // An unambiguous incomplete heredoc is data through actual EOF. An
        // ambiguous append or an exhausted lookahead is not evidence of a
        // heredoc; never mask an arbitrary later regex for those cases.
        if definite && tail.is_empty() {
            self.tail = tail;
            self.skipped += count;
            return true;
        }
        false
    }

    pub(super) fn header(&mut self, prefix: &str, rest: &str) -> Option<usize> {
        let tail = rest.strip_prefix("<<")?;
        let indent = tail.starts_with(['-', '~']);
        let tail = &tail[usize::from(indent)..];
        let quote = tail
            .chars()
            .next()
            .filter(|&c| matches!(c, '\'' | '"' | '`'));
        let (name, width) = if let Some(q) = quote {
            let n = tail[1..].find(q)? + 1;
            (&tail[1..n], n + 1)
        } else {
            let c = tail.chars().next()?;
            if !(c == '_' || c.is_alphabetic()) {
                return None;
            }
            let n = tail
                .find(|c: char| !(c == '_' || c.is_alphanumeric()))
                .unwrap_or(tail.len());
            (&tail[..n], n)
        };
        if name.is_empty() {
            return None;
        }
        let definite = extra::slash_allowed(prefix);
        if !definite {
            let prev = prefix.trim_end();
            let command = prev
                .rsplit(|c: char| !c.is_alphanumeric() && c != '_')
                .next()
                .unwrap_or("");
            // A bare command argument (including a lowercase delimiter) has
            // whitespace before <<; a compact shift/append does not.
            if prefix.len() == prev.len() || command.is_empty() {
                return None;
            }
        }
        self.seek(name, indent, definite)
            .then_some(2 + usize::from(indent) + width)
    }
}

impl Scanner {
    pub(super) fn literal(
        &mut self,
        lang: Lang,
        s: &str,
        i: usize,
        no_class_end: &mut bool,
    ) -> Token {
        let rest = &s[i..];
        if lang == Ruby
            && rest.starts_with("%r")
            && rest.as_bytes().get(2).is_some_and(u8::is_ascii_punctuation)
        {
            let Some(n) = extra::delimiter_end(&rest[2..], false) else {
                return Token::Partial;
            };
            return Token::Value(Literal {
                start: i + 3,
                body_end: i + 2 + n,
                end: i + 3 + n,
                raw: true,
                quote: b'/',
            });
        }
        let (prefix, raw) = literal_prefix(lang, rest);
        let token = &rest[prefix..];
        let wrapped = match lang {
            Kotlin | CSharp if rest.starts_with("\"\"\"") => {
                Some((3, Block::Fixed("\"\"\""), true))
            }
            Python => ["\"\"\"", "'''"]
                .into_iter()
                .find(|end| token.starts_with(end))
                .map(|end| (prefix + 3, Block::Fixed(end), raw)),
            Lua => Block::lua(rest).map(|n| (n + 2, Block::Lua(n), true)),
            Cpp if rest.starts_with("R\"") => {
                // C++ permits at most 16 characters in a raw-string delimiter.
                let n = rest[2..]
                    .bytes()
                    .take(16)
                    .take_while(|b| b.is_ascii_graphic() && !matches!(b, b'(' | b')' | b'\\'))
                    .count();
                rest[2 + n..]
                    .starts_with('(')
                    .then(|| (n + 3, Block::named(&rest[2..2 + n]).unwrap(), true))
            }
            _ => None,
        };
        if let Some((n, block, raw)) = wrapped {
            let start = i + n;
            let Some((width, len)) = block.end(lang, &s[start..]) else {
                self.block = Some(block);
                return Token::Partial;
            };
            return Token::Value(Literal {
                start,
                body_end: start + width,
                end: start + width + len,
                raw,
                quote: b'"',
            });
        }
        let quote = rest.as_bytes()[prefix];
        let slash = quote == b'/'
            && match lang {
                JS => !self.js_value,
                Ruby | Swift => prefix > 0 || extra::slash_allowed(&s[..i]),
                _ => false,
            };
        if !(slash
            || quote == b'"'
            || (quote == b'\'' && lang != Rust)
            || (quote == b'`' && matches!(lang, Go | JS | Ruby | Php)))
        {
            return Token::Other;
        }
        let raw =
            raw || (quote == b'`' && lang != JS) || (quote == b'\'' && matches!(lang, Ruby | Php));
        let hashes = match lang {
            Rust => prefix.saturating_sub(1),
            Swift => prefix,
            _ => 0,
        };
        let start = i + prefix + 1;
        self.js_value = lang == JS;
        let body = &s[start..];
        let end = match lang {
            CSharp if raw => verbatim_end(body),
            Swift if hashes > 0 => close(body, quote, true, hashes),
            _ if slash => regex_close(body, no_class_end),
            _ => close(body, quote, raw && matches!(lang, Rust | Go), hashes),
        };
        let Some(n) = end else {
            if quote == b'`' {
                self.block = Some(Block::Fixed("`"))
            }
            if matches!(lang, Rust | Swift) && raw && quote == b'"' {
                self.block = Some(Block::Hashes(hashes))
            }
            if lang == CSharp && raw {
                self.block = Some(Block::Verbatim)
            }
            // Stop at a partial literal instead of rescanning it as code.
            return Token::Partial;
        };
        Token::Value(Literal {
            start,
            body_end: start + n,
            end: start + n + 1 + hashes,
            raw,
            quote,
        })
    }
}

/// Recognize only a definite plain value position. In Ruby, compact
/// `receiver? /...` or `value %w[...]` may instead denote an operator;
/// punctuation or keywords on their own are not sufficient evidence for
/// the wider set of slash-literal positions.
fn ruby_plain_value_start(prefix: &str) -> bool {
    let trimmed = prefix.trim_end();
    trimmed.is_empty() || trimmed.ends_with(['=', '(', '{', '[', ',', ';', ':'])
}

/// Ruby's slash character literal and ordinary percent literal bodies are
/// not regular expressions. Only skip complete, same-line percent forms at
/// a proven value position. Interpolated forms may contain real expressions
/// (including regexes); leave them to the existing conservative scanner when
/// a hash appears in their body. No multiline state or unbounded lookahead.
pub(super) const RUBY_PERCENT_BYTES_PER_LINE: usize = 128 * 1024;

pub(super) fn ruby_nonregex_literal(prefix: &str, rest: &str, budget: &mut usize) -> Option<usize> {
    if !(rest.starts_with("?/") || rest.starts_with('%')) || !ruby_plain_value_start(prefix) {
        return None;
    }
    if rest.starts_with("?/") {
        return Some(2);
    }
    let bytes = rest.as_bytes();
    if bytes.first() != Some(&b'%') {
        return None;
    }
    let kind = *bytes.get(1)?;
    if !matches!(kind, b'w' | b'i' | b'q' | b's' | b'W' | b'I' | b'Q' | b'x') {
        return None;
    }
    // The existing delimiter walk understands paired or single ASCII
    // punctuation delimiters, escapes and nested pairs. Bound all probes
    // on this physical line together, including failed delimiter searches.
    let body = rest.get(2..)?;
    if !body
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_punctuation)
    {
        return None;
    }
    let mut limit = body.len().min(*budget);
    while !body.is_char_boundary(limit) {
        limit -= 1;
    }
    let parsed = extra::delimiter_end(&body[..limit], false);
    *budget -= parsed.map_or(limit, |end| end + 1);
    let end = parsed? + 3;
    if matches!(kind, b'W' | b'I' | b'Q' | b'x') && rest.get(3..end - 1)?.contains('#') {
        return None;
    }
    Some(end)
}
