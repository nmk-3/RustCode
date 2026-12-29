use super::infer::{Ty, Types};
use crate::code::{
    lex::{ident_part, ident_start, Lexer},
    model::{Builder, File, Kind, Role, ScopeKind, Tk, Token},
};
use crate::scan::Lang;
use std::collections::HashMap;

pub const KEYWORDS: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue",
    "def", "del", "elif", "else", "except", "finally", "for", "from", "global", "if", "import",
    "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while",
    "with", "yield",
];
pub const BUILTINS: &[&str] = &[
    "ArithmeticError",
    "AssertionError",
    "AttributeError",
    "BaseException",
    "EOFError",
    "Exception",
    "FileExistsError",
    "FileNotFoundError",
    "ImportError",
    "IndexError",
    "KeyError",
    "KeyboardInterrupt",
    "LookupError",
    "NameError",
    "NotImplemented",
    "NotImplementedError",
    "OSError",
    "OverflowError",
    "PermissionError",
    "RecursionError",
    "RuntimeError",
    "StopIteration",
    "SyntaxError",
    "SystemExit",
    "TimeoutError",
    "TypeError",
    "UnicodeDecodeError",
    "UnicodeEncodeError",
    "ValueError",
    "ZeroDivisionError",
    "BaseExceptionGroup",
    "ExceptionGroup",
    "IOError",
    "IndentationError",
    "MemoryError",
    "SystemError",
    "aiter",
    "anext",
    "BlockingIOError",
    "BrokenPipeError",
    "ConnectionError",
    "ConnectionResetError",
    "DeprecationWarning",
    "Ellipsis",
    "GeneratorExit",
    "InterruptedError",
    "IsADirectoryError",
    "ModuleNotFoundError",
    "NotADirectoryError",
    "ProcessLookupError",
    "ResourceWarning",
    "RuntimeWarning",
    "StopAsyncIteration",
    "UnicodeError",
    "UserWarning",
    "Warning",
    "__debug__",
    "__doc__",
    "__import__",
    "__file__",
    "__name__",
    "abs",
    "all",
    "any",
    "ascii",
    "bin",
    "bool",
    "breakpoint",
    "bytearray",
    "bytes",
    "callable",
    "chr",
    "classmethod",
    "compile",
    "complex",
    "delattr",
    "dict",
    "dir",
    "divmod",
    "enumerate",
    "eval",
    "exec",
    "filter",
    "float",
    "format",
    "frozenset",
    "getattr",
    "globals",
    "hasattr",
    "hash",
    "help",
    "hex",
    "id",
    "input",
    "int",
    "isinstance",
    "issubclass",
    "iter",
    "len",
    "list",
    "locals",
    "map",
    "max",
    "memoryview",
    "min",
    "next",
    "object",
    "oct",
    "open",
    "ord",
    "pow",
    "print",
    "property",
    "range",
    "repr",
    "reversed",
    "round",
    "set",
    "setattr",
    "slice",
    "sorted",
    "staticmethod",
    "str",
    "sum",
    "super",
    "tuple",
    "type",
    "vars",
    "zip",
];
const OPS: &[&str] = &[
    "...", "**=", "//=", ">>=", "<<=", ":=", "->", "==", "!=", "<=", ">=", "<>", "+=", "-=", "*=",
    "/=", "%=", "&=", "|=", "^=", "@=", "**", "//", "<<", ">>",
];

/// Where the tokenizer is inside an f-string.
enum Mode {
    Text {
        quote: &'static str,
        raw: bool,
    },
    /// Between the braces, with the number of brackets open there.
    Code {
        depth: u32,
    },
    /// After the colon: `{x:>{w}}`.
    Spec,
}

fn tokens(src: &str) -> Vec<Token> {
    let mut l = Lexer::new(src);
    let mut modes: Vec<Mode> = Vec::new();
    if l.at("\u{feff}") {
        l.bump();
    }
    while l.pos < src.len() {
        match modes.last_mut() {
            None => code(&mut l, &mut modes),
            Some(Mode::Code { depth }) => {
                let depth_now = *depth;
                match l.byte(0) {
                    b'}' if depth_now == 0 => {
                        l.op(&[]);
                        modes.pop();
                    }
                    b':' if depth_now == 0 => {
                        l.op(&[]);
                        modes.push(Mode::Spec);
                    }
                    // A conversion: `!r` names nothing.
                    b'!' if depth_now == 0 && l.byte(1) != b'=' => {
                        let start = l.pos;
                        l.pos += 1;
                        while l.byte(0).is_ascii_alphanumeric() {
                            l.pos += 1;
                        }
                        l.push(Tk::Op, start);
                    }
                    c => {
                        match c {
                            b'(' | b'[' | b'{' => *depth += 1,
                            b')' | b']' | b'}' => *depth = depth.saturating_sub(1),
                            _ => {}
                        }
                        code(&mut l, &mut modes);
                    }
                }
            }
            Some(Mode::Text { .. } | Mode::Spec) => text(&mut l, &mut modes),
        }
    }
    names_in_strings(src, l.out)
}

/// One token of ordinary code.
fn code(l: &mut Lexer, modes: &mut Vec<Mode>) {
    let Some(c) = l.peek() else { return };
    match c {
        '\\' if matches!(l.byte(1), b'\n' | b'\r') => l.pos += 1,
        _ if c.is_whitespace() => l.space(),
        '#' => l.line_comment(),
        '"' | '\'' => string(l, 0, modes),
        '0'..='9' => number(l),
        '.' if l.byte(1).is_ascii_digit() => number(l),
        _ if ident_start(c) => {
            let n = l.rest().bytes().take(3).take_while(u8::is_ascii_alphabetic);
            let n = n.count();
            let prefix = l.rest()[..n].to_ascii_lowercase();
            let known = ["r", "u", "b", "f", "t", "br", "rb", "fr", "rf", "tr", "rt"];
            if matches!(l.byte(n), b'"' | b'\'') && known.contains(&&*prefix) {
                string(l, n, modes)
            } else {
                l.ident("")
            }
        }
        _ => l.op(OPS),
    }
}

fn number(l: &mut Lexer) {
    let start = l.pos;
    let digits = |l: &mut Lexer| {
        while l.byte(0).is_ascii_digit() || l.byte(0) == b'_' {
            l.pos += 1;
        }
    };
    if l.byte(0) == b'0' && l.byte(1).is_ascii_alphabetic() && !matches!(l.byte(1), b'e' | b'E') {
        while l.byte(0).is_ascii_alphanumeric() || l.byte(0) == b'_' {
            l.pos += 1;
        }
    } else {
        digits(l);
        if l.byte(0) == b'.' {
            l.pos += 1;
            digits(l);
        }
        let sign = usize::from(matches!(l.byte(1), b'+' | b'-'));
        if matches!(l.byte(0), b'e' | b'E') && l.byte(1 + sign).is_ascii_digit() {
            l.pos += 1 + sign;
            digits(l);
        }
        if matches!(l.byte(0), b'j' | b'J' | b'l' | b'L') {
            l.pos += 1;
        }
    }
    l.push(Tk::Number, start);
}

/// A string whose quote follows a prefix of `n` letters.
fn string(l: &mut Lexer, n: usize, modes: &mut Vec<Mode>) {
    let prefix = l.rest()[..n].to_ascii_lowercase();
    let q = &l.rest()[n..];
    let quote = match () {
        _ if q.starts_with("\"\"\"") => "\"\"\"",
        _ if q.starts_with("'''") => "'''",
        _ if q.starts_with('"') => "\"",
        _ => "'",
    };
    if prefix.contains(['f', 't']) {
        let start = l.pos;
        l.pos += n + quote.len();
        l.push(Tk::Str, start);
        modes.push(Mode::Text {
            quote,
            raw: prefix.contains('r'),
        });
    } else {
        // Even in a raw string, a backslash keeps a quote from closing it.
        let open = &l.rest()[..n + quote.len()];
        l.quoted(open, quote, true, quote.len() == 3);
    }
}

