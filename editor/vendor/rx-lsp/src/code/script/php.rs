use super::infer::{Ty, Types};
use crate::code::{
    lex::{ident_part, ident_start, Lexer},
    model::{Builder, File, Kind, Role, ScopeKind, Tk, Token},
};
use crate::scan::Lang;
use std::collections::HashMap;

pub const KEYWORDS: &[&str] = &[
    "abstract",
    "and",
    "array",
    "as",
    "break",
    "callable",
    "case",
    "catch",
    "class",
    "clone",
    "const",
    "continue",
    "declare",
    "default",
    "do",
    "echo",
    "else",
    "elseif",
    "empty",
    "enddeclare",
    "endfor",
    "endforeach",
    "endif",
    "endswitch",
    "endwhile",
    "exit",
    "extends",
    "false",
    "final",
    "finally",
    "fn",
    "for",
    "foreach",
    "function",
    "global",
    "goto",
    "if",
    "implements",
    "include",
    "include_once",
    "instanceof",
    "insteadof",
    "interface",
    "isset",
    "list",
    "match",
    "namespace",
    "new",
    "null",
    "or",
    "parent",
    "print",
    "private",
    "protected",
    "public",
    "readonly",
    "require",
    "require_once",
    "return",
    "self",
    "static",
    "switch",
    "throw",
    "trait",
    "true",
    "try",
    "unset",
    "use",
    "var",
    "while",
    "xor",
    "yield",
];
pub const BUILTINS: &[&str] = &[
    "ArrayAccess",
    "ArrayIterator",
    "ArrayObject",
    "BackedEnum",
    "Closure",
    "Countable",
    "DateInterval",
    "DateTime",
    "DateTimeImmutable",
    "DateTimeInterface",
    "DateTimeZone",
    "Error",
    "ErrorException",
    "Exception",
    "Generator",
    "InvalidArgumentException",
    "Iterator",
    "IteratorAggregate",
    "JsonException",
    "JsonSerializable",
    "LogicException",
    "PDO",
    "PDOException",
    "PHP_EOL",
    "RuntimeException",
    "Stringable",
    "Throwable",
    "Traversable",
    "TypeError",
    "UnitEnum",
    "UnexpectedValueException",
    "ValueError",
    "__CLASS__",
    "__DIR__",
    "__FILE__",
    "__FUNCTION__",
    "__LINE__",
    "__METHOD__",
    "__NAMESPACE__",
    "array_chunk",
    "array_column",
    "array_combine",
    "array_diff",
    "array_fill",
    "array_filter",
    "array_flip",
    "array_intersect",
    "array_key_exists",
    "array_key_first",
    "array_key_last",
    "array_keys",
    "array_map",
    "array_merge",
    "array_pop",
    "array_push",
    "array_reduce",
    "array_reverse",
    "array_search",
    "array_shift",
    "array_slice",
    "array_splice",
    "array_sum",
    "array_unique",
    "array_unshift",
    "array_values",
    "array_walk",
    "arsort",
    "asort",
    "basename",
    "bool",
    "call_user_func",
    "call_user_func_array",
    "ceil",
    "class_exists",
    "compact",
    "count",
    "date",
    "define",
    "defined",
    "dirname",
    "explode",
    "extract",
    "fclose",
    "file_exists",
    "file_get_contents",
    "file_put_contents",
    "filter_var",
    "float",
    "floor",
    "fopen",
    "func_get_args",
    "function_exists",
    "get_class",
    "header",
    "htmlspecialchars",
    "http_build_query",
    "implode",
    "in_array",
    "int",
    "intdiv",
    "is_array",
    "is_bool",
    "is_callable",
    "is_dir",
    "is_file",
    "is_int",
    "is_null",
    "is_numeric",
    "is_object",
    "is_string",
    "iterable",
    "iterator_to_array",
    "json_decode",
    "json_encode",
    "krsort",
    "ksort",
    "lcfirst",
    "ltrim",
    "max",
    "mb_strlen",
    "mb_strtolower",
    "mb_strtoupper",
    "mb_substr",
    "method_exists",
    "microtime",
    "min",
    "mixed",
    "mkdir",
    "never",
    "number_format",
    "object",
    "preg_match",
    "preg_match_all",
    "preg_quote",
    "preg_replace",
    "preg_replace_callback",
    "preg_split",
    "print_r",
    "printf",
    "property_exists",
    "random_bytes",
    "random_int",
    "range",
    "realpath",
    "round",
    "rsort",
    "rtrim",
    "serialize",
    "sleep",
    "sort",
    "spl_autoload_register",
    "spl_object_id",
    "sprintf",
    "str_contains",
    "str_ends_with",
    "str_pad",
    "str_repeat",
    "str_replace",
    "str_split",
    "str_starts_with",
    "strcmp",
    "string",
    "strlen",
    "strpos",
    "strrpos",
    "strtolower",
    "strtotime",
    "strtoupper",
    "strtr",
    "substr",
    "substr_count",
    "time",
    "trigger_error",
    "trim",
    "uasort",
    "ucfirst",
    "ucwords",
    "uksort",
    "uniqid",
    "unlink",
    "unserialize",
    "urldecode",
    "urlencode",
    "usleep",
    "usort",
    "var_dump",
    "var_export",
    "version_compare",
    "void",
];
const OPS: &[&str] = &[
    "<=>", "**=", "...", "<<=", ">>=", "===", "!==", "??=", "?->", "=>", "->", "::", "??", "==",
    "!=", "<>", "<=", ">=", "&&", "||", "++", "--", "+=", "-=", "*=", "/=", ".=", "%=", "&=", "|=",
    "^=", "<<", ">>", "**", "|>", "#[",
];

/// What surrounds the current position in the tokenizer.
enum Mode<'a> {
    /// Inside a quote, or a heredoc with its label.
    Text { quote: u8, label: &'a str },
    /// `{$…}` with the number of braces open in it.
    Code { depth: u32 },
}

fn tokens(src: &str) -> Vec<Token> {
    let mut l = Lexer::new(src);
    let mut modes: Vec<Mode> = Vec::new();
    let mut html = true;
    while l.pos < src.len() {
        match modes.last_mut() {
            None if html => {
                let Some(n) = l.rest().find("<?") else { break };
                l.pos += n + 2;
                let tag: String = l.rest().chars().take(3).collect();
                if tag.eq_ignore_ascii_case("php") {
                    l.pos += 3;
                } else if tag == "xml" {
                    continue;
                } else if tag.starts_with('=') {
                    l.pos += 1;
                }
                html = false;
            }
            None if l.at("?>") => {
                l.op(&["?>"]);
                html = true;
            }
            Some(Mode::Text { .. }) => text(&mut l, &mut modes),
            Some(Mode::Code { depth }) => match l.byte(0) {
                b'}' if *depth == 0 => {
                    l.op(&[]);
                    modes.pop();
                }
                c => {
                    *depth += u32::from(c == b'{');
                    *depth -= u32::from(c == b'}');
                    code(&mut l, &mut modes);
                }
            },
            None => code(&mut l, &mut modes),
        }
    }
    names_in_strings(src, l.out)
}

fn variable_at(l: &Lexer, n: usize) -> bool {
    l.byte(n) == b'$' && l.src[l.pos + n + 1..].starts_with(ident_start)
}

/// A bounded complete double-quoted string with no possible interpolation.
/// Skip only exact escaped quote, backslash or dollar bytes. Other escapes
/// stay on the existing conservative interpolated-string path.
fn static_double_quote(rest: &str) -> bool {
    let bytes = rest.as_bytes();
    if bytes.first() != Some(&b'"') {
        return false;
    }
    // Preserve the original unbounded plain-string fast path: the
    // bounded probe is needed only when an escape is present.
    let Some(first) = rest[1..].find(['"', '$', '\\']).map(|n| n + 1) else {
        return false;
    };
    if bytes[first] != b'\\' {
        return bytes[first] == b'"';
    }
    let end = bytes.len().min(128 * 1024);
    let mut i = first;
    while i < end {
        match bytes[i] {
            b'"' => return true,
            b'$' => return false,
            b'\\' if i + 1 < end && matches!(bytes[i + 1], b'"' | b'\\' | b'$') => i += 2,
            b'\\' => return false,
            _ => i += 1,
        }
    }
    false
}

