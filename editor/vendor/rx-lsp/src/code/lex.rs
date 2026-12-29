//! Building blocks shared by the per-language tokenizers.
use super::model::{Tk, Token};

pub struct Lexer<'a> {
    pub src: &'a str,
    pub pos: usize,
    pub out: Vec<Token>,
}

pub fn ident_start(c: char) -> bool {
    c == '_' || c.is_alphabetic()
}
pub fn ident_part(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

impl<'a> Lexer<'a> {
    pub fn new(src: &'a str) -> Self {
        Self {
            src,
            pos: 0,
            out: Vec::new(),
        }
    }
    pub fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }
    pub fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }
    /// Byte at `pos + n`, or 0 past the end.
    pub fn byte(&self, n: usize) -> u8 {
        self.src.as_bytes().get(self.pos + n).copied().unwrap_or(0)
    }
    pub fn at(&self, s: &str) -> bool {
        self.rest().starts_with(s)
    }
    /// Step over one character.
    pub fn bump(&mut self) {
        self.pos += self.peek().map_or(0, char::len_utf8);
    }
    pub fn push(&mut self, kind: Tk, start: usize) {
        if self.pos > start {
            self.out.push(Token {
                kind,
                start: start as u32,
                end: self.pos as u32,
            });
        }
    }
    pub fn space(&mut self) {
        let s = self.rest();
        self.pos += s.len() - s.trim_start().len();
    }
    #[allow(clippy::wrong_self_convention)] // Advances the lexer; shared parser API.
    pub fn to_eol(&mut self) {
        self.pos += self.rest().find(['\n', '\r']).unwrap_or(self.rest().len());
    }
    pub fn line_comment(&mut self) {
        let start = self.pos;
        self.to_eol();
        self.push(Tk::Comment, start);
    }
    pub fn block_comment(&mut self, open: &str, close: &str, nested: bool) {
        let start = self.pos;
        self.pos += open.len();
        let mut depth = 1;
        while depth > 0 && self.pos < self.src.len() {
            if self.at(close) {
                self.pos += close.len();
                depth -= 1;
            } else if nested && self.at(open) {
                self.pos += open.len();
                depth += 1;
            } else {
                self.bump();
            }
        }
        self.push(Tk::Comment, start);
    }
    /// Consume an identifier; `extra` lists further characters it may hold.
    pub fn ident(&mut self, extra: &str) {
        let start = self.pos;
        let s = self.rest();
        self.pos += s
            .find(|c: char| !(ident_part(c) || extra.contains(c)))
            .unwrap_or(s.len());
        self.push(Tk::Ident, start);
    }
    /// Numbers are consumed loosely: `0xFF_u8`, `1.5e-3`, `10n`. A dot counts
    /// only before a digit, so `1..2` and `1.max(2)` stay apart.
    pub fn number(&mut self) {
        let start = self.pos;
        let hex = self.byte(0) == b'0' && matches!(self.byte(1), b'x' | b'X');
        loop {
            let c = self.byte(0);
            if c.is_ascii_alphanumeric() || c == b'_' {
                self.pos += 1;
                if !hex && matches!(c, b'e' | b'E') && matches!(self.byte(0), b'+' | b'-') {
                    self.pos += 1;
                }
            } else if c == b'.' && self.byte(1).is_ascii_digit() {
                self.pos += 1;
            } else {
                break;
            }
        }
        self.push(Tk::Number, start);
    }
    /// A literal without interpolation. `quote` closes it; a backslash
    /// escapes if `escape`. Stops at a line end unless `multiline`.
    pub fn quoted(&mut self, open: &str, quote: &str, escape: bool, multiline: bool) {
        let start = self.pos;
        self.pos += open.len();
        while self.pos < self.src.len() {
            if self.at(quote) {
                self.pos += quote.len();
                break;
            }
            let c = self.byte(0);
            if c == b'\\' && escape {
                self.pos += 1;
                // An escaped line break may consist of two characters.
                self.pos += usize::from(self.at("\r\n"));
                self.bump();
            } else if !multiline && (c == b'\n' || c == b'\r') {
                break;
            } else {
                self.bump();
            }
        }
        self.push(Tk::Str, start);
    }
    /// The longest operator in `table` that matches here, else one character.
    pub fn op(&mut self, table: &[&str]) {
        let start = self.pos;
        match table.iter().filter(|o| self.at(o)).max_by_key(|o| o.len()) {
            Some(o) => self.pos += o.len(),
            None => self.bump(),
        }
        self.push(Tk::Op, start);
    }
    /// The last token that is not a comment.
    pub fn last(&self) -> Option<(Tk, &'a str)> {
        self.out
            .iter()
            .rev()
            .find(|t| t.kind != Tk::Comment)
            .map(|t| (t.kind, &self.src[t.start as usize..t.end as usize]))
    }
}
