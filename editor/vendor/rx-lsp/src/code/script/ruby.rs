use crate::{
    code::{
        lex::{ident_start, Lexer},
        model::{Builder, File, Kind, Role, ScopeKind, Tk},
    },
    scan::Lang,
};
use std::collections::HashMap;

pub const KEYWORDS: &[&str] = &[
    "BEGIN",
    "END",
    "__ENCODING__",
    "__FILE__",
    "__LINE__",
    "alias",
    "and",
    "begin",
    "break",
    "case",
    "class",
    "def",
    "defined?",
    "do",
    "else",
    "elsif",
    "end",
    "ensure",
    "false",
    "for",
    "if",
    "in",
    "module",
    "next",
    "nil",
    "not",
    "or",
    "redo",
    "rescue",
    "retry",
    "return",
    "self",
    "super",
    "then",
    "true",
    "undef",
    "unless",
    "until",
    "when",
    "while",
    "yield",
];
pub const BUILTINS: &[&str] = &[
    "Array",
    "BasicObject",
    "Binding",
    "Class",
    "Dir",
    "Enumerable",
    "Exception",
    "FalseClass",
    "File",
    "Float",
    "Hash",
    "IO",
    "Integer",
    "Kernel",
    "Math",
    "Module",
    "NilClass",
    "Object",
    "Proc",
    "Range",
    "Regexp",
    "RuntimeError",
    "StandardError",
    "String",
    "Struct",
    "Symbol",
    "Thread",
    "Time",
    "TrueClass",
    "abort",
    "attr_accessor",
    "attr_reader",
    "attr_writer",
    "block_given?",
    "eval",
    "exit",
    "format",
    "lambda",
    "load",
    "loop",
    "p",
    "print",
    "printf",
    "proc",
    "puts",
    "raise",
    "rand",
    "require",
    "require_relative",
    "sleep",
];
const OPS: &[&str] = &[
    "...", "**=", "<<=", ">>=", "&&=", "||=", "<=>", "===", "!~", "=~", "==", "!=", "<=", ">=",
    "=>", "::", "&.", "<<", ">>", "**", "&&", "||", "..", "+=", "-=", "*=", "/=", "%=", "&=", "|=",
    "^=", "->",
];
const SYMBOL_OPS: &[&str] = &[
    "[]=", "[]", "<=>", "===", "==", "!=", "<=", ">=", "<<", ">>", "+@", "-@", "**", "=~", "!~",
    "+", "-", "*", "/", "%", "<", ">", "&", "|", "^", "~", "!", "`",
];
const MAX_DEPTH: usize = 128;

struct Lex<'a> {
    l: Lexer<'a>,
    docs: Vec<(String, bool, bool)>,
    certain: bool,
    terminators: HashMap<&'a str, usize>,
}

impl Lex<'_> {
    fn line_start(&self) -> bool {
        self.l.pos == 0 || self.l.src.as_bytes()[self.l.pos - 1] == b'\n'
    }

    fn last_token(&self) -> Option<&crate::code::model::Token> {
        self.l.out.iter().rev().find(|t| t.kind != Tk::Comment)
    }

    fn value_start(&self) -> bool {
        self.last_token().is_none_or(|t| {
            let prev = &self.l.src[t.start as usize..t.end as usize];
            self.l.src[t.end as usize..self.l.pos].contains('\n')
                || t.kind == Tk::Op && !matches!(prev, ")" | "]" | "}" | "." | "::" | "&.")
                || matches!(
                    prev,
                    "return"
                        | "when"
                        | "puts"
                        | "p"
                        | "raise"
                        | "if"
                        | "unless"
                        | "elsif"
                        | "else"
                        | "then"
                        | "do"
                        | "yield"
                )
        })
    }

    fn command_literal(&self) -> bool {
        self.last_token().is_some_and(|t| {
            t.kind == Tk::Ident
                && self.l.src[t.end as usize..self.l.pos]
                    .chars()
                    .all(char::is_whitespace)
                && (t.end as usize) < self.l.pos
        })
    }

    // Ruby also interpolates #@ivar, #@@cvar and #$global without braces.
    fn simple_interpolation(&mut self, part: &mut usize) -> bool {
        if !(self.l.at("#@") || self.l.at("#$")) {
            return false;
        }
        let name = self.l.rest()[2..]
            .strip_prefix('@')
            .unwrap_or(&self.l.rest()[2..]);
        if !name.chars().next().is_some_and(ident_start) {
            return false;
        }
        self.l.bump();
        self.l.push(Tk::Str, *part);
        self.identifier();
        *part = self.l.pos;
        true
    }

    fn identifier(&mut self) {
        let start = self.l.pos;
        if self.l.at("@@") {
            self.l.pos += 2;
        } else if self.l.at("@") || self.l.at("$") {
            self.l.pos += 1;
        }
        let before = self.l.out.len();
        self.l.ident("");
        if self.l.out.len() > before {
            self.l.out.last_mut().unwrap().start = start as u32;
        } else {
            self.l.push(Tk::Op, start);
        }
    }

    fn literal(&mut self, start: usize, open: char, close: char, interpolate: bool, depth: usize) {
        let mut nesting = 1usize;
        let mut part = start;
        while let Some(c) = self.l.peek() {
            if self.l.at("\\") {
                self.l.bump();
                self.l.bump();
            } else if interpolate && self.l.at("#{") {
                self.l.push(Tk::Str, part);
                let a = self.l.pos;
                self.l.pos += 2;
                self.l.push(Tk::Op, a);
                if depth >= MAX_DEPTH {
                    self.certain = false;
                    self.l.pos = self.l.src.len();
                } else {
                    self.code(true, depth + 1);
                }
                part = self.l.pos;
            } else if interpolate && self.simple_interpolation(&mut part) {
                continue;
            } else {
                self.l.bump();
                if c == close {
                    nesting -= 1;
                    if nesting == 0 {
                        break;
                    }
                } else if c == open {
                    nesting += 1;
                }
            }
        }
        self.l.push(Tk::Str, part);
    }

    /// Parse a heredoc header only when it is contiguous and a plausible identifier.
    fn heredoc(&mut self) -> bool {
        let a = self.l.pos;
        let mut p = a + 2;
        let indent = matches!(self.l.src.as_bytes().get(p), Some(b'-' | b'~'));
        p += usize::from(indent);
        let quote = self
            .l
            .src
            .as_bytes()
            .get(p)
            .copied()
            .filter(|c| matches!(c, b'\'' | b'"' | b'`'));
        p += usize::from(quote.is_some());
        let Some(c) = self.l.src.get(p..).and_then(|s| s.chars().next()) else {
            return false;
        };
        if !ident_start(c) {
            return false;
        }
        let n = self.l.src[p..]
            .find(|c: char| !crate::code::lex::ident_part(c))
            .map_or(self.l.src.len(), |n| p + n);
        let e = n + usize::from(quote.is_some());
        if quote.is_some_and(|q| self.l.src.as_bytes().get(n) != Some(&q)) {
            return false;
        }
        // Unquoted <<word may be a shift or append operation. Treat it as a
        // heredoc only in a context where a value is beginning, or an indented
        // heredoc, and let valid incomplete headers stay opaque.
        if !indent
            && quote.is_none()
            && self.l.last().is_some_and(|(k, s)| {
                k == Tk::Ident && !matches!(s, "return" | "puts" | "print" | "raise" | "p")
                    || matches!(s, ")" | "]" | "}")
            })
        {
            self.certain = false;
            // A command such as `emit <<EOF` may introduce a heredoc.
            // Index terminator lines once rather than scanning the suffix for
            // each ambiguous shift. Keep rename closed on the ambiguity.
            let plausible = self.last_token().is_some_and(|t| {
                t.kind == Tk::Ident
                    && (t.end as usize) < a
                    && self.l.src[t.end as usize..a]
                        .chars()
                        .all(char::is_whitespace)
            }) && self
                .terminators
                .get(&self.l.src[p..n])
                .is_some_and(|&at| at > e);
            if !plausible {
                return false;
            }
        }
        self.docs
            .push((self.l.src[p..n].to_owned(), indent, quote != Some(b'\'')));
        self.l.pos = e;
        self.l.push(Tk::Str, a);
        true
    }

    fn bodies(&mut self, depth: usize) {
        for (word, indent, interpolate) in std::mem::take(&mut self.docs) {
            let a = self.l.pos;
            let mut end = a;
            let mut after = self.l.src.len();
            while end < self.l.src.len() {
                let n = self.l.src[end..]
                    .find('\n')
                    .map_or(self.l.src.len(), |n| end + n);
                let raw = self.l.src[end..n].trim_end_matches('\r');
                let line = if indent { raw.trim_start() } else { raw };
                if line == word {
                    after = n;
                    break;
                }
                end = (n + 1).min(self.l.src.len());
            }
            let mut part = a;
            while self.l.pos < end {
                if interpolate && self.l.at("#{") && depth < MAX_DEPTH {
                    self.l.push(Tk::Str, part);
                    let a = self.l.pos;
                    self.l.pos += 2;
                    self.l.push(Tk::Op, a);
                    self.code(true, depth + 1);
                    part = self.l.pos;
                } else if interpolate && self.simple_interpolation(&mut part) {
                    continue;
                } else if interpolate && self.l.at("\\") {
                    self.l.bump();
                    self.l.bump();
                } else {
                    self.l.bump();
                }
            }
            self.l.pos = self.l.pos.max(after);
            self.l.push(Tk::Str, part);
            if self.l.at("\n") {
                self.l.bump();
            }
        }
    }

    /// Complete the bounded ASCII control/meta character escape after
    /// a ? followed by backslash. These prefixes can consume a literal
    /// structural bracket, so it must not be emitted as a Ruby code token.
    fn character_escape(&mut self) {
        let rest = self.l.rest();
        let prefix = ["C-", "M-", "c"].iter().find(|p| rest.starts_with(**p));
        if let Some(prefix) = prefix {
            let tail = &rest[prefix.len()..];
            if tail
                .as_bytes()
                .first()
                .is_some_and(|b| (b'!'..=b'~').contains(b) && *b != b'\\')
            {
                self.l.pos += prefix.len() + 1;
                return;
            }
            // Nested/unfinished escape: we cannot prove the character's
            // extent, and should not trust subsequent bracket/rename analysis.
            self.certain = false;
        } else {
            let first = rest.as_bytes().first();
            let (base, limit, radix) = match first {
                Some(b'x') => (1, 2, 16),
                Some(b'u') => (1, 4, 16),
                Some(b'0'..=b'7') => (0, 3, 8),
                _ => {
                    self.l.bump();
                    return;
                }
            };
            let digits = rest.as_bytes()[base..]
                .iter()
                .take(limit)
                .take_while(|b| {
                    if radix == 16 {
                        b.is_ascii_hexdigit()
                    } else {
                        matches!(b, b'0'..=b'7')
                    }
                })
                .count();
            if digits > 0 && (first != Some(&b'u') || digits == 4) {
                self.l.pos += base + digits;
                return;
            }
        }
        self.l.bump();
    }

    fn code(&mut self, interpolation: bool, depth: usize) {
        let mut braces = 0usize;
        while let Some(c) = self.l.peek() {
            let a = self.l.pos;
            if self.line_start()
                && (self.l.at("=begin\n") || self.l.at("=begin\r\n") || self.l.at("=begin "))
            {
                self.l.to_eol();
                while self.l.pos < self.l.src.len() {
                    self.l.bump();
                    let end =
                        self.l.at("=end\n") || self.l.at("=end\r\n") || self.l.rest() == "=end";
                    self.l.to_eol();
                    if end {
                        break;
                    }
                }
                self.l.push(Tk::Comment, a);
            } else if self.line_start()
                && (self.l.at("__END__\n")
                    || self.l.at("__END__\r\n")
                    || self.l.rest() == "__END__")
            {
                self.l.pos = self.l.src.len();
                self.l.push(Tk::Str, a);
            } else if c == '\n' {
                self.l.bump();
                if !self.docs.is_empty() {
                    self.bodies(depth);
                }
            } else if c.is_whitespace() || c == '\u{feff}' {
                self.l.bump();
            } else if c == '#' {
                self.l.line_comment();
            } else if matches!(c, '\'' | '"' | '`') {
                self.l.bump();
                self.literal(a, c, c, c != '\'', depth);
            } else if c == ':'
                && self.value_start()
                && !self.l.at("::")
                && SYMBOL_OPS
                    .iter()
                    .any(|op| self.l.rest()[1..].starts_with(op))
            {
                // Operator symbols (:/, :%, :[]=, etc.) cannot start regexes
                // or introduce structural bracket tokens.
                let op = SYMBOL_OPS
                    .iter()
                    .find(|op| self.l.rest()[1..].starts_with(*op))
                    .unwrap();
                self.l.pos += 1 + op.len();
                self.l.push(Tk::Str, a);
            } else if c == '%' {
                let form = self.l.byte(1);
                let offset = if matches!(
                    form,
                    b'q' | b'Q' | b'w' | b'W' | b'i' | b'I' | b'r' | b'x' | b's'
                ) {
                    2
                } else {
                    1
                };
                let delimiter = self.l.byte(offset);
                let start_value = self.value_start();
                let command = self.command_literal();
                if (offset == 2 || start_value || command)
                    && delimiter.is_ascii_punctuation()
                    && delimiter != b'='
                {
                    if command && !start_value && offset == 1 {
                        // Command-call arguments and modulo have overloaded syntax.
                        self.certain = false;
                    }
                    let open = delimiter as char;
                    let close = match open {
                        '(' => ')',
                        '[' => ']',
                        '{' => '}',
                        '<' => '>',
                        _ => open,
                    };
                    self.l.pos += offset + 1;
                    self.literal(
                        a,
                        open,
                        close,
                        !matches!(form, b'q' | b'w' | b'i' | b's'),
                        depth,
                    );
                    if form == b'r' {
                        self.flags();
                    }
                } else {
                    self.l.op(OPS);
                }
            } else if c == '/'
                && (self.value_start()
                    || self.command_literal()
                        && !self.l.byte(1).is_ascii_whitespace()
                        && self.l.rest()[1..]
                            .chars()
                            .take(4096)
                            .take_while(|&c| c != '\n')
                            .any(|c| c == '/'))
            {
                if !self.value_start() {
                    self.certain = false;
                }
                self.l.bump();
                self.literal(a, '/', '/', true, depth);
                self.flags();
            } else if c == '$'
                && self.l.rest()[1..]
                    .chars()
                    .next()
                    .is_some_and(|n| !ident_start(n) && !n.is_whitespace())
            {
                // Special globals $', $", $`, $&, $1, $~ etc. are literal
                // builtins, not string openers or user-renamable identifiers.
                self.l.bump();
                let n = self.l.peek().unwrap();
                self.l.bump();
                if n.is_ascii_digit() {
                    while self.l.peek().is_some_and(|h| h.is_ascii_digit()) {
                        self.l.bump();
                    }
                } else if n == '-' && self.l.peek().is_some_and(|h| h.is_ascii_alphabetic()) {
                    self.l.bump();
                }
                self.l.push(Tk::Str, a);
            } else if c == '?'
                && self.value_start()
                && self.l.rest()[1..]
                    .chars()
                    .next()
                    .is_some_and(|n| !n.is_whitespace())
            {
                // Ruby's ?x character syntax includes ?), ?[ and escaped
                // characters. Those characters are not structural brackets.
                self.l.bump();
                if self.l.at("\\") {
                    self.l.bump();
                    if self.l.at("u{") {
                        self.l.pos += 2;
                        while self.l.peek().is_some_and(|h| h != '}' && h != '\n') {
                            self.l.bump();
                        }
                        if self.l.at("}") {
                            self.l.bump();
                        }
                    } else {
                        self.character_escape();
                    }
                } else {
                    self.l.bump();
                }
                self.l.push(Tk::Str, a);
            } else if self.l.at("<<") && self.heredoc() {
                // Body begins after the header line, not in the header expression.
            } else if c.is_ascii_digit() {
                self.l.number();
            } else if ident_start(c)
                || (matches!(c, '@' | '$')
                    && self.l.rest()[1..]
                        .strip_prefix('@')
                        .filter(|_| c == '@')
                        .unwrap_or(&self.l.rest()[1..])
                        .chars()
                        .next()
                        .is_some_and(ident_start))
            {
                self.identifier();
                if matches!(self.l.peek(), Some('?' | '!')) && self.l.byte(1) != b'=' {
                    self.l.bump();
                    self.l.out.last_mut().unwrap().end = self.l.pos as u32;
                }
            } else {
                self.l.op(OPS);
                if interpolation {
                    match c {
                        '{' => braces += 1,
                        '}' if braces == 0 => return,
                        '}' => braces -= 1,
                        _ => {}
                    }
                }
            }
        }
    }

    fn flags(&mut self) {
        while self
            .l
            .peek()
            .is_some_and(|c| matches!(c, 'i' | 'm' | 'x' | 'o' | 'u' | 'e' | 's' | 'n'))
        {
            self.l.bump();
        }
        if let Some(t) = self.l.out.last_mut() {
            t.end = self.l.pos as u32;
        }
    }
}