/// One token of ordinary code.
fn code<'a>(l: &mut Lexer<'a>, modes: &mut Vec<Mode<'a>>) {
    let Some(c) = l.peek() else { return };
    match c {
        _ if c.is_whitespace() => l.space(),
        '#' if l.byte(1) != b'[' => comment(l),
        '/' if l.byte(1) == b'/' => comment(l),
        '/' if l.byte(1) == b'*' => l.block_comment("/*", "*/", false),
        '\'' => l.quoted("'", "'", true, true),
        '"' if static_double_quote(l.rest()) => l.quoted("\"", "\"", true, true),
        '"' | '`' => {
            let start = l.pos;
            l.pos += 1;
            l.push(Tk::Str, start);
            modes.push(Mode::Text {
                quote: c as u8,
                label: "",
            });
        }
        '<' if l.at("<<<") => heredoc(l, modes),
        '$' if variable_at(l, 0) => l.ident("$"),
        '0'..='9' => l.number(),
        '.' if l.byte(1).is_ascii_digit() => l.number(),
        _ if ident_start(c) => l.ident(""),
        _ => l.op(OPS),
    }
}

/// A line comment also ends where the PHP code does.
fn comment(l: &mut Lexer) {
    let start = l.pos;
    let line = &l.rest()[..l.rest().find(['\n', '\r']).unwrap_or(l.rest().len())];
    l.pos += line.find("?>").unwrap_or(line.len());
    l.push(Tk::Comment, start);
}

fn heredoc<'a>(l: &mut Lexer<'a>, modes: &mut Vec<Mode<'a>>) {
    let start = l.pos;
    let rest = l.rest()[3..].trim_start_matches([' ', '\t']);
    let quote = rest.bytes().next().filter(|c| matches!(c, b'\'' | b'"'));
    let name = &rest[usize::from(quote.is_some())..];
    let label = &name[..name.find(|c| !ident_part(c)).unwrap_or(name.len())];
    if label.is_empty() {
        return l.op(OPS);
    }
    l.pos = l.src.len() - name.len() + label.len();
    l.to_eol();
    if quote != Some(b'\'') {
        l.push(Tk::Str, start);
        modes.push(Mode::Text { quote: 0, label });
        return;
    }
    while l.pos < l.src.len() {
        if let Some(n) = terminator(l, label) {
            l.pos += n;
            break;
        }
        l.pos += 1;
        l.to_eol();
    }
    l.push(Tk::Str, start);
}

/// At a line break: the distance to the end of a heredoc whose label is on
/// the next line.
fn terminator(l: &Lexer, label: &str) -> Option<usize> {
    let rest = l.rest();
    let line = rest
        .strip_prefix("\r\n")
        .or_else(|| rest.strip_prefix(['\n', '\r']))?;
    let tail = line.trim_start_matches([' ', '\t']).strip_prefix(label)?;
    (!tail.starts_with(ident_part)).then(|| rest.len() - tail.len())
}

/// The literal part of a string, up to a variable or the end.
fn text<'a>(l: &mut Lexer<'a>, modes: &mut Vec<Mode<'a>>) {
    let Some(&Mode::Text { quote, label }) = modes.last() else {
        return;
    };
    let start = l.pos;
    while l.pos < l.src.len() {
        let c = l.byte(0);
        if quote != 0 && c == quote {
            l.pos += 1;
            l.push(Tk::Str, start);
            modes.pop();
            return;
        }
        if quote == 0 {
            if let Some(n) = terminator(l, label) {
                l.pos += n;
                l.push(Tk::Str, start);
                modes.pop();
                return;
            }
        }
        match c {
            b'\\' => {
                l.pos += 1;
                // A line break may start the closing line of a heredoc.
                if !matches!(l.byte(0), b'\n' | b'\r') {
                    l.bump();
                }
            }
            b'{' if l.byte(1) == b'$' => {
                l.push(Tk::Str, start);
                l.op(&[]);
                modes.push(Mode::Code { depth: 0 });
                return;
            }
            b'$' if l.byte(1) == b'{' => {
                l.push(Tk::Str, start);
                l.op(&["${"]);
                modes.push(Mode::Code { depth: 0 });
                return;
            }
            b'$' if variable_at(l, 0) => {
                l.push(Tk::Str, start);
                l.ident("$");
                element(l);
                return;
            }
            _ => l.bump(),
        }
    }
    l.push(Tk::Str, start);
}

/// `[0]`, `[key]`, `[$i]` or `->name` after a variable in a string.
fn element(l: &mut Lexer) {
    for arrow in ["->", "?->"] {
        if l.at(arrow) && l.rest()[arrow.len()..].starts_with(ident_start) {
            l.op(&[arrow]);
            return l.ident("");
        }
    }
    if l.byte(0) != b'[' {
        return;
    }
    let inner = &l.rest()[1..];
    let n = inner
        .find(|c: char| !(ident_part(c) || matches!(c, '$' | '-')))
        .unwrap_or(0);
    if n == 0 || !inner[n..].starts_with(']') {
        return;
    }
    l.op(&[]);
    if variable_at(l, 0) {
        l.ident("$");
    } else {
        // An unquoted key is a string.
        let start = l.pos;
        l.pos += n;
        l.push(Tk::Str, start);
    }
    if l.byte(0) == b']' {
        l.op(&[]);
    }
}

/// Strings that name things are split up so that the names become tokens:
/// `define('X', …)`, `compact('x')` and `[$this, 'method']`.
fn names_in_strings(src: &str, tokens: Vec<Token>) -> Vec<Token> {
    let mut out: Vec<Token> = Vec::with_capacity(tokens.len());
    // For each open parenthesis or bracket, whether it is that of `compact`.
    let mut open: Vec<bool> = Vec::new();
    // The last tokens that are not comments.
    let mut last: [&str; 6] = [""; 6];
    for (i, t) in tokens.iter().enumerate() {
        let s = &src[t.start as usize..t.end as usize];
        if t.kind == Tk::Comment {
            out.push(*t);
            continue;
        }
        let [e, d, c, b, a, z] = last;
        if t.kind == Tk::Str {
            let next = tokens
                .get(i + 1)
                .map_or("", |t| &src[t.start as usize..t.end as usize]);
            // `[$this, 'm']`, `array($this, 'm')`, `[Foo::class, 'm']`
            let callable = z == ","
                && matches!(next, "]" | ")")
                && match a {
                    "$this" => b == "[" || b == "(" && c == "array",
                    "class" => b == "::" && (matches!(d, "[" | "\\") || d == "(" && e == "array"),
                    _ => false,
                };
            let named = z == "(" && a.eq_ignore_ascii_case("define")
                || open.last() == Some(&true) && matches!(z, "(" | ",")
                || callable;
            let inner = s.get(1..s.len().max(2) - 1).unwrap_or("");
            if named
                && s.starts_with(['\'', '"'])
                && s.len() > 2
                && s.ends_with(&s[..1])
                && inner.starts_with(ident_start)
                && inner.chars().all(ident_part)
            {
                let piece = |kind, start, end| Token { kind, start, end };
                out.push(piece(Tk::Str, t.start, t.start + 1));
                out.push(piece(Tk::Ident, t.start + 1, t.end - 1));
                out.push(piece(Tk::Str, t.end - 1, t.end));
            } else {
                out.push(*t);
            }
        } else {
            match s {
                "(" => open.push(z.eq_ignore_ascii_case("compact")),
                "[" => open.push(open.last() == Some(&true)),
                ")" | "]" => {
                    open.pop();
                }
                _ => {}
            }
            out.push(*t);
        }
        last.rotate_left(1);
        last[5] = s;
    }
    out
}

pub fn parse(src: &str) -> File {
    let mut p = Php {
        b: Builder::new(src, Lang::Php, tokens(src), KEYWORDS),
        names: HashMap::new(),
        types: Types::default(),
        open: vec![Context {
            end: usize::MAX,
            scope: 0,
            kind: In::File,
            bound: HashMap::new(),
            symbol: None,
        }],
        methods: Vec::new(),
        paths: Vec::new(),
        namespaced: false,
        unpacked: 0,
        line: (0, 1),
    };
    p.run();
    p.b.finish()
}

struct Php<'a> {
    b: Builder<'a>,
    /// Variables and members by scope and name.
    names: HashMap<(u32, &'a str), usize>,
    types: Types,
    open: Vec<Context<'a>>,
    /// Names in `[$this, 'name']` with the scope of the class.
    methods: Vec<(usize, u32)>,
    /// Names that are part of a path such as `A\B`.
    paths: Vec<usize>,
    namespaced: bool,
    /// An offset and the number of its line.
    line: (usize, usize),
    /// End of the innermost `[$a, $b] = …`.
    unpacked: usize,
}

/// A construct that we are inside of.
struct Context<'a> {
    /// The token after it.
    end: usize,
    scope: u32,
    kind: In,
    /// Variables of the surrounding function that this closure uses.
    bound: HashMap<&'a str, usize>,
    /// The function, for its result.
    symbol: Option<usize>,
}

