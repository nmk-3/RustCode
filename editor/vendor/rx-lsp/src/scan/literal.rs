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