fn line_end(b: &Builder, i: usize) -> usize {
    let mut n = i + 1;
    // A malformed unmatched bracket must never scan to EOF for every statement.
    while n < b.len() && !b.newline_before(n) && !b.is(n, ";") {
        if n - i >= 512 {
            break;
        }
        let c = b.close(n);
        n = if c < b.len() { c + 1 } else { n + 1 };
    }
    n
}

fn at_statement(b: &Builder, i: usize) -> bool {
    i == 0
        || b.newline_before(i)
        || b.any(
            i - 1,
            &[";", "then", "else", "do", "begin", "=", "(", "{", ","],
        )
}

fn def_head(b: &Builder, i: usize) -> (usize, usize, Option<(usize, usize)>, bool) {
    let mut name = i + 1;
    if b.is(name, "self") && b.any(name + 1, &[".", "::"]) {
        name += 2;
    }
    if !b.ident(name) {
        return (name, name, None, false);
    }
    let setter = b.is(name + 1, "=") && b.end(name) == b.start(name + 1);
    let p = name + 1 + usize::from(setter);
    if b.is(p, "(") {
        let q = b.close(p);
        if q < b.len() {
            return (name, q + 1, Some((p + 1, q)), b.is(q + 1, "="));
        }
        return (name, p + 1, None, false);
    }
    if b.is(p, "=") {
        // Setter and endless no-argument methods differ lexically by adjacency.
        return (name, p, None, !setter && b.end(name) < b.start(p));
    }
    let q = line_end(b, name);
    let end = (p..q)
        .find(|&k| b.any(k, &["end", "return", "yield"]))
        .unwrap_or(q);
    (name, end, (end > p).then_some((p, end)), false)
}

fn block_ends(b: &Builder) -> Option<(HashMap<usize, usize>, bool)> {
    let mut complete = true;
    let mut open = Vec::new();
    let mut result = HashMap::new();
    let mut loop_line = None;
    for i in 0..b.len() {
        if b.kind(i) != Some(Tk::Ident) || i > 0 && b.any(i - 1, &[".", "::", "&.", ":"]) {
            continue;
        }
        let word = b.text(i);
        if b.is(i + 1, ":") && b.end(i) == b.start(i + 1) {
            continue;
        }
        let opens = match word {
            "def" => !def_head(b, i).3,
            "class" | "module" | "begin" | "case" | "for" => true,
            "if" | "unless" | "while" | "until" => at_statement(b, i),
            "do" => {
                let part_of_loop = loop_line.is_some_and(|prev| {
                    i - prev <= 512 && (prev + 1..=i).all(|n| !b.newline_before(n) && !b.is(n, ";"))
                });
                loop_line = None;
                !part_of_loop
            }
            "end" => {
                if let Some(k) = open.pop() {
                    result.insert(k, i);
                } else {
                    complete = false;
                }
                false
            }
            _ => false,
        };
        if opens {
            open.push(i);
            if matches!(word, "while" | "until" | "for") {
                loop_line = Some(i);
            }
            if open.len() > MAX_DEPTH {
                return None;
            }
        }
    }
    complete &= open.is_empty();
    for k in open {
        result.insert(k, b.len());
    }
    Some((result, complete))
}

