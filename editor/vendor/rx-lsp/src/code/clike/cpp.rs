//! C and C++. Header files are read as C++.
//!
//! Without the headers of a file nobody can tell types from values, so the
//! parser goes by shape: `a b` declares, and so does `a * b;` where only a
//! statement could stand.
use super::common::{
    angle, angle_until, declare, find, number, scope, shouts, split, statement_end, type_scope,
    weave, Conditions, DEPTH,
};
use crate::code::{
    lex::{ident_start, Lexer},
    model::{Builder, File, Kind, Role, ScopeKind, Span, Tk, Token},
};
use crate::scan::Lang;
use std::collections::HashSet;

#[rustfmt::skip]
pub const C_KEYWORDS: &[&str] = &[
    "_Alignas", "_Alignof", "_Atomic", "_Bool", "_Complex", "_Generic", "_Imaginary", "_Noreturn",
    "_Static_assert", "_Thread_local", "auto", "break", "case", "char", "const", "continue",
    "default", "do", "double", "else", "enum", "extern", "float", "for", "goto", "if", "inline",
    "int", "long", "register", "restrict", "return", "short", "signed", "sizeof", "static",
    "struct", "switch", "typedef", "typeof", "union", "unsigned", "void", "volatile", "while",
];
#[rustfmt::skip]
pub const KEYWORDS: &[&str] = &[
    "alignas", "alignof", "and", "and_eq", "asm", "auto", "bitand", "bitor", "bool", "break",
    "case", "catch", "char", "char16_t", "char32_t", "char8_t", "class", "co_await", "co_return",
    "co_yield", "compl", "concept", "const", "const_cast", "consteval", "constexpr", "constinit",
    "continue", "decltype", "default", "delete", "do", "double", "dynamic_cast", "else", "enum",
    "explicit", "export", "extern", "false", "float", "for", "friend", "goto", "if", "inline",
    "int", "long", "mutable", "namespace", "new", "noexcept", "not", "not_eq", "nullptr",
    "operator", "or", "or_eq", "private", "protected", "public", "register", "reinterpret_cast",
    "requires", "return", "short", "signed", "sizeof", "static", "static_assert", "static_cast",
    "struct", "switch", "template", "this", "thread_local", "throw", "true", "try", "typedef",
    "typeid", "typename", "union", "unsigned", "using", "virtual", "void", "volatile", "wchar_t",
    "while", "xor", "xor_eq",
];
#[rustfmt::skip]
pub const C_BUILTINS: &[&str] = &[
    "FILE", "NULL", "abort", "assert", "atoi", "bool", "calloc", "exit", "false", "fclose",
    "fgets", "fopen", "fprintf", "fread", "free", "fwrite", "getenv", "int16_t", "int32_t",
    "int64_t", "int8_t", "intptr_t", "isalpha", "isdigit", "isspace", "main", "malloc", "memcmp",
    "memcpy", "memmove", "memset", "offsetof", "perror", "printf", "ptrdiff_t", "putchar", "puts",
    "qsort", "realloc", "scanf", "size_t", "snprintf", "sprintf", "sscanf", "ssize_t", "stderr",
    "stdin", "stdout", "strcat", "strchr", "strcmp", "strcpy", "strdup", "strerror", "strlen",
    "strncmp", "strncpy", "strrchr", "strstr", "strtol", "strtoul", "tolower", "toupper", "true",
    "uint16_t", "uint32_t", "uint64_t", "uint8_t", "uintptr_t", "va_arg", "va_end", "va_list",
    "va_start",
];
#[rustfmt::skip]
pub const BUILTINS: &[&str] = &[
    "FILE", "NULL", "abort", "array", "assert", "atomic", "bitset", "cerr", "chrono", "cin",
    "cout", "deque", "endl", "exception", "exit", "filesystem", "forward", "free", "function",
    "get", "int16_t", "int32_t", "int64_t", "int8_t", "intptr_t", "list", "lock_guard",
    "logic_error", "make_pair", "make_shared", "make_tuple", "make_unique", "malloc", "map",
    "max", "memcpy", "memset", "min", "move", "mutex", "numeric_limits", "optional",
    "out_of_range", "pair", "printf", "ptrdiff_t", "queue", "runtime_error", "set", "shared_ptr",
    "size_t", "snprintf", "span", "stack", "std", "strcmp", "string", "string_view",
    "stringstream", "strlen", "swap", "thread", "tuple", "uint16_t", "uint32_t", "uint64_t",
    "uint8_t", "uintptr_t", "unique_lock", "unique_ptr", "unordered_map", "unordered_set",
    "variant", "vector", "weak_ptr",
];
#[rustfmt::skip]
const OPS: &[&str] = &[
    "...", "<<=", "<=>", "->*", "::", "->", ".*", "++", "--", "<<", "<=", ">=", "==", "!=", "&&",
    "||", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "##",
];
#[rustfmt::skip]
const PRIMITIVES: &[&str] = &[
    "void", "bool", "char", "short", "int", "long", "float", "double", "signed", "unsigned",
    "wchar_t", "char8_t", "char16_t", "char32_t", "_Bool", "_Complex", "__int8", "__int16",
    "__int32", "__int64", "__int128", "__int128_t", "__uint128_t", "__m128i", "__m256i",
];
#[rustfmt::skip]
const SPECIFIERS: &[&str] = &[
    "static", "extern", "inline", "virtual", "explicit", "register", "thread_local",
    "_Thread_local", "__thread", "constexpr", "consteval", "constinit", "mutable", "friend",
    "typedef", "__inline", "__inline__", "__forceinline", "_Noreturn", "const", "volatile",
    "restrict", "__restrict", "__restrict__", "__extension__", "__const", "__volatile__",
    "typename", "export", "_Atomic",
];
/// Specifiers that may take an argument in parentheses.
const ATTRIBUTES: &[&str] = &[
    "__attribute__",
    "__attribute",
    "__declspec",
    "alignas",
    "_Alignas",
    "_Pragma",
    "__pragma",
];
const TAGS: &[&str] = &["struct", "class", "union", "enum"];

/// No sane name has more parts, no type more stars.
const LONG: usize = 20;

struct Macro {
    name: Span,
    full: Span,
    args: Option<Span>,
    params: Vec<Span>,
}

#[derive(Default)]
struct Lexed {
    live: Vec<Token>,
    conditions: Conditions,
    macros: Vec<Macro>,
    links: Vec<(Span, Box<str>)>,
    folds: Vec<Span>,
    regions: Vec<u32>,
    /// Halves of names that `##` puts together.
    ignore: Vec<u32>,
    /// Has an include guard, thus is a header.
    guard: Option<Span>,
    header: bool,
}

/// White space, and line breaks hidden by a backslash.
fn space(l: &mut Lexer) -> bool {
    let start = l.pos;
    loop {
        l.space();
        if l.byte(0) == b'\\' && matches!(l.byte(1), b'\r' | b'\n') {
            l.pos += 1;
        } else {
            return l.src[start..l.pos].contains(['\n', '\r']);
        }
    }
}

/// The end of the line that `at` is on, including lines continued with a
/// backslash and comments that go on beyond it.
fn logical_end(src: &str, at: usize, comments: bool) -> usize {
    let b = src.as_bytes();
    let mut i = at;
    while i < b.len() {
        match b[i] {
            b'\\' if b.get(i + 1) == Some(&b'\r') && b.get(i + 2) == Some(&b'\n') => i += 3,
            b'\\' => i += 2,
            b'\n' | b'\r' => return i,
            b'/' if comments && b.get(i + 1) == Some(&b'*') => {
                i = src[i + 2..].find("*/").map_or(b.len(), |n| i + n + 4);
            }
            b'/' if comments && b.get(i + 1) == Some(&b'/') => return logical_end(src, i, false),
            q @ (b'"' | b'\'') if comments => {
                i += 1;
                while i < b.len() && !matches!(b[i], b'\n' | b'\r') && b[i] != q {
                    i += match b[i] {
                        b'\\' if b.get(i + 1) == Some(&b'\r') => 3,
                        b'\\' => 2,
                        _ => 1,
                    };
                }
                i += usize::from(b.get(i) == Some(&q));
            }
            _ => i += 1,
        }
    }
    let mut end = i.min(b.len());
    while !src.is_char_boundary(end) {
        end += 1;
    }
    end
}

fn quoted(l: &mut Lexer, prefix: usize) {
    let start = l.pos;
    l.pos += prefix;
    let quote = l.byte(0);
    l.pos += 1;
    while l.pos < l.src.len() {
        match l.byte(0) {
            b'\\' if l.byte(1) == b'\r' && l.byte(2) == b'\n' => l.pos += 3,
            b'\\' => {
                l.pos += 1;
                l.bump();
            }
            b'\n' | b'\r' => break,
            c => {
                l.bump();
                if c == quote {
                    break;
                }
            }
        }
    }
    l.push(Tk::Str, start);
}

/// One token other than white space.
fn token(l: &mut Lexer, cpp: bool) {
    let Some(c) = l.peek() else { return };
    match c {
        _ if l.at("//") => {
            let start = l.pos;
            l.pos = logical_end(l.src, start, false);
            l.push(Tk::Comment, start);
        }
        _ if l.at("/*") => l.block_comment("/*", "*/", false),
        '"' | '\'' => quoted(l, 0),
        '0'..='9' => number(l),
        '.' if l.byte(1).is_ascii_digit() => number(l),
        _ if ident_start(c) || c == '$' => {
            for prefix in ["", "L", "u8", "u", "U"] {
                if !l.at(prefix) {
                    continue;
                }
                let n = prefix.len();
                if n > 0 && matches!(l.byte(n), b'"' | b'\'') {
                    return quoted(l, n);
                }
                if cpp && l.byte(n) == b'R' && l.byte(n + 1) == b'"' {
                    let rest = &l.rest()[n + 2..];
                    let mark = rest.find('(').filter(|&m| {
                        m <= 16 && !rest[..m].contains([' ', ')', '\\', '"', '\n', '\t'])
                    });
                    if let Some(m) = mark {
                        let close = format!("){}\"", &rest[..m]);
                        let start = l.pos;
                        let end = rest.find(&close).map_or(rest.len(), |e| e + close.len());
                        l.pos += n + 2 + end;
                        return l.push(Tk::Str, start);
                    }
                }
            }
            l.ident("$");
        }
        _ => l.op(OPS),
    }
}