#[derive(Clone, Copy, PartialEq)]
enum In {
    File,
    Class,
    Function,
    /// An arrow function shares the variables around it.
    Arrow,
    /// The value of a member.
    Value,
}

const MODIFIERS: [&str; 8] = [
    "public",
    "protected",
    "private",
    "static",
    "abstract",
    "final",
    "readonly",
    "var",
];

impl<'a> Php<'a> {
    fn run(&mut self) {
        let mut i = 0;
        while i < self.b.len() {
            while self.open.len() > 1 && self.open.last().unwrap().end <= i {
                self.open.pop();
            }
            let next = match self.open.last().unwrap().kind {
                In::Class => self.member(i),
                _ => self.token(i),
            };
            i = next.max(i + 1);
        }
        for i in std::mem::take(&mut self.paths) {
            self.finish_path(i);
        }
        for (i, class) in std::mem::take(&mut self.methods) {
            let method = self.b.file.symbols.iter().position(|s| {
                s.scope == class && s.kind.is_callable() && *s.name == *self.b.text(i)
            });
            if let Some(id) = method {
                self.b.bind(i, id);
            } else {
                self.b.mark(i, Role::Member);
            }
        }
        self.types.apply(&mut self.b.file);
    }

    fn scope(&self) -> u32 {
        self.open.last().unwrap().scope
    }
    fn enter(&mut self, end: usize, scope: u32, kind: In) {
        // Nothing reaches beyond what surrounds it, even in broken code.
        let end = end.min(self.open.last().unwrap().end);
        self.open.push(Context {
            end,
            scope,
            kind,
            bound: HashMap::new(),
            symbol: None,
        });
    }
    /// The scope and name of the class we are in.
    fn class(&self) -> Option<(u32, Box<str>)> {
        let c = self.open.iter().rev().find(|c| c.kind == In::Class)?;
        let name = self.b.file.scopes[c.scope as usize].owner.clone();
        Some((c.scope, name))
    }
    fn after(&self, i: usize) -> usize {
        match self.b.close(i) {
            c if c < self.b.len() => c + 1,
            _ => i + 1,
        }
    }
    /// The first of `options` from `i` on, outside of brackets.
    fn find(&self, mut i: usize, options: &[&str]) -> usize {
        let end = self.open.last().unwrap().end.min(self.b.len());
        while i < end && !self.b.any(i, options) && !self.b.any(i, &["}", "?>"]) {
            i = self.after(i);
        }
        i.min(end)
    }

    /// One construct of ordinary code; returns where to go on.
    fn token(&mut self, i: usize) -> usize {
        if self.b.kind(i) != Some(Tk::Ident) {
            if self.b.any(i, &["[", "("]) {
                self.bracket(i);
            }
            return i + 1;
        }
        let word = self.b.text(i);
        if i > 0 && self.b.any(i - 1, &["->", "?->", "::"]) {
            // `$x->$name` reads the variable; `X::$name` is a property.
            if word.starts_with('$') && !self.b.is(i - 1, "::") {
                self.variable(i, true);
            }
            return i + 1;
        }
        if word.starts_with('$') {
            self.variable(i, false);
            return i + 1;
        }
        if i > 0 && self.b.kind(i - 1) == Some(Tk::Str) && self.b.end(i - 1) == self.b.start(i) {
            return self.quoted(i);
        }
        if i > 0 && self.b.is(i - 1, "${") && self.b.any(i + 1, &["}", "["]) {
            self.variable(i, true);
            return i + 1;
        }
        if (self.b.is(i + 1, "\\") || i > 0 && self.b.is(i - 1, "\\"))
            && (!self.b.is(i, "namespace") || self.b.is(i - 1, "\\"))
        {
            self.path(i);
            return i + 1;
        }
        let file = self.open.len() == 1;
        match word.to_ascii_lowercase().as_str() {
            "namespace" if file => return self.namespace(i),
            "use" if file => return self.imports(i),
            "const" if file => self.constants(i, i),
            "define" => {}
            "function" | "fn" => return self.function(i, self.leading(i)),
            "global" => {
                let mut k = i + 1;
                while self.b.text(k).starts_with('$') {
                    // Not ours: found in the file scope, or in another file.
                    let name = &self.b.text(k)[1..];
                    let function = self.open.iter().rposition(|c| c.kind != In::Arrow);
                    self.open[function.unwrap()].bound.insert(name, usize::MAX);
                    k += if self.b.is(k + 1, ",") { 2 } else { 1 };
                }
                return k;
            }
            "catch" if self.b.is(i + 1, "(") => {
                let close = self.b.close(i + 1).min(self.b.len());
                if close > 0 && self.b.text(close - 1).starts_with('$') {
                    self.variable(close - 1, false);
                    let ty = self.type_name(i + 2, close - 1);
                    if let Some(id) = self.known(close - 1).filter(|_| !ty.is_empty()) {
                        self.types.note(id, Ty::Name(ty));
                    }
                    return close;
                }
            }
            "return" => {
                let ty = self.infer(i + 1);
                let f = self.open.iter().rev().find(|c| c.kind == In::Function);
                if let Some(id) = f.and_then(|c| c.symbol) {
                    self.types.note(id, ty);
                }
            }
            "yield" => {
                let f = self.open.iter().rev().find(|c| c.kind == In::Function);
                if let Some(id) = f.and_then(|c| c.symbol) {
                    self.types.note(id, Ty::Unknown);
                }
            }
            "goto" => self.b.mark(i + 1, Role::Ignore),
            "enum" | "class" | "interface" | "trait" => {
                if let Some(next) = self.class_like(i) {
                    return next;
                }
            }
            _ if self.b.is(i + 1, ":") && i > 0 => {
                if self.b.any(i - 1, &["(", ","]) {
                    self.b.mark(i, Role::Member);
                } else if self.b.any(i - 1, &[";", "{", "}"]) && !self.b.keyword(i) {
                    self.b.mark(i, Role::Ignore);
                }
            }
            _ => {}
        }
        i + 1
    }

    /// A name that was cut out of a string.
    fn quoted(&mut self, i: usize) -> usize {
        if self.b.is(i.max(2) - 2, "(")
            && i > 2
            && self.b.text(i - 3).eq_ignore_ascii_case("define")
        {
            let end = self.b.close(i - 2).min(self.b.len() - 1);
            let full = (self.b.start(i - 3), self.b.end(end));
            let id = self.b.declare(0, Kind::Constant, i);
            let ty = self.infer(i + 3);
            self.types.note(id, ty);
            let s = self.b.sym(id);
            s.full = full;
            s.head = full;
            return i + 1;
        }
        // The end of `[$this, 'name']`, otherwise of `compact('name')`.
        if i > 3 && self.b.is(i - 2, ",") && self.b.any(i - 3, &["$this", "class"]) {
            match self.class() {
                Some((class, _))
                    if self.b.any(i - 3, &["$this"]) || self.b.any(i - 5, &["self", "static"]) =>
                {
                    self.methods.push((i, class))
                }
                _ => self.b.mark(i, Role::Member),
            }
        } else if self.known(i).is_some() {
            self.variable(i, true);
        } else {
            self.b.mark(i, Role::Ignore);
        }
        i + 1
    }

    /// Destructuring: `[$a, $b] = …`, `list($a) = …`, `as [$a, $b]`.
    fn bracket(&mut self, i: usize) {
        let end = self.after(i);
        let list = i > 0 && self.b.is(i - 1, "list");
        if self.b.is(i, "[") && (self.b.is(end, "=") || i > 0 && self.b.any(i - 1, &["as"]))
            || self.b.is(i, "(") && list
        {
            self.unpacked = self.unpacked.max(end);
        }
    }

    /// Parts of `A\B\c`: only the last one is looked up by its name.
    fn path(&mut self, i: usize) {
        self.paths.push(i);
    }
    fn finish_path(&mut self, i: usize) {
        if self.b.is(i + 1, "\\") {
            let first = i == 0 || !self.b.is(i - 1, "\\");
            // `use App\Models;` makes `Models\User` an import of its own.
            let imported = first && self.names.contains_key(&(0, self.b.text(i)));
            if !imported {
                self.b.mark(i, Role::Ignore);
            }
        } else if self.namespaced
            && (i < 2 || self.b.kind(i - 2) != Some(Tk::Ident) || self.b.keyword(i - 2))
            && self.names.contains_key(&(0, self.b.text(i)))
        {
            // `\Exception` is not the one of this namespace.
            self.b.mark(i, Role::Ignore);
        }
    }