// A singleton owner cannot be spelled as a Ruby constant path.
const SINGLETON: &str = "::<singleton>";
struct Frame {
    end: usize,
    scope: u32,
    boundary: bool,
    // Default owner of def/attr declarations; self's instance variables can
    // belong to a different receiver (the class object in a class body).
    owner: Option<u32>,
    receiver: Option<u32>,
}

/// A fixed, noninterpolated attribute spelling and its source subspan.
fn attribute_names(raw: &str, splat: bool) -> Option<Vec<(usize, usize, &str)>> {
    let (lo, hi, array) = if raw.starts_with(['"', '\'']) {
        if raw.len() < 2 || raw.as_bytes().first() != raw.as_bytes().last() {
            return None;
        }
        (1, raw.len() - 1, false)
    } else if raw.starts_with('%') {
        let form = *raw.as_bytes().get(1)?;
        if !matches!(form, b's' | b'q' | b'Q' | b'i' | b'I' | b'w' | b'W') {
            return None;
        }
        let open = *raw.as_bytes().get(2)?;
        let close = match open {
            b'(' => b')',
            b'[' => b']',
            b'{' => b'}',
            b'<' => b'>',
            c => c,
        };
        if raw.len() < 4 || raw.as_bytes().last() != Some(&close) {
            return None;
        }
        (3, raw.len() - 1, matches!(form, b'i' | b'I' | b'w' | b'W'))
    } else {
        (0, raw.len(), false)
    };
    if array != splat {
        return None;
    }
    let valid = |n: &str| {
        n.chars().next().is_some_and(ident_start) && n.chars().all(crate::code::lex::ident_part)
    };
    let body = raw.get(lo..hi)?;
    if !array {
        return valid(body).then(|| vec![(lo, hi, body)]);
    }
    // Exact slices in the literal; reject escaped or computed words.
    let mut words = Vec::new();
    let mut at = lo;
    for word in body.split_ascii_whitespace() {
        if !valid(word) || words.len() >= 512 {
            return None;
        }
        let start = at + raw[at..hi].find(word)?;
        let end = start + word.len();
        words.push((start, end, word));
        at = end;
    }
    Some(words)
}

/// An existing simple attribute atom with its exact lexical name span.
/// Literal splat words retain the original percent-literal behaviour.
fn append_attribute_atom<'a>(
    b: &Builder<'a>,
    start: usize,
    limit: usize,
    splat: bool,
    declarations: &mut Vec<(usize, (u32, u32), &'a str)>,
) -> Option<usize> {
    if start >= limit {
        return None;
    }
    let n = if start + 1 < limit
        && b.is(start, ":")
        && b.end(start) == b.start(start + 1)
        && (b.ident(start + 1) || b.kind(start + 1) == Some(Tk::Str))
    {
        start + 1
    } else if b.kind(start) == Some(Tk::Str) {
        start
    } else {
        return None;
    };
    let names = attribute_names(b.text(n), splat)?;
    for (lo, hi, name) in names {
        if declarations.len() >= 512 {
            return None;
        }
        declarations.push((n, (b.start(n) + lo as u32, b.start(n) + hi as u32), name));
    }
    Some(n + 1)
}

/// A literal flat array expanded by an explicit splat, e.g.
/// attr_reader(*[:name, "color"]). No evaluation, interpolation, nested
/// arrays, computed entries or unsplatted array calls are accepted.
fn append_attribute_array<'a>(
    b: &Builder<'a>,
    open: usize,
    limit: usize,
    declarations: &mut Vec<(usize, (u32, u32), &'a str)>,
) -> Option<usize> {
    if !b.is(open, "[") {
        return None;
    }
    let close = b.close(open);
    if close <= open
        || close >= limit
        || close - open > 512
        || !b.is(close, "]")
        || b.mate.get(close) != Some(&(open as u32))
    {
        return None;
    }
    let mut k = open + 1;
    while k < close {
        k = append_attribute_atom(b, k, close, false, declarations)?;
        if k < close {
            if !b.is(k, ",") {
                return None;
            }
            k += 1;
        }
    }
    Some(close + 1)
}