/// From inside `#if 0` to its `#else` or `#endif`.
fn skip_inactive(src: &str, mut at: usize) -> usize {
    let mut depth = 0;
    loop {
        let line = &src[at..];
        let line = &line[..line.find(['\n', '\r']).unwrap_or(line.len())];
        if let Some(d) = line.trim_start().strip_prefix('#') {
            let d = d.trim_start();
            if d.starts_with("if") {
                depth += 1;
            } else if d.starts_with("endif") {
                if depth == 0 {
                    return at;
                }
                depth -= 1;
            } else if depth == 0 && d.starts_with("el") {
                return at;
            }
        }
        at += line.len();
        if at >= src.len() {
            return src.len();
        }
        at += 1;
    }
}

fn directive(l: &mut Lexer, out: &mut Lexed, cpp: bool) {
    let hash = l.pos as u32;
    let end = logical_end(l.src, l.pos, true);
    let mut d = Lexer::new(&l.src[..end]);
    d.pos = l.pos + 1;
    space(&mut d);
    let word = d.rest();
    let word = &word[..word
        .find(|c: char| !c.is_ascii_alphabetic() && c != '_')
        .unwrap_or(word.len())];
    d.pos += word.len();
    space(&mut d);
    let mut inactive = false;
    match word {
        "include" | "include_next" | "import" => {
            let start = d.pos;
            if d.byte(0) == b'<' {
                d.pos += d.rest().find('>').map_or(d.rest().len(), |n| n + 1);
                d.push(Tk::Str, start);
            } else if d.byte(0) == b'"' {
                d.quoted("\"", "\"", false, false);
            }
            let path = l.src[start..d.pos].trim_matches(['<', '>', '"']);
            if !path.is_empty() {
                let at = (start as u32, d.pos as u32);
                out.links.push((at, path.replace('\\', "/").into()));
            }
        }
        "define" => {
            let start = d.pos;
            d.ident("$");
            if d.pos == start {
                l.pos = end;
                return;
            }
            let mut m = Macro {
                name: (start as u32, d.pos as u32),
                full: (hash, l.src[..end].trim_end().len() as u32),
                args: None,
                params: Vec::new(),
            };
            if d.byte(0) == b'(' {
                let from = d.pos + 1;
                let close = d.rest().find(')').map_or(end, |n| d.pos + n);
                m.args = Some((from as u32, close.max(from).min(end) as u32));
                while d.pos < close {
                    let n = d.out.len();
                    token(&mut d, cpp);
                    if let Some(t) = d.out.get(n).filter(|t| t.kind == Tk::Ident) {
                        m.params.push((t.start, t.end));
                    }
                    space(&mut d);
                }
            }
            let body = d.rest().trim();
            let text = |s: Span| &l.src[s.0 as usize..s.1 as usize];
            if body.is_empty() && out.guard.is_some_and(|g| text(g) == text(m.name)) {
                out.header = true;
            } else {
                out.macros.push(m);
            }
        }
        "if" => inactive = matches!(d.rest().trim(), "0" | "FALSE"),
        "pragma" => {
            let rest = d.rest();
            out.header |= rest.starts_with("once");
            if rest.starts_with("region") {
                out.regions.push(hash);
            } else if rest.starts_with("endregion") {
                let start = out.regions.pop();
                out.folds.extend(start.map(|s| (s, end as u32)));
            }
            d.pos = end;
        }
        "ifdef" | "ifndef" | "elif" | "elifdef" | "elifndef" | "undef" | "else" | "endif" => {}
        // The rest is prose: `#error Can't do that`.
        _ => d.pos = end,
    }
    match word {
        "if" | "ifdef" | "ifndef" => out.conditions.start(&l.out),
        "else" | "elif" | "elifdef" | "elifndef" => out.conditions.next(&l.out),
        "endif" => out.conditions.end(l.src, &mut l.out),
        _ => {}
    }
    while !d.rest().is_empty() {
        space(&mut d);
        token(&mut d, cpp);
    }
    if word == "ifndef" && out.guard.is_none() && out.macros.is_empty() && l.out.is_empty() {
        out.guard = d.out.first().map(|t| (t.start, t.end));
    }
    let (comments, toks): (Vec<Token>, Vec<Token>) =
        d.out.into_iter().partition(|t| t.kind == Tk::Comment);
    l.out.extend(comments);
    if word == "define" {
        let text = |t: &Token| &l.src[t.start as usize..t.end as usize];
        out.conditions.shaky |= !super::common::mates(l.src, &toks).1;
        let params = out.macros.last().map_or(&[][..], |m| &m.params);
        for (i, t) in toks.iter().enumerate() {
            let glued = i > 0 && text(&toks[i - 1]) == "##"
                || toks.get(i + 1).is_some_and(|n| text(n) == "##");
            let param = |p: &Span| text(t) == &l.src[p.0 as usize..p.1 as usize];
            if glued && t.kind == Tk::Ident && !params.iter().any(param) {
                out.ignore.push(t.start);
            }
        }
    }
    out.conditions.extra.push(toks);
    l.pos = end;
    if inactive {
        let start = l.pos;
        l.pos = skip_inactive(l.src, start);
        if !l.src[start..l.pos].trim().is_empty() {
            l.push(Tk::Comment, start);
        }
    }
}

fn lex(src: &str, cpp: bool) -> Lexed {
    let mut l = Lexer::new(src);
    let mut out = Lexed::default();
    l.pos = if src.starts_with('\u{feff}') { 3 } else { 0 };
    let mut fresh = true;
    loop {
        fresh |= space(&mut l);
        if l.rest().is_empty() {
            break;
        }
        if fresh && l.byte(0) == b'#' {
            directive(&mut l, &mut out, cpp);
            continue;
        }
        token(&mut l, cpp);
        fresh &= l.out.last().is_some_and(|t| t.kind == Tk::Comment);
    }
    out.live = l.out;
    out
}

pub fn parse(lang: Lang, src: &str) -> File {
    let cpp = lang == Lang::Cpp;
    let mut lexed = lex(src, cpp);
    let words = if cpp { KEYWORDS } else { C_KEYWORDS };
    let mut b = Builder::new(src, lang, std::mem::take(&mut lexed.live), words);
    if lexed.conditions.shaky {
        if !b.file.errors.is_empty() && std::env::var("RX_DBG").is_ok() {
            let at = b.file.errors[0].0 .0 as usize;
            println!(
                "SHAKY {} {:?} {}",
                src[..at].matches('\n').count() + 1,
                b.file.errors[0].1,
                src.len()
            );
        }
        b.file.errors.clear();
    }
    b.file.links = std::mem::take(&mut lexed.links);
    b.file.folds = std::mem::take(&mut lexed.folds);
    let word = |i| !b.any(i, SPECIFIERS) && !b.any(i, PRIMITIVES);
    let idents = (0..b.len()).map(|i| b.ident(i) && word(i)).collect();
    let mut p = C {
        b,
        cpp,
        header: cpp && lexed.header,
        hidden: false,
        values: HashSet::new(),
        types: HashSet::new(),
        idents,
    };
    let n = p.b.len();
    p.declarations(0, n, 0, "", 0);
    if !cpp {
        // Nothing but functions and variables leaves a C file.
        for s in &mut p.b.file.symbols {
            s.private |= !matches!(s.kind, Kind::Function | Kind::Variable | Kind::Constant);
        }
    }
    p.macros(&lexed.macros);
    weave(&mut p.b, lexed.conditions.extra, &lexed.ignore);
    if cpp {
        // A leading :: names the global namespace, not the closest lexical
        // binding. The simple receiver resolver has no exact global lookup.
        // Do not silently omit such a use from a rename.
        for i in 1..p.b.len() {
            if p.b.ident(i)
                && p.b.is(i - 1, "::")
                && (i < 2 || !p.b.ident(i - 2) && !p.b.any(i - 2, &[">", ">>", ")"]))
            {
                p.b.mark(i, Role::Uncertain);
            }
        }
    }
    p.b.finish()
}

#[derive(Clone, Copy, Debug)]
enum Name {
    Token(usize),
    /// `operator +=` or `~Foo`, from the first to the last token.
    Tokens(usize, usize),
}

/// What precedes the names in a declaration.
#[derive(Default)]
struct Spec {
    typedef: bool,
    fixed: bool,
    friend: bool,
    constant: bool,
    auto: bool,
    /// A type was found. Without one this is a constructor or a macro.
    typed: bool,
    ty: Box<str>,
    /// The declarator that an anonymous type was named after.
    named: Option<usize>,
}

struct Declarator {
    name: Option<Name>,
    /// `a` and `b` in `a::b::name`.
    owners: Vec<usize>,
    end: usize,
    pointer: bool,
    /// Name and pointer are in parentheses, as in `(*callback)(int)`.
    nested: bool,
}

struct Path {
    parts: Vec<usize>,
    end: usize,
    /// `::` follows, but not a name: `Foo::~Foo`, `Foo::*`.
    open: bool,
}

struct Function<'s> {
    start: usize,
    name: Name,
    owners: Vec<usize>,
    /// The parenthesis of the parameter list.
    open: usize,
    /// Where the declarator goes on after the parameters.
    after: usize,
    ty: Box<str>,
    fixed: bool,
    friend: bool,
    class: &'s str,
    templates: &'s [(usize, usize)],
}

struct C<'a> {
    b: Builder<'a>,
    cpp: bool,
    /// Included by others, so that `static` hides nothing.
    header: bool,
    /// Inside an anonymous namespace of a source file.
    hidden: bool,
    /// Names of variables, which therefore are no types: `a * b;`
    values: HashSet<&'a str>,
    types: HashSet<&'a str>,
    /// Whether each token is an identifier that can name something.
    idents: Vec<bool>,
}