/// The literal part of an f-string, up to a brace or the end.
fn text(l: &mut Lexer, modes: &mut Vec<Mode>) {
    let spec = matches!(modes.last(), Some(Mode::Spec));
    let outer = modes.iter().rev().find_map(|m| match m {
        Mode::Text { quote, raw } => Some((*quote, *raw)),
        _ => None,
    });
    let (quote, raw) = outer.unwrap();
    let start = l.pos;
    while l.pos < l.src.len() {
        let c = l.byte(0);
        if l.at(quote) || quote.len() == 1 && matches!(c, b'\n' | b'\r') {
            if spec {
                // The string ends inside the braces, which are never closed.
                l.push(Tk::Str, start);
                while !matches!(modes.last(), Some(Mode::Text { .. })) {
                    modes.pop();
                }
                return;
            }
            if l.at(quote) {
                l.pos += quote.len();
            }
            l.push(Tk::Str, start);
            modes.pop();
            return;
        }
        match c {
            b'{' if !spec && l.byte(1) == b'{' => l.pos += 2,
            b'{' => {
                l.push(Tk::Str, start);
                l.op(&[]);
                modes.push(Mode::Code { depth: 0 });
                return;
            }
            b'}' if spec => {
                l.push(Tk::Str, start);
                modes.pop();
                return;
            }
            b'\\' if !raw && l.at("\\N{") => {
                l.pos += 3;
                while !matches!(l.byte(0), 0 | b'}' | b'\n' | b'"' | b'\'') {
                    l.bump();
                }
                if l.byte(0) == b'}' {
                    l.pos += 1;
                }
            }
            b'\\' if l.byte(1) != b'{' && l.byte(1) != b'}' => {
                l.pos += 1;
                l.bump();
            }
            _ => l.bump(),
        }
    }
    l.push(Tk::Str, start);
}

/// Strings that hold names are split up so that the names become tokens:
/// annotations such as `"Node | None"`, and the entries of `__all__`.
fn names_in_strings(src: &str, tokens: Vec<Token>) -> Vec<Token> {
    #[derive(Clone, Copy, PartialEq)]
    enum In {
        Other,
        /// The parameters of a `def`.
        Params,
        /// Part of an annotation.
        Type,
        /// `Annotated[…]`: only its first part is a type.
        First,
        /// `cast("T", x)`
        Cast,
        All,
    }
    let text = |t: &Token| &src[t.start as usize..t.end as usize];
    let mut out: Vec<Token> = Vec::with_capacity(tokens.len());
    let mut open: Vec<In> = Vec::new();
    // Whether an annotation has begun, for the statement and each bracket.
    let mut typed = vec![false];
    let mut line: Vec<Token> = Vec::new();
    let mut depth_def = false;
    let mut lambda = false;
    let mut last_end = 0;
    for t in tokens {
        if t.kind == Tk::Comment {
            out.push(t);
            continue;
        }
        let s = text(&t);
        if open.is_empty() && src[last_end..t.start as usize].contains(['\n', '\r']) {
            line.clear();
            lambda = false;
            typed = vec![false];
            depth_def = false;
        }
        last_end = t.end as usize;
        let here = open.last().copied();
        let inside = *typed.last().unwrap();
        let previous = line.last().map_or("", |t| text(t));
        if t.kind == Tk::Str {
            let name = match here {
                Some(In::All) => names_only(s, false) && matches!(previous, "[" | "(" | ","),
                Some(In::First | In::Cast) => names_only(s, true) && inside,
                _ => inside && names_only(s, true),
            };
            if name {
                let mut l = Lexer::new(&src[..t.end as usize - 1]);
                let quote = |start, end| Token {
                    kind: Tk::Str,
                    start,
                    end,
                };
                l.pos = t.start as usize + 1;
                while l.pos < l.src.len() {
                    match l.peek() {
                        Some(c) if ident_start(c) => l.ident(""),
                        Some(' ') => l.space(),
                        _ => l.op(&[]),
                    }
                }
                out.push(quote(t.start, t.start + 1));
                out.extend(l.out);
                out.push(quote(t.end - 1, t.end));
            } else {
                out.push(t);
            }
            continue;
        }
        // `view.cast("B")` is something else than `typing.cast("T", x)`.
        let before = |n: usize| (out.len() >= n).then(|| text(&out[out.len() - n]));
        let method = before(2) == Some(".") && !matches!(before(3), Some("typing" | "t" | "te"));
        match s {
            "(" | "[" | "{" => {
                let kind = match previous {
                    _ if line.first().map(text) == Some("__all__")
                        && (open.is_empty() || here == Some(In::All) && previous == "(") =>
                    {
                        In::All
                    }
                    _ if s == "(" && depth_def && open.is_empty() => In::Params,
                    "cast" if !method => In::Cast,
                    "Literal" => In::Other,
                    "Annotated" if inside => In::First,
                    _ if s == "[" && inside => In::Type,
                    _ => In::Other,
                };
                open.push(kind);
                typed.push(matches!(kind, In::Type | In::First | In::Cast));
            }
            ")" | "]" | "}" => {
                open.pop();
                if typed.len() > 1 {
                    typed.pop();
                }
            }
            "lambda" => lambda = true,
            ":" if lambda => lambda = false,
            ":" if here == Some(In::Params) => *typed.last_mut().unwrap() = true,
            ":" if open.is_empty() => {
                // `x: "T"` or `self.x: "T"`, but not `else:`.
                let name = |t: &Token| t.kind == Tk::Ident && !KEYWORDS.contains(&text(t));
                let plain = line.iter().enumerate().all(|(i, t)| match i % 2 {
                    0 => name(t),
                    _ => text(t) == ".",
                });
                typed[0] = plain && line.len() % 2 == 1;
                depth_def = false;
            }
            "->" if open.is_empty() => typed[0] = true,
            "=" if previous == "bound" => *typed.last_mut().unwrap() = true,
            "=" | "," if matches!(here, Some(In::Params | In::First | In::Cast | In::Other)) => {
                *typed.last_mut().unwrap() = false
            }
            "=" if open.is_empty() => typed[0] = false,
            "def" if open.is_empty() => depth_def = true,
            _ => {}
        }
        if open.len() < 2 && line.len() < 64 {
            line.push(t);
        } else if let Some(last) = line.last_mut() {
            *last = t;
        }
        out.push(t);
    }
    out
}

/// Whether a string literal consists of names, or of a type made of them.
fn names_only(s: &str, types: bool) -> bool {
    let Some(q) = s.chars().next().filter(|c| matches!(c, '"' | '\'')) else {
        return false;
    };
    let Some(inner) = s[1..].strip_suffix(q) else {
        return false;
    };
    let mut depth = 0i32;
    inner.starts_with(ident_start)
        && inner.chars().all(|c| {
            depth += i32::from(c == '[') - i32::from(c == ']');
            depth >= 0 && (ident_part(c) || types && matches!(c, '.' | '[' | ']' | ',' | ' ' | '|'))
        })
        && depth == 0
}

pub fn parse(src: &str) -> File {
    let mut p = Python {
        b: Builder::new(src, Lang::Python, tokens(src), KEYWORDS),
        names: HashMap::new(),
        types: Types::default(),
        outside: HashMap::new(),
        globals: Vec::new(),
        frames: Vec::new(),
        matches: Vec::new(),
        decorators: None,
        depth: 0,
    };
    p.file();
    p.b.finish()
}

/// Beyond this nesting of default values, lambdas get no scope of their own.
const DEPTH: usize = 50;

struct Python<'a> {
    b: Builder<'a>,
    /// Declarations by scope and name; Python has one variable per scope.
    names: HashMap<(u32, &'a str), usize>,
    types: Types,
    /// Names that a function takes from outside, and whether with `global`.
    outside: HashMap<(u32, &'a str), bool>,
    /// Module variables that are first assigned inside a function.
    globals: Vec<usize>,
    frames: Vec<Frame<'a>>,
    /// Columns of the open `match` statements.
    matches: Vec<usize>,
    /// First token of the decorators above the next definition, and their names.
    decorators: Option<(usize, Vec<&'a str>)>,
    depth: usize,
}

/// An open function or class.
struct Frame<'a> {
    /// Column of the line it starts on.
    column: usize,
    scope: u32,
    symbol: Option<usize>,
    body: Body<'a>,
}

enum Body<'a> {
    Function {
        /// The first parameter of a method, and the scope and name of its class.
        me: Option<(&'a str, u32, &'a str)>,
    },
    Class {
        name: &'a str,
        members: Kind,
    },
}

impl<'a> Python<'a> {
    fn file(&mut self) {
        let lines = self.lines();
        for (n, &(a, column)) in lines.iter().enumerate() {
            let next = lines.get(n + 1).copied();
            let z = next.map_or(self.b.len(), |l| l.0);
            while self.frames.last().is_some_and(|f| f.column >= column) {
                self.close(a);
            }
            while self.matches.last().is_some_and(|&c| c > column) {
                self.matches.pop();
            }
            let mut i = a;
            while i < z {
                i = self.statement(i, z, column, next).max(i + 1);
            }
        }
        while !self.frames.is_empty() {
            self.close(self.b.len());
        }
        for i in std::mem::take(&mut self.globals) {
            if !self.names.contains_key(&(0, self.b.text(i))) {
                self.declare(0, Kind::Variable, i, (self.b.start(i), self.b.end(i)));
            }
        }
        self.types.apply(&mut self.b.file);
    }

