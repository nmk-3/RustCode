//! Tokens of JavaScript, TypeScript and JSX. Whether `/` starts a regular
//! expression and `<` an element depends on what precedes them, so brackets
//! are tracked together with what they mean.
use crate::code::{
    lex::{ident_part, ident_start, Lexer},
    model::{Role, Span, Tk, Token},
};
use std::collections::{HashMap, HashSet};

const OPS: &[&str] = &[
    "=>", "==", "===", "!=", "!==", "<=", ">=", "&&", "||", "??", "&&=", "||=", "??=", "?.", "...",
    "+=", "-=", "*=", "/=", "%=", "**", "**=", "&=", "|=", "^=", "<<", "<<=", "++", "--",
];
/// Keywords after which an expression starts.
const BEFORE_VALUE: &[&str] = &[
    "return",
    "typeof",
    "instanceof",
    "in",
    "new",
    "delete",
    "void",
    "throw",
    "case",
    "do",
    "else",
    "yield",
    "await",
    "default",
    "extends",
];

#[derive(Default)]
pub struct Lexed {
    pub tokens: Vec<Token>,
    /// Roles by start offset, in order.
    pub roles: Vec<(u32, Role)>,
    /// Elements: where they start and end.
    pub elements: HashMap<u32, u32>,
    /// The `{` of expressions inside elements.
    pub holes: HashSet<u32>,
}

enum Context {
    /// Whether it is the header of an `if` or a loop.
    Paren(bool),
    Bracket,
    Brace {
        block: bool,
        /// Between `case` and its colon.
        case: bool,
    },
    Template,
    Hole,
    /// Inside `<name …>`.
    Tag {
        start: u32,
        name: Span,
        closing: bool,
        named: bool,
        component: bool,
        /// Open `<` of type arguments.
        angle: u32,
    },
    /// Between the tags of an element.
    Body {
        start: u32,
        name: Span,
    },
}

struct Js<'a, 'o> {
    l: Lexer<'a>,
    out: &'o mut Lexed,
    stack: Vec<Context>,
    /// Whether the last token ends a value, so that `/` divides.
    end: bool,
    case_colon: usize,
    jsx: bool,
    closers: HashMap<String, usize>,
    /// Bytes looked at in search of the end of tags.
    searched: usize,
}

/// Tokens of `src` from the offset `from` on, added to `out`.
pub fn lex(src: &str, from: usize, jsx: bool, out: &mut Lexed) {
    let mut js = Js {
        l: Lexer::new(src),
        out,
        stack: Vec::new(),
        end: false,
        case_colon: usize::MAX,
        jsx,
        closers: HashMap::new(),
        searched: 0,
    };
    js.l.pos = from;
    if js.l.at("#!") {
        js.l.line_comment();
    }
    while js.l.pos < src.len() {
        match js.stack.last() {
            Some(Context::Tag { .. }) => js.tag(),
            Some(Context::Body { .. }) => js.body(),
            _ => js.code(),
        }
    }
    js.leave();
    let Js { l, out, .. } = js;
    if out.tokens.is_empty() {
        out.tokens = l.out;
    } else {
        out.tokens.extend(l.out);
    }
}

impl Js<'_, '_> {
    fn op(&mut self, len: usize) {
        let start = self.l.pos;
        self.l.pos += len;
        self.l.push(Tk::Op, start);
    }
    /// Text of the last token but `n`, comments not counted.
    fn before(&self, n: usize) -> &str {
        let mut tokens = self.l.out.iter().rev().filter(|t| t.kind != Tk::Comment);
        tokens
            .nth(n)
            .map_or("", |t| &self.l.src[t.start as usize..t.end as usize])
    }
    fn new_line(&self) -> bool {
        let end = self.l.out.last().map_or(0, |t| t.end as usize);
        self.l.src[end.min(self.l.pos)..self.l.pos].contains(['\n', '\r'])
    }