impl<'a> C<'a> {
    fn span(&self, lo: usize, hi: usize) -> Span {
        let start = self.b.start(lo);
        (start, self.b.end(hi).max(start))
    }
    fn ident(&self, i: usize) -> bool {
        self.idents.get(i) == Some(&true)
    }
    fn primitive(&self, i: usize) -> bool {
        self.b.any(i, PRIMITIVES)
    }
    /// The next semicolon, unless it is suspiciously far away.
    fn semicolon(&self, i: usize, hi: usize) -> usize {
        find(&self.b, i.min(hi), hi.min(i + 300), &[";"])
    }
    fn skip_parens(&self, i: usize) -> usize {
        if self.b.is(i, "(") {
            self.b.close(i) + 1
        } else {
            i
        }
    }

    fn macros(&mut self, macros: &[Macro]) {
        // Innermost scopes around the macros, which come in source order.
        let mut order: Vec<usize> = (1..self.b.file.scopes.len()).collect();
        order.sort_by_key(|&i| (self.b.file.scopes[i].span.0, i));
        let mut next = order.into_iter().peekable();
        let mut stack = vec![0];
        for m in macros {
            while let Some(i) = next.next_if(|&i| self.b.file.scopes[i].span.0 <= m.full.0) {
                stack.push(i);
            }
            while stack.len() > 1 && self.b.file.scopes[stack[stack.len() - 1]].span.1 < m.full.1 {
                stack.pop();
            }
            let id = self.b.declare_span(0, Kind::Macro, m.name);
            let s = self.b.sym(id);
            s.full = m.full;
            s.head = m.full;
            s.args = m.args;
            s.private = !self.cpp;
            if !m.params.is_empty() {
                let parent = *stack.last().unwrap() as u32;
                let inner = scope(&mut self.b, ScopeKind::Function, m.full, parent);
                for &p in &m.params {
                    self.b.declare_span(inner, Kind::Parameter, p);
                }
            }
        }
    }

    // ---- names and types

    /// `a::b<c>::d`
    fn path(&self, i: usize, hi: usize) -> Option<Path> {
        let b = &self.b;
        let mut k = i + usize::from(b.is(i, "::"));
        let mut p = Path {
            parts: Vec::new(),
            end: k,
            open: false,
        };
        while k < hi && self.ident(k) {
            if p.parts.len() >= LONG {
                return None;
            }
            p.parts.push(k);
            k += 1;
            if self.cpp && b.is(k, "<") {
                match angle(b, k) {
                    Some(e) if e < hi => k = e + 1,
                    _ => {}
                }
            }
            p.end = k;
            if !b.is(k, "::") {
                break;
            }
            k += 1 + usize::from(b.is(k + 1, "template"));
            p.open = !self.ident(k);
            if p.open {
                p.end = k;
            }
        }
        (!p.parts.is_empty()).then_some(p)
    }
    fn mark_type(&mut self, parts: &[usize]) {
        for &i in parts {
            self.types.insert(self.b.text(i));
            self.b.mark(i, Role::Type);
        }
    }
    /// The name of the type at `lo..hi`, also through smart pointers.
    fn type_name(&self, lo: usize, hi: usize) -> Box<str> {
        let b = &self.b;
        let mut k = lo;
        while k < hi && (b.any(k, SPECIFIERS) || b.any(k, TAGS) || b.any(k, &["*", "&", "&&"])) {
            k += 1;
        }
        if self.primitive(k) && k < hi {
            return if b.is(k, "void") { "" } else { b.text(k) }.into();
        }
        let Some(p) = self.path(k, hi) else {
            return "".into();
        };
        let last = *p.parts.last().unwrap();
        if b.any(last, &["unique_ptr", "shared_ptr"]) && b.is(last + 1, "<") {
            return self.type_name(last + 2, p.end.max(1) - 1);
        }
        b.text(last).into()
    }

    /// `(*name)(`, `(*name)[`, `(Foo::*name)(` or `(name)(`
    fn function_pointer(&self, i: usize) -> bool {
        let b = &self.b;
        if !b.is(i, "(") || !b.any(b.close(i) + 1, &["(", "["]) {
            return false;
        }
        let mut k = i + 1;
        if self.ident(k) && (self.ident(k + 1) || b.any(k + 1, &["*", "^"])) {
            k += 1;
        }
        b.any(k, &["*", "&", "^"])
            || self.ident(k) && b.is(k + 1, ")")
            || self
                .path(k, b.len())
                .is_some_and(|p| p.open && b.is(p.end, "*"))
    }

    /// Storage classes, qualifiers and the type at the start of a declaration.
    fn specifiers(&mut self, at: usize, d: &Context) -> (usize, Spec) {
        let mut s = Spec::default();
        let mut k = at;
        while k < d.hi && self.b.kind(k) != Some(Tk::Str) {
            let t = self.b.text(k);
            match t {
                "typedef" => s.typedef = true,
                "static" => s.fixed = true,
                "friend" => s.friend = true,
                "const" | "constexpr" => s.constant = true,
                "explicit" => k = self.skip_parens(k + 1) - 1,
                _ if SPECIFIERS.contains(&t) => {}
                "[" if self.b.is(k + 1, "[") => k = self.b.close(k),
                _ if ATTRIBUTES.contains(&t) => k = self.skip_parens(k + 1) - 1,
                _ if TAGS.contains(&t) => {
                    k = self.type_definition(k, d, &mut s);
                    s.typed = true;
                    s.auto = false;
                    continue;
                }
                "decltype" | "typeof" | "__typeof__" | "__typeof" if self.b.is(k + 1, "(") => {
                    k = self.b.close(k + 1);
                    (s.typed, s.auto) = (true, true);
                }
                "auto" => (s.typed, s.auto) = (true, true),
                _ if self.primitive(k) => {
                    // The first of `unsigned long`, but not the macro before it.
                    if s.ty.is_empty() || !PRIMITIVES.contains(&&*s.ty) {
                        s.ty = t.into();
                    }
                    s.typed = true;
                }
                _ if self.ident(k) || t == "::" => {
                    let Some(p) = self.path(k, d.hi) else { break };
                    if p.open {
                        break;
                    }
                    let n = p.end;
                    let last = *p.parts.last().unwrap();
                    let more = self.ident(n)
                        || self.primitive(n)
                        || self.b.any(n, SPECIFIERS)
                        || self.b.any(n, TAGS)
                        || self.b.any(n, ATTRIBUTES)
                        || self
                            .b
                            .any(n, &["*", "&", "&&", "^", "::", "...", "auto", "operator"])
                        || self.function_pointer(n)
                        || self.b.is(n, "[") && self.b.is(n + 1, "[");
                    if !more {
                        break;
                    }
                    // `int x UNUSED;`, unlike `int EXPORT x;`
                    if s.typed
                        && self.ident(n)
                        && shouts(self.b.text(n))
                        && !shouts(self.b.text(last))
                    {
                        break;
                    }
                    if !s.typed || !PRIMITIVES.contains(&&*s.ty) && !s.auto {
                        self.mark_type(&p.parts);
                        s.ty = self.type_name(k, n);
                    }
                    s.typed = true;
                    k = n;
                    continue;
                }
                _ => break,
            }
            k += 1;
        }
        if &*s.ty == "void" {
            s.ty = "".into();
        }
        (k.min(d.hi), s)
    }

    /// The operator after `operator` at `i`; returns its last token.
    fn operator(&self, i: usize, hi: usize) -> usize {
        let b = &self.b;
        let mut k = i + 1;
        if b.any(k, &["(", "["]) && b.close(k) == k + 1 {
            return k + 1;
        }
        if b.any(k, &["new", "delete", "co_await"]) {
            return if b.is(k + 1, "[") { b.close(k + 1) } else { k };
        }
        if b.kind(k) == Some(Tk::Str) {
            return k + usize::from(self.ident(k + 1) && !b.newline_before(k + 1));
        }
        // An operator, perhaps of several tokens, or a type to convert to.
        while k < hi && !b.any(k, &["(", ";", "{", "}"]) {
            k += 1;
        }
        k.max(i + 2) - 1
    }

    fn declarator(&self, at: usize, hi: usize, level: usize) -> Option<Declarator> {
        let b = &self.b;
        let mut d = Declarator {
            name: None,
            owners: Vec::new(),
            end: at,
            pointer: false,
            nested: false,
        };
        let mut k = at;
        while k < hi.min(at + 2 * LONG) {
            let t = b.text(k);
            match t {
                "*" | "&" | "&&" | "^" => d.pointer = true,
                "..." => {}
                _ if SPECIFIERS.contains(&t) => {}
                _ if ATTRIBUTES.contains(&t) => k = self.skip_parens(k + 1) - 1,
                "[" if b.is(k + 1, "[") => k = b.close(k),
                "(" if level < 8 => {
                    let close = b.close(k);
                    let inner = self.declarator(k + 1, close.min(hi), level + 1)?;
                    inner.name?;
                    // `(*signal(int))(int)`: the parameters are inside.
                    if b.is(inner.end, "(") {
                        return Some(inner);
                    }
                    let nested = inner.pointer || inner.nested;
                    return Some(Declarator {
                        end: close + 1,
                        nested,
                        ..inner
                    });
                }
                "operator" => {
                    let last = self.operator(k, hi);
                    d.name = Some(Name::Tokens(k, last));
                    d.end = last + 1;
                    return Some(d);
                }
                "~" if self.ident(k + 1) => {
                    d.name = Some(Name::Tokens(k, k + 1));
                    d.end = k + 2;
                    return Some(d);
                }
                _ if self.ident(k) || t == "::" => {
                    let p = self.path(k, hi)?;
                    if p.open && b.is(p.end, "*") {
                        d.pointer = true;
                        k = p.end + 1;
                        continue;
                    }
                    let mut parts = p.parts;
                    if p.open {
                        let rest = self.declarator(p.end, hi, 8)?;
                        d.name = rest.name;
                        d.owners = parts;
                        d.end = rest.end;
                        return Some(d);
                    }
                    // `int WINAPI name`, `char *CDECL name`
                    let more = self.ident(p.end) || b.any(p.end, &["*", "operator"]);
                    let trailing = shouts(b.text(p.end)) && !shouts(b.text(p.end - 1));
                    if more && !trailing && p.end < hi {
                        k = p.end;
                        continue;
                    }
                    // Not after the arguments of a specialization, `f<int>`.
                    d.name = parts.pop().map(Name::Token);
                    d.owners = parts;
                    d.end = p.end;
                    return Some(d);
                }
                _ => break,
            }
            k += 1;
        }
        d.end = k.min(hi);
        Some(d)
    }

