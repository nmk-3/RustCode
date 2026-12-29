use super::{angles, parts, scope as new_scope, skip, type_scope, DEPTH};
use crate::code::{
    lex::{ident_part, ident_start, Lexer},
    model::{Builder, File, Kind, Role, ScopeKind, Tk, Token, NONE},
    resolve::rust::rebase,
};
use crate::scan::Lang;
use std::collections::HashSet;

pub const KEYWORDS: &[&str] = &[
    "abstract", "as", "async", "await", "become", "box", "break", "const", "continue", "crate",
    "do", "dyn", "else", "enum", "extern", "false", "final", "fn", "for", "if", "impl", "in",
    "let", "loop", "match", "mod", "move", "mut", "override", "priv", "pub", "ref", "return",
    "self", "Self", "static", "struct", "super", "trait", "true", "type", "typeof", "unsafe",
    "unsized", "use", "virtual", "where", "while", "yield",
];
pub const BUILTINS: &[&str] = &[
    "Arc",
    "AsRef",
    "Box",
    "Clone",
    "Copy",
    "Debug",
    "Default",
    "Display",
    "Drop",
    "Eq",
    "Err",
    "Fn",
    "FnMut",
    "FnOnce",
    "From",
    "HashMap",
    "HashSet",
    "Hash",
    "Into",
    "Iterator",
    "None",
    "Ok",
    "Option",
    "Ord",
    "PartialEq",
    "PartialOrd",
    "PathBuf",
    "Rc",
    "RefCell",
    "Result",
    "Send",
    "Some",
    "String",
    "Sync",
    "ToString",
    "TryFrom",
    "Vec",
    "assert",
    "assert_eq",
    "assert_ne",
    "bool",
    "char",
    "dbg",
    "drop",
    "eprintln",
    "f32",
    "f64",
    "format",
    "i128",
    "i16",
    "i32",
    "i64",
    "i8",
    "isize",
    "matches",
    "panic",
    "println",
    "std",
    "str",
    "todo",
    "u128",
    "u16",
    "u32",
    "u64",
    "u8",
    "unimplemented",
    "unreachable",
    "usize",
    "vec",
    "write",
    "writeln",
];
// `<<` and `>>` stay apart because they may belong to nested generics.
const OPS: &[&str] = &[
    "::", "->", "=>", "==", "!=", "<=", "&&", "||", "+=", "-=", "*=", "/=", "%=", "^=", "&=", "|=",
    "..=", "...", "..",
];

fn tokens(src: &str) -> Vec<Token> {
    let mut l = Lexer::new(src);
    if src.starts_with("#!") && !src[2..].trim_start().starts_with('[') {
        l.line_comment();
    }
    loop {
        l.space();
        let Some(c) = l.peek() else { break };
        match c {
            _ if l.at("//") => l.line_comment(),
            _ if l.at("/*") => l.block_comment("/*", "*/", true),
            '"' => l.quoted("\"", "\"", true, true),
            '\'' => quote(&mut l),
            'b' | 'c' | 'r' if string(&mut l) => {}
            '0'..='9' => l.number(),
            _ if ident_start(c) => l.ident(""),
            '>' if l.at(">=") && src[..l.pos].ends_with(char::is_whitespace) => l.op(&[">="]),
            _ => l.op(OPS),
        }
    }
    l.out
}

/// A character literal, or a lifetime or label.
fn quote(l: &mut Lexer) {
    let mut chars = l.rest().chars().skip(1);
    let first = chars.next();
    let start = l.pos;
    match (first, chars.next()) {
        (Some('\\'), _) => l.quoted("'", "'", true, false),
        (Some(c), Some('\'')) => {
            l.pos += 2 + c.len_utf8();
            l.push(Tk::Str, start);
        }
        (Some(c), _) if ident_start(c) => {
            l.pos += 1;
            l.pos += l.rest().find(|c| !ident_part(c)).unwrap_or(l.rest().len());
            l.push(Tk::Op, start);
        }
        _ => l.op(&[]),
    }
}

/// Literals with a prefix, such as `br#"…"#`, and raw identifiers.
fn string(l: &mut Lexer) -> bool {
    let start = l.pos;
    let s = l.rest();
    let letters = s.len() - s.trim_start_matches(['b', 'c', 'r']).len();
    let (prefix, rest) = s.split_at(letters);
    if !matches!(prefix, "b" | "c" | "r" | "br" | "cr") {
        return false;
    }
    if prefix.ends_with('r') {
        let hashes = rest.len() - rest.trim_start_matches('#').len();
        if rest[hashes..].starts_with('"') {
            let close = format!("\"{}", &rest[..hashes]);
            l.quoted(&s[..letters + hashes + 1], &close, false, true);
            return true;
        }
        let named = prefix == "r" && hashes == 1 && rest[1..].starts_with(ident_start);
        if named {
            l.pos += 2;
            let tail = l.rest();
            l.pos += tail.find(|c| !ident_part(c)).unwrap_or(tail.len());
            l.push(Tk::Ident, start);
        }
        return named;
    }
    match rest.as_bytes().first() {
        Some(b'"') => l.quoted(&s[..letters + 1], "\"", true, true),
        Some(b'\'') if prefix == "b" => l.quoted("b'", "'", true, false),
        _ => return false,
    }
    true
}

/// Macros whose string arguments are not format strings.
const PLAIN: &[&str] = &[
    "compile_error",
    "concat",
    "env",
    "include",
    "include_bytes",
    "include_str",
    "json",
    "matches",
    "option_env",
    "quote",
    "regex",
    "stringify",
    "vec",
];

/// Split format strings at the variables they capture, as in `"{name:?}"`.
/// Also returns where names stand that belong to a named argument instead.
fn captures(src: &str, toks: Vec<Token>) -> (Vec<Token>, HashSet<u32>) {
    struct Call {
        /// The first argument that may be a format string.
        want: usize,
        arg: usize,
    }
    let mut named = HashSet::new();
    if !src.contains('{') {
        return (toks, named);
    }
    let text = |i: usize| {
        toks.get(i)
            .map_or("", |t: &Token| &src[t.start as usize..t.end as usize])
    };
    let mut out = Vec::with_capacity(toks.len());
    let mut stack: Vec<Option<Call>> = Vec::new();
    for (i, t) in toks.iter().enumerate() {
        let s = text(i);
        if t.kind == Tk::Op {
            match s {
                "(" | "[" | "{" => {
                    let name = i.checked_sub(2).map_or("", text);
                    let call = i > 1
                        && text(i - 1) == "!"
                        && toks[i - 2].kind == Tk::Ident
                        && !PLAIN.contains(&name);
                    stack.push(call.then_some(Call {
                        want: match name {
                            "assert_eq" | "assert_ne" | "debug_assert_eq" | "debug_assert_ne" => 2,
                            "write" | "writeln" | "assert" | "debug_assert" | "ensure" => 1,
                            _ => 0,
                        },
                        arg: 0,
                    }));
                }
                ")" | "]" | "}" => {
                    stack.pop();
                }
                "," => {
                    if let Some(Some(c)) = stack.last_mut() {
                        c.arg += 1;
                    }
                }
                _ => {}
            }
        }
        let code = |t: &&Token| t.kind != Tk::Comment;
        let near = |t: Option<&Token>| t.map_or("", |t| &src[t.start as usize..t.end as usize]);
        let whole = t.kind == Tk::Str
            && matches!(stack.last(), Some(Some(_)))
            && matches!(
                near(toks[..i].iter().rev().find(code)),
                "(" | "[" | "{" | ","
            )
            && matches!(
                near(toks[i + 1..].iter().find(code)),
                ")" | "]" | "}" | "," | ""
            );
        let format = whole && matches!(stack.last(), Some(Some(c)) if c.arg >= c.want);
        if !format || !s.starts_with(['"', 'r']) {
            out.push(*t);
            continue;
        }
        *stack.last_mut().unwrap() = None;
        let names = placeholders(s);
        let mut from = t.start;
        for (a, b) in &names {
            let (a, b) = (t.start + *a as u32, t.start + *b as u32);
            out.push(Token {
                end: a,
                start: from,
                ..*t
            });
            out.push(Token {
                kind: Tk::Ident,
                start: a,
                end: b,
            });
            from = b;
        }
        out.push(Token { start: from, ..*t });
        if names.is_empty() {
            continue;
        }
        // Names given explicitly: `println!("{x}", x = 1)`.
        let mut depth = 0;
        for (k, token) in toks
            .iter()
            .enumerate()
            .take((i + 300).min(toks.len()))
            .skip(i + 1)
        {
            match text(k) {
                _ if token.kind == Tk::Str => {}
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" if depth == 0 => break,
                ")" | "]" | "}" => depth -= 1,
                "=" if k >= 2 && depth == 0 && text(k - 2) == "," => {
                    let hits = names.iter().filter(|(a, b)| s[*a..*b] == *text(k - 1));
                    named.extend(hits.map(|(a, _)| t.start + *a as u32));
                }
                _ => {}
            }
        }
    }
    (out, named)
}

/// Where a format string names variables: `{a:>b$.c$?}`.
fn placeholders(s: &str) -> Vec<(usize, usize)> {
    let raw = s.starts_with('r');
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let word = |at: usize| {
        let tail = &s[at..];
        let len = tail.find(|c| !ident_part(c)).unwrap_or(tail.len());
        (tail.starts_with(ident_start) && &tail[..len] != "_").then_some((at, at + len))
    };
    while i < b.len() {
        match b[i] {
            b'\\' if !raw && b.get(i + 1) == Some(&b'u') => {
                i += s[i..].find('}').unwrap_or(1);
            }
            b'\\' if !raw => i += 1,
            b'{' if b.get(i + 1) == Some(&b'{') => i += 1,
            b'{' => {
                let Some(end) = s[i..].find('}').map(|n| i + n) else {
                    break;
                };
                let name = word(i + 1);
                let mut at = name.map_or(i + 1, |n| n.1);
                while at < end && (b[at] == b' ' || b[at].is_ascii_digit()) {
                    at += 1;
                }
                if at == end || b[at] == b':' {
                    out.extend(name);
                    // `width$` and `.precision$`
                    let mut k = at + 1;
                    while k < end {
                        match word(k).filter(|_| !s[..k].ends_with(ident_start)) {
                            Some((a, z)) if b.get(z) == Some(&b'$') => {
                                out.push((a, z));
                                k = z;
                            }
                            _ => k += s[k..].chars().next().map_or(1, char::len_utf8),
                        }
                    }
                }
                i = end;
            }
            _ => {}
        }
        i += 1;
    }
    out
}