    fn close(&mut self, next: usize) {
        let frame = self.frames.pop().unwrap();
        let last = self.b.end(next.max(1) - 1);
        let span = &mut self.b.file.scopes[frame.scope as usize].span;
        // Blank lines below still count, for completion on a new line.
        let rest = &self.b.src[last as usize..];
        span.1 = (last + (rest.len() - rest.trim_start().len()) as u32).max(span.0);
        if let Some(id) = frame.symbol {
            let full = &mut self.b.sym(id).full;
            full.1 = full.1.max(last);
        }
    }

    /// The first token of every logical line, and its column.
    fn lines(&self) -> Vec<(usize, usize)> {
        let b = &self.b;
        let mut out = Vec::new();
        let mut i = 0;
        while i < b.len() {
            let from = i.checked_sub(1).map_or(0, |p| b.end(p) as usize);
            let gap = &b.src[from..b.start(i) as usize];
            let joined = gap
                .trim_start_matches([' ', '\t', '\x0c'])
                .starts_with('\\');
            if i == 0 || gap.contains(['\n', '\r']) && !joined {
                let start = gap.rfind(['\n', '\r']).map_or(0, |n| n + 1);
                let column = gap[start..].bytes().fold(0, |n, c| match c {
                    b'\t' => n / 8 * 8 + 8,
                    b'\x0c' => 0,
                    _ => n + 1,
                });
                out.push((i, column));
            }
            // A line does not end inside brackets.
            i = self.after(i);
        }
        out
    }