    // ---- declarations

    /// Declarations in a file, a namespace or a class, whose name is `class`.
    fn declarations(&mut self, lo: usize, hi: usize, scope: u32, class: &str, depth: usize) {
        let mut i = lo;
        while i < hi {
            i = self.declaration(i, hi, scope, class, depth).max(i + 1);
        }
    }

    fn declaration(
        &mut self,
        start: usize,
        hi: usize,
        parent: u32,
        class: &str,
        depth: usize,
    ) -> usize {
        let mut templates = Vec::new();
        let mut i = start;
        loop {
            match self.b.text(i) {
                "template" if self.b.is(i + 1, "<") => {
                    let Some(end) = angle_until(&self.b, i + 1, &[";", "{", "}"]) else {
                        return i + 1;
                    };
                    templates.push((i + 1, end));
                    i = end + 1;
                }
                // `template class Foo<int>;`
                "template" => return self.skip(i + 1, hi, parent, depth),
                "requires" => i = self.constraint(i + 1, hi),
                "export" => i += 1,
                "[" if self.b.is(i + 1, "[") => i = self.b.close(i) + 1,
                _ => break,
            }
        }
        if self.b.kind(i) == Some(Tk::Str) {
            return i + 1;
        }
        let context = Context {
            start,
            hi,
            scope: parent,
            class,
            templates: &templates,
            depth,
            block: false,
        };
        match self.b.text(i) {
            "" | ";" | "}" | ")" | "]" | "," => i + 1,
            "{" if depth < DEPTH => {
                // The body of something we did not understand.
                let end = self.b.close(i).min(hi);
                let at = self.span(i, end);
                let inner = scope(&mut self.b, ScopeKind::Function, at, parent);
                self.block(i + 1, end, inner, depth + 1);
                end + 1
            }
            "{" => i + 1,
            _ if self.b.is(i + 1, ":")
                && (self.b.any(i, &["public", "private", "protected"]) || !class.is_empty())
                && self.b.kind(i) == Some(Tk::Ident) =>
            {
                self.b.mark(i, Role::Ignore);
                i + 2
            }
            // `public slots:`
            "public" | "private" | "protected" if self.b.is(i + 2, ":") => i + 3,
            "namespace" => self.namespace(i, hi, parent, depth),
            "inline" if self.b.is(i + 1, "namespace") => self.namespace(i + 1, hi, parent, depth),
            "using" => self.using(i, &context),
            "concept" => {
                let at = self.span(start, i);
                let inner = scope(&mut self.b, ScopeKind::Block, at, parent);
                let end = find(&self.b, i, hi, &[";"]);
                self.b.file.scopes[inner as usize].span.1 = self.b.end(end.min(hi));
                self.template_parameters(&templates, inner, depth);
                if self.ident(i + 1) {
                    let at = self.span(start, end);
                    let id = declare(&mut self.b, parent, Kind::TypeAlias, i + 1, at, at, "");
                    self.b.sym(id).private = self.hidden;
                }
                self.expression(i + 2, end, inner, depth);
                end + 1
            }
            "extern" if self.b.kind(i + 1) == Some(Tk::Str) && self.b.is(i + 2, "{") => {
                let end = self.b.close(i + 2).min(hi);
                if depth < DEPTH {
                    self.declarations(i + 3, end, parent, class, depth + 1);
                }
                end + 1
            }
            "extern" if self.b.kind(i + 1) == Some(Tk::Str) => {
                self.simple(i + 2, &context).max(i + 3)
            }
            "static_assert" | "_Static_assert" | "asm" | "__asm__" | "__asm" => {
                self.skip(i, hi, parent, depth)
            }
            _ => self.simple(i, &context),
        }
    }

    /// Over to the next semicolon, still looking for lambdas and the like.
    fn skip(&mut self, i: usize, hi: usize, scope: u32, depth: usize) -> usize {
        let end = find(&self.b, i, hi, &[";"]);
        self.expression(i, end, scope, depth);
        end + 1
    }

    /// The end of a `requires` clause that starts at `i`.
    fn constraint(&self, mut i: usize, hi: usize) -> usize {
        let b = &self.b;
        while i < hi {
            // One operand, then `&&` or `||` if it goes on.
            while b.is(i, "!") {
                i += 1;
            }
            if b.is(i, "requires") {
                i = self.skip_parens(i + 1);
                i = if b.is(i, "{") { b.close(i) + 1 } else { i };
            } else if b.is(i, "(") {
                i = b.close(i) + 1;
            } else if let Some(p) = self.path(i, hi) {
                i = self.skip_parens(p.end);
            } else {
                i += 1;
            }
            if !b.any(i, &["&&", "||", "and", "or"]) {
                break;
            }
            i += 1;
        }
        i.min(hi)
    }

    fn namespace(&mut self, i: usize, hi: usize, parent: u32, depth: usize) -> usize {
        let mut k = i + 1;
        let mut names = Vec::new();
        while k < hi && !self.b.any(k, &["{", ";", "="]) {
            if self.b.is(k, "[") {
                k = self.b.close(k);
            } else if self.ident(k) {
                names.push(k);
            } else if self.b.is(k, "(") {
                k = self.b.close(k);
            }
            k += 1;
        }
        if self.b.is(k, "=") {
            let end = find(&self.b, k, hi, &[";"]);
            if let Some(&n) = names.first() {
                let module: String = (k + 1..end).map(|t| self.b.text(t)).collect();
                self.b.import(parent, n, &module, "");
            }
            return end + 1;
        }
        if !self.b.is(k, "{") {
            return k + 1;
        }
        let end = self.b.close(k).min(hi);
        if depth >= DEPTH {
            return k + 1;
        }
        let at = self.span(i, end);
        let head = self.span(i, k - 1);
        let hidden = self.hidden;
        if names.is_empty() {
            self.hidden |= !self.header;
        }
        // Export macros may stand on either side of a name.
        if names.iter().any(|&n| !shouts(self.b.text(n))) {
            names.retain(|&n| !shouts(self.b.text(n)));
        }
        let mut inner = parent;
        for n in names {
            declare(&mut self.b, inner, Kind::Module, n, at, head, "");
            let name = self.b.text(n);
            inner = type_scope(&mut self.b, name, at, inner);
        }
        self.declarations(k + 1, end, inner, "", depth + 1);
        self.hidden = hidden;
        end + 1
    }

    fn using(&mut self, i: usize, d: &Context) -> usize {
        let end = find(&self.b, i, d.hi, &[";"]);
        let mut k = i + 1;
        if self.b.any(k, &["namespace", "enum"]) {
            if let Some(p) = self.path(k + 1, end) {
                let names: Vec<&str> = p.parts.iter().map(|&n| self.b.text(n)).collect();
                self.b.file.globs.push(names.join("::").into());
                self.mark_type(&p.parts);
            }
            return end + 1;
        }
        let assign = find(&self.b, k, end, &["="]);
        if self.ident(k) && assign < end {
            let at = self.span(d.start, end);
            let ty = self.type_name(assign + 1, end);
            let value = self.b.any(end.max(1) - 1, &[")", "]"]);
            let ty = if value { "" } else { &*ty };
            let id = declare(&mut self.b, d.scope, Kind::TypeAlias, k, at, at, ty);
            self.b.sym(id).private = self.hidden;
            let inner = scope(&mut self.b, ScopeKind::Block, at, d.scope);
            self.template_parameters(d.templates, inner, d.depth);
            self.expression(assign + 1, end, inner, d.depth);
            return end + 1;
        }
        k += usize::from(self.b.is(k, "typename"));
        while let Some(p) = self.path(k, end) {
            let last = *p.parts.last().unwrap();
            if d.class.is_empty() && !p.open && p.parts.len() > 1 {
                let module = p.parts[..p.parts.len() - 1].iter().map(|&n| self.b.text(n));
                let module = module.collect::<Vec<_>>().join("::");
                let name = self.b.text(last);
                let id = self.b.import(d.scope, last, &module, name);
                let at = self.span(i, end);
                self.b.sym(id).full = at;
                self.b.sym(id).head = at;
            }
            if !self.b.is(p.end, ",") {
                break;
            }
            k = p.end + 1;
        }
        end + 1
    }

    fn template_parameters(&mut self, templates: &[(usize, usize)], scope: u32, depth: usize) {
        for &(open, close) in templates {
            // Defaults may contain anything, even commas in brackets.
            for (a, z) in split(&self.b, open + 1, close) {
                let end = find(&self.b, a, z, &["="]);
                let n = end - 1;
                let unnamed = n == a && !self.b.is(a.max(1) - 1, "...")
                    || self.b.any(n.max(1) - 1, &["::", "."])
                    || !self.ident(n);
                if !unnamed {
                    let id = self.b.declare(scope, Kind::TypeParam, n);
                    let at = self.span(a, z - 1);
                    self.b.sym(id).head = at;
                    self.b.sym(id).full = at;
                }
                if end < z {
                    self.expression(end + 1, z, scope, depth);
                }
            }
        }
    }