pub fn parse(src: &str) -> File {
    let (toks, named) = captures(src, tokens(src));
    let mut b = Builder::new(src, Lang::Rust, toks, KEYWORDS);
    if !named.is_empty() {
        for i in 0..b.len() {
            if named.contains(&b.start(i)) {
                b.mark(i, Role::Ignore);
            }
        }
    }
    let mut p = Rust {
        b,
        impls: Vec::new(),
        bounds: Vec::new(),
        owners: Vec::new(),
        mods: Vec::new(),
        stops: Vec::new(),
        chain: Vec::new(),
        dead: 0..0,
    };
    p.stops = stops(&p.b);
    let n = p.b.len();
    p.body(0, n, 0, 0);
    // Traits implemented for the types of this file.
    for (ty, base) in p.impls {
        let found = p.b.file.symbols.iter_mut();
        for s in found.filter(|s| s.kind.is_type() && s.name == ty) {
            if !s.bases.contains(&base) {
                s.bases.push(base.clone());
            }
        }
    }
    p.b.finish()
}

fn stops(b: &Builder) -> Vec<u32> {
    let mut out = vec![b.len() as u32; b.len()];
    let mut next = vec![b.len() as u32];
    for k in (0..b.len()).rev() {
        match b.text(k) {
            _ if b.kind(k) != Some(Tk::Op) => {}
            ")" | "]" | "}" => next.push(k as u32),
            "(" | "[" | "{" if next.len() > 1 && b.mate[k] != NONE => {
                next.pop();
            }
            ";" => *next.last_mut().unwrap() = k as u32,
            _ => {}
        }
        // A closer ends what is inside, not what comes before its bracket.
        out[k] = *next.last().unwrap();
    }
    out
}

struct Rust<'a> {
    b: Builder<'a>,
    /// Types and the traits they implement.
    impls: Vec<(Box<str>, Box<str>)>,
    /// Type parameters in scope and the first trait that bounds each.
    bounds: Vec<(&'a str, Box<str>)>,
    /// What `Self` stands for.
    owners: Vec<Box<str>>,
    /// Inline modules around the current position.
    mods: Vec<&'a str>,
    /// The next `;` or closing bracket after each token, on its own level.
    stops: Vec<u32>,
    /// Closure bodies seen by `expression_end`, and where they end.
    chain: Vec<(usize, usize)>,
    /// Tokens after which no block follows.
    dead: std::ops::Range<usize>,
}

/// How a pattern binds its names.
struct Bind {
    scope: u32,
    kind: Kind,
    from: u32,
    head: (u32, u32),
}

/// Tokens after which an expression, not an operator, must follow.
const OPERAND: &[&str] = &[
    "return", "break", "in", "else", "match", "if", "while", "move", "async", "yield", "static",
];

impl<'a> Rust<'a> {
    fn body(&mut self, lo: usize, hi: usize, scope: u32, depth: usize) {
        let mut i = lo;
        while i < hi {
            i = self.step(i, hi, scope, depth).max(i + 1);
        }
    }

    /// Handle one construct starting at `i` and return where to go on.
    fn step(&mut self, i: usize, hi: usize, scope: u32, depth: usize) -> usize {
        let b = &mut self.b;
        if matches!(b.kind(i), Some(Tk::Str | Tk::Number)) {
            return i + 1;
        }
        match b.text(i) {
            "let" => self.bind(i, hi, scope),
            "$" if b.kind(i + 1) == Some(Tk::Ident) => {
                if !b.is(i + 1, "crate") {
                    b.mark(i + 1, Role::Ignore);
                }
                i + 2
            }
            "!" if i > 0 && b.kind(i - 1) == Some(Tk::Ident) && b.any(i + 1, &["(", "[", "{"]) => {
                self.call(i, hi, scope, depth)
            }
            // `@rule` selects a rule of a macro.
            "@" if b.kind(i + 1) == Some(Tk::Ident) => {
                b.mark(i + 1, Role::Ignore);
                i + 2
            }
            "#" => match self.attribute(i) {
                Some(end) => self.item(i, end + 1, hi, scope, depth).unwrap_or(end + 1),
                None => i + 1,
            },
            "=" if i > 1 && b.ident(i - 1) && b.any(i - 2, &["<", ","]) => {
                // `Iterator<Item = u8>`, or a field of a tracing macro.
                b.mark(i - 1, Role::Ignore);
                i + 1
            }
            _ if depth >= DEPTH => i + 1,
            "|" | "||" if self.operand(i) => self.closure(i, hi, scope, depth),
            "if" | "while" => {
                let open = self.header(i + 1, hi, depth);
                if open >= hi {
                    return i + 1;
                }
                let end = self.b.close(open).min(hi);
                let span = (self.b.start(i), self.b.end(end));
                let inner = new_scope(&mut self.b, ScopeKind::Block, span, scope);
                self.conditions(i + 1, open, inner, depth + 1);
                self.body(open + 1, end, inner, depth + 1);
                end + 1
            }
            "for" if !self.b.is(i + 1, "<") => {
                let mut to = i + 1;
                while to < hi && !self.b.any(to, &["in", ";", "}"]) {
                    to = skip(&self.b, to);
                }
                let open = self.header(to + 1, hi, depth);
                if !self.b.is(to, "in") || open >= hi {
                    return i + 1;
                }
                let end = self.b.close(open).min(hi);
                let span = (self.b.start(i), self.b.end(end));
                let inner = new_scope(&mut self.b, ScopeKind::Block, span, scope);
                let bind = Bind {
                    scope: inner,
                    kind: Kind::Variable,
                    from: self.b.start(open),
                    head: (span.0, self.b.end(open - 1)),
                };
                self.pattern(i + 1, to, &bind);
                self.body(to + 1, open, inner, depth + 1);
                self.body(open + 1, end, inner, depth + 1);
                end + 1
            }
            "match" => {
                let open = self.header(i + 1, hi, depth);
                if open >= hi {
                    return i + 1;
                }
                self.body(i + 1, open, scope, depth + 1);
                let end = self.b.close(open).min(hi);
                self.arms(open + 1, end, scope, depth + 1);
                end + 1
            }
            "{" => {
                if self.literal(i) {
                    self.fields(i, false, None);
                    return i + 1;
                }
                let end = self.b.close(i).min(hi);
                let span = (self.b.start(i), self.b.end(end));
                let inner = new_scope(&mut self.b, ScopeKind::Block, span, scope);
                self.body(i + 1, end, inner, depth + 1);
                end + 1
            }
            _ => self.item(i, i, hi, scope, depth).unwrap_or(i + 1),
        }
    }

    /// `#[…]` or `#![…]` at `i`: its last token. Names inside it are not ours.
    fn attribute(&mut self, i: usize) -> Option<usize> {
        let open = i + 1 + usize::from(self.b.is(i + 1, "!"));
        if !self.b.is(open, "[") {
            return None;
        }
        let end = self.b.close(open).min(self.b.len() - 1);
        for k in open..end {
            if self.b.kind(k) == Some(Tk::Ident) {
                self.b.mark(k, Role::Ignore);
            }
        }
        if self.b.is(open + 1, "path") && self.b.kind(open + 3) == Some(Tk::Str) {
            self.link(open + 3);
        }
        Some(end)
    }
    fn link(&mut self, i: usize) {
        let path = self.b.text(i).trim_matches('"');
        let at = (self.b.start(i), self.b.end(i));
        self.b.file.links.push((at, format!("./{path}").into()));
    }

    /// Whether an operand is expected at `i`, so that `|` opens a closure.
    fn operand(&self, i: usize) -> bool {
        let b = &self.b;
        i == 0
            || match b.kind(i - 1) {
                Some(Tk::Op) => {
                    !b.any(i - 1, &[")", "]", "}", "?"]) && !b.text(i - 1).starts_with('\'')
                }
                Some(Tk::Ident) => b.any(i - 1, OPERAND),
                _ => false,
            }
    }

    /// Declare a name. Items of an inline module belong to that module.
    fn declare(&mut self, scope: u32, kind: Kind, i: usize) -> usize {
        let id = self.b.declare(scope, kind, i);
        if scope != 0 && self.b.file.scopes[scope as usize].kind == ScopeKind::File {
            let owner = self.b.file.scopes[scope as usize].owner.clone();
            self.b.sym(id).container = owner;
        }
        id
    }
    fn is_member(&self, scope: u32) -> bool {
        self.b.file.scopes[scope as usize].kind == ScopeKind::Type
    }

    /// An item whose first token is `first`; attributes end before `i`.
    fn item(
        &mut self,
        first: usize,
        i: usize,
        hi: usize,
        scope: u32,
        depth: usize,
    ) -> Option<usize> {
        let mut k = i;
        while k < hi {
            match self.b.text(k) {
                "#" => k = self.attribute(k)? + 1,
                "pub" => {
                    k += 1;
                    if self.b.is(k, "(") && self.b.any(k + 1, &["crate", "self", "super", "in"]) {
                        k = self.b.close(k) + 1;
                    }
                }
                "const" | "async" | "unsafe" | "safe" | "default" | "auto" | "extern"
                    if depth < DEPTH =>
                {
                    let next = k + 1 + usize::from(self.b.kind(k + 1) == Some(Tk::Str));
                    let modifies = [
                        "fn", "unsafe", "extern", "async", "impl", "trait", "type", "const",
                    ];
                    if !self.b.any(next, &modifies) || self.b.is(next + 1, "{") {
                        break;
                    }
                    k = next;
                }
                _ => break,
            }
        }
        // What does not begin an item continues as an expression.
        let resume = (k > i).then_some(k);
        if depth >= DEPTH || k >= hi {
            return resume;
        }
        // The signature starts after the attributes.
        let mut start = first;
        while start < k && self.b.is(start, "#") {
            start = self.attribute(start).map_or(k, |e| e + 1);
        }
        let span = (first, start);
        let named = self.b.ident(k + 1);
        match self.b.text(k) {
            "fn" if named || self.b.any(k + 1, &["$", "["]) => {
                self.function(span, k, hi, scope, depth)
            }
            "struct" | "enum" if named || self.b.is(k + 1, "$") => {
                Some(self.record(span, k, scope, depth))
            }
            "union" if named && self.b.any(k + 2, &["{", "<"]) => {
                Some(self.record(span, k, scope, depth))
            }
            "trait" if named => Some(self.interface(span, k, scope, depth)),
            "impl" if first < k || k == 0 || self.b.any(k - 1, &["{", "}", ";", "]"]) => {
                self.implementation(k, scope, depth)
            }
            "type" if named => Some(self.alias(span, k, scope)),
            "const" | "static" => self.constant(span, k, hi, scope),
            "mod" if named => Some(self.module(span, k, scope, depth)),
            "use" if !self.b.is(k + 1, "<") => Some(self.imports(k, scope)),
            "extern" if self.b.is(k + 1, "crate") => {
                let b = &mut self.b;
                if b.ident(k + 2) {
                    let name = b.text(k + 2);
                    if !b.is(k + 3, "as") {
                        b.import(scope, k + 2, name, "");
                    } else if b.ident(k + 4) && !b.is(k + 4, "_") {
                        b.import(scope, k + 4, name, "");
                    }
                }
                Some(k + 3)
            }
            "extern" if self.b.is(k + 1, "{") => Some(k + 2),
            // Foreign items are declared right in the surrounding scope.
            "extern" if self.b.is(k + 2, "{") => Some(k + 3),
            "macro_rules" if self.b.is(k + 1, "!") => {
                Some(self.macro_rules(span, k + 2, scope, depth))
            }
            "macro" if named && self.b.any(k + 2, &["(", "{"]) => {
                Some(self.macro_rules(span, k + 1, scope, depth))
            }
            _ => resume,
        }
    }