    /// The symbol that the variable at `i` stands for, if it is declared.
    fn known(&self, i: usize) -> Option<usize> {
        let name = self.b.text(i).trim_start_matches('$');
        for c in self.open.iter().rev() {
            if let Some(&id) = c.bound.get(name) {
                return (id != usize::MAX).then_some(id);
            }
            if let Some(&id) = self.names.get(&(c.scope, name)) {
                if matches!(c.kind, In::File | In::Function | In::Arrow) {
                    let kind = self.b.file.symbols[id].kind;
                    return matches!(kind, Kind::Variable | Kind::Parameter).then_some(id);
                }
            }
            if matches!(c.kind, In::File | In::Function) {
                return None;
            }
        }
        None
    }

    /// The variable at `i`. Its first use in a function declares it: whatever
    /// a function uses is its own. With `bind`, the token alone would not be
    /// taken for a variable.
    fn variable(&mut self, i: usize, bind: bool) {
        let name = self.b.text(i).trim_start_matches('$');
        const SUPER: [&str; 12] = [
            "this", "GLOBALS", "_GET", "_POST", "_SERVER", "_SESSION", "_COOKIE", "_FILES", "_ENV",
            "_REQUEST", "argv", "argc",
        ];
        if SUPER.contains(&name) {
            return;
        }
        for c in (0..self.open.len()).rev() {
            let kind = self.open[c].kind;
            if kind == In::Class {
                return;
            }
            if let Some(&id) = self.open[c].bound.get(name) {
                if id == usize::MAX {
                    return;
                }
                self.b.bind(i, id);
                return self.assigned(i, id);
            }
            if matches!(kind, In::File | In::Function) {
                let scope = self.open[c].scope;
                let id = match self.names.get(&(scope, name)) {
                    Some(&id) => id,
                    None => {
                        let id = self.b.declare(scope, Kind::Variable, i);
                        let end = match self.b.is(i + 1, "=") {
                            true => self.find(i + 1, &[";", ",", ")", "]"]).max(i + 1),
                            false => i + 1,
                        };
                        let span = (self.b.start(i), self.b.end(end - 1));
                        let s = self.b.sym(id);
                        s.full = span;
                        s.head = span;
                        self.names.insert((scope, name), id);
                        if !self.b.is(i + 1, "=") {
                            self.types.note(id, Ty::Unknown);
                        }
                        id
                    }
                };
                if bind {
                    self.b.bind(i, id);
                }
                return self.assigned(i, id);
            }
            if let Some(&id) = self.names.get(&(self.open[c].scope, name)) {
                if kind == In::Arrow {
                    if bind {
                        self.b.bind(i, id);
                    }
                    return self.assigned(i, id);
                }
            }
        }
    }
    /// Learn from an assignment to the variable at `i`.
    fn assigned(&mut self, i: usize, id: usize) {
        let before = i > 0 && self.b.any(i - 1, &["as", "&", "=>"]);
        if self.b.is(i + 1, "=") && !before {
            let ty = self.infer(i + 2);
            self.types.note(id, ty);
        } else if before || i < self.unpacked || self.b.any(i + 1, &["??=", ".=", "+=", "-=", "*="])
        {
            self.types.note(id, Ty::Unknown);
        }
    }

    /// The type of the expression at `i`, if its form tells and it is all
    /// there is.
    fn infer(&self, i: usize) -> Ty {
        let b = &self.b;
        let over = |i: usize| i >= b.len() || b.any(i, &[";", ",", ")", "]", "}", "?>"]);
        if over(i) {
            return Ty::Nothing;
        }
        let class = |name: &str| match self.class() {
            Some((_, owner)) if matches!(name, "self" | "static" | "$this") => Ty::Name(owner),
            _ if matches!(name, "self" | "static" | "$this" | "parent" | "class") => Ty::Unknown,
            _ => Ty::name(name),
        };
        let word = b.text(i);
        if b.kind(i) == Some(Tk::Str) {
            let mut k = i;
            while b.kind(k) == Some(Tk::Str) {
                k += 1;
            }
            return if over(k) {
                Ty::name("string")
            } else {
                Ty::Unknown
            };
        }
        match word {
            "new" => {
                let mut k = i + 1;
                while b.is(k, "\\") || b.is(k + 1, "\\") {
                    k += 1;
                }
                let end = if b.is(k + 1, "(") {
                    self.after(k + 1)
                } else {
                    k + 1
                };
                if b.kind(k) == Some(Tk::Ident) && over(end) && !(b.text(k).starts_with('$')) {
                    return class(b.text(k));
                }
                return Ty::Unknown;
            }
            "[" if over(self.after(i)) => return Ty::name("array"),
            "array" if b.is(i + 1, "(") && over(self.after(i + 1)) => return Ty::name("array"),
            "clone" => return self.infer(i + 1),
            _ => {}
        }
        if over(i + 1) {
            return match word {
                "null" | "NULL" => Ty::Nothing,
                "true" | "false" => Ty::name("bool"),
                "$this" => class(word),
                _ if word.starts_with('$') => self.known(i).map_or(Ty::Unknown, Ty::Same),
                _ if b.kind(i) == Some(Tk::Number) => {
                    let hex = word.starts_with("0x");
                    let float = !hex && word.contains(['.', 'e', 'E']);
                    Ty::name(if float { "float" } else { "int" })
                }
                _ => Ty::Unknown,
            };
        }
        // `f()`, or members of something: `$x->a->b()`, `X::c()`.
        if b.kind(i) != Some(Tk::Ident) {
            return Ty::Unknown;
        }
        let mut k = i + 1;
        let mut ty = match word {
            _ if b.is(k, "(") && !word.starts_with('$') => {
                k = self.after(k);
                Ty::Call(word.into())
            }
            "$this" | "self" | "static" => class(word),
            _ if word.starts_with('$') => self.known(i).map_or(Ty::Unknown, Ty::Same),
            _ if b.is(k, "::") => class(word),
            _ => Ty::Unknown,
        };
        for _ in 0..2 {
            if over(k) || ty == Ty::Unknown || !b.any(k, &["->", "?->", "::"]) {
                break;
            }
            let name = b.text(k + 1).trim_start_matches('$');
            let called = b.is(k + 2, "(");
            if b.kind(k + 1) != Some(Tk::Ident)
                || b.is(k, "::") && !called && name == b.text(k + 1)
                || !b.is(k, "::") && name != b.text(k + 1)
            {
                return Ty::Unknown;
            }
            ty = match ty {
                // Longer chains are followed only from a known name.
                Ty::Member(of, first, call) => match *of {
                    Ty::Name(of) => {
                        Ty::Name(format!("{of}::{first}{}", if call { "()" } else { "" }).into())
                    }
                    _ => return Ty::Unknown,
                },
                other => other,
            };
            ty = Ty::Member(ty.into(), name.into(), called);
            k = if called { self.after(k + 2) } else { k + 2 };
        }
        if over(k) {
            ty
        } else {
            Ty::Unknown
        }
    }

    /// The single type that `lo..hi` names, leaving out `null`.
    fn type_name(&self, lo: usize, hi: usize) -> Box<str> {
        let mut found = "";
        for i in lo..hi {
            let s = self.b.text(i);
            if self.b.is(i + 1, "\\") || matches!(s, "null" | "\\" | "|" | "?" | "false") {
                continue;
            }
            if self.b.kind(i) != Some(Tk::Ident) || s.starts_with('$') || !found.is_empty() {
                return "".into();
            }
            found = s;
        }
        match self.class() {
            Some((_, owner)) if matches!(found, "self" | "static") => owner,
            _ => found.into(),
        }
    }
    /// A type from the doc comment above `at`: `@var Foo|null`.
    fn documented(&self, at: u32, tag: &str) -> Box<str> {
        let comments = &self.b.file.comments;
        let n = comments.partition_point(|c| c.1 <= at);
        let Some(&(a, z)) = n.checked_sub(1).map(|n| &comments[n]) else {
            return "".into();
        };
        let text = &self.b.src[a as usize..z as usize];
        if !self.b.src[z as usize..at as usize].trim().is_empty() || !text.starts_with("/**") {
            return "".into();
        }
        let Some((_, tail)) = text.split_once(tag) else {
            return "".into();
        };
        let Some(ty) = tail
            .split_whitespace()
            .next()
            .filter(|_| tail.starts_with([' ', '\t']))
        else {
            return "".into();
        };
        let mut parts = ty.split('|').filter(|p| !p.eq_ignore_ascii_case("null"));
        let (Some(one), None) = (parts.next(), parts.next()) else {
            return "".into();
        };
        let name = one
            .trim_start_matches('?')
            .rsplit('\\')
            .next()
            .unwrap_or("");
        let plain = !name.is_empty() && name.chars().all(ident_part);
        match self.class() {
            Some((_, owner)) if matches!(name, "self" | "static") => owner,
            _ if plain && !matches!(name, "mixed" | "self" | "static" | "this") => name.into(),
            _ => "".into(),
        }
    }