    /// `struct`, `class`, `union` or `enum` at `kw`, with a body or as part
    /// of a type. Returns what follows.
    fn type_definition(&mut self, kw: usize, d: &Context, s: &mut Spec) -> usize {
        let hi = d.hi;
        let is_enum = self.b.is(kw, "enum");
        let mut k = kw + 1;
        let scoped = is_enum && self.b.any(k, &["class", "struct"]);
        k += usize::from(scoped);
        // Attributes and export macros before the name.
        loop {
            if self.b.any(k, ATTRIBUTES) {
                k = self.skip_parens(k + 1);
            } else if self.b.is(k, "[") && self.b.is(k + 1, "[") {
                k = self.b.close(k) + 1;
            } else if self.ident(k) && self.b.is(k + 1, "(") && self.ident(self.b.close(k + 1) + 1)
            {
                k = self.b.close(k + 1) + 1;
            } else if self.ident(k)
                && self.ident(k + 1)
                && !self.b.is(k + 1, "final")
                && (self.b.any(k + 2, &["{", ":", "final", "<"]) || shouts(self.b.text(k)))
            {
                k += 1;
            } else {
                break;
            }
        }
        let path = self.path(k, hi);
        let mut open = path.as_ref().map_or(k, |p| p.end);
        while self.b.is(open, "final") || self.b.any(open, ATTRIBUTES) {
            open = self.skip_parens(open + 1);
        }
        let mut bases = Vec::new();
        if self.b.is(open, ":") {
            let from = open + 1;
            let brace = find(&self.b, from, hi, &["{", ";"]);
            if self.b.is(brace, "{") {
                if !is_enum {
                    for (a, z) in split(&self.b, from, brace) {
                        let mut a = a;
                        while self
                            .b
                            .any(a, &["public", "private", "protected", "virtual"])
                        {
                            a += 1;
                        }
                        if let Some(p) = self.path(a, z) {
                            self.mark_type(&p.parts);
                            bases.push(self.b.text(*p.parts.last().unwrap()).into());
                        }
                    }
                }
                open = brace;
            } else if is_enum && path.is_some() && !self.b.is(brace, "{") {
                open = brace;
            }
        }
        let name = path.as_ref().map(|p| *p.parts.last().unwrap());
        if !self.b.is(open, "{") {
            // A reference or a forward declaration.
            if let Some(p) = &path {
                self.mark_type(&p.parts);
                s.ty = self.b.text(name.unwrap()).into();
            }
            return open.max(kw + 1);
        }
        let end = self.b.close(open).min(hi);
        // An anonymous type goes by the name of what is declared with it.
        let mut next = end + 1;
        while self.b.any(next, &["*", "const"]) || self.b.any(next, ATTRIBUTES) {
            next = self.skip_parens(next + 1);
        }
        let follower = Some(next).filter(|&n| name.is_none() && self.ident(n));
        let kind = if is_enum {
            Kind::Enum
        } else if self.b.is(kw, "class") {
            Kind::Class
        } else {
            Kind::Struct
        };
        let outer: Box<str> = self.b.file.scopes[d.scope as usize].owner.clone();
        let owner: Box<str> = match (name, follower) {
            (Some(n), _) => self.b.text(n).into(),
            (None, Some(n)) if s.typedef => self.b.text(n).into(),
            (None, Some(n)) => format!("{outer}.{}", self.b.text(n)).into(),
            // Members of an anonymous union belong to what surrounds it.
            (None, None) => outer,
        };
        // Types in a C struct are not local to it.
        let mut home = d.scope;
        while !self.cpp && self.b.file.scopes[home as usize].kind == ScopeKind::Type {
            home = self.b.file.scopes[home as usize].parent;
        }
        let mut around = home;
        if let Some(p) = &path {
            // `struct Outer::Inner { … }`
            let at = self.span(d.start, end);
            for &n in &p.parts[..p.parts.len() - 1] {
                self.b.mark(n, Role::Type);
                let name = self.b.text(n);
                around = type_scope(&mut self.b, name, at, around);
            }
        }
        let named = name.or(follower.filter(|_| s.typedef));
        if let Some(n) = named {
            self.types.insert(self.b.text(n));
            let semicolon = self.b.is(end + 1, ";") || name.is_none();
            let last = if semicolon {
                self.semicolon(end + 1, hi)
            } else {
                end
            };
            let full = self.span(d.start, last.min(hi));
            let head = self.span(d.start, open - 1);
            let id = declare(&mut self.b, around, kind, n, full, head, "");
            let sym = self.b.sym(id);
            // An anonymous type is named behind its body.
            sym.head = head;
            sym.bases = bases;
            sym.private = self.hidden;
        }
        s.named = follower;
        s.ty = if named.is_none() && is_enum {
            "".into()
        } else {
            owner.clone()
        };
        if d.depth >= DEPTH {
            return end + 1;
        }
        if is_enum {
            self.enumerators(open, end, home, around, scoped, &owner, d);
        } else {
            let from = if d.templates.is_empty() { kw } else { d.start };
            let at = self.span(from, end);
            let inner = type_scope(
                &mut self.b,
                &owner,
                at,
                if name.is_some() { around } else { d.scope },
            );
            self.template_parameters(d.templates, inner, d.depth);
            let class = name.map_or("", |n| self.b.text(n));
            // Anything will do to tell members from globals.
            let class = if class.is_empty() { "{" } else { class };
            self.declarations(open + 1, end, inner, class, d.depth + 1);
        }
        end + 1
    }

    #[allow(clippy::too_many_arguments)]
    fn enumerators(
        &mut self,
        open: usize,
        end: usize,
        home: u32,
        around: u32,
        scoped: bool,
        owner: &str,
        d: &Context,
    ) {
        let at = self.span(open, end);
        let inner = if scoped {
            type_scope(&mut self.b, owner, at, around)
        } else {
            home
        };
        for (a, z) in split(&self.b, open + 1, end) {
            if self.ident(a) {
                let at = self.span(a, z - 1);
                let ty = if owner.contains('.') { "" } else { owner };
                let id = declare(&mut self.b, inner, Kind::EnumMember, a, at, at, ty);
                self.b.sym(id).private = self.hidden;
                self.expression(a + 1, z, inner, d.depth);
            }
        }
    }

    /// Whether the parenthesis at `open` holds parameters, not arguments.
    fn parameters_ahead(&self, open: usize, block: bool) -> bool {
        let b = &self.b;
        let close = b.close(open);
        let f = open + 1;
        if f >= close {
            return true;
        }
        if b.any(f, &["...", "void"]) || b.is(f, "[") && b.is(f + 1, "[") {
            return true;
        }
        if self.primitive(f) || b.is(f, "auto") {
            return !b.any(f + 1, &["(", "{"]) || self.function_pointer(f + 1);
        }
        if b.any(f, SPECIFIERS) || b.any(f, TAGS) || b.any(f, ATTRIBUTES) || b.is(f, "decltype") {
            return true;
        }
        let Some(p) = self.path(f, close).filter(|p| !p.open) else {
            return false;
        };
        let mut n = p.end;
        if self.ident(n) || self.primitive(n) || b.any(n, SPECIFIERS) || b.is(n, "...") {
            return true;
        }
        if n == close || b.is(n, ",") {
            return !block;
        }
        if b.any(n, &["*", "&", "&&"]) {
            while b.any(n, &["*", "&", "&&", "..."]) || b.any(n, SPECIFIERS) {
                n += 1;
            }
            let ends = |i: usize| i == close || b.any(i, &[",", "=", "["]);
            return ends(n) || self.ident(n) && ends(n + 1) && !block;
        }
        b.is(n, "=") && !block || self.function_pointer(n)
    }

    /// Everything that begins with a type. Returns the token after it.
    fn simple(&mut self, i: usize, d: &Context) -> usize {
        let hi = d.hi;
        let (mut k, mut s) = self.specifiers(i, d);
        if s.typed && self.b.is(k, ";") {
            return k + 1;
        }
        if s.auto && self.b.is(k, "[")
            || s.auto && self.b.any(k, &["&", "&&"]) && self.b.is(k + 1, "[")
        {
            return self.bindings(k + usize::from(!self.b.is(k, "[")), d);
        }
        let mut first = true;
        while k < hi {
            let Some(q) = self.declarator(k, hi, 0) else {
                break;
            };
            let Some(name) = q.name else {
                // An unnamed bit field, or something else entirely.
                k = q.end.max(k);
                break;
            };
            k = q.end;
            let token = match name {
                Name::Token(n) => n,
                Name::Tokens(_, n) => n,
            };
            // Without a type: a constructor, a conversion, or a macro.
            let special = matches!(name, Name::Tokens(..))
                || self.b.text(token) == d.class && !q.nested
                || q.owners
                    .last()
                    .is_some_and(|&o| self.b.text(o) == self.b.text(token));
            if !s.typed && !special {
                return self.untyped(i, token, k, &q, d);
            }
            let mut array = false;
            while self.b.is(k, "[") {
                array = true;
                let close = self.b.close(k).min(hi);
                self.expression(k + 1, close, d.scope, d.depth);
                k = close + 1;
            }
            let ty: Box<str> = if q.nested { "".into() } else { s.ty.clone() };
            if self.b.is(k, "(") && !(q.nested && q.pointer) {
                let close = self.b.close(k);
                if s.typedef {
                    let at = self.span(d.start, find(&self.b, close.min(hi), hi, &[";"]).min(hi));
                    let id = declare(&mut self.b, d.scope, Kind::TypeAlias, token, at, at, "");
                    self.b.sym(id).private = self.hidden;
                    self.prototype(k, d);
                    k = close + 1;
                } else if shouts(self.b.text(token))
                    && self.b.is(self.b.close(k).max(1) - 1, ")")
                    && {
                        // `extern int EXFUN(name, (int));`
                        let parts = split(&self.b, k + 1, close.min(hi));
                        parts
                            .iter()
                            .any(|p| self.b.is(p.0, "(") && self.b.close(p.0) + 1 == p.1)
                    }
                {
                    self.expression(k + 1, close.min(hi), d.scope, d.depth);
                    k = close + 1;
                } else if special || self.parameters_ahead(k, d.block) {
                    let inside = !self.b.is(q.end, "(");
                    let after = if inside || q.end == k {
                        close + 1
                    } else {
                        q.end
                    };
                    // `(*signal(int))(int)`
                    let after = if self.b.is(after, ")") {
                        self.skip_parens(after + 1)
                    } else {
                        after
                    };
                    let f = Function {
                        start: d.start,
                        name,
                        owners: q.owners,
                        open: k,
                        after,
                        ty,
                        fixed: s.fixed && d.class.is_empty(),
                        friend: s.friend,
                        class: d.class,
                        templates: d.templates,
                    };
                    return self.function(f, d);
                } else {
                    self.variable(&q, &s, &ty, (k, close + 1), d);
                    self.expression(k + 1, close.min(hi), d.scope, d.depth);
                    k = close + 1;
                }
            } else {
                let callback = q.nested && self.b.is(k, "(");
                if callback {
                    k = self.b.close(k) + 1;
                }
                // Attributes and macros behind the name.
                while k < hi && (self.b.any(k, ATTRIBUTES) || self.ident(k)) {
                    k = self.skip_parens(k + 1);
                }
                if self.b.is(k, ":") && !d.class.is_empty() {
                    let end = find(&self.b, k, hi, &[",", ";", "=", "{"]);
                    self.expression(k + 1, end, d.scope, d.depth);
                    k = end;
                }
                let mut end = k;
                if self.b.is(k, "=") {
                    end = self.initializer_end(k + 1, hi);
                } else if self.b.is(k, "{") {
                    end = (self.b.close(k) + 1).min(hi);
                }
                self.variable(&q, &s, &ty, (k, end), d);
                if callback {
                    self.prototype(q.end, d);
                }
                if end > k {
                    let value = k + usize::from(self.b.is(k, "="));
                    if self.b.is(value, "{") {
                        self.literal(value, &ty, array, 0);
                    }
                    self.expression(value, end, d.scope, d.depth);
                }
                k = end;
            }
            first = false;
            if !self.b.is(k, ",") {
                break;
            }
            s.named = None;
            k += 1;
        }
        if self.b.is(k, ";") || self.b.is(k, ":") && d.block {
            return k + 1;
        }
        if first && !s.typed {
            return i + 1;
        }
        k.max(i + 1)
    }