    /// The first `;`, or `{` that is not part of a type, from `k` on.
    fn signature_end(&self, mut k: usize, hi: usize) -> usize {
        let mut depth = 0;
        while k < hi {
            match self.b.text(k) {
                "<" => depth += 1,
                ">" => depth = (depth - 1).max(0),
                "{" if depth == 0 => return k,
                ";" | "}" | ")" | "]" => return k,
                _ => {}
            }
            k = skip(&self.b, k);
        }
        hi
    }

    fn function(
        &mut self,
        (first, start): (usize, usize),
        i: usize,
        hi: usize,
        scope: u32,
        depth: usize,
    ) -> Option<usize> {
        let b = &self.b;
        let name = b.ident(i + 1).then_some(i + 1);
        let mut k = match b.text(i + 1) {
            "$" => i + 3,
            "[" => b.close(i + 1) + 1,
            _ => i + 2,
        };
        let generics = b.is(k, "<").then_some(k);
        if let Some(g) = generics {
            k = angles(b, g, hi)? + 1;
        }
        if !b.is(k, "(") {
            return Some(i + 1);
        }
        let args = k;
        let after = b.close(args) + 1;
        let open = self.signature_end(after, hi);
        let b = &self.b;
        let end = if b.is(open, "{") {
            b.close(open)
        } else if b.is(open, ";") {
            open
        } else {
            open - 1
        };
        let full = (b.start(first), b.end(end));
        let known = self.bounds.len();
        let member = self.is_member(scope);
        let id = name.map(|n| {
            let kind = if member { Kind::Method } else { Kind::Function };
            let id = self.declare(scope, kind, n);
            let (b, s) = (&self.b, (self.b.end(args), self.b.start(after - 1)));
            let head = (b.start(start), b.end(open.max(1) - 1));
            let d = &mut self.b.file.symbols[id];
            d.full = full;
            d.head = head;
            d.args = Some((s.0.min(s.1), s.1));
            id
        });
        let inner = new_scope(&mut self.b, ScopeKind::Function, full, scope);
        if let Some(g) = generics {
            self.generics(g, inner);
        }
        let filter = (after..open).find(|&k| self.b.is(k, "where"));
        if let Some(w) = filter {
            self.clauses(w + 1, open);
        }
        if self.b.is(after, "->") {
            let ty = self.ty(after + 1, filter.unwrap_or(open));
            if let Some(id) = id {
                self.b.sym(id).ty = ty;
            }
        }
        self.parameters(args + 1, after - 1, inner);
        if self.b.is(open, "{") {
            self.body(open + 1, end.min(hi), inner, depth + 1);
        }
        self.bounds.truncate(known);
        Some(end + 1)
    }

    /// `a: A, (b, c): (B, C)`, of a function or a closure.
    fn parameters(&mut self, lo: usize, hi: usize, scope: u32) {
        for (mut a, z) in parts(&self.b, lo, hi) {
            while self.b.is(a, "#") {
                a = self.attribute(a).map_or(z, |e| e + 1);
            }
            let mut colon = a;
            while colon < z && !self.b.is(colon, ":") {
                colon = skip(&self.b, colon);
            }
            let colon = colon.min(z);
            // `fn f(u8);` in old traits names nothing.
            let closure = self.b.any(lo.max(1) - 1, &["|"]);
            if a >= z || colon == z && !closure {
                continue;
            }
            let bind = Bind {
                scope,
                kind: Kind::Parameter,
                from: self.b.start(a),
                head: (self.b.start(a), self.b.end(z - 1)),
            };
            let ty = self.ty(colon + 1, z);
            if let Some(id) = self.pattern(a, colon, &bind) {
                self.b.sym(id).ty = ty;
            }
        }
    }

    /// Declare the type parameters in `<…>` at `open`.
    fn generics(&mut self, open: usize, scope: u32) {
        let Some(end) = angles(&self.b, open, self.b.len()) else {
            return;
        };
        for (mut a, z) in parts(&self.b, open + 1, end) {
            while self.b.is(a, "#") {
                a = self.attribute(a).map_or(z, |e| e + 1);
            }
            let constant = self.b.is(a, "const");
            a += usize::from(constant);
            if a >= z || !self.b.ident(a) {
                continue;
            }
            let head = (self.b.start(a), self.b.end(z - 1));
            let bound = if constant {
                self.b.type_name(a + 2, z)
            } else if self.b.is(a + 1, ":") {
                self.bound(a + 2, z)
            } else {
                "".into()
            };
            let id = self.b.declare(scope, Kind::TypeParam, a);
            let s = self.b.sym(id);
            s.head = head;
            s.ty = bound.clone();
            if !constant {
                self.bounds.push((self.b.text(a), bound));
            }
        }
    }
    /// `where T: Shape, …` completes what the parameter list left open.
    fn clauses(&mut self, lo: usize, hi: usize) {
        for (a, z) in parts(&self.b, lo, hi) {
            if self.b.is(a + 1, ":") {
                let bound = self.bound(a + 2, z);
                let name = self.b.text(a);
                if let Some(k) = self.bounds.iter().rposition(|k| k.0 == name) {
                    if self.bounds[k].1.is_empty() {
                        self.bounds[k].1 = bound.clone();
                        let mut own = self.b.file.symbols.iter_mut().rev();
                        let s = own.find(|s| s.kind == Kind::TypeParam && *s.name == *name);
                        if let Some(s) = s {
                            s.ty = bound;
                        }
                    }
                }
            }
        }
    }
    /// The first trait in `A + 'b + ?Sized`.
    fn bound(&self, lo: usize, hi: usize) -> Box<str> {
        let mut k = lo;
        while k < hi {
            let from = k;
            while k < hi && !self.b.any(k, &["+", "="]) {
                k = skip(&self.b, k);
            }
            if self.b.text(from).starts_with('\'') || self.b.is(from, "?") {
                k += 1;
                continue;
            }
            return self.ty(from, k);
        }
        "".into()
    }