    fn code(&mut self) {
        self.l.space();
        let Some(c) = self.l.peek() else { return };
        match c {
            '/' if self.l.at("//") => self.l.line_comment(),
            '/' if self.l.at("/*") => self.l.block_comment("/*", "*/", false),
            '<' if self.l.at("<!--") => self.l.line_comment(),
            '-' if self.l.at("-->") && self.new_line() => self.l.line_comment(),
            '"' | '\'' => {
                self.string(c, true);
                self.end = true;
            }
            '`' => self.template(1),
            '0'..='9' => self.number(),
            '.' if self.l.byte(1).is_ascii_digit() => self.number(),
            '(' => {
                let control = |s: &str| matches!(s, "if" | "while" | "for" | "with");
                let name = self.before(0);
                let header = control(name) && !matches!(self.before(1), "." | "?.")
                    || name == "await" && self.before(1) == "for";
                self.stack.push(Context::Paren(header));
                self.op(1);
                self.end = false;
            }
            '[' => {
                self.stack.push(Context::Bracket);
                self.op(1);
                self.end = false;
            }
            '{' => {
                let block = self.opens_block();
                self.stack.push(Context::Brace { block, case: false });
                self.op(1);
                self.end = false;
            }
            ')' => {
                self.end = true;
                if let Some(Context::Paren(header)) = self.stack.last() {
                    self.end = !header;
                    self.stack.pop();
                }
                self.op(1);
            }
            ']' => {
                if let Some(Context::Bracket) = self.stack.last() {
                    self.stack.pop();
                }
                self.op(1);
                self.end = true;
            }
            '}' => self.close_brace(),
            '/' if !self.end && self.regex() => self.end = true,
            '<' if !self.end && self.element() => {
                self.open_tag(false);
            }
            // Never `>>`, which may close two lists of type arguments.
            '>' => {
                self.op(if self.l.at(">=") { 2 } else { 1 });
                self.end = false;
            }
            '#' if self.l.src[self.l.pos + 1..]
                .chars()
                .next()
                .is_some_and(|c| ident_start(c) || c == '$') =>
            {
                let start = self.l.pos;
                self.l.pos += 1;
                let s = self.l.rest();
                self.l.pos += s
                    .find(|c: char| !ident_part(c) && c != '$')
                    .unwrap_or(s.len());
                self.l.push(Tk::Ident, start);
                self.end = true;
            }
            _ if ident_start(c) || c == '$' => {
                let member = matches!(self.before(0), "." | "?.");
                self.l.ident("$\u{200c}\u{200d}");
                let word = self.before(0).to_owned();
                self.end = member || !BEFORE_VALUE.contains(&&*word);
                if !member && matches!(&*word, "case" | "default") {
                    if let Some(Context::Brace { block: true, case }) = self.stack.last_mut() {
                        *case = true;
                    }
                }
            }
            ':' => {
                if let Some(Context::Brace { case, .. }) = self.stack.last_mut() {
                    if std::mem::take(case) {
                        self.case_colon = self.l.pos;
                    }
                }
                self.op(1);
                self.end = false;
            }
            _ => {
                let postfix = self.end && !self.new_line();
                if self.l.at("?.") && self.l.byte(2).is_ascii_digit() {
                    self.op(1);
                } else {
                    self.l.op(OPS);
                }
                self.end = postfix && matches!(self.before(0), "!" | "++" | "--");
            }
        }
    }

    fn number(&mut self) {
        let start = self.l.pos;
        self.l.number();
        // `1.` and `1.e5`, but not `1..toFixed`.
        if self.l.byte(0) == b'.'
            && !self.l.src[start..self.l.pos].contains(['.', 'x', 'n'])
            && !matches!(self.l.byte(1), b'.')
            && !ident_start(self.l.src[self.l.pos + 1..].chars().next().unwrap_or(' '))
        {
            self.l.pos += 1;
            self.l.out.last_mut().unwrap().end += 1;
        }
        self.end = true;
    }

    /// A string in quotes. Attribute values know no escapes but may span lines.
    fn string(&mut self, quote: char, escapes: bool) {
        let start = self.l.pos;
        self.l.pos += 1;
        while let Some(c) = self.l.peek() {
            if escapes && c == '\\' {
                self.l.pos += 1;
                if self.l.at("\r\n") {
                    self.l.pos += 1;
                }
                self.l.bump();
                continue;
            }
            if escapes && (c == '\n' || c == '\r') {
                break;
            }
            self.l.bump();
            if c == quote {
                break;
            }
        }
        self.l.push(Tk::Str, start);
    }

    /// A piece of a template up to its end or the next `${`; `skip` steps
    /// over the opening backtick.
    fn template(&mut self, skip: usize) {
        let start = self.l.pos;
        self.l.pos += skip;
        loop {
            let s = self.l.rest();
            self.l.pos += s.find(['`', '$', '\\']).unwrap_or(s.len());
            match self.l.byte(0) {
                b'`' => {
                    self.l.pos += 1;
                    self.l.push(Tk::Str, start);
                    self.end = true;
                    return;
                }
                b'$' if self.l.byte(1) == b'{' => {
                    self.l.push(Tk::Str, start);
                    self.op(2);
                    self.stack.push(Context::Template);
                    self.end = false;
                    return;
                }
                b'\\' => {
                    self.l.pos += 1;
                    self.l.bump();
                }
                0 if self.l.pos >= self.l.src.len() => {
                    self.l.push(Tk::Str, start);
                    self.end = true;
                    return;
                }
                _ => self.l.bump(),
            }
        }
    }