    /// After `=`, up to the comma or semicolon.
    fn initializer_end(&self, i: usize, hi: usize) -> usize {
        let mut k = i;
        loop {
            let e = find(&self.b, k, hi, &[",", ";", "<"]);
            if !self.b.is(e, "<") {
                return e;
            }
            // `a<b, c>(…)`, but not `x < y, z > 0`.
            let close = angle(&self.b, e).filter(|&c| self.cpp && c < hi);
            let close = close.filter(|&c| {
                self.b.any(c + 1, &["(", "{", "::", ",", ";", ">"]) && self.ident(e - 1)
            });
            k = close.unwrap_or(e) + 1;
        }
    }

    /// A name followed by neither a type nor anything that explains it.
    fn untyped(&mut self, i: usize, name: usize, k: usize, q: &Declarator, d: &Context) -> usize {
        if self.b.is(k, "(") && !q.nested {
            let close = self.b.close(k).min(d.hi);
            let after = close + 1;
            let old = !self.cpp && d.scope == 0 && !shouts(self.b.text(name));
            let body = self.b.is(after, "{") || old && self.old_style(after, d.hi).is_some();
            if body && (old || !q.owners.is_empty()) {
                // `main() { … }`
                let f = Function {
                    start: d.start,
                    name: Name::Token(name),
                    owners: q.owners.clone(),
                    open: k,
                    after,
                    ty: "".into(),
                    fixed: false,
                    friend: false,
                    class: d.class,
                    templates: d.templates,
                };
                return self.function(f, d);
            }
            // `DECLARE_THING(x)`, with or without a semicolon.
            self.expression(k + 1, close, d.scope, d.depth);
            return after + usize::from(self.b.is(after, ";"));
        }
        if self.b.is(k, "=") && d.class.is_empty() {
            return self.skip(k + 1, d.hi, d.scope, d.depth);
        }
        i + 1
    }

    /// Names in the parameter list of a function type mean nothing outside.
    fn prototype(&mut self, open: usize, d: &Context) {
        if !self.b.is(open, "(") || d.depth >= DEPTH {
            return;
        }
        let close = self.b.close(open).min(d.hi);
        let at = self.span(open, close);
        let inner = scope(&mut self.b, ScopeKind::Function, at, d.scope);
        self.parameters(open, close, inner, d.depth + 1);
    }

    fn variable(&mut self, q: &Declarator, s: &Spec, ty: &str, value: (usize, usize), d: &Context) {
        let Some(Name::Token(n)) = q.name else {
            return;
        };
        if s.named == Some(n) && s.typedef {
            return;
        }
        let outer = self.b.file.scopes[d.scope as usize].kind;
        let kind = match outer {
            _ if s.typedef => Kind::TypeAlias,
            _ if s.constant && !q.pointer && !d.block => Kind::Constant,
            _ if !d.class.is_empty() || !q.owners.is_empty() => Kind::Field,
            _ => Kind::Variable,
        };
        if s.friend {
            return;
        }
        let mut scope_id = d.scope;
        let end = self.semicolon(value.1, d.hi);
        let full = self.span(
            d.start,
            if self.b.is(end, ";") {
                end
            } else {
                value.0.max(n + 1) - 1
            },
        );
        for &o in &q.owners {
            self.b.mark(o, Role::Type);
            let name = self.b.text(o);
            scope_id = type_scope(&mut self.b, name, full, scope_id);
        }
        if s.typedef {
            // `typedef struct foo { … } foo;` says nothing new.
            let text = self.b.text(n);
            let known = |o: &crate::code::model::Symbol| {
                o.scope == scope_id && *o.name == *text && o.kind.is_type()
            };
            if text == ty && self.b.file.symbols.iter().rev().take(4000).any(known) {
                self.b.mark(n, Role::Type);
                return;
            }
        }
        // Show short values, but no tables.
        let last = if self
            .b
            .end(value.1.max(1) - 1)
            .saturating_sub(self.b.start(d.start))
            < 300
        {
            value.1
        } else {
            value.0
        };
        let head = self.span(d.start, last.max(n + 1) - 1);
        let guess;
        let ty = if s.auto && !s.typedef {
            let from = value.0 + usize::from(self.b.is(value.0, "="));
            guess = self.infer(from, value.1);
            &*guess
        } else if PRIMITIVES.contains(&ty) && self.b.is(value.0, "(") {
            ""
        } else {
            ty
        };
        let id = declare(&mut self.b, scope_id, kind, n, full, head, ty);
        if kind == Kind::Variable {
            self.values.insert(self.b.text(n));
        }
        let fixed = s.fixed && d.class.is_empty() && q.owners.is_empty() && !self.header;
        self.b.sym(id).private = fixed || self.hidden;
    }

    /// `auto [a, b] = …`
    fn bindings(&mut self, open: usize, d: &Context) -> usize {
        let close = self.b.close(open).min(d.hi);
        let end = find(&self.b, close + 1, d.hi, &[";", ":"]);
        let at = self.span(d.start, end.min(d.hi).max(1) - 1);
        for k in open + 1..close {
            if self.ident(k) && self.b.any(k - 1, &["[", ",", "..."]) {
                let id = declare(&mut self.b, d.scope, Kind::Variable, k, at, at, "");
                self.b.sym(id).from = self.b.start(k);
            }
        }
        self.expression(close + 1, end, d.scope, d.depth);
        end + 1
    }

    /// Type of the expression at `i`, as far as its first tokens tell.
    fn infer(&self, mut i: usize, hi: usize) -> Box<str> {
        let b = &self.b;
        while b.any(i, &["&", "*", "co_await"]) {
            i += 1;
        }
        if b.is(i, "new") {
            return self.type_name(i + 1, hi);
        }
        if b.any(
            i,
            &[
                "static_cast",
                "dynamic_cast",
                "reinterpret_cast",
                "const_cast",
            ],
        ) && b.is(i + 1, "<")
        {
            return self.type_name(i + 2, hi);
        }
        if b.is(i, "this") && i + 1 >= hi {
            return "this".into();
        }
        // The last call in `a.b().c(…)` counts.
        let mut last = None;
        while i < hi {
            let Some(p) = self.path(i, hi).filter(|p| !p.open) else {
                return "".into();
            };
            let name = *p.parts.last().unwrap();
            if p.end >= hi {
                // A plain copy: the type is the other variable's.
                return "".into();
            }
            if b.is(p.end, "{") {
                return b.text(name).into();
            }
            if b.is(p.end, "(") {
                last = Some((name, p.end));
                i = b.close(p.end) + 1;
            } else {
                last = None;
                i = p.end;
            }
            if i >= hi || !b.any(i, &[".", "->"]) {
                break;
            }
            i += 1;
        }
        match last {
            Some((name, open)) if b.close(open) + 1 >= hi => {
                let text = b.text(name);
                if matches!(text, "make_unique" | "make_shared") && b.is(name + 1, "<") {
                    return self.type_name(name + 2, hi);
                }
                format!("{text}()").into()
            }
            _ => "".into(),
        }
    }

    /// The body of `int f(a) int a; { … }`, declared as in the old days.
    fn old_style(&self, i: usize, hi: usize) -> Option<usize> {
        let b = &self.b;
        if self.cpp
            || !(self.ident(i) || self.primitive(i) || b.any(i, TAGS) || b.any(i, SPECIFIERS))
        {
            return None;
        }
        let end = hi.min(i + 300);
        let open = (i..end).find(|&k| b.any(k, &["{", "}", "="]))?;
        (b.is(open, "{") && b.is(open - 1, ";")).then_some(open)
    }