    /// `namespace A\B;` or `namespace A { … }`
    fn namespace(&mut self, i: usize) -> usize {
        let mut k = i + 1;
        while self.b.kind(k) == Some(Tk::Ident) || self.b.is(k, "\\") {
            self.b.mark(k, Role::Ignore);
            k += 1;
        }
        if k > i + 1 {
            self.namespaced = true;
            let at = (self.b.start(i + 1), self.b.end(k - 1));
            let id = self.b.declare_span(0, Kind::Module, at);
            let end = if self.b.is(k, "{") { self.after(k) } else { k };
            let full = (self.b.start(i), self.b.end(end - 1));
            let head = (full.0, at.1);
            let s = self.b.sym(id);
            s.full = full;
            s.head = head;
        }
        k
    }

    /// `use A\B, C\D as E;`, `use function A\f;`, `use A\{B, C as D};`
    fn imports(&mut self, i: usize) -> usize {
        let end = self.find(i + 1, &[";"]);
        let full = (self.b.start(i), self.b.end(end.max(1) - 1));
        let mut k = i + 1;
        while k < end {
            k = self.import(k, end, "", full);
        }
        end
    }
    fn import(&mut self, lo: usize, hi: usize, prefix: &str, full: (u32, u32)) -> usize {
        let mut path = prefix.to_owned();
        let mut i = lo;
        if self.b.any(i, &["function", "const"]) {
            i += 1;
        }
        let mut last = None;
        while i < hi {
            if self.b.is(i, "{") {
                let close = self.b.close(i).min(hi);
                let mut k = i + 1;
                while k < close && prefix.is_empty() {
                    k = self.import(k, close, &path, full);
                }
                return close + 1;
            } else if self.b.is(i, "\\") {
                if let Some(l) = last.take() {
                    path.push_str(self.b.text(l));
                    path.push('\\');
                    self.b.mark(l, Role::Ignore);
                }
            } else if self.b.kind(i) == Some(Tk::Ident) && !self.b.is(i, "as") {
                last = Some(i);
            } else {
                break;
            }
            i += 1;
        }
        let Some(l) = last else { return i + 1 };
        let (module, name) = (path.trim_end_matches('\\'), self.b.text(l));
        let alias = self.b.is(i, "as") && self.b.ident(i + 1);
        let at = if alias { i + 1 } else { l };
        let id = self.b.import(0, at, module, name);
        let s = self.b.sym(id);
        s.full = full;
        s.head = full;
        self.names.entry((0, self.b.text(at))).or_insert(id);
        if alias {
            self.b.alias_of(l, id);
            i += 2;
        }
        i + 1
    }

    /// `const A = 1, B = 2;` with an optional type.
    fn constants(&mut self, start: usize, i: usize) {
        let scope = self.scope();
        let end = self.find(i + 1, &[";"]);
        let full = (self.b.start(start), self.b.end(end.max(i + 1) - 1));
        let mut k = i + 1;
        while k < end {
            let eq = self.find(k, &["=", ";"]);
            if !self.b.is(eq, "=") {
                break;
            }
            if self.b.kind(eq - 1) == Some(Tk::Ident) && eq > k {
                let id = self.b.declare(scope, Kind::Constant, eq - 1);
                let ty = self.infer(eq + 1);
                self.types.note(id, ty);
                let s = self.b.sym(id);
                s.full = full;
                s.head = full;
                self.names.entry((scope, self.b.text(eq - 1))).or_insert(id);
            }
            k = self.find(eq + 1, &[",", ";"]) + 1;
        }
    }

    /// A class, interface, trait or enum whose keyword is at `i`.
    fn class_like(&mut self, i: usize) -> Option<usize> {
        let word = self.b.text(i).to_ascii_lowercase();
        let anonymous = word == "class"
            && self.b.any(i.max(1) - 1, &["new", "readonly"])
            && !self.b.ident(i + 1);
        let mut k = i + 1;
        if !anonymous {
            if self.b.kind(k) != Some(Tk::Ident) {
                return None;
            }
            if word == "enum" && !self.b.any(k + 1, &["{", ":", "implements"]) {
                return None;
            }
            k += 1;
        } else if self.b.is(k, "(") {
            // The arguments belong to the code outside.
            let close = self.after(k);
            for a in k + 1..close {
                self.token(a);
            }
            k = close;
        }
        let mut open = k;
        let mut bases: Vec<Box<str>> = Vec::new();
        while open < self.b.len() && !self.b.any(open, &["{", ";", "}", "("]) {
            let name = self.b.kind(open) == Some(Tk::Ident) && !self.b.keyword(open);
            if name && (self.b.is(open + 1, "\\") || self.b.is(open - 1, "\\")) {
                self.path(open);
            }
            if name && !self.b.is(open + 1, "\\") && !(word == "enum" && self.b.is(open - 1, ":")) {
                bases.push(self.b.text(open).into());
            }
            open += 1;
        }
        if !self.b.is(open, "{") {
            return None;
        }
        let end = self.after(open);
        if word == "enum" {
            self.b.mark(i, Role::Ignore);
        }
        let start = self.leading(i);
        let kind = match &*word {
            "interface" => Kind::Interface,
            "enum" => Kind::Enum,
            _ => Kind::Class,
        };
        let at = if anonymous { i } else { i + 1 };
        // A class inside a function is as global as any other.
        let id = self.b.declare(0, kind, at);
        if anonymous {
            let at = self.b.start(i) as usize;
            self.line.1 += self.b.src[self.line.0..at.max(self.line.0)]
                .matches('\n')
                .count();
            self.line.0 = at.max(self.line.0);
            let line = self.line.1;
            self.b.sym(id).name = format!("class@{line}").into();
        } else {
            self.names.entry((0, self.b.text(at))).or_insert(id);
        }
        let full = (self.b.start(start), self.b.end(end - 1));
        let mut first = start;
        while self.b.is(first, "#[") {
            first = self.after(first);
        }
        let head = (self.b.start(first), self.b.end(open - 1));
        let s = self.b.sym(id);
        s.full = full;
        s.head = head;
        s.bases = bases;
        let name = s.name.clone();
        let span = (self.b.start(open), full.1);
        let parent = self.outer();
        let scope = self.b.type_scope(&name, span, parent);
        self.enter(end, scope, In::Class);
        self.open.last_mut().unwrap().symbol = Some(id);
        Some(open + 1)
    }
    /// Where the modifiers and attributes before a declaration begin.
    fn leading(&self, i: usize) -> usize {
        let mut start = i;
        while start > 0 && self.b.any(start - 1, &MODIFIERS) {
            start -= 1;
        }
        while start > 0 && self.b.is(start - 1, "]") {
            let m = self.b.mate[start - 1] as usize;
            if m >= start || !self.b.is(m, "#[") {
                break;
            }
            start = m;
        }
        start
    }
    /// The scope for a definition that does not see what surrounds it.
    fn outer(&self) -> u32 {
        self.class().map_or(0, |c| c.0)
    }

    /// A member of a class, or whatever stands in its place.
    fn member(&mut self, i: usize) -> usize {
        let mut k = i;
        while self.b.is(k, "#[") {
            k = self.after(k);
        }
        let first = k;
        while self.b.any(k, &MODIFIERS) {
            k += 1;
            if self.b.is(k, "(") {
                // `private(set)`
                k = self.after(k);
            }
        }
        let class = self.scope();
        match self.b.text(k).to_ascii_lowercase().as_str() {
            "use" => {
                let end = self.find(k + 1, &[";", "{"]);
                for t in k + 1..end {
                    if self.b.kind(t) != Some(Tk::Ident) {
                        continue;
                    }
                    if self.b.is(t + 1, "\\") || self.b.is(t - 1, "\\") {
                        self.path(t);
                    }
                    if !self.b.is(t + 1, "\\") {
                        let name = self.b.text(t).into();
                        if let Some(id) = self.open.last().unwrap().symbol {
                            self.b.sym(id).bases.push(name);
                        }
                    }
                }
                if !self.b.is(end, "{") {
                    return end + 1;
                }
                let close = self.after(end);
                for t in end..close {
                    // `a insteadof B; b as c;`
                    if self.b.kind(t) == Some(Tk::Ident) && !self.b.is(t - 1, "::") {
                        self.b.mark(t, Role::Ignore);
                    }
                }
                close
            }
            "const" => {
                self.constants(first, k);
                let end = self.find(k, &[";"]);
                self.enter(end, class, In::Value);
                k + 1
            }
            "case" if self.b.kind(k + 1) == Some(Tk::Ident) => {
                let end = self.find(k, &[";"]);
                let id = self.b.declare(class, Kind::EnumMember, k + 1);
                let full = (self.b.start(first), self.b.end(end.max(k + 2) - 1));
                let owner = self.class().map_or("".into(), |c| c.1);
                let s = self.b.sym(id);
                s.ty = owner;
                s.full = full;
                s.head = full;
                self.enter(end, class, In::Value);
                k + 2
            }
            "function" => self.function(k, i),
            _ => self.property(i, first, k),
        }
    }