    fn close_brace(&mut self) {
        // Broken code may have left brackets open.
        let brace =
            |c: &Context| matches!(c, Context::Brace { .. } | Context::Template | Context::Hole);
        let open = self.stack.iter().rposition(brace);
        self.op(1);
        self.end = false;
        let Some(n) = open else { return };
        self.stack.truncate(n + 1);
        match self.stack.pop() {
            Some(Context::Template) => self.template(0),
            Some(Context::Brace { block, .. }) => self.end = !block,
            _ => {}
        }
    }

    /// Whether a `{` here starts a block or the like rather than an object.
    fn opens_block(&self) -> bool {
        let Some((kind, last)) = self.l.last() else {
            return true;
        };
        match kind {
            Tk::Ident => matches!(last, "do" | "else") || !BEFORE_VALUE.contains(&last),
            Tk::Op => match last {
                ";" | "{" | "}" | ")" | "=>" | ">" | "]" => true,
                ":" => {
                    let start = self.l.out.last().map_or(0, |t| t.start as usize);
                    start == self.case_colon
                        || matches!(
                            self.stack.last(),
                            None | Some(Context::Brace { block: true, .. })
                        ) && matches!(self.before(2), "" | ";" | "{" | "}")
                }
                _ => false,
            },
            _ => true,
        }
    }