    fn function(&mut self, f: Function, d: &Context) -> usize {
        let hi = d.hi;
        let close = self.b.close(f.open).min(hi);
        let old = self.old_style(f.after, hi);
        let name = match f.name {
            Name::Token(n) => self.b.text(n),
            Name::Tokens(..) => "",
        };
        let owner = f.owners.last().map_or(f.class, |&o| self.b.text(o));
        let constructor = !name.is_empty() && name == owner;
        let (mut k, mut body, mut inits) = (f.after, None, None);
        let mut ty = f.ty;
        if let Some(open) = old {
            body = Some(open);
            k = open;
        }
        while body.is_none() && k < hi {
            match self.b.text(k) {
                "{" => body = Some(k),
                ";" => break,
                "=" => {
                    k = find(&self.b, k, hi, &[";", ","]);
                    break;
                }
                "const" | "volatile" | "&" | "&&" | "override" | "final" | "try" | "mutable" => {
                    k += 1;
                }
                "noexcept" | "throw" => k = self.skip_parens(k + 1),
                "[" if self.b.is(k + 1, "[") => k = self.b.close(k) + 1,
                "requires" => k = self.constraint(k + 1, hi),
                "->" => {
                    let end = find(&self.b, k + 1, hi, &["{", ";", "=", "requires"]);
                    ty = self.type_name(k + 1, end);
                    k = end.max(k + 1);
                }
                ":" if constructor => {
                    inits = Some(k);
                    k = self.initializers_end(k, hi);
                    if !self.b.is(k, "{") {
                        break;
                    }
                }
                _ if self.b.any(k, ATTRIBUTES) || self.b.any(k, &["asm", "__asm__", "__asm"]) => {
                    k = self.skip_parens(k + 1);
                }
                _ if self.ident(k) => {
                    // A macro, unless the next declaration starts here.
                    let n = self.skip_parens(k + 1);
                    let ends = self
                        .b
                        .any(n, &[";", "{", ":", "=", "const", "noexcept", "override"]);
                    if !ends && (self.b.newline_before(k) || !self.ident(n)) {
                        break;
                    }
                    k = n;
                }
                _ => break,
            }
        }
        let end = match body {
            Some(open) => self.b.close(open).min(hi),
            None if self.b.is(k, ";") => k,
            None => k.max(close + 1) - 1,
        };
        let at = self.span(f.start, end);
        let mut parent = d.scope;
        if f.friend {
            // Not a member, although it is written among them.
            while self.b.file.scopes[parent as usize].kind == ScopeKind::Type
                && *self.b.file.scopes[parent as usize].owner == *f.class
                && parent != 0
            {
                parent = self.b.file.scopes[parent as usize].parent;
            }
        }
        for &o in &f.owners {
            self.b.mark(o, Role::Type);
            let name = self.b.text(o);
            parent = type_scope(&mut self.b, name, at, parent);
        }
        let space = f.owners.last().is_some_and(|&o| {
            let text = self.b.text(o);
            let is = |s: &crate::code::model::Symbol| s.kind == Kind::Module && *s.name == *text;
            self.b.file.symbols.iter().any(is)
        });
        let kind = if constructor {
            Kind::Constructor
        } else if !owner.is_empty() && !space && !f.friend {
            Kind::Method
        } else {
            Kind::Function
        };
        let stop = [body, inits].into_iter().flatten().min().unwrap_or(end + 1);
        let last = if body.is_none() && self.b.is(end, ";") {
            end
        } else {
            stop
        };
        let head = self.span(f.start, last.max(close + 1) - 1);
        let args = (self.b.end(f.open), self.b.start(close));
        let ty: Box<str> = match &*ty {
            _ if constructor => owner.into(),
            "void" => "".into(),
            _ => ty,
        };
        if !f.friend || body.is_some() {
            let id = match f.name {
                Name::Token(n) => declare(&mut self.b, parent, kind, n, at, head, &ty),
                Name::Tokens(a, z) => {
                    let id = self.b.declare_span(parent, kind, self.span(a, z));
                    let s = self.b.sym(id);
                    (s.full, s.head, s.ty) = ((at.0, at.1.max(s.at.1)), head, ty);
                    id
                }
            };
            let s = self.b.sym(id);
            s.args = Some((args.0, args.1.max(args.0)));
            s.private = f.fixed && !self.header || self.hidden;
        }
        if d.depth >= DEPTH {
            return f.open + 1;
        }
        let inner = scope(&mut self.b, ScopeKind::Function, at, parent);
        self.template_parameters(f.templates, inner, d.depth);
        self.parameters(f.open, close, inner, d.depth + 1);
        if let Some(open) = old {
            self.old_parameters(f.after, open, inner, d);
        }
        if let (Some(i), Some(open)) = (inits, body) {
            self.initializers(i, open, owner, inner, d.depth + 1);
        }
        if let Some(open) = body {
            self.block(open + 1, end, inner, d.depth + 1);
        }
        end + 1
    }

    /// The brace of the body behind `: a(1), b{2}`.
    fn initializers_end(&self, colon: usize, hi: usize) -> usize {
        let mut k = colon + 1;
        while let Some(p) = self.path(k, hi) {
            if !self.b.any(p.end, &["(", "{"]) {
                return p.end;
            }
            k = self.b.close(p.end) + 1;
            k += usize::from(self.b.is(k, "..."));
            if !self.b.is(k, ",") {
                break;
            }
            k += 1;
        }
        k.min(hi)
    }
    fn initializers(&mut self, colon: usize, hi: usize, class: &str, scope: u32, depth: usize) {
        let mut k = colon + 1;
        while let Some(p) = self.path(k, hi) {
            if let [n] = p.parts[..] {
                self.b.member_of(n, class);
            }
            let close = self.b.close(p.end).min(hi);
            self.expression(p.end + 1, close, scope, depth);
            k = close + 1;
            k += usize::from(self.b.is(k, "..."));
            if !self.b.is(k, ",") {
                break;
            }
            k += 1;
        }
    }

    /// Types of the parameters `a` and `b` in `f(a, b) int a; char *b; {`.
    fn old_parameters(&mut self, lo: usize, hi: usize, scope: u32, d: &Context) {
        let mut i = lo;
        while i < hi {
            let c = Context {
                start: i,
                hi,
                scope,
                class: "",
                templates: &[],
                depth: d.depth + 1,
                block: true,
            };
            let (mut k, s) = self.specifiers(i, &c);
            let end = find(&self.b, k, hi, &[";"]);
            while let Some(q) = self.declarator(k, end, 0) {
                if let Some(Name::Token(n)) = q.name {
                    let text = self.b.text(n);
                    let mut all = self.b.file.symbols.iter_mut().rev();
                    if let Some(p) = all.find(|p| p.scope == scope && *p.name == *text) {
                        if !q.nested {
                            p.ty = s.ty.clone();
                        }
                    }
                }
                k = find(&self.b, q.end, end, &[","]) + 1;
                if k >= end {
                    break;
                }
            }
            i = end.max(i) + 1;
        }
    }

    fn parameters(&mut self, open: usize, close: usize, scope: u32, depth: usize) {
        for (a, z) in split(&self.b, open + 1, close) {
            let d = Context {
                start: a,
                hi: z,
                scope,
                class: "",
                templates: &[],
                depth,
                block: true,
            };
            let (k, s) = self.specifiers(a, &d);
            if !s.typed {
                // A lone type, or a name in an old-style list.
                if let Some(p) = self.path(k, z) {
                    let old = !self.cpp && self.b.any(close + 1, &["{"])
                        || self.old_style(close + 1, self.b.len()).is_some();
                    if old && p.end == z {
                        declare(
                            &mut self.b,
                            scope,
                            Kind::Parameter,
                            k,
                            (u32::MAX, 0),
                            (u32::MAX, 0),
                            "",
                        );
                    } else {
                        self.mark_type(&p.parts);
                        self.expression(p.end, z, scope, depth);
                    }
                }
                continue;
            }
            let Some(q) = self.declarator(k, z, 0) else {
                continue;
            };
            let value = find(&self.b, q.end.min(z), z, &["="]);
            if let Some(Name::Token(n)) = q.name {
                let at = self.span(a, z - 1);
                let ty = if q.nested || s.auto { "" } else { &*s.ty };
                declare(&mut self.b, scope, Kind::Parameter, n, at, at, ty);
                self.values.insert(self.b.text(n));
            }
            if q.nested {
                self.prototype(q.end, &d);
            }
            if value < z {
                self.expression(value + 1, z, scope, depth);
            }
        }
    }

    // ---- statements and expressions

    /// Whether a declaration starts at `i`, where a statement could, too.
    /// In a condition, only one with an initializer counts.
    fn declares(&self, i: usize, hi: usize, condition: bool) -> bool {
        let b = &self.b;
        if b.kind(i) != Some(Tk::Ident) && !b.any(i, &["::", "["]) {
            return false;
        }
        if b.is(i, "[") {
            return b.is(i + 1, "[");
        }
        if b.any(i, SPECIFIERS) || b.any(i, TAGS) || b.any(i, ATTRIBUTES) {
            return true;
        }
        if self.primitive(i) || b.is(i, "auto") {
            return !b.any(i + 1, &["(", "{", "::"]) || self.function_pointer(i + 1);
        }
        if b.any(i, &["decltype", "typeof", "__typeof__", "__typeof"]) {
            return b.is(i + 1, "(") && {
                let n = b.close(i + 1) + 1;
                self.ident(n) || b.any(n, &["*", "&", "&&", "const"])
            };
        }
        let Some(p) = self.path(i, hi).filter(|p| !p.open) else {
            return false;
        };
        let mut n = p.end;
        let name = b.text(i);
        let known = self.values.contains(name) && !self.types.contains(name);
        if known && p.parts.len() == 1 && (n > i + 1 || !self.ident(n))
            || b.any(i, &["emit", "Q_EMIT"])
        {
            return false;
        }
        let mut pointers = 0;
        let mut both = false;
        while n < hi
            && (b.any(n, &["*", "&", "&&"]) || b.any(n, SPECIFIERS) || b.any(n, ATTRIBUTES))
        {
            pointers += usize::from(b.any(n, &["*", "&"]));
            both |= b.is(n, "&&");
            n = if b.any(n, ATTRIBUTES) {
                self.skip_parens(n + 1)
            } else {
                n + 1
            };
        }
        if n >= hi {
            return false;
        }
        if !self.ident(n) {
            if b.is(n, "[") && b.is(n + 1, "[") {
                return false;
            }
            return self.function_pointer(n)
                && !(self.ident(n + 1))
                && b.any(b.close(b.close(n) + 1) + 1, &["=", ";", ","]);
        }
        let next = n + 1;
        // A macro on a line of its own is no type.
        if pointers == 0 && b.newline_before(n) && shouts(b.text(i)) {
            return false;
        }
        if condition {
            return b.any(next, &["=", ":"]) || self.cpp && b.is(next, "{");
        }
        if both {
            return b.any(next, &["=", ":"]);
        }
        b.any(next, &["=", ";", ",", "[", ":"])
            || b.is(next, "(")
            || self.cpp && b.is(next, "{")
            || next >= hi
            || pointers == 0
                && (self.ident(next) || b.any(next, &["*", ")"]) || b.any(next, ATTRIBUTES))
    }

    fn block(&mut self, lo: usize, hi: usize, scope: u32, depth: usize) {
        self.walk(lo, hi, scope, depth, true);
    }
    fn expression(&mut self, lo: usize, hi: usize, scope: u32, depth: usize) {
        self.walk(lo, hi, scope, depth, false);
    }

    /// Statements in `lo..hi`, or an expression unless `start` is set.
    fn walk(&mut self, lo: usize, hi: usize, scope: u32, depth: usize, mut start: bool) {
        let mut i = lo;
        while i < hi {
            let next = if start {
                self.statement(i, hi, scope, depth)
            } else {
                None
            };
            if let Some(n) = next {
                i = n.max(i + 1);
                continue;
            }
            let (n, s) = self.term(i, hi, scope, depth, start);
            i = n.max(i + 1);
            start = s;
        }
    }