    /// `private ?Foo $a = null, $b;`
    fn property(&mut self, start: usize, first: usize, k: usize) -> usize {
        let class = self.scope();
        let mut name = k;
        while name < self.b.len() && !self.b.text(name).starts_with('$') {
            let part = self.b.kind(name) == Some(Tk::Ident)
                || self.b.any(name, &["?", "|", "&", "\\", "(", ")"]);
            if !part {
                return k + 1;
            }
            if self.b.is(name + 1, "\\") || name > 0 && self.b.is(name - 1, "\\") {
                self.path(name);
            }
            name += 1;
        }
        let mut ty = self.type_name(k, name);
        if ty.is_empty() {
            ty = self.documented(self.b.start(start), "@var");
        }
        let end = self.find(name, &[";", "{"]);
        let full = (self.b.start(start), self.b.end(end.max(name + 1) - 1));
        let head = (self.b.start(first), full.1);
        let mut n = name;
        while n < end.max(name + 1) && self.b.text(n).starts_with('$') {
            let id = self.b.declare(class, Kind::Field, n);
            let key = (class, self.b.text(n).trim_start_matches('$'));
            self.names.entry(key).or_insert(id);
            if self.b.is(n + 1, "=") {
                let ty = self.infer(n + 2);
                self.types.note(id, ty);
            } else {
                self.types.note(id, Ty::Nothing);
            }
            let s = self.b.sym(id);
            s.full = full;
            s.head = head;
            s.ty = ty.clone();
            n = self.find(n + 1, &[",", ";", "{"]) + 1;
        }
        if self.b.is(end, "{") {
            // Hooks: `{ get => …; set($v) { … } }`
            let close = self.after(end);
            let span = (self.b.start(end), self.b.end(close - 1));
            let scope = self.b.scope(ScopeKind::Function, span, class);
            for t in end + 1..close {
                if self.b.any(t, &["get", "set"]) && !self.b.any(t - 1, &["->", "::"]) {
                    self.b.mark(t, Role::Ignore);
                }
            }
            self.enter(close, scope, In::Function);
            return end + 1;
        }
        self.enter(end, class, In::Value);
        name + 1
    }

    /// `function name(…): T { … }`, a closure, or `fn(…) => …`. Attributes and
    /// modifiers start at `start`.
    fn function(&mut self, i: usize, start: usize) -> usize {
        let arrow = self.b.text(i).eq_ignore_ascii_case("fn");
        let mut k = i + 1;
        if self.b.is(k, "&") {
            k += 1;
        }
        let name = (!arrow && self.b.kind(k) == Some(Tk::Ident)).then_some(k);
        let open = if name.is_some() { k + 1 } else { k };
        if !self.b.is(open, "(") {
            return i + 1;
        }
        let class = self.open.last().unwrap().kind == In::Class;
        let close = self.b.close(open);
        let mut after = close.min(self.b.len() - 1) + 1;
        let mut bound = HashMap::new();
        if self.b.is(after, "use") && self.b.is(after + 1, "(") && name.is_none() {
            let end = self.after(after + 1);
            for t in after + 2..end {
                if self.b.text(t).starts_with('$') {
                    // Declares it outside if it is only filled in here.
                    self.variable(t, true);
                    if let Some(id) = self.known(t) {
                        bound.insert(&self.b.text(t)[1..], id);
                    }
                }
            }
            after = end;
        }
        let stop = ["{", ";", "=>", "}", ")", ",", "?>"];
        let mut body = after;
        while body < self.b.len() && !self.b.any(body, &stop) {
            body = if self.b.is(body, "(") {
                self.after(body)
            } else {
                body + 1
            };
        }
        let end = match self.b.text(body) {
            "{" => self.after(body),
            // `fn() => fn() => …`: both end together.
            "=>" if arrow
                && self.b.is(i.max(1) - 1, "=>")
                && self.open.last().unwrap().kind == In::Arrow =>
            {
                self.open.last().unwrap().end
            }
            "=>" if arrow => self.find(body + 1, &[";", ",", ")", "]"]),
            _ => body,
        };
        let end = end.min(self.open.last().unwrap().end).max(open + 1);
        let last = self.b.end(end.min(self.b.len()) - 1);
        let mut first = start;
        while self.b.is(first, "#[") {
            first = self.after(first);
        }
        let mut symbol = None;
        if let Some(n) = name {
            let kind = match self.b.text(n) {
                "__construct" if class => Kind::Constructor,
                _ if class => Kind::Method,
                _ => Kind::Function,
            };
            // A function inside another one is as global as any other.
            let scope = if class { self.scope() } else { 0 };
            let mut ty: Box<str> = "".into();
            if self.b.is(after, ":") {
                // PHP's relative static return type refers to the called
                // class, unlike self. Keep its origin rather than storing
                // the declaring class. Composite forms are marked too,
                // but only the exact simple type can prove navigation.
                ty = if class
                    && (after + 1..body).any(|i| {
                        self.b.text(i).eq_ignore_ascii_case("static")
                            && !(self.b.is(i.saturating_sub(1), "\\") || self.b.is(i + 1, "\\"))
                    }) {
                    "static".into()
                } else {
                    self.type_name(after + 1, body)
                };
            }
            if ty.is_empty() {
                ty = self.documented(self.b.start(start), "@return");
            }
            let id = self.b.declare(scope, kind, n);
            let args = (self.b.end(open), self.b.start(close).max(self.b.end(open)));
            let head = (self.b.start(first), self.b.end(body.max(1) - 1));
            let full = (self.b.start(start), last.max(self.b.end(n)));
            let s = self.b.sym(id);
            s.full = full;
            s.head = (head.0, head.1.max(head.0));
            s.args = Some(args);
            s.ty = ty;
            symbol = Some(id);
        }
        let parent = match arrow || class {
            true => self.scope(),
            false => self.outer(),
        };
        let span = (self.b.start(open), last.max(self.b.end(open)));
        let scope = self.b.scope(ScopeKind::Function, span, parent);
        let owner = class.then(|| self.scope());
        self.params(open, close, scope, owner);
        let kind = if arrow { In::Arrow } else { In::Function };
        self.enter(end, scope, kind);
        let top = self.open.last_mut().unwrap();
        top.bound = bound;
        top.symbol = symbol;
        open + 1
    }