    /// The token after `i`, past the whole group if `i` opens a bracket.
    fn after(&self, i: usize) -> usize {
        match self.b.close(i) {
            c if c < self.b.len() => c + 1,
            _ => i + 1,
        }
    }
    /// The first of `options` in `lo..hi` that is not inside brackets, or `hi`.
    fn find(&self, lo: usize, hi: usize, options: &[&str]) -> usize {
        let mut i = lo;
        while i < hi && !self.b.any(i, options) {
            i = self.after(i);
        }
        i.min(hi)
    }
    /// The colon that ends a header; those of lambdas do not count.
    fn colon(&self, lo: usize, hi: usize) -> usize {
        let mut lambdas = 0;
        let mut i = lo;
        while i < hi {
            match self.b.text(i) {
                "lambda" => lambdas += 1,
                ":" if lambdas == 0 => return i,
                ":" => lambdas -= 1,
                _ => {}
            }
            i = self.after(i);
        }
        hi
    }
    /// The parts of `lo..hi` between commas.
    fn parts(&self, lo: usize, hi: usize) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        let mut i = lo;
        while i < hi {
            // A comma in the parameters of a lambda separates nothing here.
            let mut end = i;
            while end < hi && !self.b.is(end, ",") {
                end = if self.b.is(end, "lambda") {
                    self.colon(end + 1, hi)
                } else {
                    self.after(end)
                };
            }
            let end = end.min(hi);
            if end > i {
                out.push((i, end));
            }
            i = end + 1;
        }
        out
    }

    fn scope(&self) -> u32 {
        self.frames.last().map_or(0, |f| f.scope)
    }
    /// The class whose body we are directly in.
    fn class(&self) -> Option<(&'a str, u32, Kind)> {
        let f = self.frames.last()?;
        match f.body {
            Body::Class { name, members } => Some((name, f.scope, members)),
            _ => None,
        }
    }
    /// The class that `name` is an instance of, if it is the `self` of a method.
    fn instance(&self, name: &str) -> Option<(u32, &'a str)> {
        self.frames.iter().rev().find_map(|f| match f.body {
            Body::Function {
                me: Some((me, scope, class)),
                ..
            } if me == name => Some((scope, class)),
            _ => None,
        })
    }

    /// Declare a name once per scope; returns the symbol if there is one.
    fn declare(&mut self, scope: u32, kind: Kind, i: usize, full: (u32, u32)) -> usize {
        let name = self.b.text(i);
        if let Some(&id) = self.names.get(&(scope, name)) {
            return id;
        }
        let id = self.b.declare(scope, kind, i);
        let s = self.b.sym(id);
        s.full = full;
        s.head = full;
        s.from = full.1;
        self.names.insert((scope, name), id);
        id
    }
    /// `name = …` in the current scope.
    fn variable(&mut self, i: usize, full: (u32, u32), ty: Ty) {
        let scope = self.scope();
        self.variable_in(scope, i, full, ty);
    }
    fn variable_in(&mut self, scope: u32, i: usize, full: (u32, u32), ty: Ty) {
        let name = self.b.text(i);
        if let Some(&global) = self.outside.get(&(scope, name)) {
            if global {
                self.globals.push(i);
            }
            return;
        }
        let capital = name.len() > 1
            && name.contains(|c: char| c.is_ascii_uppercase())
            && !name.contains(char::is_lowercase);
        let kind = match self.class() {
            Some((_, s, members)) if s == scope => match members {
                Kind::EnumMember if !name.starts_with('_') => Kind::EnumMember,
                _ if capital => Kind::Constant,
                _ => Kind::Field,
            },
            _ if capital && scope == 0 => Kind::Constant,
            _ => Kind::Variable,
        };
        let id = self.declare(scope, kind, i, full);
        if kind == Kind::EnumMember {
            self.b.sym(id).ty = self.class().unwrap().0.into();
        }
        self.types.note(id, ty);
    }
    /// `self.name = …`
    fn field(&mut self, i: usize, class: u32, full: (u32, u32), ty: Ty) -> usize {
        let id = self.declare(class, Kind::Field, i, full);
        self.types.note(id, ty);
        id
    }

    /// Declare every name that `lo..hi` assigns to.
    fn targets(&mut self, lo: usize, hi: usize, scope: u32, full: (u32, u32), ty: Ty) {
        let mut i = lo;
        while i < hi {
            let member = i > lo && self.b.is(i - 1, ".");
            if self.b.ident(i) && !self.b.any(i + 1, &[".", "(", "["]) {
                if !member {
                    self.variable_in(scope, i, full, ty.clone());
                } else if i > lo + 1 && (i < lo + 3 || !self.b.is(i - 3, ".")) {
                    if let Some((class, _)) = self.instance(self.b.text(i - 2)) {
                        self.field(i, class, full, ty.clone());
                    }
                }
            }
            // Subscripts and calls are read, not assigned.
            let used = i > lo
                && (self.b.ident(i - 1) || self.b.any(i - 1, &[")", "]"]))
                && self.b.any(i, &["(", "["]);
            i = if used { self.after(i) } else { i + 1 };
        }
    }

    /// Handle the statement at `i` and return where the next one starts.
    fn statement(
        &mut self,
        i: usize,
        z: usize,
        column: usize,
        next: Option<(usize, usize)>,
    ) -> usize {
        let scope = self.scope();
        let decorators = self.decorators.take();
        let word = match self.b.kind(i) {
            Some(Tk::Str) => "",
            _ => self.b.text(i),
        };
        match word {
            "@" => {
                let end = self.find(i, z, &["("]);
                let mut names = decorators.unwrap_or((i, Vec::new()));
                names.1.push(self.b.text(end - 1));
                if end > i + 2 && self.b.is(end - 2, ".") {
                    // `@x.setter` continues the property x.
                    if self.b.any(end - 1, &["setter", "deleter", "getter"]) {
                        names.1.push("accessor");
                    }
                }
                self.expression(i + 1, z, scope);
                self.decorators = Some(names);
                return z;
            }
            "async" if self.b.any(i + 1, &["def", "for", "with"]) => {
                if !self.b.is(i + 1, "def") {
                    return i + 1;
                }
                return self.function(i, i + 1, z, column, decorators);
            }
            "def" => return self.function(i, i, z, column, decorators),
            "class" if self.b.ident(i + 1) => return self.class_(i, z, column, decorators),
            _ => {}
        }
        // A header that ends in a colon, or a simple statement.
        let compound = matches!(
            word,
            "if" | "elif" | "else" | "while" | "for" | "with" | "try" | "except" | "finally"
        );
        if compound {
            let colon = self.colon(i + 1, z);
            self.header(word, i, colon, scope);
            return colon + 1;
        }
        let soft = self.b.kind(i + 1).is_some_and(|k| k != Tk::Op)
            || self.b.any(i + 1, &["(", "[", "{", "-", "*"]);
        if soft && i + 1 < z && matches!(word, "match" | "case") {
            let colon = self.colon(i + 1, z);
            let pattern = word == "case" && self.matches.last().is_some_and(|&c| c < column);
            let subject = word == "match"
                && colon + 1 == z
                && next.is_some_and(|(n, c)| c > column && self.b.is(n, "case"));
            if subject || pattern && colon < z {
                self.b.mark(i, Role::Ignore);
            }
            if subject {
                self.matches.push(column);
                self.expression(i + 1, colon, scope);
                return z;
            }
            if pattern && colon < z {
                let guard = self.find(i + 1, colon, &["if"]);
                self.pattern(i + 1, guard, scope);
                self.expression(guard, colon, scope);
                return colon + 1;
            }
        }
        let end = self.find(i, z, &[";"]);
        let full = (self.b.start(i), self.b.end(end.max(i + 1) - 1));
        match word {
            "import" => self.imports(i + 1, end, scope),
            "from" => self.from(i, end, scope),
            "global" | "nonlocal" => {
                for k in i + 1..end {
                    if self.b.ident(k) && scope != 0 {
                        let name = self.b.text(k);
                        self.outside.insert((scope, name), word == "global");
                    }
                }
            }
            "return" => {
                let ty = self.infer(i + 1, end);
                if let Some(Frame {
                    symbol: Some(id),
                    body: Body::Function { .. },
                    ..
                }) = self.frames.last()
                {
                    self.types.note(*id, ty);
                }
                self.expression(i + 1, end, scope);
            }
            "type" if self.b.ident(i + 1) && self.b.any(i + 2, &["=", "["]) => {
                let id = self.declare(scope, Kind::TypeAlias, i + 1, full);
                let eq = self.find(i + 2, end, &["="]);
                self.b.mark(i, Role::Ignore);
                self.b.sym(id).ty = self.annotation(eq + 1, end);
                if self.b.is(i + 2, "[") {
                    let inner = self.b.scope(ScopeKind::Block, full, scope);
                    self.type_params(i + 2, inner);
                }
            }
            _ if self.b.keyword(i) => self.expression(i, end, scope),
            _ => self.assignment(i, end, full),
        }
        end + 1
    }

    fn header(&mut self, word: &str, i: usize, colon: usize, scope: u32) {
        let full = (
            self.b.start(i),
            self.b.end(colon.max(1) - 1).max(self.b.end(i)),
        );
        match word {
            "for" => {
                let end = self.find(i + 1, colon, &["in"]);
                self.targets(i + 1, end, scope, full, Ty::Unknown);
            }
            "with" | "except" => {
                for k in i + 1..colon {
                    if !self.b.is(k, "as") {
                        continue;
                    }
                    let end = self.find(k + 1, colon, &[",", ")"]);
                    let mut ty = Ty::Unknown;
                    if word == "except" {
                        let name = self.annotation(i + 1, k);
                        if !name.is_empty() {
                            ty = Ty::Name(name);
                        }
                    }
                    self.targets(k + 1, end, scope, full, ty);
                }
                // `except Error, e:` of Python 2.
                if word == "except" && self.b.is(colon.max(2) - 2, ",") && colon > i + 3 {
                    self.targets(colon - 1, colon, scope, full, Ty::Unknown);
                }
            }
            _ => {}
        }
        self.expression(i + 1, colon, scope);
    }

    /// The names a `case` pattern binds.
    fn pattern(&mut self, lo: usize, hi: usize, scope: u32) {
        let full = (self.b.start(lo), self.b.end(hi.max(lo + 1) - 1));
        for i in lo..hi {
            if !self.b.ident(i) || self.b.is(i, "_") {
                continue;
            }
            if self.b.is(i + 1, "=") {
                self.b.mark(i, Role::Member);
            } else if !(self.b.any(i + 1, &[".", "("]) || i > lo && self.b.is(i - 1, ".")) {
                self.variable_in(scope, i, full, Ty::Unknown);
            }
        }
    }

    /// `import a.b.c, d as e`
    fn imports(&mut self, lo: usize, hi: usize, scope: u32) {
        for (a, z) in self.parts(lo, hi) {
            let end = self.find(a, z, &["as"]);
            let module = self.module(a, end, "");
            if !self.b.ident(a) {
                continue;
            }
            if self.b.ident(end + 1) && end < z {
                self.b.mark(a, Role::Ignore);
                self.import(scope, end + 1, &module, "", (a, z));
            } else {
                let name = self.b.text(a);
                if !self.names.contains_key(&(scope, name)) {
                    self.import(scope, a, name, "", (a, z));
                }
            }
        }
    }
    fn import(
        &mut self,
        scope: u32,
        i: usize,
        module: &str,
        name: &str,
        at: (usize, usize),
    ) -> usize {
        let id = self.b.import(scope, i, module, name);
        let full = (self.b.start(at.0), self.b.end(at.1 - 1));
        let s = self.b.sym(id);
        s.full = full;
        s.head = full;
        let key = (scope, self.b.text(i));
        self.names.entry(key).or_insert(id);
        id
    }
    /// The dotted path `lo..hi`, each part of which leads to a file.
    fn module(&mut self, lo: usize, hi: usize, prefix: &str) -> String {
        let mut path = prefix.to_owned();
        let relative = !prefix.is_empty();
        for i in lo..hi {
            if self.b.kind(i) != Some(Tk::Ident) {
                continue;
            }
            if i > lo {
                path.push(if relative { '/' } else { '.' });
                self.b.mark(i, Role::Ignore);
            }
            path.push_str(self.b.text(i));
            let at = (self.b.start(i), self.b.end(i));
            self.b.file.links.push((at, path.as_str().into()));
        }
        path
    }
    /// `from ..a.b import (c, d as e)`
    fn from(&mut self, i: usize, hi: usize, scope: u32) {
        let end = self.find(i + 1, hi, &["import"]);
        let mut a = i + 1;
        let mut dots = 0;
        while a < end && self.b.any(a, &[".", "..."]) {
            dots += self.b.text(a).len();
            a += 1;
        }
        let mut prefix = match dots {
            0 => String::new(),
            1 => "./".into(),
            n => "../".repeat(n - 1),
        };
        if a < end {
            self.b.mark(a, Role::Ignore);
        } else {
            prefix.pop();
        }
        let module = match a < end {
            true => self.module(a, end, &prefix),
            false => prefix,
        };
        if module.is_empty() || end == hi {
            return;
        }
        if self.b.is(end + 1, "*") {
            self.b.file.globs.push(module.into());
            return;
        }
        let (mut lo, mut hi) = (end + 1, hi);
        if self.b.is(lo, "(") {
            hi = self.b.close(lo).min(hi);
            lo += 1;
        }
        for (a, z) in self.parts(lo, hi) {
            if self.b.kind(a) != Some(Tk::Ident) {
                continue;
            }
            let name = self.b.text(a);
            if self.b.is(a + 1, "as") && self.b.ident(a + 2) && a + 2 < z {
                let id = self.import(scope, a + 2, &module, name, (i, z));
                self.b.alias_of(a, id);
            } else {
                self.import(scope, a, &module, name, (i, z));
            }
        }
    }

    /// `[T, *Ts, **P, U: Bound]`
    fn type_params(&mut self, open: usize, scope: u32) {
        let close = self.b.close(open).min(self.b.len());
        for (mut a, z) in self.parts(open + 1, close) {
            while self.b.any(a, &["*", "**"]) {
                a += 1;
            }
            if self.b.ident(a) {
                let full = (self.b.start(a), self.b.end(z - 1));
                self.declare(scope, Kind::TypeParam, a, full);
            }
        }
    }

    fn class_(
        &mut self,
        i: usize,
        z: usize,
        column: usize,
        decorators: Option<(usize, Vec<&'a str>)>,
    ) -> usize {
        let outer = self.scope();
        let name = self.b.text(i + 1);
        let colon = self.colon(i + 1, z);
        let generics = self.b.is(i + 2, "[").then_some(i + 2);
        let open = generics.map_or(i + 2, |g| self.after(g));
        let mut bases: Vec<Box<str>> = Vec::new();
        if self.b.is(open, "(") {
            for (a, end) in self.parts(open + 1, self.b.close(open).min(colon)) {
                if self.b.is(a + 1, "=") {
                    self.b.mark(a, Role::Ignore);
                } else {
                    let base = self.path(a, end);
                    if !base.is_empty() {
                        bases.push(base.into());
                    }
                }
            }
        }
        let is_enum = bases
            .iter()
            .any(|b| matches!(&**b, "Enum" | "IntEnum" | "StrEnum" | "Flag" | "IntFlag"));
        let start = decorators.map_or(i, |d| d.0);
        let head = (self.b.start(i), self.b.end(colon.max(1) - 1));
        // Members would be found under both classes of the same name.
        let id = self
            .b
            .declare(outer, if is_enum { Kind::Enum } else { Kind::Class }, i + 1);
        self.names.entry((outer, name)).or_insert(id);
        let full = (self.b.start(start), head.1);
        let s = self.b.sym(id);
        s.full = full;
        s.head = head;
        s.bases = bases;
        let from = self.b.start(generics.unwrap_or(colon)).min(head.1);
        let scope = self.b.type_scope(name, (from, head.1), outer);
        if let Some(g) = generics {
            self.type_params(g, scope);
        }
        self.expression(open, colon, outer);
        self.frames.push(Frame {
            column,
            scope,
            symbol: Some(id),
            body: Body::Class {
                name,
                members: if is_enum {
                    Kind::EnumMember
                } else {
                    Kind::Field
                },
            },
        });
        colon + 1
    }
    /// The last name of `a.b.C` or `a.b.C[…]`, if that is all there is.
    fn path(&self, lo: usize, hi: usize) -> &'a str {
        let mut i = lo;
        if !self.b.ident(i) {
            return "";
        }
        while self.b.is(i + 1, ".") && self.b.ident(i + 2) && i + 2 < hi {
            i += 2;
        }
        let end = if self.b.is(i + 1, "[") {
            self.after(i + 1)
        } else {
            i + 1
        };
        if end >= hi {
            self.b.text(i)
        } else {
            ""
        }
    }

    fn function(
        &mut self,
        i: usize,
        def: usize,
        z: usize,
        column: usize,
        decorators: Option<(usize, Vec<&'a str>)>,
    ) -> usize {
        let outer = self.scope();
        let name = def + 1;
        let generics = self.b.is(def + 2, "[").then_some(def + 2);
        let open = generics.map_or(def + 2, |g| self.after(g));
        if self.b.kind(name) != Some(Tk::Ident) || !self.b.is(open, "(") || open >= z {
            return self.find(i, z, &[";"]) + 1;
        }
        let close = self.b.close(open).min(z);
        let colon = self.colon(close, z);
        let class = self.class();
        let (start, names) = decorators.unwrap_or((i, Vec::new()));
        let is = |n: &str| names.contains(&n);
        // Other decorators may change what is returned.
        let plain = names.iter().all(|n| {
            n.ends_with("property")
                || matches!(
                    *n,
                    "classmethod" | "staticmethod" | "abstractmethod" | "override"
                )
        });
        let head = (self.b.start(i), self.b.end(colon.max(1) - 1));
        let property = class.is_some() && names.iter().any(|n| n.ends_with("property"));
        // `@x.setter` belongs to the property, whose name it repeats.
        let accessor = is("accessor") && self.names.contains_key(&(outer, self.b.text(name)));
        let repeated =
            outer != 0 && class.is_none() && self.names.contains_key(&(outer, self.b.text(name)));
        let mut symbol = None;
        if !accessor && !repeated {
            let kind = match self.b.text(name) {
                _ if class.is_none() => Kind::Function,
                "__init__" => Kind::Constructor,
                _ if property => Kind::Field,
                _ => Kind::Method,
            };
            let id = self.b.declare(outer, kind, name);
            self.names.entry((outer, self.b.text(name))).or_insert(id);
            let args = (self.b.end(open), self.b.start(close).max(self.b.end(open)));
            let ty = match self.b.is(close + 1, "->") {
                true => self.annotation(close + 2, colon),
                false => "".into(),
            };
            let full = (self.b.start(start), head.1);
            let s = self.b.sym(id);
            s.full = full;
            s.head = head;
            s.from = head.1;
            s.args = (!property).then_some(args);
            s.ty = ty;
            symbol = Some(id);
        }
        let from = self.b.start(generics.unwrap_or(open));
        let scope = self.b.scope(ScopeKind::Function, (from, head.1), outer);
        if let Some(g) = generics {
            self.type_params(g, scope);
            if let Some(id) = symbol {
                self.concrete(id, scope);
            }
        }
        let around = if generics.is_some() { scope } else { outer };
        self.params(open + 1, close, scope, around);
        if colon > close + 1 {
            // The return type cannot refer to a parameter.
            let span = (self.b.start(close + 1), head.1);
            self.b.scope(ScopeKind::Block, span, around);
        }
        let mut me = None;
        if let Some((class, class_scope, _)) = class {
            let first = open + 1;
            let known = self.names.get(&(scope, self.b.text(first))).copied();
            if let Some(id) = known.filter(|_| !is("staticmethod")) {
                me = Some((self.b.text(first), class_scope, class));
                if self.b.sym(id).ty.is_empty() {
                    self.b.sym(id).ty = class.into();
                }
            }
        }
        if let Some(id) = symbol.filter(|_| !plain) {
            self.types.note(id, Ty::Unknown);
        }
        self.frames.push(Frame {
            column,
            scope,
            symbol,
            body: Body::Function { me },
        });
        colon + 1
    }

    /// Parameters of a function or lambda. Defaults and annotations are
    /// evaluated outside, in the scope `around`.
    fn params(&mut self, lo: usize, hi: usize, scope: u32, around: u32) {
        for (mut a, z) in self.parts(lo, hi) {
            while self.b.any(a, &["*", "**"]) {
                a += 1;
            }
            if self.b.is(a, "(") {
                // Python 2 took tuples apart here.
                let full = (self.b.start(a), self.b.end(z - 1));
                for k in a..self.after(a).min(z) {
                    if self.b.ident(k) {
                        self.declare(scope, Kind::Parameter, k, full);
                    }
                }
            }
            if a >= z || !self.b.ident(a) {
                continue;
            }
            let full = (self.b.start(a), self.b.end(z - 1));
            let eq = self.find(a, z, &["="]);
            let id = self.declare(scope, Kind::Parameter, a, full);
            if self.b.is(a + 1, ":") {
                self.b.sym(id).ty = self.annotation(a + 2, eq);
                self.concrete(id, around);
            }
            self.types.note(id, Ty::Unknown);
            if a + 1 < z {
                let span = (self.b.start(a + 1), full.1);
                let outside = self.b.scope(ScopeKind::Block, span, around);
                self.expression(a + 1, z, outside);
            }
        }
    }

    /// Forget a type that is only a type parameter.
    fn concrete(&mut self, id: usize, scope: u32) {
        let s = &self.b.file.symbols[id];
        let generic = |&i: &usize| self.b.file.symbols[i].kind == Kind::TypeParam;
        if self.names.get(&(scope, &*s.ty)).is_some_and(generic) {
            self.b.sym(id).ty = "".into();
        }
    }

    /// `a = b = v`, `x: T = v`, `x += v`, or a mere expression.
    fn assignment(&mut self, lo: usize, hi: usize, full: (u32, u32)) {
        let scope = self.scope();
        let colon = self.colon(lo, hi);
        let mut eq = self.find(lo, hi, &["="]);
        if colon < eq {
            let ty = self.annotation(colon + 1, eq);
            let last = colon.max(1) - 1;
            let mut id = None;
            if last == lo && self.b.ident(lo) {
                self.variable(lo, full, Ty::Nothing);
                id = self.names.get(&(scope, self.b.text(lo))).copied();
            } else if last == lo + 2 && self.b.is(lo + 1, ".") && self.b.ident(last) {
                if let Some((class, _)) = self.instance(self.b.text(lo)) {
                    id = Some(self.field(last, class, full, Ty::Nothing));
                }
            }
            if let Some(id) = id {
                let s = self.b.sym(id);
                if &*ty == "TypeAlias" {
                    s.kind = Kind::TypeAlias;
                    let target = self.annotation(eq + 1, hi);
                    self.b.sym(id).ty = target;
                } else if s.ty.is_empty() || s.kind == Kind::EnumMember {
                    if s.kind == Kind::EnumMember {
                        s.kind = Kind::Field;
                    }
                    s.ty = ty;
                }
            }
            self.expression(colon + 1, hi, scope);
            return;
        }
        let mut from = lo;
        let mut found = Vec::new();
        while eq < hi {
            found.push((from, eq));
            from = eq + 1;
            eq = self.find(from, hi, &["="]);
        }
        let value = self.infer(from, hi);
        for (a, z) in found {
            let simple = z == a + 1 || z == a + 3 && self.b.is(a + 1, ".");
            let ty = if simple { value.clone() } else { Ty::Unknown };
            self.targets(a, z, scope, full, ty);
        }
        self.expression(lo, hi, scope);
    }

    /// The type that an annotation names, if it is a single one.
    fn annotation(&self, lo: usize, hi: usize) -> Box<str> {
        let b = &self.b;
        let (mut lo, mut hi) = (lo, hi);
        while hi > lo && b.kind(lo) == Some(Tk::Str) && b.end(lo) - b.start(lo) == 1 {
            lo += 1;
            if hi > lo && b.kind(hi - 1) == Some(Tk::Str) {
                hi -= 1;
            }
        }
        // `None | T`, `T | None`
        if b.is(lo, "None") && b.is(lo + 1, "|") {
            lo += 2;
        } else if hi > lo + 2 && b.is(hi - 1, "None") && b.is(hi - 2, "|") {
            hi -= 2;
        }
        if lo >= hi {
            return "".into();
        }
        if b.is(lo, "None") && hi == lo + 1 {
            return "None".into();
        }
        let name = self.path(lo, hi);
        let open = (lo..hi).find(|&i| b.is(i, "["));
        match (name, open) {
            (
                "Optional" | "Final" | "ClassVar" | "Annotated" | "Required" | "NotRequired"
                | "ReadOnly",
                Some(open),
            ) if self.depth < DEPTH => {
                let end = self.find(open + 1, b.close(open).min(hi), &[","]);
                self.annotation(open + 1, end)
            }
            ("Union" | "Any" | "Final" | "ClassVar", _) => "".into(),
            ("Self", _) => "Self".into(),
            _ => name.into(),
        }
    }

    /// The variable called `name` as seen from here.
    fn visible(&self, name: &str) -> Option<usize> {
        let mut scopes = self.frames.iter().rev().map(|f| f.scope).chain([0]);
        let id = scopes.find_map(|s| self.names.get(&(s, name)))?;
        self.b.file.symbols[*id].kind.is_value().then_some(*id)
    }

    /// The type of the expression `lo..hi`, as far as its form tells.
    fn infer(&mut self, lo: usize, hi: usize) -> Ty {
        let b = &self.b;
        let mut lo = lo;
        if b.is(lo, "await") {
            lo += 1;
        }
        if lo >= hi {
            return Ty::Nothing;
        }
        let single = lo + 1 == hi;
        match b.kind(lo) {
            Some(Tk::Str) if (lo..hi).all(|i| b.kind(i) == Some(Tk::Str)) => {
                let text = b.text(lo).as_bytes();
                let bytes = text.iter().take(2).any(|c| matches!(c, b'b' | b'B'));
                return Ty::name(if bytes { "bytes" } else { "str" });
            }
            Some(Tk::Number) if single => {
                let hex = b.text(lo).starts_with("0x");
                let float = !hex && b.text(lo).contains(['.', 'e', 'E']);
                return Ty::name(if float { "float" } else { "int" });
            }
            _ => {}
        }
        match b.text(lo) {
            "None" if single => return Ty::Nothing,
            "True" | "False" if single => return Ty::name("bool"),
            "[" if b.close(lo) + 1 == hi => return Ty::name("list"),
            "{" if b.close(lo) + 1 == hi => {
                let dict =
                    self.colon(lo + 1, hi - 1) < hi - 1 || lo + 2 == hi || b.is(lo + 1, "**");
                return Ty::name(if dict { "dict" } else { "set" });
            }
            _ => {}
        }
        if !b.ident(lo) {
            return Ty::Unknown;
        }
        let name = b.text(lo);
        if single {
            if let Some((_, class)) = self.instance(name) {
                return Ty::name(class);
            }
            return self.visible(name).map_or(Ty::Unknown, Ty::Same);
        }
        let mut last = lo;
        while b.is(last + 1, ".") && b.ident(last + 2) {
            last += 2;
        }
        // `self.a.b`, `x.f()`, `X.make()`
        let member = |called: bool| {
            let mut ty = match self.instance(name) {
                Some((_, class)) => Ty::name(class),
                None if name.starts_with(char::is_uppercase) => Ty::name(name),
                None => match self.visible(name) {
                    Some(id) => Ty::Same(id),
                    None => return Ty::Unknown,
                },
            };
            if last > lo + 4 || last == lo {
                return Ty::Unknown;
            }
            if last == lo + 4 {
                let Ty::Name(of) = ty else {
                    return Ty::Unknown;
                };
                ty = Ty::name(format!("{of}::{}", b.text(lo + 2)));
            }
            Ty::Member(ty.into(), b.text(last).into(), called)
        };
        if last + 1 == hi {
            return member(false);
        }
        if !b.is(last + 1, "(") || b.close(last + 1) + 1 != hi {
            return Ty::Unknown;
        }
        let callee = b.text(last);
        const TYPES: [&str; 10] = [
            "str",
            "int",
            "float",
            "bool",
            "bytes",
            "list",
            "dict",
            "set",
            "tuple",
            "frozenset",
        ];
        let class = callee
            .trim_start_matches('_')
            .starts_with(char::is_uppercase);
        if class || last == lo && TYPES.contains(&callee) {
            // `self.Factory()` may be anything.
            return if last > lo && self.instance(name).is_some() {
                Ty::Unknown
            } else {
                Ty::name(callee)
            };
        }
        if last == lo && name == "cls" {
            if let Some((_, class)) = self.instance(name) {
                return Ty::name(class);
            }
        }
        if last == lo {
            return Ty::Call(callee.into());
        }
        member(true)
    }

    /// Lambdas, comprehensions, `:=` and named arguments in `lo..hi`.
    fn expression(&mut self, lo: usize, hi: usize, scope: u32) {
        if self.depth > DEPTH {
            return;
        }
        self.depth += 1;
        let mut scope = scope;
        // Open lambdas and comprehensions: where each ends, the scope around
        // it, and the bracket depth of a lambda.
        let mut open: Vec<(usize, u32, Option<usize>)> = Vec::new();
        // Whether each open bracket is that of a call.
        let mut brackets: Vec<bool> = Vec::new();
        let mut i = lo;
        while i < hi {
            while let Some(&(_, outer, _)) = open.last().filter(|o| o.0 <= i) {
                scope = outer;
                open.pop();
            }
            if self.b.kind(i) == Some(Tk::Str) {
                i += 1;
                continue;
            }
            match self.b.text(i) {
                "lambda" => {
                    let colon = self.colon(i + 1, hi);
                    let end = match open.last() {
                        // Directly inside another lambda: both end together.
                        Some(&(end, _, Some(depth))) if depth == brackets.len() => end,
                        _ => self.lambda_end(colon + 1, hi),
                    };
                    let span = (self.b.start(i), self.b.end(end.max(i + 1) - 1));
                    let inner = self.b.scope(ScopeKind::Function, span, scope);
                    self.params(i + 1, colon, inner, scope);
                    open.push((end, scope, Some(brackets.len())));
                    scope = inner;
                    i = colon;
                }
                "(" | "[" | "{" => {
                    let called = i > 0
                        && (self.b.ident(i - 1) || self.b.any(i - 1, &[")", "]"]))
                        && !self.b.newline_before(i);
                    brackets.push(called && self.b.is(i, "("));
                    let close = self.b.close(i).min(hi);
                    if close < hi {
                        if let Some(inner) = self.comprehension(i, close, scope) {
                            open.push((close, scope, None));
                            scope = inner;
                        }
                    }
                }
                ")" | "]" | "}" => {
                    brackets.pop();
                }
                ":=" if i > lo && self.b.ident(i - 1) => {
                    let full = (self.b.start(i - 1), self.b.end(i));
                    self.variable(i - 1, full, Ty::Unknown);
                }
                "=" if brackets.last() == Some(&true)
                    && i > lo + 1
                    && self.b.kind(i - 1) == Some(Tk::Ident)
                    && self.b.any(i - 2, &["(", ","])
                    && !self.b.file.roles.contains_key(&(i as u32 - 1)) =>
                {
                    self.b.mark(i - 1, Role::Member);
                }
                "yield" => {
                    if let Some(Frame {
                        symbol: Some(id),
                        body: Body::Function { .. },
                        ..
                    }) = self.frames.last()
                    {
                        self.types.note(*id, Ty::Unknown);
                    }
                }
                _ => {}
            }
            i += 1;
        }
        self.depth -= 1;
    }
    fn lambda_end(&self, lo: usize, hi: usize) -> usize {
        let mut lambdas = 0;
        let mut i = lo;
        while i < hi {
            match self.b.text(i) {
                "lambda" => lambdas += 1,
                ":" if lambdas > 0 => lambdas -= 1,
                "," if lambdas > 0 => {}
                "," | ")" | "]" | "}" | ":" | "for" | "async" | ";" | "=" => return i,
                _ => {}
            }
            i = self.after(i);
        }
        hi
    }
    /// The scope of a comprehension in the brackets `open..close`, if it is one.
    fn comprehension(&mut self, open: usize, close: usize, scope: u32) -> Option<u32> {
        let mut at = self.find(open + 1, close, &["for"]);
        if at >= close || at == open + 1 {
            return None;
        }
        let span = (self.b.end(open), self.b.start(close).max(self.b.end(open)));
        let inner = self.b.scope(ScopeKind::Block, span, scope);
        let mut first = true;
        while at < close {
            let end = self.find(at + 1, close, &["in"]);
            let full = (self.b.start(at), self.b.end(end.min(close) - 1));
            let mut k = at + 1;
            while k < end {
                if self.b.ident(k) && !self.b.is(k - 1, ".") && !self.b.any(k + 1, &[".", "["]) {
                    self.declare(inner, Kind::Variable, k, full);
                }
                k += 1;
            }
            at = self.find(end + 1, close, &["for"]);
            if first && end + 1 < at.min(close) {
                // The first iterable is evaluated outside.
                let stop = self.find(end + 1, at, &["if", "async"]);
                let span = (self.b.start(end + 1), self.b.end(stop - 1));
                self.b.scope(ScopeKind::Block, span, scope);
            }
            first = false;
        }
        Some(inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code::testing::{goto, no_errors, outline, refs, robust, Project};

    const SAMPLE: &str = r##"#!/usr/bin/env python3
"""Module docstring."""
from __future__ import annotations

import os.path, sys as system
from collections import (
    OrderedDict,
    defaultdict as dd,  # comment
)
from . import sibling
from .shapes.base import *
import enum

__all__ = ["Shape", "area_of"]
LIMIT = 10
_cache: dict[str, "Shape"] = {}
pairs = [(a, b) for a in range(3) if a for b in range(a)]


@dataclass(frozen=True)
class Shape:
    """A shape."""

    name: str
    tags: list[str] = field(default_factory=lambda: ["x", "y"])

    class Meta:
        ordering = "name"

    @property
    def label(self) -> str:
        return f"{self.name!r:>{WIDTH}} {self.tags[0]:{'<'}10} {{literal}} {f'{LIMIT + 1}'}"

    @label.setter
    def label(self, value): self.name = value


class Color(enum.IntEnum):
    RED = 1
    GREEN = 2

    @classmethod
    def parse(cls, text: "str | None" = None, /, *args, strict=False, **kw) -> "Color":
        try:
            first, *rest = text.split(",")
        except (ValueError, TypeError) as error:
            raise RuntimeError(f"bad: {text}") from error
        except OSError as e: pass
        return cls[first]


class Rect(Shape, metaclass=abc.ABCMeta):
    unit = "cm"

    def __init__(self, w: float, h: float = 1.0):
        super().__init__(name="rect")
        self.w, self.h = w, h
        self.color: Color = Color.RED
        self.parent = None

    def scale(self, k):
        def inner(z):
            nonlocal k
            k = z
            return self.w * k
        with open("a") as f, lock:
            for i, line in enumerate(f):
                if (n := len(line)) > 10:
                    print(n, file=f)
        self.parent = Rect(1, 2)
        return self

    async def load(self, url): \
        return await get(url,
    timeout=3)

def area_of(shape):
    global counter
    counter = 1
    match shape:
        case Rect(w=width, h=1 | 2 as height) if width > 1:
            return width * height
        case [first, *others] | {"k": first, **others}:
            pass
        case Color.RED | None:
            pass
        case _:
            x = 1; y = 2
    match = re.match(r"\d\"", '\'')
    return match

def generic[T: int, *Ts](x: T) -> T: return x
type Pair[A] = tuple[A, A]
if __name__ == "__main__":
	r = Rect(1, h=2)
	r.scale(3)
"##;

    #[test]
    fn declarations() {
        no_errors(Lang::Python, SAMPLE);
        robust(Lang::Python, SAMPLE);
        assert_eq!(
            outline(Lang::Python, SAMPLE),
            [
                "Import annotations",
                "Import os",
                "Import system",
                "Import OrderedDict",
                "Import dd",
                "Import sibling",
                "Import enum",
                "Variable __all__: list",
                "Constant LIMIT: int",
                "Variable _cache: dict",
                "Variable pairs: list",
                "Variable a",
                "Variable b",
                "Class Shape",
                "Field Shape.name: str",
                "Field Shape.tags: list",
                "Class Shape.Meta",
                "Field Meta.ordering: str",
                "Field Shape.label: str",
                "Parameter self: Shape",
                "Parameter self: Shape",
                "Parameter value",
                "Enum Color",
                "EnumMember Color.RED: Color",
                "EnumMember Color.GREEN: Color",
                "Method Color.parse: Color",
                "Parameter cls: Color",
                "Parameter text: str",
                "Parameter args",
                "Parameter strict",
                "Parameter kw",
                "Variable first",
                "Variable rest",
                "Variable error",
                "Variable e: OSError",
                "Class Rect",
                "Field Rect.unit: str",
                "Constructor Rect.__init__",
                "Parameter self: Rect",
                "Parameter w: float",
                "Parameter h: float",
                "Field Rect.w",
                "Field Rect.h",
                "Field Rect.color: Color",
                "Field Rect.parent: Rect",
                "Method Rect.scale: Rect",
                "Parameter self: Rect",
                "Parameter k",
                "Function inner",
                "Parameter z",
                "Variable f",
                "Variable i",
                "Variable line",
                "Variable n",
                "Method Rect.load",
                "Parameter self: Rect",
                "Parameter url",
                "Function area_of",
                "Parameter shape",
                "Variable counter",
                "Variable width",
                "Variable height",
                "Variable first",
                "Variable others",
                "Variable x: int",
                "Variable y: int",
                "Variable match",
                "Function generic",
                "TypeParam T",
                "TypeParam Ts",
                "Parameter x",
                "TypeAlias Pair: tuple",
                "TypeParam A",
                "Variable r: Rect",
            ]
        );
    }

    fn py(marked: &str) {
        goto(&[("a.py", marked)]);
    }

    #[test]
    fn scopes() {
        py("def f(¤x):\n    return §x\nx = 1");
        py("¤x = 1\ndef f():\n    return §x");
        py("x = 1\ndef f():\n    print(§x)\n    ¤x = 2");
        // Defaults and annotations are evaluated outside.
        py("¤x = 1\ndef f(x=§x):\n    return x");
        py("x = 1\ndef f(¤x=x):\n    return §x");
        py("class ¤date: pass\ndef f(date: §date): pass");
        py("¤i = 1\nf = lambda i=§i: i");
        py("i = 1\nf = lambda ¤i=i: §i");
        py("def f(a, g=lambda ¤x: §x + 1, x=2): pass");
        py("¤xs = []\nys = [xs for xs in §xs if xs]");
        py("xs = []\nys = [§x + 1 for ¤x in xs if x]\nx = 2");
        py("ys = {k: [v for v in §k] for ¤k, v in xs.items()}");
        py("class A:\n    ¤SIZE = 3\n    def f(self, n=§SIZE): pass");
        py("¤SIZE = 1\nclass A:\n    SIZE = 3\n    def f(self): return §SIZE");
        py("¤n = 0\ndef f():\n    global n\n    §n += 1");
        py("n = 0\ndef f():\n    ¤n = 1\n    def g():\n        nonlocal n\n        §n = 2");
        py("def f():\n    global ready\n    ¤ready = 1\nprint(§ready)");
        py("def f():\n    if (¤m := g()): pass\n    return [§m for _ in x]");
        py("with open(a) as ¤f, b:\n    §f.read()");
        py("def f():\n    match p:\n        case Q(x=¤x): return §x");
        py("class ¤T: pass\nclass A:\n    T: §T = None");
        py("class ¤T: pass\nclass A:\n    def T(self) -> §T: pass");
        py("def f[¤T](x: §T): pass");
        py("def f():\n\tif a:\n\t\t¤b = 1\n        \treturn §b");
        py("def f(a,\n¤b):\n  return (a +\n§b)");
        py("def f():\n    ¤x = 1\n# comment\n    return §x\nx = 2");
        py("def f():\n    x = 1\n\n¤x = 2\nprint(§x)");
        py("if a: ¤b = 1; print(§b)");
        py("def f(¤a): return §a; b = 1");
    }

    #[test]
    fn strings() {
        py("¤x = 1\ny = f\"{§x}\"");
        py("¤x = 1\ny = f'{x!r:>{§x}}'");
        py("¤x = {}\ny = f\"{§x[\"a\"]} {x['b']}\"");
        py("¤x = 1\ny = f'''{\n  §x:%H:%M}'''");
        py("¤x = 1\ny = rf'\\{§x}\\d{{x}}'");
        py("¤x = 1\ny = f'\\N{DASH}{§x=}'");
        py("¤x = 1\ny = f'{f\"{§x}\"}'");
        py("¤w = 3\ny = f'{(lambda x: x)(§w):{w}.{w}}'");
        py("class ¤Node:\n    next: \"§Node | None\" = None");
        py("class ¤Node:\n    def f(self, a: Optional['§Node'] = \"Node\"): pass");
        py("class ¤Node: pass\ndef f() -> 'list[§Node]': pass");
        py("class Node: pass\nx: Literal['§Node']");
        py("class Node: pass\nx: str = '§Node'\n");
        py("def ¤f(): pass\n__all__ = ['§f', 'g']");
        py("def ¤f(): pass\n__all__ += [\"§f\"]");
        let p = Project::new(&[("a.py", "§x = 1\nprint(f\"{x} x {{x}} {x:{x}}\", 'x')")]);
        assert_eq!(
            p.rename("y").unwrap(),
            ["y = 1\nprint(f\"{y} x {{x}} {y:{y}}\", 'x')"]
        );
    }

    #[test]
    fn members() {
        py("class A:\n    def f(self):\n        self.¤x = 1\n    def g(self):\n        return self.§x");
        py("class A:\n    def f(self): self.x = 1\nclass B:\n    def f(self): self.¤x = 1\n    def g(self): self.§x");
        py("class A:\n    def ¤run(self): pass\na = A()\na.§run()");
        py("class A:\n    def ¤run(self): pass\ndef f(a: A): a.§run()");
        py("class A:\n    def ¤run(self): pass\ndef f(a: \"A | None\"): a.§run()");
        py("class A:\n    def run(self): pass\nclass B:\n    def ¤run(self): pass\ndef f():\n    x = A()\n    y = B()\n    y.§run()");
        // Contradicting assignments leave the type open.
        py("class A:\n    def ¤run(self): pass\nclass B:\n    def ¤run(self): pass\nx = A()\nx = B()\nx.§run()");
        py("class A:\n    def ¤run(self): pass\nclass B(A):\n    def run(self):\n        super().§run()");
        py("class A:\n    def ¤run(self): pass\nclass B(A): pass\nB().§run()");
        py("class A:\n    @property\n    def b(self) -> B: pass\nclass B:\n    ¤c = 1\nA().b.§c");
        py("class A:\n    @property\n    def ¤b(self): pass\n    @§b.setter\n    def b(self, v): pass");
        py("class A:\n    def make(self): return A()\n    def ¤go(self): pass\na = A()\na.make().§go()");
        py("def make() -> A: pass\nclass A:\n    ¤go = 1\na = make()\na.§go");
        py("class A:\n    def __init__(self, b: B): self.b = b\n    def f(self): self.b.§go\nclass B:\n    ¤go = 1");
        py("class A:\n    @classmethod\n    def new(cls): return cls.§K\n    ¤K = 1");
        py("class A:\n    def f(self):\n        def g(): self.¤x = 1\n        return self.§x");
        py("class ¤A: pass\nx = [§A()]");
        // The module `os` is not ours.
        py("import os\nclass A:\n    def join(self): pass\nos.path.§join(a)");
        let p = Project::new(&[(
            "a.py",
            "class A:\n    def __init__(self):\n        self.size = 1\n    def area(self):\n        return self.§\n",
        )]);
        assert_eq!(p.labels(), ["__init__", "size", "area"]);
    }

    #[test]
    fn named_arguments() {
        py("def f(a, ¤b=1): pass\nf(1, §b=2)");
        py("def f(a, ¤b=1): pass\nf(1, b=2, **g(1, c=[2, f(§b=3)]))");
        py("class P:\n    def __init__(self, ¤x): self.x = x\nP(§x=1)");
        py("class P:\n    def __init__(self, ¤x): self.x = x\nclass Q(P): pass\nQ(§x=1)");
        py("@dataclass\nclass P:\n    ¤x: int\nP(§x=1)");
        py("class P:\n    x = 1\nprint(§x=1)");
        let source = |x: &str, y: &str| {
            format!(
                "class P:\n    def __init__(self, {x}):\n        self.x = {y}\n\
                 def g(x): return P(x=x)\nP(x=1).x"
            )
        };
        // Only the parameter, not the field of the same name.
        let p = Project::new(&[("a.py", &source("§x", "x"))]);
        assert_eq!(
            p.rename("z").unwrap(),
            ["class P:\n    def __init__(self, z):\n        self.x = z\n\
              def g(x): return P(z=x)\nP(z=1).x"]
        );
        let p = Project::new(&[("a.py", &source("x", "x").replace("self.x", "self.§x"))]);
        assert_eq!(
            p.rename("z").unwrap(),
            ["class P:\n    def __init__(self, x):\n        self.z = x\n\
              def g(x): return P(x=x)\nP(x=1).z"]
        );
        let p = Project::new(&[
            ("a.py", "def f(§x): pass"),
            ("b.py", "from a import f\nf(x=1)"),
        ]);
        assert!(p.rename("z").is_err());
    }

    #[test]
    fn imports() {
        goto(&[
            ("a.py", "from pkg.util import run\n§run()"),
            ("pkg/util.py", "def ¤run(): pass"),
            ("other/util.py", "def run(): pass"),
        ]);
        goto(&[
            ("pkg/a.py", "from .util import run as go\n§go()"),
            ("pkg/util.py", "def ¤run(): pass"),
            ("util.py", "def run(): pass"),
        ]);
        goto(&[
            ("pkg/sub/a.py", "from ..util import §run"),
            ("pkg/util.py", "def ¤run(): pass"),
            ("pkg/sub/util.py", "def run(): pass"),
        ]);
        goto(&[
            ("pkg/a.py", "from . import util\nutil.§run()"),
            ("pkg/util.py", "def ¤run(): pass"),
        ]);
        goto(&[
            ("a.py", "import pkg.util\npkg.util.§run()"),
            ("pkg/util.py", "def ¤run(): pass"),
        ]);
        goto(&[
            ("a.py", "import pkg.util as u\nu.§run()"),
            ("pkg/util.py", "def ¤run(): pass"),
        ]);
        goto(&[
            ("a.py", "import pkg.§util as u"),
            ("pkg/util.py", "¤def run(): pass"),
        ]);
        goto(&[
            ("a.py", "from pkg import §util"),
            ("pkg/__init__.py", ""),
            ("pkg/util.py", "¤def run(): pass"),
        ]);
        // Through the package's own imports.
        goto(&[
            ("a.py", "from pkg import Shape\nShape().§area()"),
            ("pkg/__init__.py", "from .shape import Shape"),
            ("pkg/shape.py", "class Shape:\n    def ¤area(self): pass"),
            ("x.py", "class Shape:\n    def area(self): pass"),
        ]);
        goto(&[
            ("a.py", "import pkg as p\np.§run()"),
            ("pkg/__init__.py", "from .one import *"),
            ("pkg/one.py", "from .two import go as run"),
            ("pkg/two.py", "def ¤go(): pass"),
        ]);
        goto(&[
            ("a.py", "from pkg import *\n§run()"),
            ("pkg/__init__.py", "from .one import *"),
            ("pkg/one.py", "def ¤run(): pass"),
        ]);
        // The standard library, not a submodule of the same name.
        goto(&[
            ("pkg/a.py", "import ¤json\n§json.dumps(1)"),
            ("pkg/sub/json.py", "def dumps(): pass"),
            ("pkg/sub/__init__.py", ""),
        ]);
        refs(&[
            ("pkg/__init__.py", "from .shape import ¤Shape, area as a"),
            ("pkg/shape.py", "class ¤Shape: pass\nx = ¤§Shape()"),
            (
                "main.py",
                "from pkg import ¤Shape as ¤S\nimport pkg\npkg.¤Shape()\n¤S()",
            ),
            ("other.py", "class Shape: pass\nShape()"),
        ]);
        let p = Project::new(&[
            ("a.py", "class §Node: pass\nclass B:\n    Node = 1"),
            (
                "b.py",
                "from a import Node as N, x\nfrom a import Node\ndef f(n: 'Node'): N()",
            ),
        ]);
        assert_eq!(
            p.rename("Item").unwrap(),
            [
                "class Item: pass\nclass B:\n    Node = 1",
                "from a import Item as N, x\nfrom a import Item\ndef f(n: 'Item'): N()"
            ]
        );
    }

    /// Classes of the same name are told apart, or left alone.
    #[test]
    fn same_names() {
        goto(&[
            (
                "a.py",
                "class Node:\n    def ¤run(self): pass\n    def f(self): self.§run()",
            ),
            ("b.py", "class Node:\n    def run(self): pass"),
        ]);
        let p = Project::new(&[(
            "test.py",
            "def a():\n    class T:\n        def go(self): self.§x = 1\n\
             def b():\n    class T:\n        def go(self): self.x = 1",
        )]);
        assert_eq!(p.rename("y").unwrap()[0].matches("self.y").count(), 1,);
    }

    #[test]
    fn completes_at_the_end_of_a_block() {
        let p = Project::new(&[("a.py", "def f(alpha):\n    beta = 1\n    §\n\ngamma = 2\n")]);
        let labels = p.labels();
        for name in ["alpha", "beta", "gamma", "print", "return"] {
            assert!(labels.contains(&name.into()), "{name}");
        }
    }

    #[test]
    fn deep_nesting() {
        for unit in [
            "(",
            "[",
            "f'{",
            "lambda: ",
            "lambda x=",
            "[x for x in ",
            "if a:\n",
            "x[",
            "-",
        ] {
            for n in [1000, 100_000] {
                let _ = parse(&unit.repeat(n));
            }
        }
        let blocks: String = (0..3000).map(|n| " ".repeat(n) + "def f():\n").collect();
        let _ = parse(&blocks);
        let _ = parse(&format!("{}{}", "(".repeat(100_000), ")".repeat(100_000)));
        let _ = parse(&"a = ".repeat(100_000));
        let _ = parse(&"def f(a): b = a; return b\n".repeat(20_000));
    }
}