    /// Handle what can only be told at the start of a statement, and return
    /// where the next one starts.
    fn statement(&mut self, i: usize, hi: usize, parent: u32, depth: usize) -> Option<usize> {
        let nested = depth < DEPTH;
        let b = &mut self.b;
        if b.kind(i) == Some(Tk::Str) {
            return None;
        }
        match b.text(i) {
            ";" | "else" | "do" | "try" => return Some(i + 1),
            "[" if b.is(i + 1, "[") => return Some(b.close(i) + 1),
            "{" => {
                if !nested {
                    return Some(i + 1);
                }
                let end = b.close(i).min(hi);
                let at = self.span(i, end);
                let inner = scope(&mut self.b, ScopeKind::Block, at, parent);
                self.block(i + 1, end, inner, depth + 1);
                return Some(end + 1);
            }
            "case" => {
                let end = find(b, i, hi, &[":", ";"]);
                self.expression(i + 1, end, parent, depth);
                return Some(end + 1);
            }
            "default" if b.is(i + 1, ":") => return Some(i + 2),
            "for" | "if" | "while" | "switch" | "catch" => {
                let open = i + 1 + usize::from(b.is(i + 1, "constexpr"));
                if !b.is(open, "(") {
                    return Some(i + 1);
                }
                let close = b.close(open).min(hi);
                let opens = b.any(i, &["for", "catch"]) || {
                    let first = find(&self.b, open + 1, close, &[";"]);
                    first < close || self.declares(open + 1, close, true)
                };
                if !opens || !nested {
                    self.expression(open + 1, close, parent, depth);
                    return Some(close + 1);
                }
                let end = statement_end(&self.b, i, hi);
                let at = self.span(i, end.max(i + 1) - 1);
                let inner = scope(&mut self.b, ScopeKind::Block, at, parent);
                if self.b.is(i, "catch") {
                    self.parameters(open, close, inner, depth + 1);
                } else {
                    self.block(open + 1, close, inner, depth + 1);
                }
                self.block(close + 1, end, inner, depth + 1);
                return Some(end);
            }
            "goto" => {
                b.mark(i + 1, Role::Ignore);
                return Some(i + 2);
            }
            "using" | "namespace" | "template" | "static_assert" | "asm" => {
                return Some(self.declaration(i, hi, parent, "", depth));
            }
            _ => {}
        }
        if b.ident(i) && b.is(i + 1, ":") {
            b.mark(i, Role::Ignore);
            return Some(i + 2);
        }
        let mut k = i;
        while self.b.is(k, "[") {
            k = self.b.close(k) + 1;
        }
        // `if (x = 1)` is told from `if (T x = 1)` by the caller.
        let condition = i > 0 && self.b.is(i - 1, "(") && !self.b.is(i.max(2) - 2, "for");
        if !self.declares(k, hi, condition) {
            return None;
        }
        let d = Context {
            start: i,
            hi,
            scope: parent,
            class: "",
            templates: &[],
            depth,
            block: true,
        };
        Some(self.simple(k, &d))
    }

    /// One step through an expression. Also returns whether a statement
    /// starts after it.
    fn term(
        &mut self,
        i: usize,
        hi: usize,
        parent: u32,
        depth: usize,
        fresh: bool,
    ) -> (usize, bool) {
        let nested = depth < DEPTH;
        let b = &mut self.b;
        if b.kind(i) == Some(Tk::Str) {
            return (i + 1, false);
        }
        match b.text(i) {
            ";" => (i + 1, true),
            "}" => (i + 1, true),
            "struct" | "union" | "class" | "enum" if b.ident(i + 1) => {
                b.mark(i + 1, Role::Type);
                (i + 2, false)
            }
            "{" => {
                let after_call = i > 1 && b.is(i - 1, ")") && {
                    let m = b.mate[i - 1] as usize;
                    m > 0 && m < i && self.ident(m - 1)
                };
                let block = after_call || i > 0 && self.b.is(i - 1, "(") || fresh;
                if block && nested {
                    // `FOREACH(x) { … }` or `({ … })`
                    let end = self.b.close(i).min(hi);
                    let at = self.span(i, end);
                    let inner = scope(&mut self.b, ScopeKind::Block, at, parent);
                    self.block(i + 1, end, inner, depth + 1);
                    return (end + 1, after_call);
                }
                if i > 1 && self.b.is(i - 1, ")") {
                    // `(struct point){ .x = 1 }`
                    let m = self.b.mate[i - 1] as usize;
                    if m < i {
                        let ty = self.type_name(m + 1, i - 1);
                        let array = self.b.is(i - 2, "]");
                        self.literal(i, &ty, array, 0);
                    }
                } else if i > 0 && self.ident(i - 1) {
                    let ty = self.b.text(i - 1);
                    self.literal(i, ty, false, 0);
                }
                (i + 1, false)
            }
            "." if i > 0 && b.any(i - 1, &["{", ","]) && b.ident(i + 1) => {
                if !b.file.roles.contains_key(&(i as u32 + 1)) {
                    b.mark(i + 1, Role::Member);
                }
                (i + 2, false)
            }
            "[" if self.cpp && nested => match self.lambda(i, hi, parent, depth) {
                Some(end) => (end, false),
                None => (i + 1, false),
            },
            "requires" if nested && b.is(i + 1, "(") => {
                // `requires (T t) { t.size(); }`
                let open = b.close(i + 1) + 1;
                if !b.is(open, "{") || open >= hi {
                    return (i + 1, false);
                }
                let end = b.close(open).min(hi);
                let at = self.span(i, end);
                let inner = scope(&mut self.b, ScopeKind::Function, at, parent);
                self.parameters(i + 1, open - 1, inner, depth + 1);
                self.block(open + 1, end, inner, depth + 1);
                (end + 1, false)
            }
            "&&" if fresh => (i + 2, false),
            _ => (i + 1, false),
        }
    }

    /// Tell whose members the designators in `{ .x = 1 }` are.
    fn literal(&mut self, open: usize, ty: &str, array: bool, level: usize) {
        if level > 16 || ty.is_empty() || PRIMITIVES.contains(&ty) {
            return;
        }
        let close = self.b.close(open);
        for (a, z) in split(&self.b, open + 1, close) {
            if self.b.is(a, "[") {
                // `[KEY] = { … }`
                let value = find(&self.b, a, z, &["="]) + 1;
                if self.b.is(value, "{") {
                    self.literal(value, ty, false, level + 1);
                }
            } else if self.b.is(a, ".") && self.b.ident(a + 1) {
                let mut k = a + 1;
                let mut owner = String::from(ty);
                loop {
                    self.b.member_of(k, &owner);
                    owner = format!("{owner}.{}", self.b.text(k));
                    if !(self.b.is(k + 1, ".") && self.b.ident(k + 2)) {
                        break;
                    }
                    k += 2;
                }
                let value = k + 1 + usize::from(self.b.is(k + 1, "="));
                if self.b.is(value, "{") && value < z {
                    self.literal(value, &owner, false, level + 1);
                }
            } else if self.b.is(a, "{") && array {
                self.literal(a, ty, false, level + 1);
            }
        }
    }

    /// `[captures](parameters) -> T { … }`, or None if `[` is an index.
    fn lambda(&mut self, i: usize, hi: usize, parent: u32, depth: usize) -> Option<usize> {
        let b = &self.b;
        if i > 0 {
            let value = self.ident(i - 1)
                || b.any(i - 1, &[")", "]", "this", "delete", "new", ">"])
                || matches!(b.kind(i - 1), Some(Tk::Str | Tk::Number))
                || self.primitive(i - 1);
            if value {
                return None;
            }
        }
        let captures = b.close(i);
        let mut k = captures + 1;
        let mut templates = Vec::new();
        if b.is(k, "<") {
            let end = angle_until(b, k, &[";", "{", "}"])?;
            templates.push((k, end));
            k = end + 1;
        }
        let args = b.is(k, "(").then_some(k);
        k = self.skip_parens(k);
        let limit = hi.min(k + 200);
        while k < limit && !b.is(k, "{") {
            match b.text(k) {
                "->" => k = find(b, k + 1, limit, &["{", ";"]),
                "mutable" | "constexpr" | "consteval" | "static" => k += 1,
                "noexcept" | "throw" => k = self.skip_parens(k + 1),
                "requires" => k = self.constraint(k + 1, limit),
                "[" if b.is(k + 1, "[") => k = b.close(k) + 1,
                _ if b.any(k, ATTRIBUTES) => k = self.skip_parens(k + 1),
                _ => return None,
            }
        }
        if !b.is(k, "{") || k >= hi {
            return None;
        }
        let end = b.close(k).min(hi);
        let at = self.span(i, end);
        let inner = scope(&mut self.b, ScopeKind::Function, at, parent);
        self.template_parameters(&templates, inner, depth);
        for (a, z) in split(&self.b, i + 1, captures.min(hi)) {
            let mut n = a;
            while self.b.any(n, &["&", "*", "..."]) {
                n += 1;
            }
            if self.ident(n) && self.b.any(n + 1, &["=", "{", "("]) && n < z {
                let ty = self.infer(n + 2, z);
                let at = self.span(a, z - 1);
                let id = declare(&mut self.b, inner, Kind::Variable, n, at, at, &ty);
                self.b.sym(id).from = at.1;
                self.expression(n + 2, z, inner, depth);
            }
        }
        if let Some(open) = args {
            let close = self.b.close(open);
            self.parameters(open, close.min(hi), inner, depth + 1);
        }
        self.block(k + 1, end, inner, depth + 1);
        Some(end + 1)
    }
}

/// Where a declaration is found.
struct Context<'s> {
    /// Its first token, including templates and attributes.
    start: usize,
    hi: usize,
    scope: u32,
    /// Name of the class whose members these are.
    class: &'s str,
    templates: &'s [(usize, usize)],
    depth: usize,
    /// Among statements, where parentheses rather hold arguments.
    block: bool,
}

#[cfg(test)]
mod tests;