fn simple_local(b: &Builder, k: usize) -> bool {
    b.ident(k)
        && b.text(k)
            .chars()
            .next()
            .is_some_and(|c| ident_start(c) && !c.is_uppercase())
}
fn remember_uncertain<'a>(
    b: &Builder<'a>,
    lo: usize,
    hi: usize,
    names: &mut std::collections::HashSet<&'a str>,
) {
    for k in lo..hi.min(b.len()) {
        if b.ident(k) {
            names.insert(b.text(k));
        }
    }
}
pub fn parse(src: &str) -> File {
    let mut lex = Lex {
        l: Lexer::new(src),
        docs: Vec::new(),
        certain: true,
        terminators: {
            let mut at = 0usize;
            let mut map = HashMap::new();
            for line in src.split_inclusive('\n') {
                let word = line.trim_end_matches(['\n', '\r']);
                if word.chars().next().is_some_and(ident_start)
                    && word.chars().all(crate::code::lex::ident_part)
                {
                    map.insert(word, at);
                }
                at += line.len();
            }
            map
        },
    };
    lex.code(false, 0);
    let mut b = Builder::new(src, Lang::Ruby, lex.l.out, KEYWORDS);
    // Expanded-array attributes add generated names only in ordinary source.
    // Explicit metaprogramming or a same-file attr DSL override can change
    // what such a call does, even if its argument array is literal. Scan
    // once, not once per declaration. Legacy scalar/percent forms keep
    // their previous behaviour.
    let array_attribute_context_uncertain = (0..b.len()).any(|i| {
        b.kind(i) == Some(Tk::Ident)
            && (b.any(
                i,
                &[
                    "send",
                    "__send__",
                    "public_send",
                    "eval",
                    "class_eval",
                    "module_eval",
                    "instance_eval",
                    "define_method",
                    "define_singleton_method",
                    "alias",
                    "alias_method",
                    "undef",
                    "undef_method",
                    "remove_method",
                    "prepend",
                    "extend",
                    "include",
                    "method_added",
                    "singleton_method_added",
                ],
            ) || b.is(i, "def")
                && (i + 1..(i + 4).min(b.len()))
                    .any(|k| b.any(k, &["attr", "attr_reader", "attr_writer", "attr_accessor"])))
    });

    // Ruby's overloaded slash and shift operators can make bracket diagnosis
    // ambiguous. Never report a bracket error from an uncertain tokenization.
    if !lex.certain {
        b.file.errors.clear();
        b.file.rename_incomplete = true;
    }
    if !b.file.errors.is_empty() {
        b.file.rename_incomplete = true;
    }
    let Some((ends, complete)) = block_ends(&b) else {
        b.file.rename_incomplete = true;
        for i in 0..b.len() {
            if b.ident(i) {
                b.mark(i, Role::Uncertain);
            }
        }
        return b.finish();
    };
    b.file.rename_incomplete |= !complete;
    let all = (0, src.len() as u32);
    let file_scope = b.scope(ScopeKind::Block, all, 0);
    let mut frames = vec![Frame {
        end: b.len(),
        scope: file_scope,
        boundary: true,
        owner: None,
        receiver: None,
    }];
    let mut locals: HashMap<(u32, &str), usize> = HashMap::new();
    let mut fields: HashMap<(u32, &str), usize> = HashMap::new();
    let mut pending_fields = Vec::new();
    let mut attributes = std::collections::HashSet::new();
    let mut singleton_scopes = HashMap::new();
    let mut known_types = std::collections::HashSet::new();
    let mut forced_locals = std::collections::HashSet::new();
    let mut loop_in = std::collections::HashSet::new();
    let mut rescue_arrows = std::collections::HashSet::new();
    let mut lambda_bodies = std::collections::HashSet::new();
    let mut uncertain_names = std::collections::HashSet::new();
    let mut i = 0;
    while i < b.len() {
        while frames.len() > 1 && frames.last().unwrap().end <= i {
            frames.pop();
        }
        let frame = frames.last().unwrap();
        let scope = frame.scope;
        let owner = frame.owner;
        let receiver = frame.receiver;
        let prev = i.checked_sub(1);
        let member = prev.is_some_and(|p| b.any(p, &[".", "::", "&."]));
        let symbol = prev.is_some_and(|p| b.is(p, ":") && b.end(p) == b.start(i));
        if !member
            && !symbol
            && (b.text(i).len() == 2
                && b.text(i).as_bytes()[0] == b'_'
                && matches!(b.text(i).as_bytes()[1], b'1'..=b'9')
                || !frame.boundary && b.is(i, "it"))
        {
            // Numbered / implicit block parameter names are not normal
            // lexical declarations. Do not guess which receiver binds them.
            b.file.rename_incomplete = true;
            uncertain_names.insert(b.text(i));
        }
        if b.kind(i) == Some(Tk::Str) {
            let raw = b.text(i);
            for (prefix, close) in [("(?<", '>'), ("(?'", '\'')] {
                for (at, _) in raw.match_indices(prefix) {
                    let tail = &raw[at + prefix.len()..];
                    let name = tail
                        .char_indices()
                        .take(128)
                        .find(|&(_, c)| c == close)
                        .map(|(end, _)| &tail[..end]);
                    if let Some(name) = name.filter(|n| {
                        n.chars().next().is_some_and(ident_start)
                            && n.chars().all(crate::code::lex::ident_part)
                    }) {
                        b.file.rename_incomplete = true;
                        uncertain_names.insert(name);
                    }
                }
            }
        }
        // Ruby's loop and rescue binders live in the surrounding lexical scope.
        // Model simple binders, refuse uncertain destructuring and pattern forms.
        if !member && !symbol && b.is(i, "for") {
            let z = line_end(&b, i);
            let sep = (i + 1..z).find(|&k| b.is(k, "in"));
            if let Some(sep) = sep {
                loop_in.insert(sep);
                if sep == i + 2 && simple_local(&b, i + 1) {
                    forced_locals.insert(i + 1);
                } else {
                    b.file.rename_incomplete = true;
                    remember_uncertain(&b, i + 1, sep, &mut uncertain_names);
                }
            } else {
                b.file.rename_incomplete = true;
            }
        }
        if !member && !symbol && b.is(i, "in") && !loop_in.contains(&i) {
            b.file.rename_incomplete = true;
            remember_uncertain(&b, i + 1, line_end(&b, i), &mut uncertain_names);
        }
        if !member && !symbol && b.is(i, "rescue") {
            let z = line_end(&b, i);
            if let Some(arrow) = (i + 1..z).find(|&k| b.is(k, "=>")) {
                rescue_arrows.insert(arrow);
                if simple_local(&b, arrow + 1) {
                    forced_locals.insert(arrow + 1);
                } else {
                    b.file.rename_incomplete = true;
                    remember_uncertain(&b, arrow + 1, z, &mut uncertain_names);
                }
            }
        }
        // A simple multiple assignment at a statement boundary declares each
        // LHS variable, not only the last one directly adjacent to '='.
        let statement = i == 0
            || b.newline_before(i)
            || prev.is_some_and(|p| b.any(p, &[";", "then", "else", "do", "begin"]));
        if !member && !symbol && statement && (b.is(i + 1, ",") || b.any(i, &["(", "*"])) {
            let z = line_end(&b, i);
            let mut names = Vec::new();
            let mut k = i;
            while k < z && simple_local(&b, k) && names.len() < 512 {
                names.push(k);
                k += 1;
                if !b.is(k, ",") {
                    break;
                }
                k += 1;
            }
            if names.len() > 1 && b.is(k, "=") && !prev.is_some_and(|p| b.any(p, &["(", "[", ","]))
            {
                forced_locals.extend(names);
            } else if let Some(eq) = (i..z).find(|&k| b.is(k, "=")) {
                // Nested/splatted LHS or other unsupported assignment-shaped
                // construct: do not bind names by guess.
                if (i..eq).any(|k| b.is(k, ",")) {
                    b.file.rename_incomplete = true;
                    remember_uncertain(&b, i, eq, &mut uncertain_names);
                }
            }
        }
        // Rightward pattern assignment's bindings are not ordinary expressions.
        // If not an obvious hash rocket, fail closed.
        if b.is(i, "=>") && !rescue_arrows.contains(&i) {
            let in_hash = (i.saturating_sub(128)..i)
                .rev()
                .find(|&k| b.any(k, &["{", "("]) && b.close(k) > i)
                .is_some_and(|k| {
                    if b.is(k, "{") {
                        !k.checked_sub(1)
                            .is_some_and(|p| b.ident(p) || b.any(p, &[")", "]", "->"]))
                    } else {
                        k.checked_sub(1).is_some_and(|p| b.ident(p))
                    }
                });
            if !in_hash {
                b.file.rename_incomplete = true;
                remember_uncertain(&b, i + 1, line_end(&b, i), &mut uncertain_names);
            }
        }
        // Lambda parameters precede the opening block rather than appearing
        // between |...|. Give the parameter list and body one closure scope.
        if b.is(i, "->") {
            let (a, z, body) = if b.is(i + 1, "(") {
                let close = b.close(i + 1);
                (i + 2, close, close.saturating_add(1))
            } else if simple_local(&b, i + 1) && b.any(i + 2, &["{", "do"]) {
                (i + 1, i + 2, i + 2)
            } else {
                (i + 1, i + 1, i + 1)
            };
            if a < z && z < b.len() && b.any(body, &["{", "do"]) {
                let end = if b.is(body, "{") {
                    b.close(body)
                } else {
                    ends.get(&body).copied().unwrap_or(b.len())
                };
                if end > body && frames.len() <= MAX_DEPTH {
                    let upper = b.file.scopes[scope as usize].span.1;
                    let range = (b.start(i), b.end(end).min(upper).max(b.start(i)));
                    let f = b.scope(ScopeKind::Block, range, scope);
                    let mut k = a;
                    let mut params = Vec::new();
                    let mut valid = true;
                    while k < z {
                        if !simple_local(&b, k) || params.len() >= 512 {
                            valid = false;
                            break;
                        }
                        params.push(k);
                        k += 1;
                        if b.is(k, "=") {
                            k += 1;
                            if !(matches!(b.kind(k), Some(Tk::Number | Tk::Str))
                                || b.any(k, &["true", "false", "nil"]))
                            {
                                valid = false;
                            }
                            let start = k;
                            while k < z && !b.is(k, ",") {
                                let close = b.close(k);
                                k = if close < z { close + 1 } else { k + 1 };
                            }
                            if k != start + 1 {
                                valid = false;
                            }
                        }
                        if k == z {
                            break;
                        }
                        if !b.is(k, ",") {
                            valid = false;
                            break;
                        }
                        k += 1;
                    }
                    if valid {
                        for k in params {
                            let id = b.declare(f, Kind::Parameter, k);
                            locals.insert((f, b.text(k)), id);
                        }
                    } else {
                        b.file.rename_incomplete = true;
                        remember_uncertain(&b, a, z, &mut uncertain_names);
                    }
                    lambda_bodies.insert(body);
                    frames.push(Frame {
                        end,
                        scope: f,
                        boundary: false,
                        owner,
                        receiver,
                    });
                    i += 1;
                    continue;
                }
            } else if a != z || !b.any(body, &["{", "do", "("]) {
                b.file.rename_incomplete = true;
                remember_uncertain(&b, i + 1, line_end(&b, i), &mut uncertain_names);
            }
        }
        if !symbol
            && b.any(
                i,
                &[
                    "send",
                    "__send__",
                    "public_send",
                    "method",
                    "public_method",
                    "instance_method",
                    "public_instance_method",
                    "instance_methods",
                    "private_instance_methods",
                    "protected_instance_methods",
                    "singleton_methods",
                    "singleton_class",
                    "methods",
                    "respond_to?",
                    "method_missing",
                    "respond_to_missing?",
                    "define_method",
                    "define_singleton_method",
                    "alias",
                    "alias_method",
                    "undef",
                    "undef_method",
                    "remove_method",
                    "instance_variable_get",
                    "instance_variable_set",
                    "instance_variable_defined?",
                    "remove_instance_variable",
                    "class_variable_get",
                    "class_variable_set",
                    "const_get",
                    "const_set",
                    "const_defined?",
                    "remove_const",
                    "eval",
                    "class_eval",
                    "module_eval",
                    "instance_eval",
                    "binding",
                    "local_variable_get",
                    "local_variable_set",
                    "class_exec",
                    "module_exec",
                    "instance_exec",
                    "extend",
                    "include",
                    "prepend",
                    "module_function",
                    "autoload",
                ],
            )
        {
            b.file.rename_incomplete = true;
        }
        if !member && !symbol && b.any(i, &["alias", "undef"]) {
            // The left side of alias is not a reference to an existing method.
            let z = line_end(&b, i);
            for j in i + 1..z {
                if b.ident(j) || b.kind(j) == Some(Tk::Str) {
                    b.mark(j, Role::Uncertain);
                }
            }
            i = z.max(i + 1);
            continue;
        }
        if symbol && (b.ident(i) || b.kind(i) == Some(Tk::Str)) {
            // Symbols can be method names, argument labels or ordinary values.
            // Do not guess a target, and do not perform a partial rename.
            b.mark(i, Role::Uncertain);
        } else if !member
            && owner.is_some()
            && frames.last().is_some_and(|f| f.boundary)
            && b.file.scopes[scope as usize].kind == ScopeKind::Block
            && b.any(i, &["attr", "attr_reader", "attr_writer", "attr_accessor"])
            && at_statement(&b, i)
        {
            let parent = owner.unwrap();
            let paren = b.is(i + 1, "(");
            let a = i + 1 + usize::from(paren);
            let z = if paren {
                b.close(i + 1)
            } else {
                line_end(&b, i)
            };
            // Static symbol/string names and literal splats only.
            let mut declarations = Vec::new();
            let mut k = a;
            let mut valid = z < b.len() || !paren;
            let mut array_splat = false;
            while valid && k < z {
                if k - a > 512 {
                    valid = false;
                    break;
                }
                let splat = b.is(k, "*");
                let k0 = k + usize::from(splat);
                let next = if splat && b.is(k0, "[") {
                    array_splat = true;
                    append_attribute_array(&b, k0, z, &mut declarations)
                } else {
                    append_attribute_atom(&b, k0, z, splat, &mut declarations)
                };
                let Some(next) = next else {
                    valid = false;
                    break;
                };
                k = next;
                if k == z {
                    break;
                }
                if !b.is(k, ",") {
                    valid = false;
                    break;
                }
                k += 1;
            }
            if array_splat {
                // The new form must not infer conditional/deferred generated
                // attributes or choose one of repeated name declarations.
                let mut seen = std::collections::HashSet::new();
                valid &= !array_attribute_context_uncertain
                    && declarations.iter().all(|(_, _, n)| seen.insert(*n));
                if paren && z + 1 < b.len() {
                    valid &= b.is(z + 1, ";")
                        || b.newline_before(z + 1) && !b.any(z + 1, &[".", "&.", "::", "{", "do"]);
                }
            }
            if valid {
                let reader = !b.is(i, "attr_writer");
                let writer = !b.is(i, "attr_reader") && !b.is(i, "attr");
                let full = (
                    b.start(i),
                    b.end(if paren { z } else { z.saturating_sub(1) }),
                );
                for (n, span, name) in declarations {
                    attributes.insert((parent, name));
                    if b.kind(n) == Some(Tk::Str) {
                        b.mark(n, Role::Uncertain);
                    }
                    for is_writer in [false, true] {
                        if (is_writer && !writer) || (!is_writer && !reader) {
                            continue;
                        }
                        let id = b.declare_span(parent, Kind::Method, span);
                        let s = b.sym(id);
                        s.full = full;
                        s.head = full;
                        s.rename_unsafe = true;
                        if is_writer {
                            s.name = format!("{name}=").into();
                        }
                    }
                }
            } else {
                b.file.rename_incomplete = true;
                for j in a..z.min(b.len()) {
                    if b.ident(j) || b.kind(j) == Some(Tk::Str) {
                        b.mark(j, Role::Uncertain);
                    }
                }
            }
            i = (z + usize::from(paren)).min(b.len()).max(i + 1);
            continue;
        } else if !symbol && b.any(i, &["attr", "attr_reader", "attr_writer", "attr_accessor"]) {
            // Runtime/nonclass attribute declaration is not statically owned.
            b.file.rename_incomplete = true;
        } else if !member && !symbol && b.is(i, "class") && b.is(i + 1, "<<") {
            let end = ends.get(&i).copied().unwrap_or(b.len());
            let class = owner.and_then(|p| singleton_scopes.get(&p).copied());
            if let Some(class) =
                class.filter(|class| b.is(i + 2, "self") && receiver == Some(*class))
            {
                let range = (b.start(i), b.end(end.min(b.len())));
                // Inside the singleton class body self is a meta-class, not C.
                let meta = b.type_scope("?", range, class);
                let local = b.scope(ScopeKind::Block, range, meta);
                frames.push(Frame {
                    end,
                    scope: local,
                    boundary: true,
                    owner: Some(class),
                    receiver: None,
                });
                i = i.saturating_add(3);
                continue;
            }
            // Singleton definitions on arbitrary values have unknown ownership.
            b.file.rename_incomplete = true;
            for j in i + 2..end.min(b.len()) {
                if b.ident(j) {
                    b.mark(j, Role::Uncertain);
                }
            }
            i = (end + 1).min(b.len());
            continue;
        } else if !member && !symbol && b.any(i, &["class", "module"]) && b.ident(i + 1) {
            let mut name = i + 1;
            while b.is(name + 1, "::") && b.ident(name + 2) && name - i < 128 {
                name += 2;
            }
            let end = ends.get(&i).copied().unwrap_or_else(|| line_end(&b, i));
            let last = b.end(end);
            let p = owner.unwrap_or(0);
            let actual = b.text(name).to_owned();
            let lexical = owner.map_or("", |o| &*b.file.scopes[o as usize].owner);
            let prefix = if name > i + 1 {
                let explicit = (i + 1..name)
                    .filter(|k| b.ident(*k))
                    .map(|k| b.text(k))
                    .collect::<Vec<_>>()
                    .join("::");
                if !lexical.is_empty() {
                    // A relative qualified declaration in a nested class can
                    // refer to a different constant table at runtime.
                    b.file.rename_incomplete = true;
                }
                explicit
            } else {
                lexical
                    .strip_suffix(SINGLETON)
                    .unwrap_or(lexical)
                    .to_owned()
            };
            let full_name = if prefix.is_empty() {
                actual.clone()
            } else {
                format!("{prefix}::{actual}")
            };
            let id = b.declare(
                p,
                if b.is(i, "class") {
                    Kind::Class
                } else {
                    Kind::Module
                },
                name,
            );
            b.sym(id).container = prefix.into();
            let head_end = line_end(&b, i).min(end).max(name + 1);
            let base = if b.is(name + 1, "<") && b.ident(name + 2) {
                let mut k = name + 2;
                let mut parts = vec![b.text(k)];
                while b.is(k + 1, "::") && b.ident(k + 2) && parts.len() < 16 {
                    k += 2;
                    parts.push(b.text(k));
                }
                let mut base = parts.join("::");
                if parts.len() == 1 && !b.sym(id).container.is_empty() {
                    let candidate = format!("{}::{base}", b.sym(id).container);
                    if known_types.contains(&candidate) {
                        base = candidate;
                    }
                }
                Some(base)
            } else {
                None
            };
            let start = b.start(i);
            let head = b.end(head_end - 1);
            let s = b.sym(id);
            s.full = (start, last.max(head));
            s.head = (start, head);
            if let Some(base) = base {
                s.bases.push(base.into());
            }
            let range = (start, last.max(head));
            known_types.insert(full_name.clone());
            let type_scope = b.type_scope(&full_name, range, p);
            let singleton = b.type_scope(&format!("{full_name}{SINGLETON}"), range, type_scope);
            singleton_scopes.insert(type_scope, singleton);
            let local_scope = b.scope(ScopeKind::Block, range, singleton);
            frames.push(Frame {
                end: end.max(name + 1),
                scope: local_scope,
                boundary: true,
                owner: Some(type_scope),
                receiver: Some(singleton),
            });
            i = name + 1;
            continue;
        } else if !member && !symbol && b.is(i, "def") {
            let (name, head_end, args, endless) = def_head(&b, i);
            if !frame.boundary || b.file.scopes[scope as usize].kind == ScopeKind::Function {
                b.file.rename_incomplete = true;
                let end = ends.get(&i).copied().unwrap_or_else(|| line_end(&b, i));
                for j in i + 1..end.min(b.len()) {
                    if b.ident(j) {
                        b.mark(j, Role::Uncertain);
                    }
                }
                i = (end + 1).min(b.len());
                continue;
            }
            let explicit_self = b.is(i + 1, "self") && b.any(i + 2, &[".", "::"]);
            let arbitrary_receiver = b.ident(i + 1) && b.any(i + 2, &[".", "::"]);
            if arbitrary_receiver
                || explicit_self && owner.and_then(|o| singleton_scopes.get(&o)).is_none()
            {
                b.file.rename_incomplete = true;
                let end = ends.get(&i).copied().unwrap_or_else(|| line_end(&b, i));
                for j in i + 1..end.min(b.len()) {
                    if b.ident(j) {
                        b.mark(j, Role::Uncertain);
                    }
                }
                i = (end + 1).min(b.len());
                continue;
            }
            if !b.ident(name) {
                // Operator methods need their own receiver/function scope.
                // Until modeled, never certify edits to a matching name
                // across this unparsed method body.
                let end = ends.get(&i).copied().unwrap_or_else(|| line_end(&b, i));
                b.mark_rename_opaque(i + 1, end);
                i += 1;
                continue;
            }
            if b.any(
                name,
                &[
                    "method_missing",
                    "respond_to_missing?",
                    "const_missing",
                    "method_added",
                    "singleton_method_added",
                    "inherited",
                    "append_features",
                    "extend_object",
                    "included",
                    "prepended",
                    "extended",
                ],
            ) {
                b.file.rename_incomplete = true;
            }
            let end = if endless {
                line_end(&b, i)
            } else {
                ends.get(&i).copied().unwrap_or(b.len())
            };
            let end = end.max(head_end);
            let start = b.start(i);
            let last = b.end(end.min(b.len()));
            let head = b.end(head_end.max(name + 1) - 1);
            let method_owner = if explicit_self {
                owner.and_then(|o| singleton_scopes.get(&o).copied())
            } else {
                owner
            };
            let p = method_owner.unwrap_or(0);
            let kind = if method_owner.is_some() {
                Kind::Method
            } else {
                Kind::Function
            };
            let setter = b.is(name + 1, "=") && b.end(name) == b.start(name + 1);
            let id = b.declare(p, kind, name);
            if setter {
                let n = format!("{}=", b.text(name));
                b.sym(id).name = n.into();
                // Writer-call tokens exclude '='. Refuse separate writer
                // rename until we can prove all assignment spellings.
                b.sym(id).rename_unsafe = true;
            }
            let arg_span = args.map(|(a, z)| (b.start(a), b.start(z)));
            let s = b.sym(id);
            s.full = (start, last.max(head));
            s.head = (start, head);
            s.args = arg_span;
            let range = (b.start(name), last.max(head));
            let f = b.scope(ScopeKind::Function, range, p);
            if let Some((a, z)) = args {
                let mut k = a;
                while k < z {
                    while b.any(k, &["*", "**", "&"]) {
                        k += 1;
                    }
                    if b.any(k, &["(", "[", "{"]) {
                        b.file.rename_incomplete = true;
                        remember_uncertain(&b, k, b.close(k).min(z), &mut uncertain_names);
                    } else if b.ident(k) {
                        let n = b.text(k);
                        let id = b.declare(f, Kind::Parameter, k);
                        locals.insert((f, n), id);
                    }
                    while k < z && !b.is(k, ",") {
                        let q = b.close(k);
                        k = if q < z { q + 1 } else { k + 1 };
                    }
                    k += 1;
                }
            }
            frames.push(Frame {
                end,
                scope: f,
                boundary: true,
                owner: method_owner,
                receiver: method_owner,
            });
            i = name + 1;
            continue;
        } else if !member && b.any(i, &["do", "{"]) {
            if lambda_bodies.contains(&i) {
                i += 1;
                continue;
            }
            let close = if b.is(i, "{") {
                b.close(i)
            } else {
                ends.get(&i).copied().unwrap_or(i)
            };
            // A brace after an invocation or lambda starts a block; braces
            // in a hash literal are not lexical closure scopes.
            let block = b.is(i, "do") && ends.contains_key(&i)
                || b.is(i, "{") && prev.is_some_and(|p| b.ident(p) || b.any(p, &[")", "]", "->"]));
            if block && close > i + 1 && frames.len() <= MAX_DEPTH {
                let upper = b.file.scopes[scope as usize].span.1;
                let range = (b.start(i), b.end(close).min(upper).max(b.start(i)));
                let f = b.scope(ScopeKind::Block, range, scope);
                let mut after = i + 1;
                if b.is(i + 1, "|") {
                    let mut end = i + 2;
                    while end < close && end - i < 512 && !b.is(end, "|") && !b.newline_before(end)
                    {
                        end += 1;
                    }
                    if b.is(end, "|") {
                        if (i + 2..end).any(|k| b.any(k, &["(", "[", "{", "*", "**", "&"])) {
                            b.file.rename_incomplete = true;
                            remember_uncertain(&b, i + 2, end, &mut uncertain_names);
                        } else {
                            for k in i + 2..end {
                                if b.ident(k) && (k == i + 2 || b.any(k - 1, &[",", ";"])) {
                                    let id = b.declare(f, Kind::Parameter, k);
                                    locals.insert((f, b.text(k)), id);
                                }
                            }
                        }
                        after = end + 1;
                    } else {
                        b.file.rename_incomplete = true;
                    }
                } else if b.is(i + 1, "||") {
                    after += 1;
                }
                frames.push(Frame {
                    end: close,
                    scope: f,
                    boundary: false,
                    owner,
                    receiver,
                });
                i = after;
                continue;
            } else if b.is(i, "{")
                && prev.is_some_and(|p| b.any(p, &["->", ")"]))
                && close >= b.len()
            {
                b.file.rename_incomplete = true;
            }
        } else if !member && b.any(i, &["require", "require_relative", "load"]) {
            let path = i + 1 + usize::from(b.is(i + 1, "("));
            if b.kind(path) == Some(Tk::Str) {
                let t = b.text(path);
                if let Some(s) = t
                    .strip_prefix('"')
                    .and_then(|v| v.strip_suffix('"'))
                    .or_else(|| t.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
                {
                    if !s.contains(['\\', '#', '$']) && !s.is_empty() {
                        let module = if b.is(i, "require_relative") && !s.starts_with('.') {
                            format!("./{s}")
                        } else {
                            s.to_owned()
                        };
                        let range = (b.start(path) + 1, b.end(path) - 1);
                        b.file.links.push((range, module.as_str().into()));
                        b.file.globs.push(module.into());
                    }
                }
            }
        }
        if !member && !symbol && b.ident(i) {
            let n = b.text(i);
            let existing = frames
                .iter()
                .rev()
                .find_map(|f| locals.get(&(f.scope, n)).copied());
            let mut current = None;
            for f in frames.iter().rev() {
                if let Some(&id) = locals.get(&(f.scope, n)) {
                    current = Some(id);
                    break;
                }
                if f.boundary {
                    break;
                }
            }
            let assignment = forced_locals.contains(&i)
                || b.any(
                    i + 1,
                    &[
                        "=", "+=", "-=", "*=", "/=", "%=", "**=", "<<=", ">>=", "&=", "|=", "^=",
                        "||=", "&&=",
                    ],
                );
            let label = b.is(i + 1, ":") && b.end(i) == b.start(i + 1);
            if label {
                // A label with an explicit value is not a local-variable use.
                // A shorthand label can be both a keyword argument and a local.
                // Don't guess the receiver: reject potentially partial rename.
                b.mark(i, Role::Uncertain);
            } else if n.starts_with("@@") {
                b.mark(i, Role::Uncertain);
                b.file.rename_incomplete = true;
            } else if n.starts_with('@') {
                if let Some(owner) = receiver {
                    if let Some(&id) = fields.get(&(owner, n)) {
                        b.bind(i, id);
                    } else if assignment {
                        let id = b.declare(owner, Kind::Field, i);
                        fields.insert((owner, n), id);
                    } else {
                        pending_fields.push((i, owner, n));
                    }
                } else {
                    b.mark(i, Role::Uncertain);
                }
            } else if assignment {
                if let Some(id) = current {
                    b.bind(i, id);
                    b.sym(id).ty = "".into();
                } else {
                    let kind = if n.starts_with(char::is_uppercase) {
                        Kind::Constant
                    } else {
                        Kind::Variable
                    };
                    let p = if kind == Kind::Constant {
                        owner.unwrap_or(0)
                    } else if n.starts_with('$') {
                        0
                    } else {
                        scope
                    };
                    let id = b.declare(p, kind, i);
                    locals.insert((scope, n), id);
                    let mut ty = String::new();
                    if b.ident(i + 2) && b.text(i + 2).starts_with(char::is_uppercase) {
                        let mut k = i + 2;
                        let mut path = vec![b.text(k)];
                        while b.is(k + 1, "::")
                            && b.ident(k + 2)
                            && b.text(k + 2).starts_with(char::is_uppercase)
                            && path.len() < 16
                        {
                            k += 2;
                            path.push(b.text(k));
                        }
                        if b.any(k + 1, &[".", "::"]) && b.is(k + 2, "new") {
                            // An unqualified nested constant can be resolved
                            // lexically only when a matching known class exists.
                            ty = path.join("::");
                            if path.len() == 1 {
                                if let Some(o) = owner {
                                    let prefix = b.file.scopes[o as usize]
                                        .owner
                                        .strip_suffix(SINGLETON)
                                        .unwrap_or(&b.file.scopes[o as usize].owner);
                                    let candidate = format!("{prefix}::{ty}");
                                    if known_types.contains(&candidate) {
                                        ty = candidate;
                                    }
                                }
                            }
                        }
                    }
                    b.sym(id).ty = ty.into();
                }
            } else if let Some(id) = current {
                if !n.starts_with(['@', '$']) {
                    let next = i + 1;
                    let same_line = next < b.len() && !b.newline_before(next);
                    let command_arg = same_line
                        && b.end(i) < b.start(next)
                        && (matches!(b.kind(next), Some(Tk::Number | Tk::Str))
                            || b.ident(next)
                            || b.is(next, ":") && b.end(next) == b.start(next + 1));
                    let block = same_line && b.any(next, &["{", "do"]);
                    let splat = same_line
                        && b.end(i) < b.start(next)
                        && b.any(next, &["*", "**", "&"])
                        && b.end(next) == b.start(next + 1);
                    if b.is(next, "(") || (command_arg || block || splat) && at_statement(&b, i) {
                        // Ruby command-call syntax and explicit arguments call
                        // the method even beside a same-spelled local variable.
                        b.mark(i, Role::Call);
                    } else if command_arg
                        || block
                        || splat
                        || same_line
                            && b.end(i) < b.start(next)
                            && b.any(next, &["[", "-", "+"])
                            && b.end(next) == b.start(next + 1)
                    {
                        // Command/block precedence and unary arguments can be
                        // ambiguous in a larger expression. Never rename a guess.
                        b.file.rename_incomplete = true;
                        b.mark(i, Role::Uncertain);
                    } else {
                        b.bind(i, id);
                    }
                } else {
                    b.bind(i, id);
                }
            } else if existing.is_some()
                && !n.starts_with('$')
                && !n.starts_with(char::is_uppercase)
            {
                // A method or class does not close over outer local variables.
                // Constants and globals are not such locals.
                b.mark(i, Role::Ignore);
            }
        }
        if let Some(&end) = ends.get(&i) {
            if !b.any(i, &["def", "class", "module"]) && end < b.len() {
                b.file.folds.push((b.start(i), b.end(end)));
            }
        }
        i += 1;
    }
    for (i, owner, n) in pending_fields {
        if let Some(&id) = fields.get(&(owner, n)) {
            b.bind(i, id);
        } else {
            b.mark(i, Role::Uncertain);
        }
    }
    for ((owner, field), id) in fields {
        if field
            .strip_prefix('@')
            .is_some_and(|name| attributes.contains(&(owner, name)))
        {
            b.sym(id).rename_unsafe = true;
        }
    }
    if !uncertain_names.is_empty() {
        let declared: std::collections::HashSet<_> = b.file.symbols.iter().map(|s| s.at).collect();
        for i in 0..b.len() {
            if b.ident(i)
                && uncertain_names.contains(b.text(i))
                && !declared.contains(&(b.start(i), b.end(i)))
            {
                b.file.aliased.remove(&(i as u32));
                b.mark(i, Role::Uncertain);
            }
        }
    }
    b.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code::testing::{goto, no_errors, outline, refs, robust, Project};
    #[test]
    fn simple_character_escapes_are_opaque() {
        for raw in [
            r"?\C-[",
            r"?\C-]",
            r"?\M-(",
            r"?\c[",
            r"?\c]",
            r"?\x5b",
            r"?\133",
            r"?\u005B",
            r"?\u{005B}",
        ] {
            let src = format!("value = {raw}\nvalue");
            let f = parse(&src);
            assert!(f.errors.is_empty(), "{src}: {:?}", f.errors);
            assert!(
                f.tokens
                    .iter()
                    .enumerate()
                    .any(|(i, t)| t.kind == Tk::Str && f.text(&src, i) == raw),
                "{src}"
            );
        }
        goto(&[(
            "a.rb",
            r"¤value = ?\C-[
§value",
        )]);
    }

    const SAMPLE: &str = r##"#!/usr/bin/env ruby
require_relative 'helpers'
module Geometry
  class Shape
    def initialize(name)
      @name = name
    end
    def label(prefix = 'shape')
      "#{prefix}: #{@name}"
    end
  end
  class Box < Shape
    PI = 3.14
    def area(width, height)
      result = width * height
      [1, 2].each do |factor|
        result += factor
      end
      result if result > 0
    end
    def side(x) = x * 2
  end
end
def calculate(value, flag = true)
  label = %Q{value=#{value}}
  regex = /[a-z]+#{value}/i
  words = %w[alpha beta]
  doc = <<~TEXT
    body #{value} [({}
  TEXT
  puts label, regex, words, doc
end
calculate(4)
"##;
    #[test]
    fn outline_and_prefixes() {
        no_errors(Lang::Ruby, SAMPLE);
        robust(Lang::Ruby, SAMPLE);
        let out = outline(Lang::Ruby, SAMPLE);
        for expected in [
            "Module Geometry",
            "Class Geometry.Shape",
            "Method Geometry::Shape.initialize",
            "Field Geometry::Shape.@name",
            "Class Geometry.Box",
            "Method Geometry::Box.area",
            "Parameter width",
            "Parameter factor",
            "Function calculate",
            "Variable label",
            "Variable regex",
            "Variable doc",
        ] {
            assert!(out.iter().any(|s| s == expected), "{expected}: {out:?}");
        }
    }
    #[test]
    fn lexical_and_members() {
        goto(&[("a.rb", "def f(¤x)\n  puts \"#{§x}\"\nend")]);
        goto(&[(
            "a.rb",
            "def f(x)\n  [1].each do |¤x|\n   puts §x\n  end\nend",
        )]);
        goto(&[(
            "a.rb",
            "class A\n def ¤go(x)\n x\n end\nend\na = A.new\na.§go(1)",
        )]);
        goto(&[(
            "a.rb",
            "class A\n def init(x)\n ¤@x = x\n end\n def read\n §@x\n end\nend",
        )]);
        goto(&[
            ("a.rb", "require_relative 'helpers'\n§hello(1)"),
            ("helpers.rb", "def ¤hello(a)\n puts a\nend"),
        ]);
        refs(&[(
            "a.rb",
            "def f(¤§x)\n puts \"#{¤x}\"\n puts ¤x\nend\ndef g(x)\n puts x\nend",
        )]);
        let p = Project::new(&[("a.rb", "def f(§x)\n puts \"#{x}\"\n puts 'x'\nend")]);
        assert_eq!(
            p.rename("y").unwrap(),
            ["def f(y)\n puts \"#{y}\"\n puts 'x'\nend"]
        );
        let p = Project::new(&[("a.rb", "def f(alpha)\n §\nend")]);
        assert!(p.labels().iter().any(|x| x == "alpha"));
    }
    #[test]
    fn literal_contexts() {
        let sample = r###"ops = { :/ => "divide", :[] => "get", :[]= => "set", :% => "modulo" }
def handle(text)
  if text.empty?
    /[\[]/
  else
    /#{text}+/i
  end
  sample = $'
  second = $"
  third = $`
  char = ?)
  line %[hello #{text}]
  @name = text
  puts "value=#@name"
end
"###;
        no_errors(Lang::Ruby, sample);
        robust(Lang::Ruby, sample);
    }

    #[test]
    fn deep_nesting() {
        for text in [
            "def f()\n",
            "if true\n",
            "a={",
            "foo { |x| ",
            "\"#{",
            "begin\n",
        ] {
            let _ = parse(&text.repeat(100_000));
        }
    }
}

#[cfg(test)]
mod attribute_regressions {
    use super::*;
    use crate::code::testing::{goto, no_errors, robust, Project};
    use serde_json::json;

    #[test]
    fn flat_literal_array_splats_index_only_complete_static_attributes() {
        let src = "class C\n attr_reader(*[:radius, \"color\",])\n attr_writer *[:height, :length]\n attr_accessor(*[:width, \"age\"], :depth)\nend\nc=C.new\nc.§";
        let p = Project::new(&[("a.rb", src)]);
        let labels = p.labels();
        for expected in [
            "radius", "color", "height=", "length=", "width", "width=", "age", "age=", "depth",
            "depth=",
        ] {
            assert!(
                labels.contains(&expected.to_owned()),
                "{expected}: {labels:?}"
            );
        }
        for absent in ["radius=", "color=", "height", "length"] {
            assert!(!labels.contains(&absent.to_owned()), "{absent}: {labels:?}");
        }
        goto(&[("a.rb","class C\n attr_reader(*[:¤radius, \"color\"])\nend\nclass D\n attr_reader :radius\nend\nc=C.new\nc.§radius")]);
        goto(&[(
            "a.rb",
            "class C\n attr_writer(*[:height,\"¤length\"])\nend\nc=C.new\nc.§length = 2",
        )]);
        goto(&[(
            "a.rb",
            "class C\n attr_accessor *[:width,\"¤age\"]\nend\nc=C.new\nc.§age",
        )]);
        goto(&[(
            "a.rb",
            "class C\n attr_accessor *[:width,\"¤age\"]\nend\nc=C.new\nc.§age=1",
        )]);
        for text in [
            "class C\n attr_accessor(*[:radius,:size])\nend\nc=C.new\nc.§radius",
            "class C\n attr_writer(*[:radius,:size])\nend\nc=C.new\nc.§radius=1",
            "class C\n attr_reader(*[:radius,:size])\n def init\n §@radius=1\n end\nend",
        ] {
            assert!(
                Project::new(&[("a.rb", text)]).rename("updated").is_err(),
                "{text}"
            );
        }
        for call in [
            "attr_reader([:radius])",
            "attr_reader(*[:radius, dynamic_name])",
            "attr_reader(*[:radius, *names])",
            "attr_reader(*[:radius, [:nested]])",
            "attr_reader(*[:radius, :radius])",
            "attr_reader(*[:radius, \"#{name}\"])",
            "attr_reader(*[:radius]) if enabled",
            "attr_reader(*[:radius]).other",
            "attr_reader(*[:radius]) { puts :other }",
        ] {
            let src = format!("class C\n {call}\nend");
            let f = parse(&src);
            assert!(
                !f.symbols.iter().any(|s| s.kind == Kind::Method
                    && s.container.as_ref() == "C"
                    && s.name.as_ref() == "radius"),
                "{call}"
            );
            assert!(f.rename_incomplete, "{call}");
        }
        for before in [
            "def self.attr_reader(*names)\n nil\n end",
            "define_singleton_method(:attr_reader) { |*names| nil }",
            "class_eval { nil }",
        ] {
            let text = format!("class C\n {before}\n attr_reader(*[:radius])\nend\nclass D\n attr_reader :radius\nend\nc=C.new\nc.§radius");
            goto(&[("a.rb", &text)]);
            assert!(
                Project::new(&[("a.rb", &text)]).rename("updated").is_err(),
                "{before}"
            );
        }
        for call in [
            "attr_reader(*[:radius, dynamic_name])",
            "attr_reader(*[:radius, :radius])",
            "attr_reader(*[:radius]) if enabled",
        ] {
            let text = format!(
                "class C\n {call}\nend\nclass D\n attr_reader :radius\nend\nc=C.new\nc.§radius"
            );
            goto(&[("a.rb", &text)]);
            assert!(
                Project::new(&[("a.rb", &text)]).rename("updated").is_err(),
                "{call}"
            );
        }
        let f = parse("class C\n attr_reader(*[])\nend");
        assert!(!f.symbols.iter().any(|s| s.kind == Kind::Method));
    }

    #[test]
    fn generated_attributes() {
        let src = r#"class C
 attr_reader :radius
 attr_writer(:height)
 attr_accessor :width, "color"
 def initialize(r)
 @radius = r
 end
end
c=C.new(1)
c.
"#;
        no_errors(Lang::Ruby, src);
        robust(Lang::Ruby, src);
        let p = Project::new(&[(
            "a.rb",
            &src.replace(
                "c.
", "c.§
",
            ),
        )]);
        let labels = p.labels();
        for name in ["radius", "height=", "width", "width=", "color", "color="] {
            assert!(labels.iter().any(|l| l == name), "{name}: {labels:?}");
        }
        assert!(!labels
            .iter()
            .any(|l| matches!(l.as_str(), "radius=" | "height")));
        goto(&[(
            "a.rb",
            "class C
 attr_reader :¤radius
end
c=C.new
c.§radius",
        )]);
        goto(&[(
            "a.rb",
            "class C
 attr_writer :¤radius
end
c=C.new
c.§radius = 2",
        )]);
        goto(&[(
            "a.rb",
            "class C
 attr_writer :radius
end
c=C.new
c.§radius",
        )]);
        goto(&[(
            "a.rb",
            "class C
 attr_reader :radius
end
c=C.new
c.§radius = 2",
        )]);
        goto(&[(
            "a.rb",
            "class C
 def configure
 attr_reader :radius
 end
end
c=C.new
c.§radius",
        )]);
        let p = Project::new(&[(
            "a.rb",
            "class C
 attr_reader :radius
 def init(x)
 §@radius=x
 end
end",
        )]);
        assert!(p.ask("prepareRename", json!({})).unwrap().is_null());
        assert!(p.rename("@other").is_err());
        let p = Project::new(&[(
            "a.rb",
            "class C
 attr_accessor :radius
end
c=C.new
c.§radius",
        )]);
        assert!(p.rename("other").is_err());
    }

    #[test]
    fn refuses_ambiguous_symbol_dispatch() {
        for literal in [":greet", r#":"greet""#, r#""greet""#] {
            let text = format!(
                "def §greet
 :ok
end
greet
send({literal})
"
            );
            let p = Project::new(&[("a.rb", &text)]);
            assert!(p.rename("hello").is_err());
        }
        let p = Project::new(&[(
            "a.rb",
            "def §greet
 :ok
end
greet
",
        )]);
        assert_eq!(
            p.rename("hello").unwrap(),
            ["def hello
 :ok
end
hello
"]
        );
        let p = Project::new(&[
            (
                "a.rb",
                "class C
 def f
 §@radius=1
 end
end",
            ),
            (
                "b.rb",
                "class C
 attr_reader :radius
end",
            ),
        ]);
        assert!(p.rename("@other").is_err());
    }
}

#[cfg(test)]
mod adversarial_remediation {
    use super::*;
    use crate::code::testing::{goto, no_errors, robust, sound, Project};
    use serde_json::json;

    fn refuse(src: &str, new: &str) {
        let p = Project::new(&[("a.rb", src)]);
        assert!(p.rename(new).is_err(), "{src}");
    }

    #[test]
    fn ruby_setter_and_singleton_identity() {
        goto(&[(
            "a.rb",
            "class C\n def ¤radius=(n)\n @radius=n\n end\nend\nc=C.new\nc.§radius=2",
        )]);
        goto(&[(
            "a.rb",
            "class C\n def radius=(n)\n @radius=n\n end\nend\nc=C.new\nc.§radius",
        )]);
        refuse(
            "class C\n def §radius=(n)\n @radius=n\n end\nend\nc=C.new\nc.radius=2",
            "other",
        );
        goto(&[("a.rb","class C\n def self.greet\n :singleton\n end\n def ¤greet\n :instance\n end\nend\nc=C.new\nc.§greet")]);
        goto(&[("a.rb","class C\n def self.¤greet\n :singleton\n end\n def greet\n :instance\n end\nend\nC.§greet")]);
        goto(&[(
            "a.rb",
            "class C\n def self.greet\n end\nend\nc=C.new\nc.§greet",
        )]);
        goto(&[("a.rb", "class C\n def greet\n end\nend\nC.§greet")]);
        let p = Project::new(&[(
            "a.rb",
            "class C\n def self.greet\n end\n def §greet\n end\nend\nC.greet\nc=C.new\nc.greet",
        )]);
        assert_eq!(
            p.rename("hello").unwrap(),
            ["class C\n def self.greet\n end\n def hello\n end\nend\nC.greet\nc=C.new\nc.hello"]
        );
        let p = Project::new(&[(
            "a.rb",
            "class C\n class << self\n attr_reader :count\n end\n attr_writer :value\nend\nC.§",
        )]);
        let labels = p.labels();
        assert!(
            labels.contains(&"count".to_owned()) && !labels.contains(&"value=".to_owned()),
            "{labels:?}"
        );
        let p=Project::new(&[("a.rb","class C\n class << self\n attr_reader :count\n end\n attr_writer :value\nend\nc=C.new\nc.§")]);
        let labels = p.labels();
        assert!(
            labels.contains(&"value=".to_owned()) && !labels.contains(&"count".to_owned()),
            "{labels:?}"
        );
        let p=Project::new(&[("a.rb","class C\n @radius=2\n def self.show\n @radius\n end\n def initialize\n §@radius=1\n end\n def show\n @radius\n end\nend")]);
        assert_eq!(p.rename("@other").unwrap(),["class C\n @radius=2\n def self.show\n @radius\n end\n def initialize\n @other=1\n end\n def show\n @other\n end\nend"]);
        let p = Project::new(&[("a.rb", "class C\n §FOO=1\n def f\n FOO\n end\nend")]);
        assert_eq!(
            p.rename("BAR").unwrap(),
            ["class C\n BAR=1\n def f\n BAR\n end\nend"]
        );
    }

    #[test]
    fn ruby_namespace_and_parameterless_block() {
        goto(&[("a.rb","module A\n class Item\n def ¤value\n :a\n end\n end\nend\nmodule B\n class Item\n def value\n :b\n end\n end\nend\na=A::Item.new\na.§value")]);
        let p=Project::new(&[("a.rb","module A\n class Item\n def §value\n :a\n end\n end\nend\nmodule B\n class Item\n def value\n :b\n end\n end\nend\nA::Item.new.value\nB::Item.new.value")]);
        assert_eq!(p.rename("changed").unwrap(),["module A\n class Item\n def changed\n :a\n end\n end\nend\nmodule B\n class Item\n def value\n :b\n end\n end\nend\nA::Item.new.changed\nB::Item.new.value"]);
        for (open, close) in [("2.times do", "end"), ("2.times {", "}"), ("f=-> {", "}")] {
            let text=format!("def temporary\n :method\nend\n{open}\n §temporary=1\n puts temporary\n{close}\nputs temporary");
            let p = Project::new(&[("a.rb", &text)]);
            let wanted=format!("def temporary\n :method\nend\n{open}\n changed=1\n puts changed\n{close}\nputs temporary");
            assert_eq!(p.rename("changed").unwrap(), [wanted]);
        }
    }

    #[test]
    fn ruby_static_attributes_and_dynamic_rename_refusal() {
        let text="class C\n attr_reader %s(radius), %q(color)\n attr_writer(*%i[height length])\n attr_accessor(*%w[width age])\nend\nc=C.new\nc.§";
        no_errors(Lang::Ruby, &text.replace('§', ""));
        robust(Lang::Ruby, &text.replace('§', ""));
        let p = Project::new(&[("a.rb", text)]);
        let labels = p.labels();
        for expected in [
            "radius", "color", "height=", "length=", "width", "width=", "age", "age=",
        ] {
            assert!(
                labels.contains(&expected.to_owned()),
                "{expected}: {labels:?}"
            );
        }
        for absent in ["radius=", "color=", "height", "length"] {
            assert!(!labels.contains(&absent.to_owned()), "{labels:?}");
        }
        refuse(
            "class C\n attr_reader %s(radius)\n def init\n §@radius=1\n end\nend",
            "@other",
        );
        let p = Project::new(&[
            ("a.rb", "class C\n def init\n §@radius=1\n end\nend"),
            ("b.rb", "class C\n attr_accessor %s(radius)\nend"),
        ]);
        assert!(p.rename("@other").is_err());
        for call in [
            "send(%s(greet))",
            "send(%q(greet))",
            "send(*%i[greet])",
            "send('gr' 'eet')",
            "define_method(%s(greet)) { :new }",
            "alias another greet",
        ] {
            refuse(&format!("def §greet\n :ok\nend\ngreet\n{call}"), "hello");
        }
        refuse(
            "class C\n def method_missing(name,*args)\n :ok\n end\n def §greet\n end\nend",
            "hello",
        );
        refuse(
            "class C\n def f\n §@radius=1\n instance_variable_get(%s(@radius))\n end\nend",
            "@other",
        );
        let p = Project::new(&[(
            "a.rb",
            "def emit(s)\nend\ndef §greet\n :ok\nend\nemit <<EOF\ngreet\nEOF\ngreet",
        )]);
        assert!(p.ask("prepareRename", json!({})).unwrap().is_null());
        assert!(p.rename("hello").is_err());
    }

    #[test]
    fn ruby_identifier_categories_and_malformed_runs() {
        refuse("class §Point\nend\np=Point.new", "point");
        refuse("def f\n §x=1\n puts x\nend", "X");
        refuse("def f\n §x=1\n puts x\nend", "x?");
        refuse("class C\n def f\n §@x=1\n end\nend", "@x?");
        refuse("def §greet(x)\n x\nend\ngreet(1)", "greet=");
        refuse("class C\n §FOO=1\nend", "foo");
        let malformed = "@".repeat(100_000);
        let start = std::time::Instant::now();
        sound(Lang::Ruby, &malformed);
        assert!(start.elapsed().as_secs() < 10);
    }
}

#[cfg(test)]
mod binder_adversarial_regressions {
    use crate::code::testing::{goto, refs, Project};

    fn rename(src: &str, new: &str, want: &str) {
        let p = Project::new(&[("a.rb", src)]);
        assert_eq!(p.rename(new).unwrap(), [want], "{src}");
    }
    fn refuse(src: &str, new: &str) {
        let p = Project::new(&[("a.rb", src)]);
        assert!(p.rename(new).is_err(), "{src}");
    }
    #[test]
    fn ruby_simple_binders_keep_method_namespace_distinct() {
        for binding in [
            "for target in [1,2]\n puts target\nend\nputs target",
            "target,y=1,2\nputs target",
            "begin\n raise\nrescue => target\n puts target\nend",
            "target **= 2\nputs target",
            "target <<= 2\nputs target",
        ] {
            let src = format!("def §target\n :method\nend\n{binding}\ntarget()");
            let want = format!("def other\n :method\nend\n{binding}\nother()");
            rename(&src, "other", &want);
        }
        rename(
            "def greet\n :ok\nend\n§greet=1\ngreet()\nputs greet",
            "other",
            "def greet\n :ok\nend\nother=1\ngreet()\nputs other",
        );
        goto(&[("a.rb", "def ¤greet\n :ok\nend\ngreet=1\n§greet()")]);
    }
    #[test]
    fn ruby_lambda_shadow_and_uncertain_binders() {
        for param in ["x", "x=2"] {
            rename(
                &format!("def f\n §x=1\n g=->({param}) {{ x+1 }}\n puts x\nend"),
                "other",
                &format!("def f\n other=1\n g=->({param}) {{ x+1 }}\n puts other\nend"),
            );
        }
        for param in ["(x,y)", "*x", "**x", "&x"] {
            refuse(
                &format!("def f\n §x=1\n proc do |{param}|\n puts x\n end\n puts x\nend"),
                "other",
            );
        }
        refuse(
            "def §target\n :method\nend\ncase [1]\nin [target]\n puts target\nend\ntarget()",
            "other",
        );
        refuse(
            "def §name\n :method\nend\ndef f((name,y))\n puts name\nend\nname()",
            "other",
        );
        refuse(
            "def §name\n :ok\nend\n/(?<name>.+)/ =~ \"abc\"\nputs name\nname()",
            "other",
        );
        for numbered in ["_1", "_9"] {
            refuse("def f\n §x=1\n puts x\nend", numbered);
        }
        rename(
            "def f\n §x=1\n puts x\nend",
            "_10",
            "def f\n _10=1\n puts _10\nend",
        );
        rename(
            "def f\n §x=1\n h={:foo => x}\n puts x\nend",
            "other",
            "def f\n other=1\n h={:foo => other}\n puts other\nend",
        );
    }
    #[test]
    fn ruby_writer_references_and_percent_word_whitespace() {
        refs(&[("a.rb","class C\n def ¤radius=(n)\n @radius=n\n end\nend\nc=C.new\nc.¤§radius = 2\nc.¤radius = 3")]);
        refs(&[(
            "a.rb",
            "class C\n attr_accessor :¤radius\nend\nc=C.new\nc.¤§radius = 2\nc.¤radius = 3",
        )]);
        let p = Project::new(&[(
            "a.rb",
            "class C\n attr_reader(*%w[foo\u{a0}bar])\nend\nc=C.new\nc.§",
        )]);
        assert!(!p.labels().iter().any(|s| s == "foo" || s == "bar"));
    }
}

#[cfg(test)]
mod command_call_regressions {
    use crate::code::testing::{goto, Project};
    #[test]
    fn ruby_command_call_does_not_rename_local_shadow() {
        for call in [
            "greet 2",
            "greet \"arg\"",
            "greet { puts :hello }",
            "greet do\n puts :hello\nend",
        ] {
            let text = format!("def greet(x=nil)\n :ok\nend\n§greet=1\n{call}\nputs greet");
            let p = Project::new(&[("a.rb", &text)]);
            let want = format!("def greet(x=nil)\n :ok\nend\nother=1\n{call}\nputs other");
            assert_eq!(p.rename("other").unwrap(), [want]);
        }
        goto(&[("a.rb", "def ¤greet(x)\n :ok\nend\ngreet=1\n§greet 2")]);
        let p = Project::new(&[("a.rb", "def greet(x)\n :ok\nend\n§greet=1\nputs greet+2")]);
        assert_eq!(
            p.rename("other").unwrap(),
            ["def greet(x)\n :ok\nend\nother=1\nputs other+2"]
        );
        let p = Project::new(&[("a.rb", "def f\n §x=1\n puts x\n")]);
        assert!(p.rename("other").is_err());
    }
}
