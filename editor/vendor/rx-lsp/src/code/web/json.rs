//! JSON with comments: nothing but keys and brackets.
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
    b.finish()
}