    /// The name of the type in `lo..hi` whose members a value of it has.
    fn ty(&self, lo: usize, hi: usize) -> Box<str> {
        let name = self.plain_type(lo, hi);
        match name {
            "Self" => self.owners.last().cloned().unwrap_or_default(),
            _ => match self.bounds.iter().rev().find(|b| b.0 == name) {
                Some((_, bound)) => bound.clone(),
                None => name.into(),
            },
        }
    }
    fn plain_type(&self, lo: usize, hi: usize) -> &'a str {
        // These dereference to what they hold.
        const POINTERS: [&str; 8] = [
            "Box",
            "Rc",
            "Arc",
            "Pin",
            "Cow",
            "Ref",
            "RefMut",
            "MutexGuard",
        ];
        let b = &self.b;
        let mut found = "";
        let mut i = lo;
        while i < hi.min(b.len()) {
            let s = b.text(i);
            match s {
                "&" | "&&" | "*" | "mut" | "const" | "dyn" | "impl" | "," if found.is_empty() => {}
                "(" if found.is_empty() && b.any(i + 1, &["dyn", "impl"]) => {}
                "for" if found.is_empty() && b.is(i + 1, "<") => match angles(b, i + 1, hi) {
                    Some(end) => i = end,
                    None => break,
                },
                "::" => {}
                "<" if POINTERS.contains(&found) => found = "",
                _ if s.starts_with('\'') && found.is_empty() => {}
                _ if b.kind(i) == Some(Tk::Ident) && (found.is_empty() || b.is(i - 1, "::")) => {
                    found = s;
                }
                _ => break,
            }
            i += 1;
        }
        found
    }

    /// `(…) {`-less header of a type: declare it and return its scope, and
    /// where the generics end.
    fn record(
        &mut self,
        (first, start): (usize, usize),
        i: usize,
        scope: u32,
        depth: usize,
    ) -> usize {
        let n = i + 1;
        let b = &self.b;
        let mut k = n + if b.is(n, "$") { 2 } else { 1 };
        let generics = b.is(k, "<").then_some(k);
        if let Some(g) = generics {
            k = angles(b, g, b.len()).unwrap_or(k) + 1;
        }
        let tuple = b.is(k, "(").then_some(k);
        let open = self.signature_end(tuple.map_or(k, |t| b.close(t) + 1), b.len());
        let end = if b.is(open, "{") {
            b.close(open)
        } else if b.is(open, ";") {
            open
        } else {
            open.max(1) - 1
        };
        let full = (b.start(first), b.end(end));
        let name = if b.ident(n) { b.text(n) } else { "" };
        let kind = if b.is(i, "enum") {
            Kind::Enum
        } else {
            Kind::Struct
        };
        let head = (
            b.start(start),
            b.end(if b.is(open, "{") { open - 1 } else { end }),
        );
        let args = tuple.map(|t| (b.end(t), b.start(b.close(t))));
        if !name.is_empty() {
            let id = self.declare(scope, kind, n);
            let s = self.b.sym(id);
            s.full = full;
            s.head = head;
            s.args = args;
        }
        let inner = type_scope(&mut self.b, name, full, scope);
        let known = self.bounds.len();
        self.owners.push(name.into());
        if let Some(g) = generics {
            self.generics(g, inner);
        }
        if let Some(t) = tuple {
            self.fields(t, false, None);
        }
        if self.b.is(open, "{") {
            if kind == Kind::Enum {
                self.variants(open, end, name, inner);
            } else if (open..end)
                .any(|k| self.b.is(k, "const") && self.b.any(k - 1, &["{", ";", "]"]))
            {
                // `bitflags! { struct Flags: u8 { const A = 1; } }`
                self.body(open + 1, end, inner, depth + 1);
            } else {
                self.fields(open, true, Some(inner));
            }
        }
        self.owners.pop();
        self.bounds.truncate(known);
        end + 1
    }

    fn variants(&mut self, open: usize, end: usize, owner: &str, scope: u32) {
        for (first, z) in parts(&self.b, open + 1, end) {
            let mut n = first;
            while self.b.is(n, "#") {
                n = self.attribute(n).map_or(z, |e| e + 1);
            }
            if n >= z || !self.b.ident(n) {
                continue;
            }
            let b = &mut self.b;
            let (full, head) = ((b.start(first), b.end(z - 1)), (b.start(n), b.end(z - 1)));
            let args = b
                .is(n + 1, "(")
                .then(|| (b.end(n + 1), b.start(b.close(n + 1))));
            let id = b.declare(scope, Kind::EnumMember, n);
            let s = b.sym(id);
            s.full = full;
            s.head = head;
            s.args = args;
            s.ty = owner.into();
            if b.is(n + 1, "{") {
                // The payload's fields belong to the variant.
                let name = format!("{owner}::{}", b.text(n));
                let inner = type_scope(b, &name, (b.start(n + 1), b.end(z - 1)), scope);
                self.fields(n + 1, true, Some(inner));
            }
        }
    }

    /// The fields in the brackets at `open`: declarations in a type's
    /// `scope`, or else the values of a struct literal.
    fn fields(&mut self, open: usize, named: bool, scope: Option<u32>) {
        let end = self.b.close(open);
        let list = if scope.is_some() || !self.b.is(open, "{") {
            parts(&self.b, open + 1, end)
        } else {
            // Here `<` may well be a comparison.
            let mut out = Vec::new();
            let (mut k, mut from) = (open + 1, open + 1);
            while k < end {
                if self.b.is(k, ",") {
                    out.push((from, k));
                    from = k + 1;
                }
                k = skip(&self.b, k);
            }
            out.push((from, end));
            out
        };
        for (first, z) in list {
            let mut n = first;
            while self.b.is(n, "#") && n < z {
                n = self.attribute(n).map_or(z, |e| e + 1);
            }
            let Some(scope) = scope else {
                if n < z && self.b.is(open, "{") && self.b.ident(n) {
                    if self.b.is(n + 1, ":") {
                        self.b.mark(n, Role::Member);
                    } else if n + 1 == z {
                        self.b.mark(n, Role::Shorthand);
                    }
                }
                continue;
            };
            let from = n;
            while n < z && !(self.b.ident(n) && self.b.is(n + 1, ":")) {
                n = skip(&self.b, n);
            }
            if !named || n >= z {
                continue;
            }
            let ty = self.ty(n + 2, z);
            let id = self.b.declare(scope, Kind::Field, n);
            let (full, head) = (
                (self.b.start(first), self.b.end(z - 1)),
                (self.b.start(from), self.b.end(z - 1)),
            );
            let s = self.b.sym(id);
            s.full = full;
            s.head = head;
            s.ty = ty;
        }
    }

    fn interface(
        &mut self,
        (first, start): (usize, usize),
        i: usize,
        scope: u32,
        depth: usize,
    ) -> usize {
        let b = &self.b;
        let n = i + 1;
        let mut k = n + 1;
        let generics = b.is(k, "<").then_some(k);
        if let Some(g) = generics {
            k = angles(b, g, b.len()).unwrap_or(k) + 1;
        }
        let open = self.signature_end(k, b.len());
        let end = if b.is(open, "{") {
            b.close(open)
        } else {
            open.min(b.len() - 1)
        };
        let (name, full) = (b.text(n), (b.start(first), b.end(end)));
        let head = (b.start(start), b.end(open - 1));
        let id = self.declare(scope, Kind::Interface, n);
        let inner = type_scope(&mut self.b, name, full, scope);
        let known = self.bounds.len();
        self.owners.push(name.into());
        if let Some(g) = generics {
            self.generics(g, inner);
        }
        let mut bases = Vec::new();
        if self.b.any(k, &[":", "="]) {
            let mut from = k + 1;
            let mut k = from;
            while k <= open {
                if k == open || self.b.any(k, &["+", "where"]) {
                    let ty = self.ty(from, k);
                    if !ty.is_empty() && !self.b.is(from, "?") {
                        bases.push(ty);
                    }
                    if !self.b.is(k, "+") {
                        break;
                    }
                    from = k + 1;
                }
                // Angle brackets need no care: `+` ends a complete name.
                k = skip(&self.b, k);
            }
        }
        let s = self.b.sym(id);
        s.full = full;
        s.head = head;
        s.bases = bases;
        if self.b.is(open, "{") {
            self.body(open + 1, end, inner, depth + 1);
        }
        self.owners.pop();
        self.bounds.truncate(known);
        end + 1
    }

    fn implementation(&mut self, i: usize, scope: u32, depth: usize) -> Option<usize> {
        let b = &self.b;
        let mut k = i + 1;
        let generics = b.is(k, "<").then_some(k);
        if let Some(g) = generics {
            k = angles(b, g, b.len())? + 1;
        }
        let open = self.signature_end(k, b.len());
        if !b.is(open, "{") {
            return None;
        }
        let end = b.close(open);
        // `Trait for Type where …`
        let mut depth_of = 0;
        let (mut of, mut stop) = (None, open);
        let mut j = k;
        while j < open {
            match b.text(j) {
                "<" => depth_of += 1,
                ">" => depth_of -= 1,
                "for" if depth_of == 0 && !b.is(j + 1, "<") => of = Some(j),
                "where" if depth_of == 0 => {
                    stop = j;
                    break;
                }
                _ => {}
            }
            j = skip(b, j);
        }
        let from = of.map_or(k, |f| f + 1);
        let mut owner: Box<str> = self.plain_type(from, stop).into();
        if owner.is_empty() && from < stop {
            // `impl Trait for [T; 2]`: no name, but not a free function, either.
            let text = &b.src[b.start(from) as usize..b.end(stop - 1) as usize];
            owner = text.chars().take(40).collect::<String>().into();
        }
        let span = (b.start(i), b.end(end));
        let inner = type_scope(&mut self.b, &owner, span, scope);
        let known = self.bounds.len();
        self.owners.push(owner.clone());
        if let Some(g) = generics {
            self.generics(g, inner);
        }
        self.clauses(stop + 1, open);
        if let Some(f) = of {
            let from = k + usize::from(self.b.is(k, "!"));
            let base = self.ty(from, f);
            if !base.is_empty() && from == k {
                self.impls.push((owner, base));
            }
        }
        self.body(open + 1, end, inner, depth + 1);
        self.owners.pop();
        self.bounds.truncate(known);
        Some(end + 1)
    }

    /// The end of a statement: its `;`, or the last token before a closer.
    fn statement_end(&self, k: usize, hi: usize) -> usize {
        let k = self.stops.get(k).map_or(hi, |&s| hi.min(s as usize)).max(k);
        if self.b.is(k, ";") {
            k
        } else {
            k.min(self.b.len()).max(1) - 1
        }
    }

    fn alias(&mut self, (first, start): (usize, usize), i: usize, scope: u32) -> usize {
        let end = self.statement_end(i, self.b.len());
        let mut eq = i + 2;
        let generics = self.b.is(eq, "<").then_some(eq);
        if let Some(g) = generics {
            eq = angles(&self.b, g, end).map_or(end, |e| e + 1);
        }
        // Bounds may hold `Item = X`.
        let mut depth = 0;
        while eq < end && !(depth <= 0 && self.b.is(eq, "=")) {
            depth += i32::from(self.b.is(eq, "<")) - i32::from(self.b.is(eq, ">"));
            eq += 1;
        }
        let id = self.declare(scope, Kind::TypeAlias, i + 1);
        let full = (self.b.start(first), self.b.end(end));
        let head = (self.b.start(start), full.1);
        let known = self.bounds.len();
        if let Some(g) = generics {
            let span = (self.b.start(g), full.1);
            let inner = new_scope(&mut self.b, ScopeKind::Block, span, scope);
            self.generics(g, inner);
        }
        let ty = self.ty(eq + 1, end);
        self.bounds.truncate(known);
        let associated = self.is_member(scope);
        let s = self.b.sym(id);
        s.full = full;
        s.head = head;
        s.ty = ty;
        // Associated type declarations and trait impls are not yet linked
        // for rename. Do not produce a partial trait contract edit.
        s.rename_unsafe = associated;
        // Go on inside, where associated types are named in bounds.
        i + 2
    }

    fn constant(
        &mut self,
        (first, start): (usize, usize),
        i: usize,
        hi: usize,
        scope: u32,
    ) -> Option<usize> {
        let mut n = i + 1;
        while self.b.any(n, &["mut", "ref"]) {
            n += 1;
        }
        if !self.b.ident(n) || !self.b.any(n + 1, &[":", "="]) {
            return Some(i + 1);
        }
        if self.b.is(n, "_") {
            return Some(n + 1);
        }
        let end = self.statement_end(n, hi);
        let id = self.declare(scope, Kind::Constant, n);
        let full = (self.b.start(first), self.b.end(end));
        let mut stop = n;
        while stop <= end && !self.b.is(stop, "{") {
            stop = if self.b.is(stop, "[") {
                skip(&self.b, stop)
            } else {
                stop + 1
            };
        }
        let head = (self.b.start(start), self.b.end(stop.max(n + 1) - 1));
        let ty = if self.b.is(n + 1, ":") {
            self.ty(n + 2, end)
        } else {
            self.owners.last().cloned().unwrap_or_default()
        };
        let from = self.b.file.scopes[scope as usize].span.0;
        let s = self.b.sym(id);
        s.full = full;
        s.head = head;
        s.ty = ty;
        s.from = from;
        Some(n + 1)
    }

    fn module(
        &mut self,
        (first, start): (usize, usize),
        i: usize,
        scope: u32,
        depth: usize,
    ) -> usize {
        let n = i + 1;
        let b = &self.b;
        let open = n + 1;
        let end = if b.is(open, "{") {
            b.close(open)
        } else if b.is(open, ";") {
            open
        } else {
            n
        };
        let full = (b.start(first), b.end(end));
        let head = (b.start(start), b.end(n));
        let name = b.text(n);
        let id = self.declare(scope, Kind::Module, n);
        let s = self.b.sym(id);
        s.full = full;
        s.head = head;
        if self.b.is(open, "{") {
            let inner = new_scope(&mut self.b, ScopeKind::File, full, scope);
            self.b.file.scopes[inner as usize].owner = name.into();
            self.mods.push(name);
            self.body(open + 1, end, inner, depth + 1);
            self.mods.pop();
        }
        end + 1
    }

    /// `use a::{self, b as c, d::*};`
    fn imports(&mut self, i: usize, scope: u32) -> usize {
        let end = self.statement_end(i + 1, self.b.len());
        let mut path: Vec<usize> = Vec::new();
        let mut groups: Vec<usize> = Vec::new();
        let mut k = i + 1;
        while k <= end {
            let join = |p: &[usize], b: &Builder| {
                p.iter().map(|&t| b.text(t)).collect::<Vec<_>>().join("::")
            };
            match self.b.text(k) {
                "{" => groups.push(path.len()),
                "}" => path.truncate(groups.pop().unwrap_or(0)),
                "," => path.truncate(groups.last().copied().unwrap_or(0)),
                "*" => {
                    let module = rebase(&join(&path, &self.b), &self.mods);
                    if !module.is_empty() {
                        self.b.file.globs.push(module.into());
                    }
                }
                "::" | ";" => {}
                "as" => k += 1,
                "$" => {}
                _ if self.b.kind(k) != Some(Tk::Ident) => break,
                _ if self.b.is(k + 1, "::") => {
                    // Very long paths are not worth the time.
                    if path.len() < 64 {
                        path.push(k);
                    }
                    self.b.mark(k, Role::Member);
                }
                text => {
                    let own = text == "self" && !path.is_empty();
                    let token = if own { path[path.len() - 1] } else { k };
                    let to = path.len() - usize::from(own);
                    let module = rebase(&join(&path[..to], &self.b), &self.mods);
                    let name = self.b.text(token);
                    let owner = &self.b.file.scopes[scope as usize].owner;
                    let owner = match self.is_member(scope) {
                        false => owner.clone(),
                        true => "".into(),
                    };
                    if self.b.is(k + 1, "as") {
                        if self.b.ident(k + 2) && !self.b.is(k + 2, "_") {
                            let id = self.b.import(scope, k + 2, &module, name);
                            self.b.sym(id).container = owner;
                            self.b.alias_of(token, id);
                        } else {
                            self.b.mark(k, Role::Member);
                        }
                    } else if self.b.ident(token) {
                        let id = self.b.import(scope, token, &module, name);
                        self.b.sym(id).container = owner;
                    }
                }
            }
            k += 1;
        }
        end + 1
    }

    fn macro_rules(
        &mut self,
        (first, start): (usize, usize),
        n: usize,
        scope: u32,
        depth: usize,
    ) -> usize {
        let b = &self.b;
        if !b.ident(n) {
            return n;
        }
        let mut open = n + 1;
        let head = (b.start(start), b.end(n));
        // `macro name($x:expr) { … }`
        let args = (b.is(open, "(") && b.is(b.close(open) + 1, "{")).then_some(open);
        if args.is_some() {
            open = b.close(open) + 1;
        }
        if !b.any(open, &["(", "[", "{"]) {
            return n + 1;
        }
        let end = b.close(open);
        let last = if b.is(end + 1, ";") { end + 1 } else { end };
        let full = (b.start(first), b.end(last));
        let id = self.declare(scope, Kind::Macro, n);
        let s = self.b.sym(id);
        s.full = full;
        s.head = head;
        if let Some(a) = args {
            self.ignore(a, open);
            let span = (self.b.start(open), self.b.end(end));
            let inner = new_scope(&mut self.b, ScopeKind::Block, span, scope);
            self.body(open + 1, end, inner, depth + 1);
            return end + 1;
        }
        let mut k = open + 1;
        while k < end {
            // `(pattern) => { code };`
            let arrow = skip(&self.b, k);
            self.ignore(k, arrow.min(end));
            if !self.b.is(arrow, "=>") {
                k = arrow;
                continue;
            }
            let close = self.b.close(arrow + 1).min(end);
            let span = (self.b.start(arrow + 1), self.b.end(close));
            let inner = new_scope(&mut self.b, ScopeKind::Block, span, scope);
            self.body(arrow + 2, close, inner, depth + 1);
            k = close + 1;
        }
        last + 1
    }
    fn ignore(&mut self, lo: usize, hi: usize) {
        for k in lo..hi {
            if self.b.kind(k) == Some(Tk::Ident) {
                self.b.mark(k, Role::Ignore);
            }
        }
    }

    /// A macro call whose `!` is at `i`.
    fn call(&mut self, i: usize, hi: usize, scope: u32, depth: usize) -> usize {
        let open = i + 1;
        let end = self.b.close(open).min(hi);
        let items = !matches!(
            self.b.file.scopes[scope as usize].kind,
            ScopeKind::Function | ScopeKind::Block
        );
        let mut path = i - 1;
        while path > 1 && self.b.is(path - 1, "::") {
            path -= 2;
        }
        let statement = path == 0 || self.b.any(path - 1, &["{", "}", ";", "]"]);
        match self.b.text(i - 1) {
            "quote" | "quote_spanned" | "parse_quote" | "parse_quote_spanned" => {
                // Generated code. Only `#name` refers to something here.
                for k in open..end {
                    if self.b.kind(k) == Some(Tk::Ident) && !self.b.is(k - 1, "#") {
                        self.b.mark(k, Role::Ignore);
                    }
                }
                return end + 1;
            }
            "include" | "include_str" if self.b.kind(open + 1) == Some(Tk::Str) => {
                self.link(open + 1);
            }
            "matches" | "assert_matches" | "debug_assert_matches" if depth < DEPTH => {
                let mut comma = open + 1;
                while comma < end && !self.b.is(comma, ",") {
                    comma = skip(&self.b, comma);
                }
                if comma < end {
                    let span = (self.b.start(open), self.b.end(end));
                    let inner = new_scope(&mut self.b, ScopeKind::Block, span, scope);
                    self.body(open + 1, comma, inner, depth + 1);
                    let mut stop = comma + 1;
                    while stop < end && !self.b.any(stop, &["if", ",", "=>"]) {
                        stop = skip(&self.b, stop);
                    }
                    let from = self.b.start(comma + 1);
                    self.branch(comma + 1, stop.min(end), from, inner);
                    self.body(stop, end, inner, depth + 1);
                    return end + 1;
                }
            }
            "select" | "select_biased" if depth < DEPTH && self.b.is(open, "{") => {
                self.select(open + 1, end, scope, depth + 1);
                return end + 1;
            }
            "cfg_if" if items && depth < DEPTH => {
                // Its branches are transparent for the items in them.
                let mut k = open + 1;
                while k < end {
                    if self.b.is(k, "#") {
                        k = self.attribute(k).unwrap_or(k) + 1;
                    } else if self.b.is(k, "{") {
                        let close = self.b.close(k).min(end);
                        self.body(k + 1, close, scope, depth + 1);
                        k = close + 1;
                    } else {
                        k += 1;
                    }
                }
                return end + 1;
            }
            // `thread_local! { static A: … }` declares A right here.
            _ if items && statement => return i + 2,
            _ => {}
        }
        i + 1
    }

    /// The arms of tokio's `select!`: `pattern = future, if guard => body`.
    fn select(&mut self, lo: usize, hi: usize, scope: u32, depth: usize) {
        let mut k = lo;
        while k < hi {
            if self.b.any(k, &[",", ";"]) || self.b.is(k, "biased") {
                k += 1;
                continue;
            }
            let mut arrow = k;
            let mut eq = None;
            while arrow < hi && !self.b.is(arrow, "=>") {
                if self.b.is(arrow, "=") && eq.is_none() {
                    eq = Some(arrow);
                }
                arrow = skip(&self.b, arrow);
            }
            if arrow >= hi {
                self.body(k, hi, scope, depth);
                return;
            }
            let end = self.arm_end(arrow + 1, hi, depth);
            let span = (self.b.start(k), self.b.end(end - 1));
            let inner = new_scope(&mut self.b, ScopeKind::Block, span, scope);
            // crossbeam: `recv(r) -> msg => …`
            let dash = (k..arrow).find(|&n| self.b.is(n, "->"));
            let pattern = match (eq, dash) {
                (Some(e), _) => (k, e),
                (None, Some(d)) => (d + 1, arrow),
                _ => (arrow, arrow),
            };
            self.branch(pattern.0, pattern.1, self.b.start(arrow), inner);
            let code = eq.map_or(k, |e| e + 1);
            self.body(code, dash.unwrap_or(arrow), inner, depth + 1);
            self.body(arrow + 1, end, inner, depth + 1);
            k = end;
        }
    }
    /// A pattern that tests a value rather than taking it apart.
    fn branch(&mut self, lo: usize, hi: usize, from: u32, scope: u32) {
        if lo < hi {
            let bind = Bind {
                scope,
                kind: Kind::Variable,
                from,
                head: (self.b.start(lo), self.b.end(hi - 1)),
            };
            self.pattern(lo, hi, &bind);
        }
    }

    /// Declare the names in the pattern `lo..hi`. If it is nothing but a
    /// name, that one is returned.
    fn pattern(&mut self, lo: usize, hi: usize, to: &Bind) -> Option<usize> {
        let mut seen: HashSet<&str> = HashSet::new();
        let mut open: Vec<bool> = Vec::new();
        let mut only = None;
        let mut k = lo;
        while k < hi.min(self.b.len()) {
            let b = &mut self.b;
            match b.text(k) {
                "(" | "[" => open.push(false),
                "{" => open.push(true),
                ")" | "]" | "}" => {
                    open.pop();
                }
                "#" => {
                    k = self.attribute(k).unwrap_or(k) + 1;
                    continue;
                }
                "::" if b.is(k + 1, "<") => {
                    k = angles(b, k + 1, hi).unwrap_or(k) + 1;
                    continue;
                }
                "const" if b.is(k + 1, "{") => {
                    k = b.close(k + 1) + 1;
                    continue;
                }
                "!" if b.any(k + 1, &["(", "[", "{"]) => {
                    k = b.close(k + 1) + 1;
                    continue;
                }
                "$" => k += 1,
                name if b.ident(k) && name != "_" => {
                    let field = open.last() == Some(&true);
                    let path = b.any(k + 1, &["::", "(", "{", "!"]) || k > lo && b.is(k - 1, "::");
                    let first = name.trim_start_matches('_').chars().next();
                    // An upper-case name is a constant, unit struct or variant.
                    let binds = !path && !first.is_some_and(char::is_uppercase) || b.is(k + 1, "@");
                    if field && b.is(k + 1, ":") {
                        b.mark(k, Role::Member);
                    } else if binds {
                        if field && b.any(k + 1, &[",", "}"]) {
                            b.mark(k, Role::Shorthand);
                        }
                        if seen.insert(name) {
                            let id = b.declare(to.scope, to.kind, k);
                            let s = b.sym(id);
                            s.from = to.from;
                            s.head = to.head;
                            let bare = (lo..k).all(|p| b.any(p, &["mut", "ref", "&", "|"]));
                            if bare && k + 1 >= hi {
                                only = Some(id);
                            }
                        }
                    }
                }
                _ => {}
            }
            k += 1;
        }
        only
    }

    /// `let` at `i`, as a statement or in a condition that ends at `hi`.
    fn bind(&mut self, i: usize, hi: usize, scope: u32) -> usize {
        let b = &self.b;
        let (mut colon, mut eq) = (None, None);
        let mut depth = 0;
        let mut k = i + 1;
        while k < hi {
            match b.text(k) {
                ":" if colon.is_none() => colon = Some(k),
                "<" => depth += 1,
                ">" => depth -= 1,
                "=" if depth <= 0 => {
                    eq = Some(k);
                    break;
                }
                ";" | ")" | "]" | "}" => break,
                _ => {}
            }
            k = skip(b, k);
        }
        let stop = k.min(hi);
        let end = self.statement_end(eq.unwrap_or(i + 1), hi);
        self.bind_to(i, colon.unwrap_or(stop), stop, eq, end, scope)
    }
    fn bind_to(
        &mut self,
        i: usize,
        colon: usize,
        stop: usize,
        eq: Option<usize>,
        end: usize,
        scope: u32,
    ) -> usize {
        let b = &self.b;
        let mut cut = if colon < stop { stop } else { end + 1 };
        if colon >= stop {
            // Show the value unless it is a block, or very long.
            let mut k = stop;
            while k <= end {
                if k > stop + 100 {
                    cut = k;
                    break;
                }
                if b.is(k, "{") {
                    cut = k;
                    break;
                }
                k = if b.any(k, &["(", "["]) {
                    skip(b, k)
                } else {
                    k + 1
                };
            }
        }
        let bind = Bind {
            scope,
            kind: Kind::Variable,
            from: b.end(end),
            head: (b.start(i), b.end(cut.min(b.len()).max(i + 1) - 1)),
        };
        let ty = if colon < stop {
            self.ty(colon + 1, stop)
        } else {
            eq.map_or("".into(), |e| self.infer(e + 1, end + 1))
        };
        if let Some(id) = self.pattern(i + 1, colon, &bind) {
            self.b.sym(id).ty = ty;
        }
        stop.min(colon).max(i + 1)
    }

    /// The header of `if`, `while` or a match guard: `let` binds up to `&&`.
    fn conditions(&mut self, lo: usize, hi: usize, scope: u32, depth: usize) {
        let mut k = lo;
        while k < hi {
            if !self.b.is(k, "let") {
                k = self.step(k, hi, scope, depth).max(k + 1);
                continue;
            }
            let mut eq = k + 1;
            while eq < hi && !self.b.is(eq, "=") {
                eq = skip(&self.b, eq);
            }
            let mut end = eq;
            while end < hi && !self.b.any(end, &["&&", "||"]) {
                end = skip(&self.b, end);
            }
            let (eq, end) = (eq.min(hi), end.min(hi));
            let bind = Bind {
                scope,
                kind: Kind::Variable,
                from: self.b.end(end - 1),
                head: (self.b.start(k), self.b.end(end - 1)),
            };
            self.pattern(k + 1, eq, &bind);
            self.body(eq + 1, end, scope, depth);
            k = end;
        }
    }

    fn arms(&mut self, lo: usize, hi: usize, scope: u32, depth: usize) {
        let mut k = lo;
        while k < hi {
            if self.b.is(k, "#") {
                k = self.attribute(k).unwrap_or(k) + 1;
                continue;
            }
            let (mut arrow, mut guard) = (k, None);
            while arrow < hi && !self.b.is(arrow, "=>") {
                if self.b.is(arrow, "if") && guard.is_none() {
                    guard = Some(arrow);
                }
                arrow = skip(&self.b, arrow);
            }
            if arrow >= hi {
                self.body(k, hi, scope, depth);
                return;
            }
            let end = self.arm_end(arrow + 1, hi, depth);
            let span = (self.b.start(k), self.b.end(end - 1));
            let inner = new_scope(&mut self.b, ScopeKind::Block, span, scope);
            self.branch(k, guard.unwrap_or(arrow), span.0, inner);
            if let Some(g) = guard {
                self.conditions(g + 1, arrow, inner, depth + 1);
            }
            self.body(arrow + 1, end, inner, depth + 1);
            k = end + usize::from(self.b.is(end, ","));
        }
    }
    /// One past the body of a match arm. A block needs no comma after it.
    fn arm_end(&mut self, from: usize, hi: usize, depth: usize) -> usize {
        let b = &self.b;
        let mut k = from;
        if b.text(k).starts_with('\'') && b.is(k + 1, ":") {
            k += 2;
        }
        let end = match b.text(k) {
            "{" => b.close(k) + 1,
            "unsafe" | "loop" if b.is(k + 1, "{") => b.close(k + 1) + 1,
            "match" | "while" | "for" => b.close(self.block_after(k + 1, hi, depth)) + 1,
            "if" => {
                let mut end = b.close(self.block_after(k + 1, hi, depth)) + 1;
                while b.is(end, "else") {
                    let next = end + 1;
                    end = if b.is(next, "if") {
                        b.close(self.block_after(next + 1, hi, depth)) + 1
                    } else {
                        b.close(next) + 1
                    };
                }
                end
            }
            _ => self.expression_end(k, hi),
        };
        // `match x { … }.method()` goes on.
        let end = if self.b.any(end, &[".", "?"]) && !self.b.is(end - 1, "?") {
            self.expression_end(end, hi)
        } else {
            end
        };
        end.clamp(from, hi).max(from)
    }

    /// One past the expression at `k`, which ends at a comma or a closer.
    fn expression_end(&mut self, mut k: usize, hi: usize) -> usize {
        if let Some(&(_, end)) = self.chain.iter().find(|c| c.0 == k) {
            return end.min(hi);
        }
        self.chain.clear();
        let b = &self.b;
        while k < hi {
            match b.text(k) {
                "," | ";" | "=>" | ")" | "]" | "}" => break,
                "::" if b.is(k + 1, "<") => k = angles(b, k + 1, hi).unwrap_or(k),
                "|" if self.operand(k) => {
                    let end = self.bar(k, hi);
                    if end < hi {
                        k = end;
                        self.chain.push((end + 1, 0));
                    }
                }
                _ => {}
            }
            k = skip(b, k);
        }
        let end = k.min(hi);
        // Closures in a row, `|a| |b| …`, all end here.
        self.chain.reverse();
        self.chain.iter_mut().for_each(|c| c.1 = end);
        end
    }
    /// The `|` that ends the parameters of the closure at `i`.
    fn bar(&self, i: usize, hi: usize) -> usize {
        let mut k = i + 1;
        while k < hi && !self.b.is(k, "|") {
            if self.b.any(k, &[";", ")", "]", "}", "=>"]) {
                return hi;
            }
            k = skip(&self.b, k);
        }
        k
    }

    fn closure(&mut self, i: usize, hi: usize, scope: u32, depth: usize) -> usize {
        let last = if self.b.is(i, "||") {
            i
        } else {
            self.bar(i, hi)
        };
        if last >= hi {
            return i + 1;
        }
        let mut p = last + 1;
        if self.b.is(p, "->") {
            p = self.signature_end(p + 1, hi);
        }
        let end = if self.b.is(p, "{") {
            self.b.close(p) + 1
        } else {
            self.expression_end(p, hi)
        }
        .min(hi);
        let span = (self.b.start(i), self.b.end(end - 1));
        let inner = new_scope(&mut self.b, ScopeKind::Function, span, scope);
        if last > i {
            self.parameters(i + 1, last, inner);
        }
        self.body(last + 1, end, inner, depth + 1);
        end
    }

    /// `block_after`, which would find nothing again and again when a long
    /// run of headers lacks its blocks.
    fn header(&mut self, i: usize, hi: usize, depth: usize) -> usize {
        if self.dead.contains(&i) {
            return hi;
        }
        let open = self.block_after(i, hi, depth);
        if open >= hi {
            self.dead = i..self.stops.get(i).map_or(0, |&s| s as usize);
        }
        open
    }

    /// The `{` of the block that belongs to a header starting at `i`.
    fn block_after(&self, mut i: usize, hi: usize, depth: usize) -> usize {
        let b = &self.b;
        while i < hi && depth < DEPTH {
            match b.text(i) {
                ";" | "}" | ")" | "]" | "=>" => return hi,
                "let" => {
                    while i < hi && !b.any(i, &["=", ";"]) {
                        i = skip(b, i);
                    }
                }
                "match" | "if" => {
                    i = b.close(self.block_after(i + 1, hi, depth + 1));
                    while b.is(i + 1, "else") {
                        let next = i + 2;
                        i = if b.is(next, "if") {
                            b.close(self.block_after(next + 1, hi, depth + 1))
                        } else {
                            b.close(next)
                        };
                    }
                }
                "{" => {
                    let operand = [
                        "unsafe", "loop", "else", "async", "move", "const", "match", "if", "while",
                        "in", "=", "==", "!=", "&&", "||", "(", ",", "!", "&", "*", "+", "-", "<",
                        "|",
                    ];
                    if i == 0 || !b.any(i - 1, &operand) {
                        return i;
                    }
                    i = b.close(i);
                }
                "(" | "[" => i = b.close(i),
                _ => {}
            }
            i += 1;
        }
        hi
    }

    /// Whether `{` at `i` opens a struct literal rather than a block.
    fn literal(&self, i: usize) -> bool {
        let b = &self.b;
        if i == 0 {
            return false;
        }
        let name = b.text(i - 1);
        if !(b.ident(i - 1) || name == "Self" || name == ">") || i > 1 && b.is(i - 2, "$") {
            return false;
        }
        let mut k = i + 1;
        while b.is(k, "#") && b.is(k + 1, "[") {
            k = b.close(k + 1) + 1;
        }
        let field = b.is(k + 1, ":") && (b.ident(k) || b.kind(k) == Some(Tk::Number));
        field
            || name.starts_with(char::is_uppercase)
                && (b.any(k, &["}", ".."]) || b.ident(k) && b.any(k + 1, &[",", "}"]))
    }

    /// The type of the expression in `lo..hi`, as far as its form tells.
    fn infer(&self, mut i: usize, hi: usize) -> Box<str> {
        let b = &self.b;
        while b.any(i, &["&", "mut"]) {
            i += 1;
        }
        if b.is(i, "self") && b.is(i + 1, ".") && b.ident(i + 2) && b.is(i + 3, "(") {
            let owner = self.owners.last().map_or("", |o| o);
            return match self.ends(b.close(i + 3) + 1, hi) && !owner.is_empty() {
                true => format!("{owner}::{}()", b.text(i + 2)).into(),
                false => "".into(),
            };
        }
        let upper = |s: &str| {
            s.starts_with(char::is_uppercase) && (s.len() == 1 || s.contains(char::is_lowercase))
        };
        let (mut owner, mut name) = ("", "");
        while b.ident(i) || b.any(i, &["crate", "self", "super", "Self"]) {
            owner = name;
            name = b.text(i);
            i += 1;
            if b.is(i, "::") && b.is(i + 1, "<") {
                i = match angles(b, i + 1, hi) {
                    Some(end) => end + 1,
                    None => return "".into(),
                };
            }
            if !b.is(i, "::") {
                break;
            }
            i += 1;
        }
        let me = |s: &str| match s {
            "Self" => self.owners.last().cloned().unwrap_or_default(),
            _ => s.into(),
        };
        if name.is_empty() || b.is(i, "!") {
            return "".into();
        }
        if b.is(i, "{") {
            if !self.ends(b.close(i) + 1, hi) || !upper(name) {
                return "".into();
            }
            return me(if upper(owner) { owner } else { name });
        }
        if b.is(i, "(") {
            if !self.ends(b.close(i) + 1, hi) {
                return "".into();
            }
            if upper(name) {
                return match name {
                    _ if upper(owner) => me(owner),
                    "Some" | "Ok" | "Err" => "".into(),
                    _ => me(name),
                };
            }
            if name == "new" && matches!(owner, "Box" | "Rc" | "Arc") {
                return self.infer(i + 1, b.close(i));
            }
            return match upper(owner) {
                true => format!("{}::{name}()", me(owner)).into(),
                false => format!("{name}()").into(),
            };
        }
        if self.ends(i, hi) && upper(name) && name != "None" && name.len() > 1 {
            return me(if upper(owner) { owner } else { name });
        }
        "".into()
    }
    /// Whether an expression is over at `i`, but for an `await`.
    fn ends(&self, mut i: usize, hi: usize) -> bool {
        if self.b.is(i, ".") && self.b.is(i + 1, "await") {
            i += 2;
        }
        i >= hi || self.b.any(i, &[";", "else"])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code::testing::{goto, no_errors, outline, refs, robust, Project};

    const SAMPLE: &str = r##"#!/usr/bin/env run-cargo-script
//! Shapes.
#![allow(dead_code)]
use std::{collections::HashMap, fmt::{self, Display, Write as _}, io as stdio};
use super::*;
pub(crate) mod util;

/// A shape.
#[derive(Debug, Clone)]
pub enum Shape<'a> {
    /// Round.
    Circle { center: Point, radius: f64 },
    Rect(Point, Point),
    #[default]
    Named(&'a str) = 3,
    Empty,
}

#[derive(Default)]
pub struct Point { pub x: f64, #[serde(rename = "}")] pub(crate) y: f64 }
struct Wrapper<T: ?Sized + Area, const N: usize = 3>(pub T);
union Bits { int: u32, float: f32 }

pub trait Area: Display + 'static {
    const UNIT: &'static str = "m²";
    type Output<'x>: Iterator<Item = u8> where Self: 'x;
    fn area(&self) -> f64;
    fn twice(&self) -> f64 { self.area() * 2.0 }
}

impl<'a> Shape<'a> {
    pub const ZERO: Point = Point { x: 0.0, y: 0.0 };
    pub fn new(r: f64) -> Self { Shape::Circle { center: Self::ZERO, radius: r } }
    pub async unsafe fn get<F>(&'a mut self, (a, b): (u8, u8), mut f: F) -> Option<Box<dyn Area>>
    where
        F: FnMut(u8) -> Vec<Vec<u8>>,
    {
        let c = 'c'; let d = '\''; let e = b'\\'; let g = "}"; let h = r#"""}"#;
        'outer: loop { break 'outer; }
        None
    }
}

impl<T> Area for Wrapper<T, 4> where T: Area {
    type Output<'x> = std::vec::IntoIter<u8> where Self: 'x;
    fn area(&self) -> f64 { self.0.area() }
}

static mut COUNT: [u8; { 1 + 2 }] = [0; 3];
type Map<K> = HashMap<K, Point>;

macro_rules! square {
    ($x:expr $(, $rest:tt)*) => {{ let y = $x; y * y }};
    () => { fn hidden() {} };
}

extern "C" { fn puts(s: *const u8) -> i32; }

thread_local! {
    static CACHE: RefCell<Map<u8>> = RefCell::new(Map::new());
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let shape = Shape::new(1.5);
    let Point { x, y: py } = Shape::ZERO else { panic!("{{}}") };
    let total: u32 = [1, 2].iter().map(|&n| n * 2).sum();
    if let Shape::Circle { radius, .. } = &shape && *radius > x {
        println!("{radius:>width$} {:?} {py}", total, width = 3);
    }
    match shape {
        Shape::Rect(a @ Point { .. }, b) | Shape::Rect(b, a) if a.x < b.x => {}
        Shape::Named(name) => return Err(name.into()),
        Shape::Empty => if x > 1.0 { } else { }
        MAX => match total { 0 | 1 => (), n => drop(n) },
        _ => {}
    }
    for (i, item) in vec![1].into_iter().enumerate() { let _ = i + item; }
    while let Some(top) = stack.pop() {}
    let add = move |a: i32, b| -> i32 { a + b };
    let r#type = add(1, 2) << 3 >> 1;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn helper() {}
}
"##;

    #[test]
    fn declarations() {
        no_errors(Lang::Rust, SAMPLE);
        for l in outline(Lang::Rust, SAMPLE) {
            println!("{l}");
        }
        robust(Lang::Rust, SAMPLE);
    }

    fn one(src: &str) {
        goto(&[("src/lib.rs", src)]);
    }

    #[test]
    fn locals() {
        one("fn f(¤x: u8) -> u8 { §x }");
        one("fn f() { let ¤x = 1; { let x = 2; } §x; }");
        one("fn f() { let x = 1; let ¤x = x; §x; }");
        one("fn f() { let ¤x = 1; let x = §x; x; }");
        one("fn f(¤x: u8) { if let Some(x) = §x { x } }");
        one("fn f(x: u8) { if let Some(¤x) = x { §x } }");
        one("fn f(¤x: u8) { if let Some(x) = x { x } else { §x } }");
        one("fn f(x: u8) { if let Some(¤y) = x && let Some(z) = §y.z && z > y {} }");
        one("fn f(x: u8) { if let Some(y) = x && let Some(¤z) = y.z && §z > y {} }");
        one("fn f(¤x: u8) { let Some(x) = x else { return §x; }; }");
        one("fn f(x: u8) { let Some(¤x) = x else { return x; }; §x }");
        one("fn f(x: u8) { match x { Some(x) => x, ¤x if x > 1 => §x } }");
        one("fn f(¤x: u8) { match x { Some(x) => x, _ => §x } }");
        one("fn f(x: E) { match x { E::A(¤y) | E::B(y) => §y } }");
        one("fn f(x: E) { match x { A => if x { 1 } else { 2 } ¤y => §y } }");
        one("fn f(x: E) { match x { ¤y => match y { 1 => 2 }.a(§y) } }");
        one("fn f(¤x: u8) { for x in §x {} }");
        one("fn f(x: u8) { for (¤x, y) in x { §x } }");
        one("fn f(x: u8) { g(|¤x| x + 1 + §x, x) }");
        one("fn f(¤x: u8) { g(|x| x + 1, §x) }");
        one("fn f(x: u8) { let g = |(a, ¤x), y: u8| -> u8 { §x }; }");
        one("fn f(a: u8) { a | §a }".replace("f(a", "f(¤a").as_str());
        one("fn f() { let ¤x = 1; println!(\"{§x:?}\"); }");
        one("fn f() { let ¤w = 1; println!(\"{:>§w$}\", 1); }");
        one("fn f() { let w = 1; println!(\"{§w}\", w = 2); }");
        one("fn f() { let w = 1; println!(\"{{§w}}\"); }");
        one("fn f(v: E) { if matches!(v, E::A(¤n) if §n > 1) {} }");
        one("fn f() { let x = match y { Foo { a, b: Some(¤c), .. } => §c }; }");
        one("fn f() { loop { select! { Some(¤m) = rx.recv() => { §m } _ = z => {} } } }");
        one("fn f() { §g(); fn ¤g() {} }");
        one("fn f() { let g = 1; g!(); §g } fn g() {}"
            .replace("let g", "let ¤g")
            .as_str());
        one("fn f<¤T>(x: Vec<§T>) {}");
        one("impl<¤T: X> A<T> where T: Y { fn f(x: §T) {} }");
        one("fn f(x: &dyn Fn(u8) -> u8, ¤y: [u8; 2]) { §y }");
        one("fn f() { let x = Foo { ¤a: 1 }; }"
            .replace("¤a", "§a")
            .as_str());
    }

    #[test]
    fn members() {
        one("struct A { ¤n: u8 } impl A { fn f(&self) { self.§n } }");
        one("struct A { ¤n: u8 } struct B { n: u8 } fn f() { let b = A { §n: 1 }; }");
        one("struct A { ¤n: u8 } struct B { n: u8 } fn f(b: A) { let A { §n: m } = b; }");
        one("struct A { ¤n: u8 } struct B { a: A, n: u8 } fn f(b: &mut Box<B>) { b.a.§n }");
        one("struct A; impl A { fn new() -> Self { A } fn ¤g(&self) {} } struct B; impl B { fn new() -> Self { B } fn g(&self) {} } fn f() { let a = A::new(); a.§g(); }");
        one("struct A; impl A { fn ¤new() -> Self { A } } struct B; impl B { fn new() {} } fn f() { A::§new(); }");
        one("struct A; impl A { fn ¤new() -> Self { Self::§new() } } struct B; impl B { fn new() {} }");
        one("enum E { ¤A, B } enum F { A } fn f() { E::§A }");
        one("enum E { A { ¤x: u8 }, B { x: u8 } } fn f() { E::A { §x: 1 } }");
        one("enum E { A { ¤x: u8 }, B { x: u8 } } impl E { fn f(&self) { match self { Self::A { §x: y } => {} } } }");
        one("trait T { fn ¤g(&self) {} } struct A; impl T for A {} fn f(a: A) { a.§g() }");
        one("trait T { fn ¤g(&self) {} } struct B; impl B { fn g(&self) {} } fn f<X: T>(a: &X) { a.§g() }");
        one("trait T { fn ¤g(&self) {} } struct B; impl B { fn g(&self) {} } fn f<X>(a: &X) where X: T { a.§g() }");
        one("struct K { ¤kind: kind::Kind } impl K { fn f(&self) { self.§kind } }");
        one("struct K { kind: §kind::Kind } mod ¤kind { pub struct Kind; }");
        one("impl Iterator for A { type Item = §Item; } struct ¤Item;");
        one("struct ¤A; impl A { fn f() -> §Self {} }");
        one("fn f() { std::mem::§swap() } struct S { mem: S } impl S { fn swap() {} }");
        one("const ¤MAX: u8 = 1; fn f(x: u8) { match x { §MAX => {} } }");
        one("fn f() { let s = String::new(); s.§len() } struct A { } impl A { fn len() {} }");
    }

    #[test]
    fn modules() {
        let scan = ("src/scan.rs", "pub enum ¤Lang { Rust } pub fn go() {}");
        let other = ("src/other/scan.rs", "pub enum Lang {}");
        goto(&[
            scan,
            other,
            ("src/main.rs", "mod scan; use scan::Lang; fn f(x: §Lang) {}"),
        ]);
        goto(&[
            scan,
            other,
            ("src/a/b.rs", "use crate::scan::{self, §Lang};"),
        ]);
        goto(&[
            scan,
            other,
            ("src/a/b.rs", "use crate::scan; fn f(x: scan::§Lang) {}"),
        ]);
        goto(&[
            scan,
            other,
            ("src/a/b.rs", "use super::super::scan::*; fn f(x: §Lang) {}"),
        ]);
        goto(&[
            scan,
            other,
            ("src/a/b.rs", "fn f(x: crate::scan::§Lang) {}"),
        ]);
        goto(&[
            scan,
            other,
            ("src/a/b.rs", "use crate::scan::Lang as L; fn f(x: §L) {}"),
        ]);
        goto(&[
            scan,
            other,
            ("src/a/b.rs", "use crate::scan::§Lang as L; fn f(x: L) {}"),
        ]);
        goto(&[
            ("src/lib.rs", "mod scan;"),
            ("src/scan.rs", "¤enum A {}"),
            ("src/x.rs", "use crate::{§scan::A};"),
        ]);
        goto(&[
            ("src/lib.rs", "mod §scan;"),
            ("src/scan/mod.rs", "¤enum A {}"),
        ]);
        goto(&[
            ("src/k.rs", "pub enum K { ¤A } pub enum J { A }"),
            ("src/x.rs", "use crate::k::K::*; fn f() { §A }"),
        ]);
        goto(&[
            ("src/k.rs", "pub enum K { ¤A } pub enum J { A }"),
            ("src/x.rs", "use crate::k::K; use K::A; fn f() { §A }"),
        ]);
        goto(&[
            ("src/k.rs", "pub enum K { ¤A } pub enum J { A }"),
            ("src/x.rs", "use crate::k::{K}; use K::*; fn f() { §A }"),
        ]);
        // Not our `regex`, but the crate of that name.
        goto(
            &[
                ("src/lib.rs", "pub mod a; pub mod regex;"),
                ("src/regex.rs", "pub struct Regex;"),
                ("src/a.rs", "use regex::Regex; fn f(x: §Regex) {}"),
            ]
            .map(|(a, b)| (a, b))
            .map(|f| {
                if f.0 == "src/a.rs" {
                    (f.0, "use regex::¤Regex; fn f(x: §Regex) {}")
                } else {
                    f
                }
            }),
        );
        one("fn ¤a() {} mod tests { use super::*; fn b() { §a() } }");
        one("mod x { pub fn ¤a() {} } fn a() {} fn b() { x::§a() }");
        one("mod x { fn ¤a() {} mod y { fn b() { super::§a() } } } fn a() {}");
        one("mod x { fn ¤a() {} fn b() { let c = §a(); } } fn a() {}");
        goto(&[
            ("my-lib/src/lib.rs", "pub struct ¤A;"),
            ("app/src/main.rs", "use my_lib::A; fn f(a: §A) {}"),
        ]);
        goto(&[
            ("my-lib/src/lib.rs", "pub mod q;"),
            ("my-lib/src/q.rs", "impl A { pub fn ¤g() {} } pub struct A;"),
            ("app/src/main.rs", "fn f() { my_lib::q::A::§g() }"),
        ]);
        goto(&[
            ("src/a.rs", "pub struct B; impl B { pub fn ¤new() {} }"),
            ("src/b.rs", "pub struct B; impl B { pub fn new() {} }"),
            ("src/c.rs", "use crate::a::B; fn f() { B::§new() }"),
        ]);
        goto(&[
            ("src/m.rs", "#[macro_export] macro_rules! ¤log { () => {} }"),
            ("src/c.rs", "fn f(log: u8) { §log!() }"),
        ]);
        goto(&[
            ("tests/common/mod.rs", "pub fn ¤run() {}"),
            ("tests/it.rs", "mod common; fn f() { common::§run() }"),
        ]);
    }

    #[test]
    fn references_and_rename() {
        refs(&[
            (
                "src/a.rs",
                "pub fn ¤run() { §¤run() } fn f() { let run = 1; run; x.run(); }",
            ),
            (
                "src/b.rs",
                "use crate::a::{¤run as ¤go}; fn f() { ¤go(); crate::a::¤run(); }",
            ),
            (
                "src/c.rs",
                "use crate::a; fn run() {} fn f() { run(); a::¤run(); }",
            ),
        ]);
        let p = Project::new(&[("src/a.rs", "struct P { §x: u8, y: u8 }\nfn f(p: P, x: u8) { let a = P { x, y: 1 }; let P { ref x, y } = p; println!(\"{x}\"); p.x }")]);
        assert_eq!(p.rename("z").unwrap(), ["struct P { z: u8, y: u8 }\nfn f(p: P, x: u8) { let a = P { z: x, y: 1 }; let P { z: ref x, y } = p; println!(\"{x}\"); p.z }"]);
        let p = Project::new(&[("src/a.rs", "struct P { x: u8 }\nfn f(p: P) { let P { ref mut §x } = p; println!(\"{x} {}\", P { x }); }")]);
        assert_eq!(p.rename("z").unwrap(), ["struct P { x: u8 }\nfn f(p: P) { let P { x: ref mut z } = p; println!(\"{z} {}\", P { x: z }); }"]);
        let p = Project::new(&[
            (
                "src/a.rs",
                "pub struct A;\nimpl A { fn §go(&self) {} }\nfn f(a: A) { a.go() }",
            ),
            ("src/b.rs", "use super::a::A;\nfn f() { A::go(&A) }"),
        ]);
        assert_eq!(
            p.rename("run").unwrap(),
            [
                "pub struct A;\nimpl A { fn run(&self) {} }\nfn f(a: A) { a.run() }",
                "use super::a::A;\nfn f() { A::run(&A) }"
            ]
        );
        let p = Project::new(&[
            (
                "src/a.rs",
                "pub struct §A;\nimpl A { fn a() -> Self { A } }",
            ),
            (
                "src/b.rs",
                "use crate::a::A as B;\nfn f(b: B, a: crate::a::A) {}",
            ),
        ]);
        assert_eq!(
            p.rename("Z").unwrap(),
            [
                "pub struct Z;\nimpl Z { fn a() -> Self { Z } }",
                "use crate::a::Z as B;\nfn f(b: B, a: crate::a::Z) {}"
            ]
        );
    }

    #[test]
    fn renames_trait_methods_as_a_whole() {
        let p = Project::new(&[(
            "src/a.rs",
            "trait T { fn go(&self); }\nstruct A; impl T for A { fn §go(&self) {} }\nstruct B; impl T for B { fn go(&self) {} }\nstruct C; impl C { fn go(&self) {} }\nfn f<X: T>(x: X, a: A, c: C) { x.go(); a.go(); c.go(); T::go(&a) }",
        )]);
        assert_eq!(p.rename("run").unwrap(), ["trait T { fn run(&self); }\nstruct A; impl T for A { fn run(&self) {} }\nstruct B; impl T for B { fn run(&self) {} }\nstruct C; impl C { fn go(&self) {} }\nfn f<X: T>(x: X, a: A, c: C) { x.run(); a.run(); c.go(); T::run(&a) }"]);
        let p = Project::new(&[(
            "src/a.rs",
            "struct A; impl<T> fmt::Display<T> for A { fn §fmt(&self) {} }",
        )]);
        assert!(p.rename("run").is_err());
        let p = Project::new(&[("src/a.rs", "struct A; impl<T> A { fn §fmt(&self) {} }")]);
        assert!(p.rename("run").is_ok());
    }

    #[test]
    fn re_exports() {
        goto(&[
            (
                "src/lib.rs",
                "mod imp; pub use imp::Kind::{self, *}; pub use imp::{inner, Thing as Other};",
            ),
            (
                "src/imp.rs",
                "pub mod inner; pub enum Kind { ¤A } pub struct Thing;",
            ),
            ("src/imp/inner.rs", "pub fn go() {}"),
            ("src/x.rs", "use super::*; fn f() { §A }"),
        ]);
        goto(&[
            (
                "src/lib.rs",
                "mod imp; pub use imp::{inner, Thing as Other};",
            ),
            ("src/imp.rs", "pub mod inner; pub struct ¤Thing;"),
            ("src/x.rs", "use crate::Other; fn f(a: §Other) {}"),
        ]);
        goto(&[
            (
                "src/lib.rs",
                "mod imp; pub use imp::{inner, Thing as Other};",
            ),
            ("src/imp.rs", "pub mod inner; pub struct Thing;"),
            ("src/imp/inner.rs", "pub fn ¤go() {}"),
            ("src/x.rs", "fn f() { crate::inner::§go() }"),
        ]);
        goto(&[
            ("src/a.rs", "pub use super::b::*;"),
            ("src/b.rs", "pub use super::a::*;"),
            ("src/x.rs", "use super::a::*; fn f() { §go() }"),
        ]);
        goto(&[
            (
                "src/e.rs",
                "pub struct E<T>; impl<T> E<T> { pub fn ¤raw() {} }",
            ),
            ("src/lib.rs", "mod e; pub type E = e::E<u8>;"),
            ("src/x.rs", "use crate::E; fn f() { E::§raw() }"),
        ]);
    }

    #[test]
    fn completion() {
        let p = Project::new(&[(
            "src/a.rs",
            "struct P { x: u8 } impl P { fn go(&self) { self.§ } }",
        )]);
        assert_eq!(p.labels(), ["x", "go"]);
        let p = Project::new(&[("src/a.rs", "enum E { A, B } fn f() { E::§ }")]);
        assert_eq!(p.labels(), ["A", "B"]);
        let p = Project::new(&[
            ("src/a.rs", "pub fn go() {} struct X; impl X { fn no() {} }"),
            ("src/b.rs", "fn f() { crate::a::§ }"),
        ]);
        assert_eq!(p.labels(), ["go", "X"]);
        let p = Project::new(&[(
            "src/a.rs",
            "fn f(alpha: u8) { let beta = 1; if let Some(gamma) = x { § } let delta = 1; }",
        )]);
        let labels = p.labels();
        for l in ["alpha", "beta", "gamma", "f", "match", "Some"] {
            assert!(labels.contains(&l.into()), "{l}");
        }
        assert!(!labels.contains(&"delta".into()));
    }

    #[test]
    fn deep_nesting() {
        for (open, close) in [
            ("(", ")"),
            ("{", "}"),
            ("if a {", "}"),
            ("match a { b => ", "}"),
            ("|a| ", ""),
            ("fn f() {", "}"),
            ("mod a {", "}"),
            ("impl A for B {", "}"),
            ("f!(\"{a}\", ", ")"),
            ("Vec<", ">"),
            ("match ", ""),
            ("if ", ""),
            ("let a = ", ""),
            ("P { a: ", "}"),
            ("use a::{", "};"),
            ("/*", "*/"),
            ("struct A { a: ", "}"),
            ("a::", ""),
            ("#[a]", ""),
            ("fn f<", ">()"),
            ("matches!(a, ", ")"),
            ("for a in ", ""),
            ("macro_rules! a { () => {", "}}"),
        ] {
            let n = 20_000;
            let src = format!("{}x{}", open.repeat(n), close.repeat(n));
            let t = std::time::Instant::now();
            parse(&src);
            assert!(t.elapsed().as_secs() < 30, "{open} {:?}", t.elapsed());
            eprintln!("{open} {:?}", t.elapsed());
        }
    }
}