    fn regex(&mut self) -> bool {
        let start = self.l.pos;
        let mut class = false;
        // A slash in a class that is never closed, as in the broken `/[a/`.
        let mut fallback = None;
        let mut chars = self.l.rest()[1..].char_indices();
        while let Some((i, c)) = chars.next() {
            match c {
                '\n' | '\r' => break,
                '\\' => {
                    if chars.next().is_none_or(|(_, c)| c == '\n') {
                        break;
                    }
                }
                '[' => class = true,
                ']' => class = false,
                '/' => {
                    fallback = fallback.or(Some(i));
                    if !class {
                        fallback = Some(i);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(end) = fallback else { return false };
        self.l.pos += end + 2;
        let s = self.l.rest();
        self.l.pos += s.find(|c: char| !ident_part(c)).unwrap_or(s.len());
        self.l.push(Tk::Str, start);
        true
    }

    /// Whether `<` starts an element, not a type cast or type parameters.
    /// Without a way to end the element, the rest of the file would be taken
    /// for its text, so look for one first.
    fn element(&mut self) -> bool {
        let rest = &self.l.rest()[1..];
        if rest.starts_with('>') {
            return self.closer("") > self.l.pos;
        }
        if !rest.starts_with(|c| ident_start(c) || c == '$') {
            return false;
        }
        let len = rest
            .find(|c: char| !ident_part(c) && !"$-.:".contains(c))
            .unwrap_or(rest.len());
        let name = &rest[..len];
        let after = rest[len..].trim_start();
        if after.starts_with([',', '=', '[', '(', '|', '&'])
            || after.starts_with("extends ")
            || name == "const"
            || !self.jsx
                && matches!(
                    name,
                    "any" | "string" | "number" | "boolean" | "unknown" | "object" | "never"
                )
        {
            return false;
        }
        if self.closer(name) > self.l.pos {
            return true;
        }
        // `<a b="…" c={…} />`
        let (mut depth, mut angle, mut last) = (0, 0, 0);
        // Tags nested in attributes are seen again and again.
        let limit = if self.searched > 20 * self.l.src.len() {
            50
        } else {
            4000
        };
        self.searched += after.len().min(limit);
        let mut bytes = after.bytes().enumerate();
        while let Some((i, c)) = bytes.next() {
            match c {
                b'"' | b'\'' => {
                    for (_, q) in bytes.by_ref() {
                        if q == c {
                            break;
                        }
                    }
                }
                b'{' => depth += 1,
                b'}' => depth -= 1,
                b'<' if depth == 0 => angle += 1,
                b'>' if depth == 0 && angle == 0 => return last == b'/',
                b'>' if depth == 0 => angle -= 1,
                b';' if depth == 0 => return false,
                _ => {}
            }
            if depth < 0 {
                return false;
            }
            if i > limit {
                return self.jsx;
            }
            last = c;
        }
        false
    }
    /// Offset of the last closing tag for `name`, or 0.
    fn closer(&mut self, name: &str) -> usize {
        if let Some(&at) = self.closers.get(name) {
            return at;
        }
        let at = self.l.src.rfind(&format!("</{name}>")).unwrap_or(0);
        self.closers.insert(name.to_owned(), at);
        at
    }

    fn open_tag(&mut self, closing: bool) {
        let start = self.l.pos as u32;
        self.op(if closing { 2 } else { 1 });
        self.stack.push(Context::Tag {
            start,
            name: (0, 0),
            closing,
            named: false,
            component: false,
            angle: 0,
        });
    }
    fn role(&mut self, role: Role) {
        let at = self.l.out.last().map_or(0, |t| t.start);
        self.out.roles.push((at, role));
    }

    fn tag(&mut self) {
        self.l.space();
        let Some(c) = self.l.peek() else { return };
        let Some(Context::Tag {
            start,
            name,
            closing,
            named,
            component,
            angle,
        }) = self.stack.last_mut()
        else {
            return;
        };
        let (start, closing) = (*start, *closing);
        match c {
            '/' if self.l.at("/*") => self.l.block_comment("/*", "*/", false),
            '/' if self.l.at("//") => self.l.line_comment(),
            '/' if self.l.at("/>") => {
                self.stack.pop();
                self.op(2);
                self.finish(start);
            }
            '>' if *angle > 0 => {
                *angle -= 1;
                self.op(1);
            }
            '>' if closing => {
                let name = *name;
                self.stack.pop();
                self.op(1);
                self.close_tag(name);
            }
            '>' => {
                let name = *name;
                self.stack.pop();
                self.stack.push(Context::Body { start, name });
                self.op(1);
            }
            '<' if *angle > 0 || self.l.out.last().is_some_and(|t| t.kind == Tk::Ident) => {
                *angle += 1;
                self.op(1);
            }
            '<' => {
                if self.before(0) == "=" {
                    self.open_tag(false);
                } else {
                    self.leave();
                }
            }
            '{' => {
                self.out.holes.insert(self.l.pos as u32);
                self.stack.push(Context::Hole);
                self.op(1);
                self.end = false;
            }
            '"' | '\'' => self.string(c, false),
            _ if ident_start(c) || c == '$' => {
                if !*named {
                    *named = true;
                    let from = self.l.pos;
                    let s = self.l.rest();
                    let len = s
                        .find(|c: char| !ident_part(c) && !"$-.:".contains(c))
                        .unwrap_or(s.len());
                    let full = &s[..len];
                    *name = (from as u32, (from + len) as u32);
                    *component = full.contains('.')
                        || !full.contains(['-', ':'])
                            && !full.starts_with(|c: char| c.is_lowercase());
                    let role = (!*component).then_some(Role::Ignore);
                    while self.l.pos < from + len {
                        if matches!(self.l.byte(0), b'.' | b':' | b'-') {
                            self.op(1);
                        } else {
                            self.l.ident("$");
                            if let Some(role) = role {
                                self.role(role);
                            }
                        }
                    }
                    return;
                }
                let role = match (*angle, *component) {
                    (0, true) => Some(Role::Member),
                    (0, false) => Some(Role::Ignore),
                    _ => None,
                };
                self.l.ident("$-");
                if let Some(role) = role {
                    self.role(role);
                }
            }
            '=' | ':' | '.' => self.op(1),
            ',' | '|' | '&' | '[' | ']' if *angle > 0 => self.op(1),
            _ => self.leave(),
        }
    }

    fn body(&mut self) {
        let start = self.l.pos;
        let s = self.l.rest();
        let len = s.find(['<', '{', '}']).unwrap_or(s.len());
        let text = s[..len].trim_end();
        self.l.pos += len - s[..len].trim_start().len();
        if !text.trim().is_empty() {
            let from = self.l.pos;
            self.l.pos = start + text.len();
            self.l.push(Tk::Str, from);
        }
        self.l.pos = start + len;
        let next = s[len..].chars().nth(1).unwrap_or(' ');
        match self.l.byte(0) {
            b'{' => {
                self.out.holes.insert(self.l.pos as u32);
                self.stack.push(Context::Hole);
                self.op(1);
                self.end = false;
            }
            // Not allowed in text: the element was never closed.
            b'}' => self.leave(),
            b'<' if next == '/' => self.open_tag(true),
            b'<' if next == '>' || next == '$' || ident_start(next) => self.open_tag(false),
            b'<' => self.op(1),
            _ => {}
        }
    }

    fn close_tag(&mut self, name: Span) {
        let text = |s: Span| &self.l.src[s.0 as usize..s.1 as usize];
        let mut n = self.stack.len();
        for _ in 0..64 {
            match n.checked_sub(1).map(|i| &self.stack[i]) {
                Some(Context::Body { start, name: open }) => {
                    n -= 1;
                    if text(*open) == text(name) {
                        let start = *start;
                        self.stack.truncate(n);
                        self.finish(start);
                        return;
                    }
                }
                _ => return,
            }
        }
    }
    fn finish(&mut self, start: u32) {
        self.out.elements.insert(start, self.l.pos as u32);
        self.end = true;
    }
    /// Give up on the elements that are open here.
    fn leave(&mut self) {
        while let Some(Context::Tag { start, .. } | Context::Body { start, .. }) = self.stack.last()
        {
            let start = *start;
            self.stack.pop();
            self.finish(start);
        }
    }
}