    fn params(&mut self, open: usize, close: usize, scope: u32, class: Option<u32>) {
        let mut lo = open + 1;
        let close = close.min(self.b.len());
        while lo < close {
            let mut hi = lo;
            while hi < close && !self.b.is(hi, ",") {
                hi = self.after(hi);
            }
            let hi = hi.min(close);
            let mut k = lo;
            while self.b.is(k, "#[") {
                k = self.after(k);
            }
            let first = k;
            while k < hi && self.b.any(k, &MODIFIERS) {
                k += 1;
                if self.b.is(k, "(") {
                    k = self.after(k);
                }
            }
            let promoted = k > first;
            let name = (k..hi).find(|&n| self.b.text(n).starts_with('$'));
            if let Some(n) = name {
                let mut z = n;
                while z > k && self.b.any(z - 1, &["&", "..."]) {
                    z -= 1;
                }
                let ty = if self.b.is(n - 1, "...") {
                    "array".into()
                } else {
                    self.type_name(k, z)
                };
                let full = (self.b.start(first), self.b.end(hi - 1));
                // The property comes first and stands for both.
                let kinds = [
                    class.filter(|_| promoted).map(|c| (c, Kind::Field)),
                    Some((scope, Kind::Parameter)),
                ];
                for (scope, kind) in kinds.into_iter().flatten() {
                    let id = self.b.declare(scope, kind, n);
                    let s = self.b.sym(id);
                    s.full = full;
                    s.head = full;
                    s.ty = ty.clone();
                    let key = (scope, self.b.text(n).trim_start_matches('$'));
                    self.names.entry(key).or_insert(id);
                    self.types.note(id, Ty::Unknown);
                }
            }
            lo = hi + 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code::testing::{goto, no_errors, outline, refs, robust, Project};
    #[test]
    fn static_double_strings_keep_escapes_and_interpolation_distinct() {
        for raw in [
            r#""abc""#,
            r#""with \" quote""#,
            r#""with \$value""#,
            r#""with \\ slash""#,
            r#""{\$name}""#,
        ] {
            assert!(static_double_quote(raw), "{raw}");
            let src = format!("<?php $v = {raw};");
            let f = parse(&src);
            let literals: Vec<_> = f
                .tokens
                .iter()
                .enumerate()
                .filter(|(_, t)| t.kind == Tk::Str)
                .map(|(i, _)| f.text(&src, i))
                .collect();
            assert_eq!(literals, [raw], "{src}");
            assert!(f.errors.is_empty(), "{src}: {:?}", f.errors);
        }
        for raw in [
            r#""$value""#,
            r#""${value}""#,
            r#""{$value}""#,
            r#""\\$name""#,
            r#""\n""#,
            r#""unterminated"#,
        ] {
            assert!(!static_double_quote(raw), "{raw}");
        }
        let large = format!("\"{}\"", "x".repeat(128 * 1024 + 1));
        assert!(static_double_quote(&large));
        goto(&[("a.php", "<?php $¤value = 1; echo \"$§value\";")]);
    }

    const SAMPLE: &str = r##"<?php

declare(strict_types=1);

namespace App\Models;

use App\Contracts\{HasName, Storable as StorableContract};
use App\Support\Collection;
use DateTimeImmutable;
use InvalidArgumentException;
use function App\Support\str_slug;
use const App\Support\MAX_ITEMS;

/**
 * A user of the system.
 */
#[Entity(table: 'users'), Cached]
final class User extends Model implements HasName, StorableContract, \JsonSerializable
{
    use Notifiable, SoftDeletes {
        Notifiable::send as protected sendNow;
        SoftDeletes::restore insteadof Notifiable;
    }

    public const string ROLE_ADMIN = 'admin', ROLE_USER = 'user';
    private const DEFAULTS = [
        'role' => self::ROLE_USER,
        'limit' => MAX_ITEMS * 2,
    ];

    /** @var Collection|null */
    protected $posts;
    private static ?self $instance = null;
    public ?string $email = null, $phone;
    private array $handlers = [];
    protected static int $count = 0;

    public string $fullName {
        get => "{$this->first} {$this->last}";
        set(string $value) {
            [$this->first, $this->last] = explode(' ', $value, 2);
        }
    }

    public function __construct(
        private readonly int $id,
        protected string $first = '',
        public string $last = "",
        #[SensitiveParameter] private ?Address $address = null,
        DateTimeImmutable $created = new DateTimeImmutable('now'),
        int ...$flags,
    ) {
        parent::__construct($id);
        $this->posts = new Collection();
        static::$count++;
        self::$instance ??= $this;
        if ($id < 0) {
            throw new InvalidArgumentException("Bad id: {$id}, $first[0] and ${last} \$x {$this->address?->city->name}");
        }
    }

    public static function instance(): static
    {
        return self::$instance ?? new static(0);
    }

    public static function create(array $data): self
    {
        ['first' => $first, 'last' => $last, 'tags' => [$tag, , $other]] = $data;
        $user = new self(id: count($data), first: $first, last: $last);
        foreach ($data['posts'] ?? [] as $key => ['title' => $title]) {
            $user->addPost(new Post($title, slug: str_slug($title)), $key);
        }
        return $user;
    }

    private function addPost(Post $post, int|string $key): void
    {
        $this->posts->push($post);
        $total = 0;
        $add = function (int $n) use (&$total, $key): int {
            $total += $n;
            return $total . $key;
        };
        $scale = fn(int $x): int => $x * $total;
        array_map(fn($p) => fn($q) => $p + $q + $total, [$add(1), $scale(2)]);
        usort($this->handlers, [$this, 'compare']);
        array_walk($this->handlers, [self::class, 'handle']);
    }

    public function compare(mixed $a, mixed $b): int { return $a <=> $b; }
    public static function handle() { static $calls = 0; global $config; return $config[$calls++]; }

    public function role(): Role
    {
        return match (true) {
            $this->id === 1, $this->email === 'root' => Role::Admin,
            default => Role::from(self::DEFAULTS['role']),
        };
    }

    abstract protected function list(): array;

    public function sql(string $table): string
    {
        $where = <<<SQL
            SELECT * FROM {$table}
            WHERE id = $this->id AND name = "{$this->first}" AND x = '$table[id]'
            SQL . ' LIMIT 1';
        $raw = <<<'TXT'
            {$not} $a $variable
        TXT;
        return $where . $raw . `ls $table`;
    }

    public function jsonSerialize(): array
    {
        $first = $this->first;
        $email = $this->email;
        return compact('first', "email") + ['x' => fn() => $this];
    }
}

enum Role: string implements HasLabel
{
    case Admin = 'admin';
    case User = 'user';
    const Default = self::User;

    public function label(): string
    {
        return ucfirst($this->value) . static::Default->name;
    }
}

trait Notifiable
{
    abstract function via(): array;
    public function send(string $message): void
    {
        $handler = new class($message) extends Handler implements Countable {
            private int $n = 1;
            public function __construct(public string $text) {}
            public function count(): int { return $this->n; }
        };
        $handler->count();
        try {
            $this->via();
        } catch (NetworkException | TimeoutException $e) {
            goto done;
        } catch (\Exception $error) {
            echo $error->getMessage(), PHP_EOL;
        } finally {
            unset($handler);
        }
        done:
        return;
    }
}

const VERSION = '1.0', BUILD = 7;
define('LEGACY', 12);
if (!function_exists('helper')) {
    function &helper(string $name, &$out = null, callable $f = null): ?User
    {
        preg_match('/x/', $name, $matches);
        $out = $matches[1];
        list($a, list(, $b)) = $out;
        return $GLOBALS['user'];
    }
}
$user = helper(name: 'x', f: strlen(...));
$prop = 'email';
echo $user?->$prop, $user->{$prop . 'x'}, User::{$prop}, $user::ROLE_ADMIN, (new User(1))->role()->label();
?>
<!DOCTYPE html>
<?php /* template */ foreach ($users as $i => $user): ?>
  <li class="{{ <?= $user->email ?>" onclick="f({"> <?php // note ?> it's
  <?php if ($i > 3): ?> (x <?php elseif ($i): ?> y) <?php else: ?> { <?php endif; endforeach ?>
</ul>
"##;

    #[test]
    fn declarations() {
        no_errors(Lang::Php, SAMPLE);
        robust(Lang::Php, SAMPLE);
        assert_eq!(
            outline(Lang::Php, SAMPLE),
            [
                "Module App\\Models",
                "Import HasName",
                "Import StorableContract",
                "Import Collection",
                "Import DateTimeImmutable",
                "Import InvalidArgumentException",
                "Import str_slug",
                "Import MAX_ITEMS",
                "Class User",
                "Constant User.ROLE_ADMIN: string",
                "Constant User.ROLE_USER: string",
                "Constant User.DEFAULTS: array",
                "Field User.posts: Collection",
                "Field User.instance: User",
                "Field User.email: string",
                "Field User.phone: string",
                "Field User.handlers: array",
                "Field User.count: int",
                "Field User.fullName: string",
                "Variable value",
                "Constructor User.__construct",
                "Field User.id: int",
                "Parameter id: int",
                "Field User.first: string",
                "Parameter first: string",
                "Field User.last: string",
                "Parameter last: string",
                "Field User.address: Address",
                "Parameter address: Address",
                "Parameter created: DateTimeImmutable",
                "Parameter flags: array",
                "Method User.instance: static",
                "Method User.create: User",
                "Parameter data: array",
                "Variable first",
                "Variable last",
                "Variable tag",
                "Variable other",
                "Variable user: User",
                "Variable key",
                "Variable title",
                "Method User.addPost: void",
                "Parameter post: Post",
                "Parameter key",
                "Variable total",
                "Variable add",
                "Parameter n: int",
                "Variable scale",
                "Parameter x: int",
                "Parameter p",
                "Parameter q",
                "Method User.compare: int",
                "Parameter a: mixed",
                "Parameter b: mixed",
                "Method User.handle",
                "Variable calls: int",
                "Method User.role: Role",
                "Method User.list: array",
                "Method User.sql: string",
                "Parameter table: string",
                "Variable where",
                "Variable raw: string",
                "Method User.jsonSerialize: array",
                "Variable first: User::first",
                "Variable email: User::email",
                "Enum Role",
                "EnumMember Role.Admin: Role",
                "EnumMember Role.User: Role",
                "Constant Role.Default",
                "Method Role.label: string",
                "Class Notifiable",
                "Method Notifiable.via: array",
                "Method Notifiable.send: void",
                "Parameter message: string",
                "Variable handler",
                "Class class@141",
                "Field class@141.n: int",
                "Constructor class@141.__construct",
                "Field class@141.text: string",
                "Parameter text: string",
                "Method class@141.count: int",
                "Variable e",
                "Variable error",
                "Constant VERSION: string",
                "Constant BUILD: int",
                "Constant LEGACY: int",
                "Function helper: User",
                "Parameter name: string",
                "Parameter out",
                "Parameter f: callable",
                "Variable matches",
                "Variable a",
                "Variable b",
                "Variable user",
                "Variable prop: string",
                "Variable users",
                "Variable i",
            ]
        );
    }

    fn php(marked: &str) {
        goto(&[("a.php", &format!("<?php\n{marked}"))]);
    }

    #[test]
    fn variables() {
        php("function f($¤x) { return $§x; }");
        php("$x = 1; function f() { $¤x = 2; return $§x; }");
        php("$¤x = 1; function f() { $x = 2; } echo $§x;");
        php("$¤x = 1; function f() { global $x; echo $§x; }");
        php("function f() { $¤x = 1; return fn($y) => $§x + $y; }");
        php("function f() { $x = 1; return fn($¤x) => $§x; }");
        php("function f() { $¤x = 1; return function() use ($x) { return fn() => $§x; }; }");
        php("function f() { $x = 1; return function() { $¤x = 2; return $§x; }; }");
        php("function f() { $g = function() use (&$¤o) { $o = 1; }; $g(); return $§o; }");
        php("function f($s) { preg_match('/a/', $s, $¤m); return $§m[1]; }");
        php("foreach ($a as $k => [$¤v, 'x' => $w]) { $§v; }");
        php("try {} catch (A | B $¤e) { $§e; }");
        php("function f() { static $¤n = 0; return ++$§n; }");
        php("$¤x = 'a'; $o->$§x;");
        php("$¤x = 'a'; echo \"a $§x[0] {$x}\";");
        php("$¤x = 'a'; echo \"a ${§x}\";");
        php("$x = 'a'; echo \"\\$§x {$ x}\", '$x';");
        php("$¤x = 'a'; echo <<<EOT\n  EOTX {$§x}\n  EOT . $x;");
        php("$x = 'a'; echo <<<'EOT'\n {$§x}\nEOT;");
        php("$¤x = 1; ?> <b>$x</b> <?= $§x ?>");
        php("$¤x = 1; // $x ?> it's <?php echo $§x;");
        php("$¤x = 1; # it's ' \n #[A('\"')] \n echo $§x;");
        php("function f($¤a) { return compact('§a', 'b'); }");
        let p = Project::new(&[(
            "a.php",
            "<?php function f(int $§n) { $g = fn() => $n; $h = function() use ($n) { return \"$n ${n} {$n}\"; }; return compact('n'); } $n = 1;",
        )]);
        assert_eq!(
            p.rename("$m").unwrap(),
            ["<?php function f(int $m) { $g = fn() => $m; $h = function() use ($m) { return \"$m ${m} {$m}\"; }; return compact('m'); } $n = 1;"]
        );
    }

    #[test]
    fn members() {
        php("class A { public $¤x; function f() { return $this->§x; } function x() {} }");
        php("class A { public $x; function f() { return $this->§x(); } function ¤x() {} }");
        php("class A { static $¤x; const x = 1; function f() { return self::$§x; } }");
        php("class A { static $x; const ¤X = 1; function f() { return static::§X; } }");
        php("class A { function __construct(private B $¤b) {} function f() { $this->§b; } }");
        php("class A { function __construct(private B $¤b) { $§b->x; } }");
        php("class A { function __construct(private B $b) { $b->§x; } } class B { var $¤x; }");
        php("class A { /** @var B|null */ private $b; function f() { $this->b->§x; } } class B { var $¤x; }");
        php("class A { private ?B $b; function f() { $c = $this->b; $c->§x; } } class B { var $¤x; }");
        php("class A { static function make(): static {} function ¤go() {} } $a = A::make(); $a->§go();");
        php("class A { static function make(): static {} function ¤go() {} } A::make()->§go();");
        php("class A { function ¤go() {} } (new A())->§go();");
        php("class A { function ¤go() {} } function f(): A {} $x = f(); $x->§go();");
        php("abstract class P { function ¤go() {} } class A extends P { function f() { parent::§go(); } function go() {} }");
        php("trait T { function ¤go() {} } class A { use T; function f() { $this->§go(); } }");
        php("interface ¤I {} class A implements B, §I {}");
        php("enum E: string { case ¤A = 'a'; function l() { return self::§A; } }");
        php("enum E { case A; function ¤l() {} } $e = E::A; $e->§l(); ");
        php("class ¤A { } $x = function(): ?§A { };");
        php("$o = new class { public $¤x; function f() { $this->§x; } };");
        php("class A { function f() { usort($a, [$this, '§cmp']); } function ¤cmp() {} }");
        php("class A { function ¤cmp() {} } $f = [A::class, '§cmp'];");
        php("class A { public string $n { get => $this->§m; } private $¤m; }");
        php("class A { function __construct(public int $¤x) {} } new A(§x: 1);");
        php("class A { function __construct(int $¤x) {} } new A(§x: 1);");
        php("function f($a, $¤b) {} f(1, §b: $b ? c : d);");
        let p = Project::new(&[
            (
                "a.php",
                "<?php class A { function __construct(public int $x) { $§x = 1; } }",
            ),
            ("b.php", "<?php $a = new A(x: 1); echo $a->x, $a->x();"),
        ]);
        assert_eq!(
            p.rename("y").unwrap(),
            [
                "<?php class A { function __construct(public int $y) { $y = 1; } }",
                "<?php $a = new A(y: 1); echo $a->y, $a->x();"
            ]
        );
        let p = Project::new(&[(
            "a.php",
            "<?php class A { public $x; private $y; function f() {} function g() { $this->§ } }",
        )]);
        assert_eq!(p.labels(), ["x", "y", "f", "g"]);
        let p = Project::new(&[("a.php", "<?php function f($alpha) { $beta = 1; $§ }")]);
        assert_eq!(p.labels(), ["alpha", "beta"]);
    }

    #[test]
    fn namespaces() {
        goto(&[
            (
                "a.php",
                "<?php namespace X; use App\\Models\\User; new §User;",
            ),
            ("m.php", "<?php namespace App\\Models; class ¤User {}"),
            ("n.php", "<?php namespace App\\Http; class User {}"),
        ]);
        goto(&[
            ("a.php", "<?php namespace App\\Models; new §User;"),
            ("m.php", "<?php namespace App\\Models; class ¤User {}"),
            ("n.php", "<?php namespace App\\Http; class User {}"),
        ]);
        goto(&[
            (
                "a.php",
                "<?php use App\\{Models\\User as U, Http}; §U::x();",
            ),
            ("m.php", "<?php namespace App\\Models; class ¤User {}"),
        ]);
        goto(&[
            ("a.php", "<?php use function App\\run; §run();"),
            ("m.php", "<?php namespace App; function ¤run() {}"),
        ]);
        // Somebody else's class is not ours of the same name.
        goto(&[
            ("a.php", "<?php use Vendor\\¤User; new §User;"),
            ("m.php", "<?php namespace App; class User {}"),
        ]);
        goto(&[(
            "a.php",
            "<?php namespace App; class Exception extends \\§Exception {}",
        )]);
        refs(&[
            ("a.php", "<?php namespace App; class ¤§User {} new ¤User;"),
            (
                "b.php",
                "<?php use App\\¤User as ¤U; new ¤U; function f(\\App\\¤User $user) {}",
            ),
            ("c.php", "<?php namespace Other; class User {} new User;"),
        ]);
    }

    #[test]
    fn deep_nesting() {
        for unit in [
            "(",
            "[",
            "{",
            "\"{$a",
            "fn() => ",
            "function() {",
            "new class {",
            "$a = ",
            "$a->b",
            "#[",
            "`${",
            "class A { function f() {",
            "use A\\{",
            "[$a",
            "<<<A\n{$a",
            "'",
            "?><?php ",
        ] {
            for n in [1000, 100_000] {
                let _ = parse(&format!("<?php {}", unit.repeat(n)));
            }
        }
    }
}
