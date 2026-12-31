//! Declarations of JavaScript, TypeScript and JSX.
use super::{
    jslex::{lex, Lexed},
    minified,
};
use crate::code::model::{Builder, File, Kind, Role, ScopeKind, Span, Tk, NONE};
use crate::scan::Lang;
use std::collections::{HashMap, HashSet};

pub const KEYWORDS: &[&str] = &[
    "await",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "debugger",
    "default",
    "delete",
    "do",
    "else",
    "enum",
    "export",
    "extends",
    "false",
    "finally",
    "for",
    "function",
    "if",
    "import",
    "in",
    "instanceof",
    "let",
    "new",
    "null",
    "return",
    "super",
    "switch",
    "this",
    "throw",
    "true",
    "try",
    "typeof",
    "var",
    "void",
    "while",
    "with",
    "yield",
];
pub const BUILTINS: &[&str] = &[
    "AbortController",
    "Array",
    "ArrayBuffer",
    "DataView",
    "TextDecoder",
    "TextEncoder",
    "Int8Array",
    "Uint8ClampedArray",
    "Int16Array",
    "Uint16Array",
    "Int32Array",
    "Uint32Array",
    "Float32Array",
    "Float64Array",
    "BigInt64Array",
    "BigUint64Array",
    "BigInt",
    "Blob",
    "File",
    "FileReader",
    "Response",
    "Request",
    "Headers",
    "ReadableStream",
    "WritableStream",
    "TransformStream",
    "AbortSignal",
    "Boolean",
    "Date",
    "Error",
    "Event",
    "FormData",
    "Function",
    "HTMLElement",
    "Infinity",
    "Intl",
    "JSON",
    "Map",
    "Math",
    "NaN",
    "Number",
    "Object",
    "Partial",
    "Pick",
    "Omit",
    "Promise",
    "Proxy",
    "RangeError",
    "Readonly",
    "Record",
    "Required",
    "Exclude",
    "Extract",
    "NonNullable",
    "Awaited",
    "Parameters",
    "ReturnType",
    "InstanceType",
    "ConstructorParameters",
    "ThisParameterType",
    "OmitThisParameter",
    "Uppercase",
    "Lowercase",
    "Capitalize",
    "Uncapitalize",
    "Reflect",
    "RegExp",
    "Set",
    "String",
    "Symbol",
    "SyntaxError",
    "TypeError",
    "ReferenceError",
    "URIError",
    "EvalError",
    "AggregateError",
    "URL",
    "URLSearchParams",
    "Uint8Array",
    "WeakMap",
    "WeakSet",
    "abstract",
    "any",
    "arguments",
    "as",
    "async",
    "boolean",
    "clearInterval",
    "clearTimeout",
    "console",
    "constructor",
    "decodeURIComponent",
    "declare",
    "document",
    "encodeURIComponent",
    "exports",
    "fetch",
    "from",
    "globalThis",
    "implements",
    "infer",
    "interface",
    "isNaN",
    "isFinite",
    "keyof",
    "localStorage",
    "module",
    "namespace",
    "never",
    "number",
    "of",
    "parseFloat",
    "parseInt",
    "private",
    "process",
    "protected",
    "public",
    "queueMicrotask",
    "readonly",
    "require",
    "requestAnimationFrame",
    "satisfies",
    "setInterval",
    "setTimeout",
    "static",
    "string",
    "structuredClone",
    "type",
    "undefined",
    "unknown",
    "window",
    "navigator",
    "location",
    "performance",
    "sessionStorage",
    "matchMedia",
    "cancelAnimationFrame",
];
const MODIFIERS: &[&str] = &[
    "public",
    "private",
    "protected",
    "static",
    "abstract",
    "override",
    "readonly",
    "declare",
    "async",
    "accessor",
    "get",
    "set",
    "in",
    "out",
];
/// Statements never start inside an expression: it is unfinished.
const STATEMENTS: &[&str] = &[
    "break", "case", "catch", "const", "continue", "debugger", "do", "else", "export", "finally",
    "for", "if", "let", "return", "switch", "throw", "try", "var", "while", "with",
];

/// Beyond this nesting, code is skipped. Every level of any construct counts.
const DEPTH: u32 = 160;
/// Stands for a member whose declaration is still to come.
const RESERVED: usize = usize::MAX;

pub fn parse(lang: Lang, src: &str) -> File {
    let mut lexed = Lexed::default();
    lex(src, 0, lang == Lang::Jsx, &mut lexed);
    let mut js = Js::new(src, lang, lexed);
    let n = js.b.len();
    if !minified(src) {
        js.program(0, n);
    }
    js.settle();
    js.b.finish()
}

/// Where a piece of code stands.
#[derive(Clone, Copy)]
pub struct At {
    pub scope: u32,
    /// The scope that `var` belongs to.
    fun: u32,
    /// The scope with the members of `this`, if known.
    this: u32,
    /// Between `?` and `:`, where a colon does not announce a type.
    choice: bool,
    depth: u32,
}

impl At {
    fn deeper(self) -> Self {
        Self {
            depth: self.depth + 1,
            ..self
        }
    }
    fn within(self, scope: u32) -> Self {
        Self {
            scope,
            choice: false,
            ..self.deeper()
        }
    }
}

/// What `null`, `""` or `[]` says about a value that may change later.
fn first_value(ty: &str) -> bool {
    matches!(ty, "string" | "number" | "boolean" | "Array" | "RegExp")
}

struct Callable {
    next: usize,
    args: Span,
    head: u32,
    ty: Box<str>,
}

#[derive(PartialEq)]
enum What {
    Plain,
    Object,
    Function,
    Class,
}

/// The right-hand side of a declaration or assignment.
struct Value {
    next: usize,
    what: What,
    ty: Box<str>,
    args: Option<Span>,
    /// Where the part ends that is worth showing.
    head: u32,
    bases: Vec<Box<str>>,
}

pub struct Js<'a> {
    pub b: Builder<'a>,
    elements: HashMap<u32, u32>,
    holes: HashSet<u32>,
    /// What each scope declares.
    known: HashMap<(u32, &'a str), usize>,
    /// Scopes for the members of a symbol: a class or an object. They are
    /// empty spans, so that no code inside sees members as plain names.
    homes: HashMap<usize, u32>,
    /// The same for types declared elsewhere: `Array.prototype.last = …`.
    foreign: HashMap<&'a str, u32>,
    owners: HashMap<String, u32>,
    /// What `module.exports` holds; it has no names in this file.
    exports: u32,
}

impl<'a> Js<'a> {
    pub fn new(src: &'a str, lang: Lang, lexed: Lexed) -> Self {
        let mut b = Builder::new(src, lang, lexed.tokens, KEYWORDS);
        for (at, role) in lexed.roles {
            let i = b.toks.partition_point(|t| t.start < at);
            b.mark(i, role);
        }
        let exports = b.type_scope("", (0, 0), 0);
        Self {
            b,
            elements: lexed.elements,
            holes: lexed.holes,
            known: HashMap::new(),
            homes: HashMap::new(),
            foreign: HashMap::new(),
            owners: HashMap::new(),
            exports,
        }
    }
    /// Statements at the top level of a file or script.
    pub fn program(&mut self, lo: usize, hi: usize) {
        let at = At {
            scope: 0,
            fun: 0,
            this: NONE,
            choice: false,
            depth: 0,
        };
        self.body(lo, hi, at);
    }
    /// Code in an attribute, which runs in a function of its own.
    pub fn handler(&mut self, lo: usize, hi: usize, span: Span) {
        let scope = self.b.scope(ScopeKind::Function, span, 0);
        let at = At {
            scope,
            fun: scope,
            this: NONE,
            choice: false,
            depth: 0,
        };
        self.body(lo, hi, at);
    }
    /// Finish what needs the whole file. Types `f()` become what `f` returns
    /// where that is known here.
    pub fn settle(&mut self) {
        // `module.exports = function f() {}` next to another `f`.
        let name = self.b.file.default_export.clone();
        if let Some(&id) = self.known.get(&(self.exports, &*name)) {
            if self.known.contains_key(&(0, &*name)) && self.b.file.symbols[id].import.is_none() {
                self.b.sym(id).name = "default".into();
                self.b.file.default_export = "default".into();
            }
        }
        // In unfinished code a scope may begin where its parent ended.
        for i in 1..self.b.file.scopes.len() {
            let (span, parent) = (self.b.file.scopes[i].span, self.b.file.scopes[i].parent);
            let (a, b) = self.b.file.scopes[parent as usize].span;
            self.b.file.scopes[i].span = (span.0.clamp(a, b), span.1.clamp(a, b));
        }
        for id in 0..self.b.file.symbols.len() {
            let s = &self.b.file.symbols[id];
            let Some(f) = s.ty.strip_suffix("()") else {
                continue;
            };
            let found = self.find(s.scope, f).map(|f| &self.b.file.symbols[f]);
            let ty = match found {
                Some(f) if f.import.as_ref().is_some_and(|i| *i.name == *f.name) => continue,
                Some(f) if f.kind == Kind::Function && !f.ty.ends_with("()") => f.ty.clone(),
                _ => "".into(),
            };
            self.b.sym(id).ty = ty;
        }
    }

    // ----- helpers -------------------------------------------------------

    fn is(&self, i: usize, s: &str) -> bool {
        self.b.is(i, s)
    }
    fn any(&self, i: usize, options: &[&str]) -> bool {
        self.b.any(i, options)
    }
    fn text(&self, i: usize) -> &'a str {
        self.b.text(i)
    }
    fn start(&self, i: usize) -> u32 {
        self.b.start(i)
    }
    fn close(&self, i: usize, hi: usize) -> usize {
        self.b.close(i).min(hi)
    }
    /// End of token `i`, or of the last one before `hi`.
    fn upto(&self, i: usize, hi: usize) -> u32 {
        self.b.end(i.min(hi.max(1) - 1))
    }
    /// Any word, reserved or not.
    fn word(&self, i: usize) -> bool {
        self.b.kind(i) == Some(Tk::Ident)
    }
    fn string(&self, i: usize) -> bool {
        self.b.kind(i) == Some(Tk::Str)
    }
    /// The contents of a plain string literal.
    fn unquoted(&self, i: usize) -> &'a str {
        if self.string(i) {
            self.text(i).trim_matches(['"', '\'', '`'])
        } else {
            ""
        }
    }
    fn key(&self, i: usize) -> bool {
        matches!(self.b.kind(i), Some(Tk::Ident | Tk::Str | Tk::Number))
    }
    /// Past token `i` and, for a bracket, everything in it.
    fn over(&self, i: usize, hi: usize) -> usize {
        if self.any(i, &["(", "[", "{", "${"]) {
            self.close(i, hi) + 1
        } else {
            i + 1
        }
    }
    /// A scope from `start` on; `fit` sets its end once it is known.
    fn open(&mut self, kind: ScopeKind, start: u32, parent: u32) -> u32 {
        let (from, end) = self.b.file.scopes[parent as usize].span;
        self.b.scope(kind, (start.clamp(from, end), end), parent)
    }
    fn open_type(&mut self, owner: &str, start: u32, parent: u32) -> u32 {
        let id = self.open(ScopeKind::Type, start, parent);
        self.b.file.scopes[id as usize].owner = owner.into();
        id
    }
    fn fit(&mut self, scope: u32, end: u32) {
        let span = &mut self.b.file.scopes[scope as usize].span;
        span.1 = end.clamp(span.0, span.1);
    }
    fn find(&self, mut scope: u32, name: &str) -> Option<usize> {
        while scope != NONE {
            if let Some(&id) = self.known.get(&(scope, name)) {
                if id != RESERVED {
                    return Some(id);
                }
            }
            scope = self.b.file.scopes[scope as usize].parent;
        }
        None
    }
    fn shared(&self, scope: u32) -> bool {
        matches!(
            self.b.file.scopes[scope as usize].kind,
            ScopeKind::File | ScopeKind::Type
        )
    }
    /// Declare a name that may occur several times, such as an overload.
    fn declare(&mut self, scope: u32, kind: Kind, i: usize) -> usize {
        let id = self.b.declare(scope, kind, i);
        self.known.entry((scope, self.text(i))).or_insert(id);
        id
    }
    /// Declare a variable unless the scope already has it.
    fn bind(&mut self, scope: u32, kind: Kind, i: usize) -> Option<usize> {
        if self.known.contains_key(&(scope, self.text(i))) {
            return None;
        }
        Some(self.declare(scope, kind, i))
    }
    /// Declare a member. The name of a quoted one includes its quotes, for
    /// nothing refers to it by a plain identifier.
    fn member(&mut self, home: u32, kind: Kind, i: usize) -> Option<usize> {
        if home == NONE {
            if self.word(i) {
                self.b.mark(i, Role::Ignore);
            }
            return None;
        }
        (self.word(i) || self.string(i)).then(|| self.declare(home, kind, i))
    }
    /// The scope for the members of a symbol. Its owner is the name of the
    /// type; for objects, a name that is unique in the file.
    fn home(&mut self, id: usize) -> u32 {
        if let Some(&home) = self.homes.get(&id) {
            return home;
        }
        let s = &self.b.file.symbols[id];
        let mut owner = s.name.to_string();
        if !s.kind.is_type() {
            if !s.container.is_empty() {
                owner = format!("{}.{owner}", s.container);
            }
            owner = self.unique(owner);
        }
        let s = &self.b.file.symbols[id];
        let (parent, at) = (s.scope, s.at.0);
        let home = self.empty_scope(&owner, at, parent);
        self.homes.insert(id, home);
        home
    }
    fn unique(&mut self, owner: String) -> String {
        let n = self.owners.entry(owner.clone()).or_insert(0);
        *n += 1;
        if *n > 1 {
            format!("{owner}#{n}")
        } else {
            owner
        }
    }
    fn empty_scope(&mut self, owner: &str, at: u32, parent: u32) -> u32 {
        let span = self.b.file.scopes[parent as usize].span;
        let at = at.clamp(span.0, span.1);
        self.b.type_scope(owner, (at, at), parent)
    }
    fn owner(&self, home: u32) -> Box<str> {
        self.b.file.scopes[home as usize].owner.clone()
    }
    /// A place where `this` is not what it is outside: in a plain function.
    fn without_this(&mut self, at: At, start: u32) -> At {
        if at.this == NONE {
            return at;
        }
        let scope = self.open_type("?", start, at.scope);
        At {
            scope,
            this: NONE,
            ..at
        }
    }
    /// A place where `this` has the members in `home`.
    fn with_this(&mut self, at: At, home: u32, start: u32) -> At {
        let owner = self.owner(home);
        if owner.is_empty() {
            return self.without_this(at, start);
        }
        let scope = self.open_type(&owner, start, at.scope);
        At {
            scope,
            this: home,
            ..at
        }
    }
    /// Record what was found out about a declaration that starts at `start`.
    fn describe(&mut self, id: usize, start: u32, v: Value, end: u32) {
        let s = self.b.sym(id);
        s.full = (start.min(s.at.0), end.max(s.at.1));
        s.head = (s.full.0, v.head.clamp(s.at.1, s.full.1));
        s.args = v.args;
        s.bases = v.bases;
        if s.ty.is_empty() {
            s.ty = v.ty;
        }
        match v.what {
            What::Function if matches!(s.kind, Kind::Field) => s.kind = Kind::Method,
            What::Function if !s.kind.is_type() && s.kind != Kind::Method => {
                s.kind = Kind::Function
            }
            What::Class => {
                s.kind = Kind::Class;
                s.ty = "".into();
            }
            _ => {}
        }
    }
    fn link(&mut self, i: usize) {
        let module = self.unquoted(i);
        if !module.is_empty() {
            let span = (self.start(i), self.b.end(i));
            self.b.file.links.push((span, module.into()));
        }
    }
    fn import_symbol(&mut self, scope: u32, i: usize, module: &str, name: &str) -> usize {
        let id = self.b.import(scope, i, module, name);
        self.known.entry((scope, self.text(i))).or_insert(id);
        id
    }

    // ----- statements ----------------------------------------------------

    fn body(&mut self, lo: usize, hi: usize, at: At) {
        let mut i = lo;
        while i < hi {
            i = self.statement(i, hi, at).max(i + 1);
        }
    }
    /// `{ … }` with its own scope.
    fn block(&mut self, i: usize, hi: usize, at: At) -> usize {
        let end = self.close(i, hi);
        let scope = self.open(ScopeKind::Block, self.start(i), at.scope);
        self.body(i + 1, end, at.within(scope));
        self.fit(scope, self.upto(end, hi));
        end + 1
    }
    fn statement(&mut self, i: usize, hi: usize, at: At) -> usize {
        self.statement_from(i, self.start(i), hi, at.deeper())
    }
    /// The statement at `i`, whose modifiers begin at the offset `start`.
    fn statement_from(&mut self, i: usize, start: u32, hi: usize, at: At) -> usize {
        if i >= hi {
            return i;
        }
        if at.depth > DEPTH {
            return self.over(i, hi);
        }
        if !self.word(i) {
            return match self.text(i) {
                "{" => self.block(i, hi, at),
                ";" => i + 1,
                "@" => {
                    let mut k = i;
                    while self.is(k, "@") && k < hi {
                        k = self.decorator(k, hi, at);
                    }
                    if self.any(k, &["class", "abstract", "export"]) {
                        self.statement_from(k, start, hi, at)
                    } else {
                        k
                    }
                }
                _ => self.expression(i, hi, at),
            };
        }
        let same_line = !self.b.newline_before(i + 1);
        let named = same_line && self.b.ident(i + 1);
        match self.text(i) {
            "import" if !self.any(i + 1, &["(", "."]) => self.import(i, hi, at),
            "export" => self.export(i, start, hi, at),
            "function" => self.function_statement(i, start, hi, at),
            "async" if same_line && self.is(i + 1, "function") => {
                self.function_statement(i, start, hi, at)
            }
            "class" => self.class_statement(i, start, hi, at),
            "abstract" if self.is(i + 1, "class") => self.class_statement(i + 1, start, hi, at),
            "const" if self.is(i + 1, "enum") => self.enumeration(i + 1, start, hi, at),
            "var" | "const" => self.variables(i, start, hi, at),
            "let" if self.b.ident(i + 1) || self.any(i + 1, &["[", "{"]) => {
                self.variables(i, start, hi, at)
            }
            "using" if named && self.any(i + 2, &["=", "of"]) => self.variables(i, start, hi, at),
            "await" if self.is(i + 1, "using") && self.b.ident(i + 2) => {
                self.variables(i + 1, start, hi, at)
            }
            "enum" if self.word(i + 1) => self.enumeration(i, start, hi, at),
            "type" if named && self.any(i + 2, &["=", "<"]) => self.alias(i, start, hi, at),
            "interface" if named && self.any(i + 2, &["{", "<", "extends"]) => {
                self.interface(i, start, hi, at)
            }
            "namespace" | "module"
                if named && self.any(i + 2, &["{", "."])
                    || same_line && self.string(i + 1) && self.is(i, "module") =>
            {
                self.namespace(i, start, hi, at)
            }
            "global" if self.is(i + 1, "{") && i > 0 && self.is(i - 1, "declare") => {
                let end = self.close(i + 1, hi);
                self.body(i + 2, end, at);
                end + 1
            }
            "declare" if same_line && self.word(i + 1) => self.statement_from(i + 1, start, hi, at),
            "if" => {
                let mut i = i;
                loop {
                    i = self.header(i, hi, at);
                    i = self.statement(i, hi, at);
                    if !self.is(i, "else") || i >= hi {
                        return i;
                    }
                    if !self.is(i + 1, "if") {
                        return self.statement(i + 1, hi, at);
                    }
                    i += 1;
                }
            }
            "while" | "with" => {
                let k = self.header(i, hi, at);
                self.statement(k, hi, at)
            }
            "do" => {
                let k = self.statement(i + 1, hi, at);
                if self.is(k, "while") && k < hi {
                    self.header(k, hi, at)
                } else {
                    k
                }
            }
            "switch" => {
                let k = self.header(i, hi, at);
                if self.is(k, "{") && k < hi {
                    self.block(k, hi, at)
                } else {
                    k
                }
            }
            "case" => {
                let k = self.expr(i + 1, hi, at, true);
                k + usize::from(self.is(k, ":") && k < hi)
            }
            "default" if self.is(i + 1, ":") => {
                self.b.mark(i, Role::Ignore);
                i + 2
            }
            "for" => self.for_loop(i, hi, at),
            "try" => {
                let mut k = self.statement(i + 1, hi, at);
                if self.is(k, "catch") && k < hi {
                    k = self.catch(k, hi, at);
                }
                if self.is(k, "finally") && k < hi {
                    k = self.statement(k + 1, hi, at);
                }
                k
            }
            "catch" if self.any(i + 1, &["(", "{"]) => self.catch(i, hi, at),
            "return" | "throw" => {
                if self.b.newline_before(i + 1) {
                    i + 1
                } else {
                    self.expression(i + 1, hi, at)
                }
            }
            "break" | "continue" => {
                if !named {
                    return i + 1;
                }
                self.b.mark(i + 1, Role::Ignore);
                i + 2
            }
            "else" | "finally" | "debugger" => i + 1,
            _ if self.is(i + 1, ":") => {
                self.b.mark(i, Role::Ignore);
                self.statement(i + 2, hi, at)
            }
            _ => self.expression(i, hi, at),
        }
    }
    /// An expression and the semicolon after it.
    fn expression(&mut self, i: usize, hi: usize, at: At) -> usize {
        let k = self.expr(i, hi, at, true);
        k + usize::from(self.is(k, ";") && k < hi)
    }
    /// The parentheses after `if` or `while`.
    fn header(&mut self, i: usize, hi: usize, at: At) -> usize {
        if !self.is(i + 1, "(") || i + 1 >= hi {
            return i + 1;
        }
        let end = self.close(i + 1, hi);
        self.exprs(i + 2, end, at);
        end + 1
    }
    fn for_loop(&mut self, i: usize, hi: usize, at: At) -> usize {
        let open = i + 1 + usize::from(self.is(i + 1, "await"));
        if !self.is(open, "(") || open >= hi {
            return open;
        }
        let end = self.close(open, hi);
        let scope = self.open(ScopeKind::Block, self.start(i), at.scope);
        let at = at.within(scope);
        let mut k = open + 1;
        if self.any(k, &["var", "let", "const"])
            || self.is(k, "using") && self.b.ident(k + 1) && !self.is(k + 1, "of")
        {
            k = self.variables(k, self.start(k), end, at);
            k += usize::from(self.any(k, &["of", "in", ";"]));
        } else if self.is(k, "await") && self.is(k + 1, "using") {
            k = self.variables(k + 1, self.start(k), end, at);
            k += usize::from(self.is(k, "of"));
        }
        self.exprs(k, end, at);
        let next = self.statement(end + 1, hi, at);
        self.fit(scope, self.upto(next.max(1) - 1, hi));
        next
    }
    fn catch(&mut self, i: usize, hi: usize, at: At) -> usize {
        let scope = self.open(ScopeKind::Block, self.start(i), at.scope);
        let at = at.within(scope);
        let mut k = i + 1;
        if self.is(k, "(") {
            let end = self.close(k, hi);
            let n = self.pattern(k + 1, end, Kind::Parameter, scope, at, None);
            if self.is(n, ":") && n < end {
                self.typ(n + 1, end, at, None);
            }
            k = end + 1;
        }
        let mut end = k;
        if self.is(k, "{") && k < hi {
            end = self.close(k, hi);
            self.body(k + 1, end, at);
            end += 1;
        }
        self.fit(scope, self.upto(end.max(1) - 1, hi));
        end
    }
    fn decorator(&mut self, i: usize, hi: usize, at: At) -> usize {
        let mut k = i + 1;
        if self.is(k, "(") {
            let end = self.close(k, hi);
            self.exprs(k + 1, end, at);
            return end + 1;
        }
        while self.word(k) && self.is(k + 1, ".") {
            k += 2;
        }
        k += 1;
        if self.is(k, "(") && k < hi && !self.b.newline_before(k) {
            let end = self.close(k, hi);
            self.exprs(k + 1, end, at);
            k = end + 1;
        }
        k
    }

    // ----- modules -------------------------------------------------------

    /// The string after `from`, for an import or export at `i`.
    fn source(&self, i: usize, hi: usize) -> Option<usize> {
        let mut k = i + 1;
        while k < hi && !self.is(k, ";") {
            if self.is(k, "from") && self.string(k + 1) {
                return Some(k + 1);
            }
            if !self.word(k) && !self.any(k, &["{", ",", "*"]) {
                return None;
            }
            k = self.over(k, hi);
        }
        None
    }
    /// The names in `{ a, b as c, type d }`: each with its alias.
    fn specifiers(&self, open: usize, hi: usize) -> Vec<(usize, Option<usize>)> {
        let end = self.close(open, hi);
        let mut out = Vec::new();
        let mut k = open + 1;
        while k < end {
            let mut n = k;
            while n < end && !self.is(n, ",") {
                n += 1;
            }
            let len = n - k;
            if self.is(k, "type") && (len == 2 || len == 4 || len == 3 && !self.is(k + 1, "as")) {
                k += 1;
            }
            if self.key(k) && k < n {
                let alias = self.is(k + 1, "as") && self.word(k + 2) && k + 2 < n;
                out.push((k, alias.then_some(k + 2)));
            }
            k = n + 1;
        }
        out
    }
    /// Past the module string at `i` and `with { type: "json" }`.
    fn after_source(&self, i: usize, hi: usize) -> usize {
        let mut k = i + 1;
        if self.any(k, &["with", "assert"]) && self.is(k + 1, "{") && !self.b.newline_before(k) {
            k = self.close(k + 1, hi) + 1;
        }
        k + usize::from(self.is(k, ";") && k < hi)
    }
    fn import(&mut self, i: usize, hi: usize, at: At) -> usize {
        if self.string(i + 1) {
            self.link(i + 1);
            return self.after_source(i + 1, hi);
        }
        let mut k = i + 1;
        if self.any(k, &["type", "defer", "source"])
            && (self.any(k + 1, &["{", "*"])
                || self.b.ident(k + 1) && (!self.is(k + 1, "from") || self.is(k + 2, "from")))
        {
            k += 1;
        }
        // `import a = require("m")` or `import a = b.c`
        if self.b.ident(k) && self.is(k + 1, "=") {
            let id = if let Some((module, name, next)) = self.require(k + 2, hi) {
                let id = self.import_symbol(at.scope, k, module, name);
                k = next;
                id
            } else {
                let id = self.declare(at.scope, Kind::Variable, k);
                k = self.expr(k + 2, hi, at, false);
                id
            };
            let head = (self.start(i), self.upto(k.max(1) - 1, hi));
            self.b.sym(id).head = head;
            return k;
        }
        let source = self.source(i, hi);
        // Unfinished; no module has this name.
        let module = source.map_or("?", |s| self.unquoted(s));
        let first = self.b.file.symbols.len();
        let stop = source.map_or(hi, |s| s - 1);
        while k < stop {
            match self.text(k) {
                "," => k += 1,
                "*" if self.is(k + 1, "as") && self.b.ident(k + 2) => {
                    self.import_symbol(at.scope, k + 2, module, "");
                    k += 3;
                }
                "{" => {
                    for (name, alias) in self.specifiers(k, hi) {
                        let original = if self.string(name) {
                            self.unquoted(name)
                        } else {
                            self.text(name)
                        };
                        if let Some(alias) = alias {
                            let id = self.import_symbol(at.scope, alias, module, original);
                            if self.word(name) {
                                self.b.alias_of(name, id);
                            }
                        } else if self.b.ident(name) {
                            self.import_symbol(at.scope, name, module, original);
                        }
                    }
                    k = self.close(k, hi) + 1;
                }
                _ if self.b.ident(k) => {
                    self.import_symbol(at.scope, k, module, "default");
                    k += 1;
                }
                _ => break,
            }
            if source.is_none() && self.b.newline_before(k) {
                break;
            }
        }
        let end = source.unwrap_or(k.max(1) - 1);
        let head = (self.start(i), self.upto(end, hi));
        for s in &mut self.b.file.symbols[first..] {
            s.head = head;
        }
        match source {
            Some(s) => {
                self.link(s);
                self.after_source(s, hi)
            }
            None => k,
        }
    }
    /// `require("m")`, `require("m").name` or `await import("m")` making up a
    /// whole expression: the module, the name in it, and what follows.
    fn require(&self, i: usize, hi: usize) -> Option<(&'a str, &'a str, usize)> {
        let wait = self.is(i, "await");
        let k = i + usize::from(wait);
        if !(self.is(k, "require") && !wait || self.is(k, "import") && wait)
            || !self.is(k + 1, "(")
            || !self.string(k + 2)
            || !self.is(k + 3, ")")
        {
            return None;
        }
        let module = self.unquoted(k + 2);
        if module.contains("${") {
            return None;
        }
        if !wait && self.is(k + 4, ".") && self.word(k + 5) && self.ends(k + 6, hi) {
            return Some((module, self.text(k + 5), k + 6));
        }
        // What `module.exports` is assigned counts as the default export.
        let name = if wait { "" } else { "default" };
        self.ends(k + 4, hi).then_some((module, name, k + 4))
    }

    /// Declare what stands for a default export without a name of its own.
    fn default_symbol(&mut self, i: usize, kind: Kind) -> usize {
        let id = self.b.declare(0, kind, i);
        self.b.sym(id).name = "default".into();
        self.b.file.default_export = "default".into();
        id
    }
    fn export(&mut self, i: usize, start: u32, hi: usize, at: At) -> usize {
        let mut k = i + 1;
        if self.is(k, "default") {
            return self.export_default(k, start, hi, at);
        }
        if self.is(k, "=") {
            return self.export_whole(k, i, start, hi, at);
        }
        if self.is(k, "type") && self.any(k + 1, &["{", "*"]) {
            k += 1;
        }
        let source = self.source(i, hi);
        let module = source.map_or("", |s| self.unquoted(s));
        match self.text(k) {
            "*" => {
                let Some(s) = source else { return k + 1 };
                if self.is(k + 1, "as") && self.word(k + 2) {
                    self.import_symbol(self.exports, k + 2, module, "");
                } else {
                    self.b.file.globs.push(module.into());
                }
                self.link(s);
                self.after_source(s, hi)
            }
            "{" => {
                for (name, alias) in self.specifiers(k, hi) {
                    let original = if self.string(name) {
                        self.unquoted(name)
                    } else {
                        self.text(name)
                    };
                    let shown = alias.unwrap_or(name);
                    if source.is_none() {
                        match alias {
                            Some(a) if self.is(a, "default") => {
                                self.b.file.default_export = original.into();
                                self.b.mark(a, Role::Ignore);
                            }
                            Some(a) => {
                                self.import_symbol(self.exports, a, "", original);
                            }
                            None => {}
                        }
                        continue;
                    }
                    if !self.word(shown) {
                        continue;
                    }
                    if self.is(shown, "default") {
                        self.b.file.default_export = "default".into();
                    }
                    let id = self.import_symbol(self.exports, shown, module, original);
                    if alias.is_some() && self.word(name) {
                        self.b.alias_of(name, id);
                    }
                }
                if let Some(s) = source {
                    self.link(s);
                    return self.after_source(s, hi);
                }
                self.close(k, hi) + 1
            }
            "as" if self.is(k + 1, "namespace") => {
                self.b.mark(k + 2, Role::Ignore);
                k + 3
            }
            "import" => self.import(k, hi, at),
            _ => self.statement_from(k, start, hi, at),
        }
    }
    fn export_default(&mut self, i: usize, start: u32, hi: usize, at: At) -> usize {
        let mut k = i + 1;
        while self.is(k, "@") && k < hi {
            k = self.decorator(k, hi, at);
        }
        let mut n = k;
        while self.any(
            n,
            &["async", "abstract", "function", "*", "class", "interface"],
        ) {
            n += 1;
        }
        let head = n > k && self.any(n - 1, &["function", "*", "class", "interface"]);
        if head && self.b.ident(n) && !self.any(n, &["implements"]) {
            self.b.file.default_export = self.text(n).into();
            return self.statement_from(k, start, hi, at);
        }
        if self.b.ident(k) && self.ends(k + 1, hi) {
            self.b.file.default_export = self.text(k).into();
            return k + 1 + usize::from(self.is(k + 1, ";") && k + 1 < hi);
        }
        let id = self.default_symbol(i, Kind::Constant);
        if self.is(k, "abstract") {
            k += 1;
        }
        let v = self.value(k, hi, at, Some(id), None);
        let next = v.next;
        let end = self.upto(next.max(1) - 1, hi);
        self.describe(id, start, v, end);
        next + usize::from(self.is(next, ";") && next < hi)
    }
    /// `module.exports = …` or `export = …`; `name` is the token to stand
    /// for the export, `eq` the equals sign.
    fn export_whole(&mut self, eq: usize, name: usize, start: u32, hi: usize, at: At) -> usize {
        let mut k = eq + 1;
        loop {
            // `module.exports = exports = …`
            if self.is(k, "exports") && self.is(k + 1, "=") {
                k += 2;
            } else if self.is(k, "module") && self.is(k + 2, "exports") && self.is(k + 3, "=") {
                k += 4;
            } else {
                break;
            }
        }
        if self.b.ident(k) && self.ends(k + 1, hi) {
            self.b.file.default_export = self.text(k).into();
            return k + 1;
        }
        if self.is(k, "{") {
            return self.object(k, hi, at, Some(self.exports));
        }
        if let Some((module, original, next)) = self.require(k, hi) {
            let id = self.import_symbol(self.exports, name, module, original);
            self.b.sym(id).name = "default".into();
            self.b.file.default_export = "default".into();
            self.link(next - 2 - 2 * usize::from(original != "default"));
            return next;
        }
        let mut n = k;
        while self.any(n, &["async", "function", "*", "class"]) {
            n += 1;
        }
        let id = if n > k && self.b.ident(n) {
            let id = self.declare(self.exports, Kind::Constant, n);
            self.b.file.default_export = self.text(n).into();
            id
        } else {
            self.default_symbol(name, Kind::Constant)
        };
        let v = self.value(k, hi, at, Some(id), None);
        let next = v.next;
        let end = self.upto(next.max(1) - 1, hi);
        self.describe(id, start, v, end);
        next
    }

    // ----- declarations --------------------------------------------------

    fn function_statement(&mut self, i: usize, start: u32, hi: usize, at: At) -> usize {
        let mut n = i + 1 + usize::from(self.is(i, "async"));
        n += usize::from(self.is(n, "*"));
        if !self.b.ident(n) {
            return self.expression(i, hi, at);
        }
        let id = if self.shared(at.scope) {
            Some(self.declare(at.scope, Kind::Function, n))
        } else {
            self.bind(at.scope, Kind::Function, n)
        };
        let from = self.start(n + 1);
        let at = match id.filter(|_| self.capital(n)) {
            Some(id) => {
                let home = self.function_home(id);
                self.with_this(at, home, from)
            }
            None => self.without_this(at, from),
        };
        let c = self.callable(n + 1, hi, at, NONE);
        let end = self.upto(c.next.max(1) - 1, hi);
        if at.scope != 0 && matches!(&*self.owner(at.scope), "?") || at.this != NONE {
            self.fit(at.scope, end);
        }
        if let Some(id) = id {
            let s = self.b.sym(id);
            s.full = (start, end.max(s.at.1));
            s.head = (start, c.head.clamp(s.at.1, s.full.1));
            s.args = Some(c.args);
            if s.kind == Kind::Function {
                s.ty = c.ty;
            }
        }
        c.next
    }
    fn capital(&self, i: usize) -> bool {
        self.text(i).starts_with(char::is_uppercase)
    }
    /// Members of a function that may turn out to be a constructor.
    fn function_home(&mut self, id: usize) -> u32 {
        if let Some(&home) = self.homes.get(&id) {
            return home;
        }
        let s = &self.b.file.symbols[id];
        let (name, parent, at) = (s.name.clone(), s.scope, s.at.0);
        let home = self.empty_scope(&name, at, parent);
        self.homes.insert(id, home);
        home
    }
    /// A function uses `this` as its own instance: it is a class.
    fn promote(&mut self, home: u32) {
        let owner = self.owner(home);
        let parent = self.b.file.scopes[home as usize].parent;
        if let Some(id) = self.find(parent, &owner) {
            let s = self.b.sym(id);
            if s.kind == Kind::Function && self.homes.get(&id) == Some(&home) {
                let s = self.b.sym(id);
                s.kind = Kind::Class;
                s.ty = "".into();
            }
        }
    }

    /// Type parameters, parameters, return type and body. Parameters with
    /// modifiers also declare a field in `fields`.
    fn callable(&mut self, i: usize, hi: usize, at: At, fields: u32) -> Callable {
        let scope = self.open(ScopeKind::Function, self.start(i), at.scope);
        let at = At {
            fun: scope,
            ..at.within(scope)
        };
        let mut k = i;
        if self.is(k, "<") {
            k = self.type_params(k, hi, at);
        }
        if !self.is(k, "(") || k >= hi {
            let end = self.upto(k.max(1) - 1, hi);
            self.fit(scope, end);
            return Callable {
                next: k,
                args: (end, end),
                head: end,
                ty: "".into(),
            };
        }
        let end = self.close(k, hi);
        self.params(k, end, at, fields);
        let args = self.inside(k, end, hi);
        k = end + 1;
        let mut ty = "".into();
        if self.is(k, ":") && k < hi {
            let n = self.typ(k + 1, hi, at, None);
            ty = self.type_name(k + 1, n);
            k = n;
        }
        let head = self.upto(k.max(1) - 1, hi);
        if self.is(k, "{") && k < hi {
            let end = self.close(k, hi);
            if at.depth <= DEPTH {
                // An ordinary named function's first direct statement is
                // unambiguous. Unlike return, throw requires an expression
                // on the same logical line (including JS line separators
                // and terminators in comments). Do not diagnose recovered
                // or unknown later statements, methods or embedded code.
                if matches!(self.b.file.lang, Lang::JS | Lang::Jsx)
                    && i >= 2
                    && self.is(i - 2, "function")
                    && self.b.ident(i - 1)
                    && self.is(end, "}")
                    && k + 1 < end
                    && self.is(k + 1, "throw")
                    && self.b.file.errors.len() < 20
                {
                    let throw_at = k + 1;
                    let next = throw_at + 1;
                    let gap =
                        &self.b.src[self.b.end(throw_at) as usize..self.b.start(next) as usize];
                    if next == end
                        || self.is(next, ";")
                        || gap.contains(['\r', '\n', '\u{2028}', '\u{2029}'])
                    {
                        self.b.file.errors.push((
                            (self.b.start(throw_at), self.b.end(throw_at)),
                            "A throw statement requires an expression on the same line.".into(),
                        ));
                    }
                }
                self.body(k + 1, end, at);
            }
            k = end + 1;
        }
        self.fit(scope, self.upto(k.max(1) - 1, hi));
        Callable {
            next: k,
            args,
            head,
            ty,
        }
    }
    /// The text between the brackets at `open` and `end`.
    fn inside(&self, open: usize, end: usize, hi: usize) -> Span {
        let from = self.b.end(open);
        let to = if end < hi {
            self.start(end)
        } else {
            self.upto(end, hi)
        };
        (from, to.max(from))
    }

    fn params(&mut self, open: usize, end: usize, at: At, fields: u32) {
        let mut k = open + 1;
        while k < end {
            let first = k;
            while self.is(k, "@") && k < end {
                k = self.decorator(k, end, at);
            }
            let mut property = false;
            while self.any(
                k,
                &["public", "private", "protected", "readonly", "override"],
            ) && self.b.ident(k + 1)
                && k + 1 < end
            {
                property = true;
                k += 1;
            }
            if self.is(k, "...") {
                k += 1;
            }
            let name = (self.b.ident(k) && k < end).then_some(k);
            let mut id = None;
            if let Some(n) = name {
                id = self.bind(at.scope, Kind::Parameter, n);
                k += 1;
            } else if self.is(k, "this") {
                k += 1;
            } else {
                k = self.pattern(k, end, Kind::Parameter, at.scope, at, None);
            }
            if self.is(k, "?") {
                k += 1;
            }
            let mut ty = "".into();
            if self.is(k, ":") && k < end {
                let n = self.typ(k + 1, end, at, id);
                ty = self.type_name(k + 1, n);
                k = n;
            }
            if self.is(k, "=") && k < end {
                k = self.expr(k + 1, end, at, false);
            }
            let full = (self.start(first), self.upto(k.max(1) - 1, end));
            if let Some(id) = id {
                let home = self.homes.get(&id).map(|&h| self.owner(h));
                let s = self.b.sym(id);
                s.full = (full.0, full.1.max(s.at.1));
                s.head = s.full;
                s.ty = home.unwrap_or(ty);
                if property && fields != NONE {
                    let (full, ty) = (s.full, s.ty.clone());
                    let field = self.declare(fields, Kind::Field, name.unwrap());
                    let s = self.b.sym(field);
                    s.full = full;
                    s.head = full;
                    s.ty = ty;
                }
            }
            while k < end && !self.is(k, ",") {
                k = self.over(k, end);
            }
            k += 1;
        }
    }

    /// Bind the names in a pattern. With `module`, they are imported from it.
    fn pattern(
        &mut self,
        i: usize,
        hi: usize,
        kind: Kind,
        scope: u32,
        at: At,
        module: Option<&str>,
    ) -> usize {
        if i >= hi || at.depth > DEPTH {
            return self.over(i, hi).min(hi);
        }
        let at = at.deeper();
        if self.b.ident(i) {
            self.bind(scope, kind, i);
            return i + 1;
        }
        let object = self.is(i, "{");
        if !object && !self.is(i, "[") {
            return i + 1;
        }
        let end = self.close(i, hi);
        let mut k = i + 1;
        while k < end {
            if self.is(k, ",") {
                k += 1;
                continue;
            }
            if self.is(k, "...") {
                k += 1;
            }
            if !object || self.is(k - 1, "...") {
                k = self.pattern(k, end, kind, scope, at, None);
            } else {
                let name = k;
                if self.is(k, "[") {
                    let close = self.close(k, end);
                    self.exprs(k + 1, close, at);
                    k = close + 1;
                } else {
                    k += 1;
                }
                if self.is(k, ":") {
                    let plain = self.b.ident(k + 1) && self.any(k + 2, &[",", "}", "="]);
                    match module.filter(|_| plain && self.word(name)) {
                        Some(m) if !self.known.contains_key(&(scope, self.text(k + 1))) => {
                            let id = self.import_symbol(scope, k + 1, m, self.text(name));
                            self.b.alias_of(name, id);
                            k += 2;
                        }
                        _ => {
                            if self.word(name) {
                                self.b.mark(name, Role::Member);
                            }
                            k = self.pattern(k + 1, end, kind, scope, at, None);
                        }
                    }
                } else if self.b.ident(name) {
                    match module {
                        Some(m) if !self.known.contains_key(&(scope, self.text(name))) => {
                            self.import_symbol(scope, name, m, self.text(name));
                        }
                        _ => {
                            self.bind(scope, kind, name);
                            self.b.mark(name, Role::Shorthand);
                        }
                    }
                }
            }
            if self.is(k, "=") && k < end {
                k = self.expr(k + 1, end, at, false).max(k + 1);
            }
            while k < end && !self.is(k, ",") {
                k = self.over(k, end);
            }
        }
        end + 1
    }

    /// `var a = 1, { b } = c`; in the header of a loop, up to `of` or `in`.
    fn variables(&mut self, i: usize, start: u32, hi: usize, at: At) -> usize {
        let scope = if self.is(i, "var") { at.fun } else { at.scope };
        let fixed = !self.any(i, &["var", "let"]);
        let kind = if fixed {
            Kind::Constant
        } else {
            Kind::Variable
        };
        let mut start = start;
        let mut k = i + 1;
        loop {
            let name = k;
            if name >= hi || !self.b.ident(k) && !self.any(k, &["{", "["]) {
                return k;
            }
            let first = self.b.file.symbols.len();
            if self.b.ident(k) {
                let mut n = k + 1;
                n += usize::from(self.is(n, "!"));
                let known = self.known.contains_key(&(scope, self.text(name)));
                let source = (self.is(n, "=") && n < hi)
                    .then(|| self.require(n + 1, hi))
                    .flatten();
                if let Some((module, original, next)) = source.filter(|_| !known) {
                    let id = self.import_symbol(scope, name, module, original);
                    self.b.sym(id).head = (start, self.upto(next.max(1) - 1, hi));
                    self.exprs(n + 1, next, at);
                    k = next;
                } else {
                    let id = self.bind(scope, kind, name);
                    k = self.variable(name, n, start, hi, at, id, fixed);
                }
            } else {
                let end = self.close(k, hi);
                let source = (self.is(end + 1, "=") && end + 1 < hi)
                    .then(|| self.require(end + 2, hi))
                    .flatten()
                    .filter(|(_, name, _)| matches!(*name, "" | "default"));
                let module = source.map(|s| s.0);
                k = self.pattern(k, hi, kind, scope, at, module);
                let own = first..self.b.file.symbols.len();
                if self.is(k, ":") && k < hi {
                    k = self.typ(k + 1, hi, at, None);
                }
                if self.is(k, "=") && k < hi {
                    k = self.expr(k + 1, hi, at, false);
                }
                let pattern_end = self.upto(end, hi);
                let mut head = (start, self.upto(k.max(1) - 1, hi));
                if head.1 - head.0 > 300 {
                    head.1 = pattern_end;
                }
                for s in &mut self.b.file.symbols[own] {
                    if s.scope == scope && s.at.1 <= pattern_end {
                        s.head = head;
                    }
                }
            }
            if !self.is(k, ",") || k >= hi {
                return k;
            }
            k += 1;
            start = self.start(k);
        }
    }
    /// The rest of a declarator from `k` on: its type and value.
    #[allow(clippy::too_many_arguments)]
    fn variable(
        &mut self,
        name: usize,
        k: usize,
        start: u32,
        hi: usize,
        at: At,
        id: Option<usize>,
        fixed: bool,
    ) -> usize {
        let mut k = k;
        let mut annotated = false;
        if self.is(k, ":") && k < hi {
            let n = self.typ(k + 1, hi, at, id);
            let mut ty = self.type_name(k + 1, n);
            if let Some(id) = id {
                if let Some(&home) = self.homes.get(&id) {
                    ty = self.owner(home);
                }
                self.b.sym(id).ty = ty;
            }
            annotated = true;
            k = n;
        }
        let bare = self.upto(k.max(1) - 1, hi);
        let mut v = Value {
            next: k,
            what: What::Plain,
            ty: "".into(),
            args: None,
            head: bare,
            bases: Vec::new(),
        };
        if self.is(k, "=") && k < hi {
            v = self.value(k + 1, hi, at, id.filter(|_| !annotated), None);
            if v.what == What::Object || v.head - start > 300 {
                v.head = bare;
            }
            if !fixed && first_value(&v.ty) || annotated {
                v.ty = "".into();
            }
        }
        let next = v.next;
        if let Some(id) = id {
            let end = self.upto(next.max(name + 1) - 1, hi);
            self.describe(id, start, v, end);
        }
        next
    }

    fn enumeration(&mut self, i: usize, start: u32, hi: usize, at: At) -> usize {
        let name = i + 1;
        if !self.word(name) || !self.is(name + 1, "{") || name + 1 >= hi {
            return i + 1;
        }
        let end = self.close(name + 1, hi);
        let id = self.declare(at.scope, Kind::Enum, name);
        let full = (start, self.upto(end, hi));
        let head = self.b.end(name);
        let s = self.b.sym(id);
        s.full = full;
        s.head = (start, head);
        // Members see each other by their plain names.
        let scope = self.open_type(self.text(name), self.start(name + 1), at.scope);
        let at = at.within(scope);
        let mut k = name + 2;
        while k < end {
            let first = k;
            let id = if self.word(k) {
                Some(self.declare(scope, Kind::EnumMember, k))
            } else {
                self.member(scope, Kind::EnumMember, k)
            };
            k += 1;
            if self.is(k, "=") && k < end {
                k = self.expr(k + 1, end, at, false);
            }
            if let Some(id) = id {
                let full = (self.start(first), self.upto(k.max(1) - 1, end));
                let s = self.b.sym(id);
                s.full = (full.0, full.1.max(s.at.1));
                s.head = s.full;
            }
            while k < end && !self.is(k, ",") {
                k = self.over(k, end);
            }
            k += 1;
        }
        self.fit(scope, full.1);
        end + 1
    }

    fn namespace(&mut self, i: usize, start: u32, hi: usize, at: At) -> usize {
        let mut k = i + 1;
        let mut at = at;
        let mut opened = Vec::new();
        loop {
            let last = !self.is(k + 1, ".");
            let id = if self.string(k) {
                let name = self.unquoted(k);
                if name.is_empty() {
                    return k + 1;
                }
                let from = self.start(k) + self.text(k).find(name).unwrap() as u32;
                self.b
                    .declare_span(at.scope, Kind::Module, (from, from + name.len() as u32))
            } else {
                self.declare(at.scope, Kind::Module, k)
            };
            let name = self.b.file.symbols[id].name.clone();
            let head = self.b.end(k);
            let s = self.b.sym(id);
            s.full = (start, head);
            s.head = (start, head);
            // An import of `a/b` looks for the members of `b`.
            let owner = name.rsplit('/').next().unwrap_or(&name).to_owned();
            let scope = self.open_type(&owner, self.start(k + 1), at.scope);
            opened.push((id, scope));
            at = At {
                fun: scope,
                ..at.within(scope)
            };
            if last {
                k += 1;
                break;
            }
            k += 2;
            if !self.b.ident(k) {
                break;
            }
        }
        if self.is(k, "{") && k < hi {
            let end = self.close(k, hi);
            self.body(k + 1, end, at);
            k = end + 1;
        }
        let end = self.upto(k.max(1) - 1, hi);
        for (id, scope) in opened.into_iter().rev() {
            self.fit(scope, end);
            let s = self.b.sym(id);
            s.full.1 = end.max(s.at.1);
        }
        k
    }

    fn interface(&mut self, i: usize, start: u32, hi: usize, at: At) -> usize {
        let name = i + 1;
        let id = self.declare(at.scope, Kind::Interface, name);
        let home = self.home(id);
        let scope = self.open(ScopeKind::Block, self.start(name + 1), at.scope);
        let at = At {
            this: home,
            ..at.within(scope)
        };
        let mut k = name + 1;
        if self.is(k, "<") {
            k = self.type_params(k, hi, at);
        }
        let mut bases = Vec::new();
        if self.is(k, "extends") {
            k = self.heritage(k + 1, hi, at, &mut bases);
        }
        let head = self.upto(k.max(1) - 1, hi);
        if self.is(k, "{") && k < hi {
            let end = self.close(k, hi);
            self.members(k + 1, end, at, home);
            k = end + 1;
        }
        let end = self.upto(k.max(1) - 1, hi);
        self.fit(scope, end);
        let s = self.b.sym(id);
        s.full = (start, end.max(s.at.1));
        s.head = (start, head.max(s.at.1));
        s.bases = bases;
        k
    }
    /// A list of types after `extends` or `implements`.
    fn heritage(&mut self, i: usize, hi: usize, at: At, bases: &mut Vec<Box<str>>) -> usize {
        let mut k = i;
        while k < hi && self.word(k) {
            // An object type cannot be mistaken for the body here.
            let mut n = k + 1;
            while self.is(n, ".") && self.word(n + 1) {
                n += 2;
            }
            if self.is(n, "<") {
                n = self.type_args(n, hi, at);
            }
            let name = self.type_name(k, n);
            if !name.is_empty() {
                bases.push(name);
            }
            k = n;
            if !self.is(k, ",") {
                break;
            }
            k += 1;
        }
        k
    }

    fn alias(&mut self, i: usize, start: u32, hi: usize, at: At) -> usize {
        let name = i + 1;
        let id = self.declare(at.scope, Kind::TypeAlias, name);
        let scope = self.open(ScopeKind::Block, self.start(name + 1), at.scope);
        let at = at.within(scope);
        let mut k = name + 1;
        if self.is(k, "<") {
            k = self.type_params(k, hi, at);
        }
        let from = if self.is(k, "=") { k + 1 } else { k };
        let next = self.typ(from, hi, at, Some(id));
        let end = self.upto(next.max(1) - 1, hi);
        self.fit(scope, end);
        let ty = self.type_name(from, next);
        let mut bases = Vec::new();
        if ty.is_empty() {
            // `Base & { … }`
            let mut part = from;
            let mut k = from;
            while k <= next {
                if k == next || self.is(k, "&") {
                    let name = self.type_name(part, k);
                    if !name.is_empty() {
                        bases.push(name);
                    }
                    part = k + 1;
                } else if self.any(k, &["|", "?", "=>"]) {
                    bases.clear();
                    break;
                }
                k = self.over(k, next);
            }
        }
        let s = self.b.sym(id);
        s.full = (start, end.max(s.at.1));
        s.head = s.full;
        s.ty = ty;
        s.bases = bases;
        next + usize::from(self.is(next, ";") && next < hi)
    }

    fn class_statement(&mut self, i: usize, start: u32, hi: usize, at: At) -> usize {
        if !self.b.ident(i + 1) {
            return self.class(i, hi, at, None).next;
        }
        let id = self.declare(at.scope, Kind::Class, i + 1);
        let v = self.class(i, hi, at, Some(id));
        let next = v.next;
        let end = self.upto(next.max(1) - 1, hi);
        self.describe(id, start, v, end);
        next
    }
    /// The class at `i`, whose members belong to the symbol `id`.
    fn class(&mut self, i: usize, hi: usize, at: At, id: Option<usize>) -> Value {
        let start = self.start(i);
        let mut at = at.deeper();
        let mut k = i + 1;
        let named = self.b.ident(k) && !self.is(k, "implements");
        let mut id = id;
        let mut wrapper = NONE;
        let visible = |id: usize| {
            let s = &self.b.file.symbols[id];
            s.at.0 == self.start(k) && s.scope != self.exports
        };
        if named && !id.is_some_and(visible) {
            // The name of a class expression is known only inside.
            wrapper = self.open(ScopeKind::Block, start, at.scope);
            at.scope = wrapper;
            match id {
                None => id = Some(self.declare(wrapper, Kind::Class, k)),
                Some(outer) => {
                    let ty = self.b.file.symbols[outer].name.clone();
                    let inner = self.declare(wrapper, Kind::Variable, k);
                    self.b.sym(inner).ty = ty;
                }
            }
        }
        k += usize::from(named);
        let home = match id {
            Some(id) => {
                if !self.homes.contains_key(&id) {
                    self.b.sym(id).kind = Kind::Class;
                }
                self.home(id)
            }
            None => {
                let owner = self.unique("class".into());
                self.empty_scope(&owner, start, at.scope)
            }
        };
        let owner = self.owner(home);
        let scope = self.open_type(&owner, start, at.scope);
        let at = At {
            this: home,
            fun: scope,
            ..at.within(scope)
        };
        if self.is(k, "<") {
            k = self.type_params(k, hi, at);
        }
        let mut bases = Vec::new();
        if self.is(k, "extends") && k < hi {
            let from = k + 1;
            let mut n = from;
            while self.word(n) && self.is(n + 1, ".") {
                n += 2;
            }
            let simple = self.b.ident(n);
            k = n + 1;
            if self.is(k, "<") {
                k = self.type_args(k, hi, at);
            }
            if simple && (self.any(k, &["{", "implements"]) || k >= hi) {
                bases.push(self.text(n).into());
            } else {
                k = self.expr(from, hi, at, false).max(from);
            }
        }
        if self.is(k, "implements") && k < hi {
            k = self.heritage(k + 1, hi, at, &mut bases);
        }
        let head = self.upto(k.max(1) - 1, hi);
        if self.is(k, "{") && k < hi {
            let end = self.close(k, hi);
            if at.depth <= DEPTH {
                self.members(k + 1, end, at, home);
            }
            k = end + 1;
        }
        let end = self.upto(k.max(1) - 1, hi);
        self.fit(scope, end);
        if wrapper != NONE {
            self.fit(wrapper, end);
            if let Some(id) = id.filter(|&id| self.b.file.symbols[id].scope == wrapper) {
                let s = self.b.sym(id);
                s.full = (start, end);
                s.head = (start, head.max(s.at.1));
                s.bases.clone_from(&bases);
            }
        }
        Value {
            next: k,
            what: What::Class,
            ty: "".into(),
            args: None,
            head,
            bases,
        }
    }

    /// Members of a class, an interface or an object type in `lo..hi`,
    /// declared in `home` unless that is NONE.
    fn members(&mut self, lo: usize, hi: usize, at: At, home: u32) {
        if home != NONE {
            self.reserve(lo, hi, home);
        }
        let mut k = lo;
        while k < hi {
            if self.any(k, &[";", ","]) {
                k += 1;
                continue;
            }
            let first = k;
            while self.is(k, "@") && k < hi {
                k = self.decorator(k, hi, at);
            }
            let (mut accessor, mut fixed) = (false, false);
            while self.any(k, MODIFIERS)
                && k + 1 < hi
                && (self.key(k + 1) || self.any(k + 1, &["[", "*", "{"]))
                && !(self.b.newline_before(k + 1) && self.any(k, &["get", "set", "async"]))
            {
                accessor |= self.any(k, &["get", "set"]);
                fixed |= self.is(k, "static");
                k += 1;
            }
            if self.any(k, &["+", "-", "*"]) {
                k += 1;
            }
            if self.is(k, "{") {
                let end = self.close(k, hi);
                if fixed {
                    let scope = self.open(ScopeKind::Function, self.start(k), at.scope);
                    let inner = At {
                        fun: scope,
                        ..at.within(scope)
                    };
                    self.body(k + 1, end, inner);
                    self.fit(scope, self.upto(end, hi));
                }
                k = end + 1;
                continue;
            }
            // The name, if it has one: calls and `new (…)` in types do not.
            let mut name = None;
            if self.is(k, "[") {
                let end = self.close(k, hi);
                if self.b.ident(k + 1) && self.is(k + 2, ":") {
                    // `[key: string]: T`
                    self.b.mark(k + 1, Role::Ignore);
                    self.typ(k + 3, end, at, None);
                } else {
                    self.exprs(k + 1, end, at);
                }
                k = end + 1;
            } else if self.key(k) {
                name = (!self.is(k, "new") || !self.any(k + 1, &["(", "<"])).then_some(k);
                k += 1;
            } else if !self.any(k, &["(", "<"]) {
                k += 1;
                continue;
            }
            if self.any(k, &["?", "!"]) {
                k += 1;
            }
            let start = self.start(first);
            if self.any(k, &["(", "<"]) && k < hi {
                let constructor = name.is_some_and(|n| self.is(n, "constructor"));
                let kind = match () {
                    _ if constructor => Kind::Constructor,
                    _ if accessor => Kind::Field,
                    _ => Kind::Method,
                };
                let id = name.and_then(|n| self.member(home, kind, n));
                let c = self.callable(k, hi, at, if constructor { home } else { NONE });
                k = c.next;
                if let Some(id) = id {
                    let end = self.upto(k.max(1) - 1, hi);
                    let s = self.b.sym(id);
                    s.full = (start, end.max(s.at.1));
                    s.head = (start, c.head.max(s.at.1));
                    s.args = (!accessor).then_some(c.args);
                    s.ty = c.ty;
                }
                continue;
            }
            let id = name.and_then(|n| self.member(home, Kind::Field, n));
            let from = k;
            if self.is(k, ":") && k < hi {
                let n = self.typ(k + 1, hi, at, id);
                if let Some(id) = id {
                    let ty = match self.homes.get(&id) {
                        Some(&home) => self.owner(home),
                        None => self.type_name(k + 1, n),
                    };
                    let mut args = None;
                    if self.is(k + 1, "(") && self.is(self.close(k + 1, hi) + 1, "=>") {
                        args = Some(self.inside(k + 1, self.close(k + 1, hi), hi));
                    }
                    let s = self.b.sym(id);
                    s.ty = ty;
                    s.args = args;
                }
                k = n;
            }
            let bare = self.upto(k.max(1) - 1, hi);
            let mut v = Value {
                next: k,
                what: What::Plain,
                ty: "".into(),
                args: id.and_then(|id| self.b.file.symbols[id].args),
                head: bare,
                bases: Vec::new(),
            };
            if self.is(k, "=") && k < hi {
                let object = id.filter(|_| from == k);
                v = self.value(k + 1, hi, at, object, Some(at));
                if v.what == What::Object || v.head.saturating_sub(start) > 300 {
                    v.head = bare;
                }
                if from < k || first_value(&v.ty) {
                    v.ty = "".into();
                }
            }
            k = v.next;
            if let Some(id) = id {
                let end = self.upto(k.max(1) - 1, hi);
                self.describe(id, start, v, end);
            }
            // On to the next member if this one was not understood.
            while k < hi && !self.any(k, &[";", ","]) && !self.b.newline_before(k) {
                k = self.over(k, hi);
            }
        }
    }
    /// Note the names of members before their bodies, which may assign to
    /// them, are read.
    fn reserve(&mut self, lo: usize, hi: usize, home: u32) {
        let mut k = lo;
        while k < hi {
            let ends = self.any(k + 1, &["(", "=", ";", ":", "?", "!", "<"])
                || self.b.newline_before(k + 1);
            let starts = k == lo
                || self.b.newline_before(k)
                || self.any(k - 1, &[";", "}", "*", ","])
                || self.any(k - 1, MODIFIERS);
            if self.word(k) && starts && ends {
                self.known.entry((home, self.text(k))).or_insert(RESERVED);
            }
            k = self.over(k, hi);
        }
    }

    // ----- types ---------------------------------------------------------

    /// `<T extends X = Y, const U>`
    fn type_params(&mut self, i: usize, hi: usize, at: At) -> usize {
        let mut k = i + 1;
        while k < hi && !self.any(k, &[">", ">="]) {
            while self.any(k, &["const", "in", "out"]) && self.b.ident(k + 1) {
                k += 1;
            }
            let before = k;
            if self.b.ident(k) {
                let id = self.declare(at.scope, Kind::TypeParam, k);
                k += 1;
                if self.is(k, "extends") {
                    k = self.typ(k + 1, hi, at, None);
                }
                if self.is(k, "=") {
                    k = self.typ(k + 1, hi, at, None);
                }
                let end = self.upto(k.max(1) - 1, hi);
                let s = self.b.sym(id);
                s.full.1 = end.max(s.at.1);
                s.head = s.full;
            }
            if self.is(k, ",") {
                k += 1;
            }
            if k == before {
                return k;
            }
        }
        k + 1
    }
    fn type_args(&mut self, i: usize, hi: usize, at: At) -> usize {
        let mut k = i + 1;
        while k < hi && !self.any(k, &[">", ">="]) {
            let before = k;
            k = self.typ(k, hi, at, None);
            if self.is(k, ",") {
                k += 1;
            }
            if k == before {
                return k;
            }
        }
        k + 1
    }
    /// Whether `<` at `i` opens type arguments of a call, and where they end.
    fn skip_type_args(&self, i: usize, hi: usize) -> Option<usize> {
        let (mut k, mut angle) = (i, 0);
        while k < hi && k < i + 400 {
            match self.text(k) {
                "<" => angle += 1,
                ">" => {
                    angle -= 1;
                    if angle == 0 {
                        return Some(k + 1);
                    }
                }
                "(" | "[" | "{" => k = self.close(k, hi),
                "," | "." | "|" | "&" | "=>" | "?" | ":" | "-" => {}
                _ if self.b.kind(k) != Some(Tk::Op) => {}
                _ => return None,
            }
            k += 1;
        }
        None
    }

    /// Walk over the type at `i` and return what follows. Members of object
    /// types belong to the symbol `id`, if given.
    fn typ(&mut self, i: usize, hi: usize, at: At, id: Option<usize>) -> usize {
        if at.depth > DEPTH {
            return self.over(i, hi);
        }
        let at = at.deeper();
        let mut k = i;
        let mut operand = true;
        let mut conditions = 0;
        while k < hi {
            let t = self.text(k);
            if operand {
                let more = self.key(k + 1) || self.any(k + 1, &["(", "{", "["]);
                match t {
                    "|" | "&" | "-" => k += 1,
                    "keyof" | "typeof" | "readonly" | "unique" | "abstract" | "asserts" | "new"
                        if more && !self.any(k + 1, &["is", "extends"]) && k + 1 < hi =>
                    {
                        k += 1
                    }
                    "infer" if self.b.ident(k + 1) => {
                        self.declare(at.scope, Kind::TypeParam, k + 1);
                        k += 2;
                        operand = false;
                    }
                    "import" if self.is(k + 1, "(") => {
                        self.link(k + 2);
                        k = self.close(k + 1, hi) + 1;
                        operand = false;
                    }
                    "<" => return self.function_type(k, hi, at),
                    "(" => {
                        let end = self.close(k, hi);
                        if self.is(end + 1, "=>") && end + 1 < hi && self.parameters(k + 1, end) {
                            return self.function_type(k, hi, at);
                        }
                        self.typ(k + 1, end, at, id);
                        k = end + 1;
                        operand = false;
                    }
                    "[" => {
                        self.tuple(k, hi, at);
                        k = self.close(k, hi) + 1;
                        operand = false;
                    }
                    "{" => {
                        k = self.object_type(k, hi, at, id);
                        operand = false;
                    }
                    _ if self.string(k) => {
                        k = self.template(k, hi, at, true);
                        operand = false;
                    }
                    _ if self.key(k) && !self.any(k, STATEMENTS) => {
                        k += 1;
                        operand = false;
                    }
                    _ => return k,
                }
                continue;
            }
            let line = self.b.newline_before(k);
            match t {
                "|" | "&" => {
                    k += 1;
                    operand = true;
                }
                "extends" => {
                    k += 1;
                    conditions += 1;
                    operand = true;
                }
                "?" if self.any(k + 1, &[",", "]"]) => k += 1,
                "?" if conditions > 0 => {
                    k += 1;
                    operand = true;
                }
                ":" if conditions > 0 => {
                    conditions -= 1;
                    k += 1;
                    operand = true;
                }
                "is" if !line => {
                    k += 1;
                    operand = true;
                }
                "." => k += 2,
                "<" if !line => k = self.type_args(k, hi, at),
                "[" if !line => {
                    let end = self.close(k, hi);
                    if end > k + 1 {
                        self.typ(k + 1, end, at, None);
                    }
                    k = end + 1;
                }
                _ => return k,
            }
        }
        k
    }
    /// Whether parameters are between the parentheses of a type, not a type:
    /// in `(): ((a: A) => B) => {}` the last arrow is that of a function.
    fn parameters(&self, i: usize, end: usize) -> bool {
        let next = match self.text(i) {
            "..." | ")" => return true,
            "{" | "[" => self.close(i, end) + 1,
            _ if self.b.ident(i) => i + 1,
            _ => return false,
        };
        next >= end || self.any(next, &[":", ",", "?", "="])
    }
    /// `(a: A) => B` or `<T>(a: T) => B`
    fn function_type(&mut self, i: usize, hi: usize, at: At) -> usize {
        let scope = self.open(ScopeKind::Function, self.start(i), at.scope);
        let at = at.within(scope);
        let mut k = i;
        if self.is(k, "<") {
            k = self.type_params(k, hi, at);
        }
        if self.is(k, "(") && k < hi {
            let end = self.close(k, hi);
            self.params(k, end, at, NONE);
            k = end + 1;
        }
        if self.is(k, "=>") && k < hi {
            k = self.typ(k + 1, hi, at, None);
        }
        self.fit(scope, self.upto(k.max(1) - 1, hi));
        k
    }
    /// `[a: string, b?: number, ...rest: T[]]`
    fn tuple(&mut self, i: usize, hi: usize, at: At) {
        let end = self.close(i, hi);
        let mut k = i + 1;
        while k < end {
            k += usize::from(self.is(k, "..."));
            let label = k + 1 + usize::from(self.is(k + 1, "?"));
            if self.word(k) && self.is(label, ":") && label < end {
                self.b.mark(k, Role::Ignore);
                k = label + 1;
            }
            k = self.typ(k, end, at, None);
            while k < end && !self.is(k, ",") {
                k = self.over(k, end);
            }
            k += 1;
        }
    }
    fn object_type(&mut self, i: usize, hi: usize, at: At, id: Option<usize>) -> usize {
        let end = self.close(i, hi);
        let mut k = i + 1;
        while self.any(k, &["readonly", "+", "-"]) {
            k += 1;
        }
        if self.is(k, "[") && self.b.ident(k + 1) && self.is(k + 2, "in") && k < end {
            // `{ [K in keyof T as N]?: T[K] }`
            let scope = self.open(ScopeKind::Block, self.start(i), at.scope);
            let at = at.within(scope);
            self.declare(scope, Kind::TypeParam, k + 1);
            let close = self.close(k, end);
            let mut n = self.typ(k + 3, close, at, None);
            if self.is(n, "as") && n < close {
                n = self.typ(n + 1, close, at, None);
            }
            n = n.max(close) + 1;
            while self.any(n, &["?", "+", "-"]) {
                n += 1;
            }
            if self.is(n, ":") && n < end {
                self.typ(n + 1, end, at, None);
            }
            self.fit(scope, self.upto(end, hi));
            return end + 1;
        }
        let home = id.map_or(NONE, |id| self.home(id));
        self.members(i + 1, end, At { this: home, ..at }, home);
        end + 1
    }

    /// The simple name of the type in `lo..hi`, or "" if it has none: `Foo`
    /// for `Foo<T> | null`, but nothing for `Foo[]` or `A | B`.
    fn type_name(&self, lo: usize, hi: usize) -> Box<str> {
        let mut found: Option<Box<str>> = None;
        let (mut part, mut k) = (lo, lo);
        let mut angle = 0;
        while k <= hi {
            if k == hi || self.is(k, "|") && angle == 0 {
                if part < k && !(k - part == 1 && self.any(part, &["null", "undefined", "void"])) {
                    if found.is_some() {
                        return "".into();
                    }
                    found = Some(self.simple_type(part, k));
                }
                part = k + 1;
                k += 1;
                continue;
            }
            match self.text(k) {
                "<" => angle += 1,
                ">" => angle -= 1,
                _ => {}
            }
            k = self.over(k, hi);
        }
        found.unwrap_or_default()
    }
    fn simple_type(&self, lo: usize, hi: usize) -> Box<str> {
        const WRAPPERS: &[&str] = &[
            "Promise",
            "PromiseLike",
            "Awaited",
            "Readonly",
            "Partial",
            "Required",
            "NonNullable",
            "Omit",
            "Pick",
        ];
        let mut lo = lo;
        while self.any(lo, &["readonly", "typeof"]) && lo + 1 < hi {
            lo += 1;
        }
        if self.is(lo, "[") || hi > lo + 2 && self.is(hi - 1, "]") && self.is(hi - 2, "[") {
            return "Array".into();
        }
        if self.is(lo, "(") && self.close(lo, hi) + 1 == hi {
            return self.type_name(lo + 1, hi - 1);
        }
        let mut n = lo;
        while self.word(n) && self.is(n + 1, ".") && n + 2 < hi {
            n += 2;
        }
        if n >= hi || !self.word(n) || self.any(n, &["null", "new", "import", "true", "false"]) {
            return "".into();
        }
        if n + 1 < hi {
            // Type arguments, and nothing after them.
            if !self.is(n + 1, "<") || self.skip_type_args(n + 1, hi) != Some(hi) {
                return "".into();
            }
            if WRAPPERS.contains(&self.text(n)) {
                let mut end = n + 2;
                let mut angle = 0;
                while end < hi - 1 && (angle > 0 || !self.is(end, ",")) {
                    match self.text(end) {
                        "<" => angle += 1,
                        ">" => angle -= 1,
                        _ => {}
                    }
                    end = self.over(end, hi - 1);
                }
                return self.type_name(n + 2, end.min(hi - 1));
            }
        }
        self.text(n).into()
    }

    // ----- expressions ---------------------------------------------------

    /// Any number of expressions, up to `hi`.
    fn exprs(&mut self, lo: usize, hi: usize, at: At) {
        let at = At {
            choice: false,
            ..at
        };
        let mut i = lo;
        while i < hi {
            i = self.expr(i, hi, at, true).max(i + 1);
        }
    }
    fn expr(&mut self, i: usize, hi: usize, at: At, comma: bool) -> usize {
        self.expr_from(i, hi, at, true, comma)
    }
    /// Whether an expression that is complete before token `k` ends there.
    fn ends(&self, k: usize, hi: usize) -> bool {
        k >= hi
            || self.any(k, &[",", ";", ")", "]", "}", ":"])
            || self.b.newline_before(k) && !self.continues(k)
    }
    /// Whether the token at the start of a line belongs to the line before.
    fn continues(&self, k: usize) -> bool {
        match self.b.kind(k) {
            Some(Tk::Op) => {
                !self.any(
                    k,
                    &["++", "--", "@", "{", "}", ")", "]", ";", "!", "~", "..."],
                ) && !self.elements.contains_key(&self.start(k))
            }
            Some(Tk::Ident) => self.any(k, &["in", "instanceof"]),
            Some(Tk::Str) => self.text(k).starts_with('`'),
            _ => false,
        }
    }
    /// Pieces of a template literal, starting with its first.
    fn template(&mut self, i: usize, hi: usize, at: At, types: bool) -> usize {
        if !self.text(i).starts_with('`') {
            return i + 1;
        }
        let mut k = i + 1;
        while self.is(k, "${") && k < hi {
            let end = self.close(k, hi);
            if types {
                self.typ(k + 1, end, at, None);
            } else {
                self.exprs(k + 1, end, at);
            }
            k = end + 1;
            if self.string(k) && self.start(k) == self.b.end(k - 1) {
                k += 1;
            }
        }
        k
    }

    /// Walk over the expression at `i` and return what follows it. `operand`
    /// says whether a value is expected first or already there.
    fn expr_from(&mut self, i: usize, hi: usize, at: At, operand: bool, comma: bool) -> usize {
        if at.depth > DEPTH {
            return self.over(i, hi);
        }
        let at = at.deeper();
        let mut operand = operand;
        let mut k = i;
        let mut ternary = 0;
        while k < hi {
            let t = self.text(k);
            if self.string(k) {
                if !operand && !t.starts_with('`') {
                    return k;
                }
                k = self.template(k, hi, at, false);
                operand = false;
                continue;
            }
            if operand {
                match t {
                    "," if comma => k += 1,
                    ";" | ")" | "]" | "}" | "," | ":" | "=>" => return k,
                    "(" | "<" | "async" if self.arrow_at(k, hi, ternary > 0 || at.choice) => {
                        let choice = ternary > 0 || at.choice;
                        k = self.arrow(k, hi, At { choice, ..at }).next;
                        operand = false;
                        if self.b.newline_before(k) && !self.any(k, &[",", ":", "?"]) {
                            return k;
                        }
                    }
                    "(" => {
                        let end = self.close(k, hi);
                        self.exprs(k + 1, end, at);
                        k = end + 1;
                        operand = false;
                    }
                    "[" => {
                        let end = self.close(k, hi);
                        self.exprs(k + 1, end, at);
                        k = end + 1;
                        operand = false;
                    }
                    "{" => {
                        k = self.object(k, hi, at, None);
                        operand = false;
                    }
                    "<" => {
                        if let Some(&end) = self.elements.get(&self.start(k)) {
                            k = self.element(k, end, hi, at);
                            operand = false;
                        } else {
                            k = self.type_args(k, hi, at).max(k + 1);
                        }
                    }
                    "@" => k = self.decorator(k, hi, at),
                    "function" => {
                        k = self.function(k, hi, at, NONE).next;
                        operand = false;
                    }
                    "async" if self.is(k + 1, "function") && !self.b.newline_before(k + 1) => {
                        k = self.function(k, hi, at, NONE).next;
                        operand = false;
                    }
                    "class" => {
                        k = self.class(k, hi, at, None).next;
                        operand = false;
                    }
                    "import" => {
                        if self.is(k + 1, "(") && self.string(k + 2) {
                            self.link(k + 2);
                        }
                        k += 1;
                        operand = false;
                    }
                    "new" if self.is(k + 1, ".") => {
                        k += 3;
                        operand = false;
                    }
                    "new" | "typeof" | "void" | "delete" | "await" | "yield" => k += 1,
                    _ if self.b.kind(k) == Some(Tk::Op) => k += 1,
                    _ if self.any(k, STATEMENTS) => return k,
                    _ if self.b.ident(k) && self.is(k + 1, "=>") && k + 1 < hi => {
                        let choice = ternary > 0 || at.choice;
                        k = self.arrow(k, hi, At { choice, ..at }).next;
                        operand = false;
                        if self.b.newline_before(k) && !self.any(k, &[",", ":", "?"]) {
                            return k;
                        }
                    }
                    "require" if self.is(k + 1, "(") && self.string(k + 2) => {
                        self.link(k + 2);
                        k += 1;
                        operand = false;
                    }
                    _ => {
                        k += 1;
                        operand = false;
                    }
                }
                continue;
            }
            if self.b.newline_before(k) && !self.continues(k) {
                return k;
            }
            match t {
                "." | "?." => {
                    k += 1;
                    k += usize::from(self.word(k));
                }
                "(" | "[" => {
                    let end = self.close(k, hi);
                    self.exprs(k + 1, end, at);
                    k = end + 1;
                }
                "<" => match self.skip_type_args(k, hi) {
                    Some(n)
                        if self.any(n, &["(", ")", "]", ",", ";", ".", "?."])
                            || self.string(n)
                            || self.b.newline_before(n) =>
                    {
                        k = self.type_args(k, hi, at).max(k + 1)
                    }
                    _ => {
                        k += 1;
                        operand = true;
                    }
                },
                "=" => match self.assignment(k, i, hi, at) {
                    Some(next) => k = next.max(k + 1),
                    None => {
                        k += 1;
                        operand = true;
                    }
                },
                "?" => {
                    ternary += 1;
                    k += 1;
                    operand = true;
                }
                ":" if ternary > 0 => {
                    ternary -= 1;
                    k += 1;
                    operand = true;
                }
                "," if comma => {
                    k += 1;
                    operand = true;
                }
                "!" | "++" | "--" => k += 1,
                "as" | "satisfies" => {
                    k = if self.is(k + 1, "const") {
                        k + 2
                    } else {
                        self.typ(k + 1, hi, at, None)
                    }
                }
                "in" | "instanceof" => {
                    k += 1;
                    operand = true;
                }
                ";" | ")" | "]" | "}" | "," | ":" | "{" | "@" | "=>" => return k,
                _ if self.b.kind(k) == Some(Tk::Op) => {
                    k += 1;
                    operand = true;
                }
                _ => return k,
            }
        }
        k
    }
    fn element(&mut self, i: usize, end: u32, hi: usize, at: At) -> usize {
        let mut k = i + 1;
        while k < hi && self.start(k) < end {
            if self.is(k, "{") && self.holes.contains(&self.start(k)) {
                let close = self.close(k, hi);
                self.exprs(k + 1, close, at);
                k = close + 1;
            } else {
                k += 1;
            }
        }
        k
    }

    /// Whether an arrow function starts at `i`. After a `?`, the colon in
    /// `a ? (b) : c => d` does not announce a return type.
    fn arrow_at(&self, i: usize, hi: usize, choice: bool) -> bool {
        let mut k = i;
        if self.is(k, "async") {
            if self.b.newline_before(k + 1) {
                return false;
            }
            if self.b.ident(k + 1) {
                return self.is(k + 2, "=>");
            }
            k += 1;
        }
        if self.is(k, "<") {
            if self.elements.contains_key(&self.start(k)) {
                return false;
            }
            match self.skip_generics(k, hi) {
                Some(n) => k = n,
                None => return false,
            }
        }
        if !self.is(k, "(") || k >= hi {
            return false;
        }
        let end = self.close(k, hi);
        if self.is(end + 1, "=>") {
            return end + 1 < hi;
        }
        if !self.is(end + 1, ":") || end + 1 >= hi {
            return false;
        }
        if choice && end > k + 1 && !(self.b.ident(k + 1) && self.any(k + 2, &[":", "?"])) {
            return false;
        }
        // A return type, then the arrow.
        let mut n = end + 2;
        let mut angle = 0;
        while n < hi && n < end + 200 {
            match self.text(n) {
                "=>" if angle == 0 => return true,
                "<" => angle += 1,
                ">" => angle -= 1,
                ";" | ")" | "]" | "}" | "=" | "&&" | "||" | "??" => return false,
                "," if angle == 0 => return false,
                _ if self.any(n, STATEMENTS) => return false,
                _ => {}
            }
            n = self.over(n, hi);
        }
        false
    }
    /// Like `skip_type_args`, for parameters with constraints and defaults.
    fn skip_generics(&self, i: usize, hi: usize) -> Option<usize> {
        let (mut k, mut angle) = (i, 0);
        while k < hi && k < i + 400 {
            match self.text(k) {
                "<" => angle += 1,
                ">" => {
                    angle -= 1;
                    if angle == 0 {
                        return Some(k + 1);
                    }
                }
                ";" | ")" | "}" | "]" | "&&" | "||" => return None,
                _ => {}
            }
            k = self.over(k, hi);
        }
        None
    }
    fn arrow(&mut self, i: usize, hi: usize, at: At) -> Callable {
        let mut k = i + usize::from(self.is(i, "async") && !self.is(i + 1, "=>"));
        let scope = self.open(ScopeKind::Function, self.start(k), at.scope);
        let choice = at.choice;
        let at = At {
            fun: scope,
            ..at.within(scope)
        };
        if self.is(k, "<") {
            k = self.type_params(k, hi, at);
        }
        let args;
        let mut ty = "".into();
        if self.is(k, "(") {
            let end = self.close(k, hi);
            self.params(k, end, at, NONE);
            args = self.inside(k, end, hi);
            k = end + 1;
            if self.is(k, ":") && k < hi {
                let n = self.typ(k + 1, hi, at, None);
                ty = self.type_name(k + 1, n);
                k = n;
            }
        } else {
            self.bind(scope, Kind::Parameter, k);
            args = (self.start(k), self.b.end(k));
            k += 1;
        }
        let head = self.upto(k, hi);
        k += usize::from(self.is(k, "=>"));
        if self.is(k, "{") && k < hi {
            let end = self.close(k, hi);
            if at.depth <= DEPTH {
                self.body(k + 1, end, at);
            }
            k = end + 1;
        } else {
            k = self.expr(k, hi, At { choice, ..at }, false);
        }
        self.fit(scope, self.upto(k.max(1) - 1, hi));
        Callable {
            next: k,
            args,
            head,
            ty,
        }
    }
    /// A function expression; `this` has the members in `home`, if known.
    fn function(&mut self, i: usize, hi: usize, at: At, home: u32) -> Callable {
        let start = self.start(i);
        let mut k = i + 1 + usize::from(self.is(i, "async"));
        k += usize::from(self.is(k, "*"));
        let outer = if home == NONE {
            self.without_this(at, start)
        } else {
            self.with_this(at, home, start)
        };
        let mut inner = outer;
        let mut id = None;
        if self.b.ident(k) {
            inner = outer.within(self.open(ScopeKind::Block, start, outer.scope));
            id = Some(self.declare(inner.scope, Kind::Variable, k));
            k += 1;
        }
        let c = self.callable(k, hi, inner, NONE);
        let end = self.upto(c.next.max(1) - 1, hi);
        if inner.scope != outer.scope {
            self.fit(inner.scope, end);
        }
        if outer.scope != at.scope {
            self.fit(outer.scope, end);
        }
        if let Some(id) = id {
            let s = self.b.sym(id);
            s.args = Some(c.args);
            s.full = (start, end.max(s.at.1));
            s.head = (start, c.head.clamp(s.at.1, s.full.1));
        }
        c
    }

    /// An object literal. Its members belong to `home`; without one, they
    /// only name members of whatever type is expected here.
    fn object(&mut self, i: usize, hi: usize, at: At, home: Option<u32>) -> usize {
        let end = self.close(i, hi);
        if at.depth > DEPTH {
            return end + 1;
        }
        let at = at.deeper();
        let at = At {
            choice: false,
            ..at
        };
        let exports = home == Some(self.exports);
        let home = home.unwrap_or(NONE);
        let mut own = None;
        let mut k = i + 1;
        while k < end {
            if self.is(k, ",") {
                k += 1;
                continue;
            }
            if self.is(k, "...") {
                if exports {
                    if let Some((module, "default", _)) = self.require(k + 1, end) {
                        self.b.file.globs.push(module.into());
                    }
                }
                k = self.expr(k + 1, end, at, false).max(k + 1);
                continue;
            }
            let first = k;
            let mut accessor = false;
            while self.any(k, &["async", "get", "set"])
                && (self.key(k + 1) || self.any(k + 1, &["[", "*"]))
            {
                accessor |= !self.is(k, "async");
                k += 1;
            }
            k += usize::from(self.is(k, "*"));
            let mut name = None;
            if self.is(k, "[") {
                let close = self.close(k, end);
                self.exprs(k + 1, close, at);
                k = close + 1;
            } else if self.key(k) {
                name = Some(k);
                k += 1;
            } else {
                k = self.over(k, end);
                continue;
            }
            let start = self.start(first);
            let method = self.any(k, &["(", "<"]) && k < end;
            if !method && !self.is(k, ":") {
                // `{ a }`, or `{ a = 1 }` in an assignment pattern. What a
                // module exports is renamed together with the variable.
                if let Some(n) = name.filter(|&n| self.b.ident(n) && !exports) {
                    self.b.mark(n, Role::Shorthand);
                }
                if self.is(k, "=") && k < end {
                    k = self.expr(k + 1, end, at, false).max(k + 1);
                }
                while k < end && !self.is(k, ",") {
                    k = self.over(k, end);
                }
                continue;
            }
            if exports && !method {
                if let Some(next) = name.and_then(|n| self.export_alias(n, k + 1, end)) {
                    k = next;
                    continue;
                }
            }
            let kind = match () {
                _ if exports && method => Kind::Function,
                _ if exports => Kind::Constant,
                _ if method && !accessor => Kind::Method,
                _ => Kind::Field,
            };
            let id = if home == NONE {
                if let Some(n) = name.filter(|&n| self.word(n)) {
                    self.b.mark(n, Role::Member);
                }
                None
            } else {
                name.and_then(|n| self.member(home, kind, n))
            };
            let inner = *own.get_or_insert_with(|| {
                let start = self.start(i);
                if home == NONE {
                    self.without_this(at, start)
                } else {
                    self.with_this(at, home, start)
                }
            });
            if method {
                let c = self.callable(k, end, inner, NONE);
                k = c.next;
                if let Some(id) = id {
                    let end = self.upto(k.max(1) - 1, end);
                    let s = self.b.sym(id);
                    s.full = (start, end.max(s.at.1));
                    s.head = (start, c.head.clamp(s.at.1, s.full.1));
                    s.args = (!accessor).then_some(c.args);
                    s.ty = c.ty;
                }
            } else {
                let mut v = self.value(k + 1, end, at, id, Some(inner));
                k = v.next.max(k + 1);
                if let Some(id) = id {
                    let bare = self.b.end(name.unwrap());
                    if v.what == What::Object || v.head.saturating_sub(start) > 300 {
                        v.head = bare;
                    }
                    if first_value(&v.ty) && !exports {
                        v.ty = "".into();
                    }
                    let end = self.upto(k - 1, end);
                    self.describe(id, start, v, end);
                }
            }
            while k < end && !self.is(k, ",") {
                k = self.over(k, end);
            }
        }
        if let Some(inner) = own.filter(|o| o.scope != at.scope) {
            self.fit(inner.scope, self.upto(end, hi));
        }
        end + 1
    }
    /// `exports.a = b` or `{ a: b }` in `module.exports`: another name for
    /// something declared here or in another module.
    fn export_alias(&mut self, name: usize, i: usize, hi: usize) -> Option<usize> {
        if !self.word(name) || self.known.contains_key(&(self.exports, self.text(name))) {
            return None;
        }
        if self.b.ident(i) && self.ends(i + 1, hi) && !self.is(i, "undefined") {
            self.import_symbol(self.exports, name, "", self.text(i));
            return Some(i + 1);
        }
        let (module, original, next) = self.require(i, hi)?;
        self.import_symbol(self.exports, name, module, original);
        self.link(next - 2 - 2 * usize::from(original != "default"));
        Some(next)
    }

    /// The value at `i` of a declaration or assignment to the symbol `id`.
    /// `own` is where a plain function sees its `this`.
    fn value(&mut self, i: usize, hi: usize, at: At, id: Option<usize>, own: Option<At>) -> Value {
        let mut v = Value {
            next: i,
            what: What::Plain,
            ty: "".into(),
            args: None,
            head: 0,
            bases: Vec::new(),
        };
        if at.depth > DEPTH {
            v.next = self.over(i, hi);
            v.head = self.upto(i, hi);
            return v;
        }
        let at = at.deeper();
        let function = self.is(i, "function")
            || self.is(i, "async") && self.is(i + 1, "function") && !self.b.newline_before(i + 1);
        let arrow = !function
            && (self.arrow_at(i, hi, at.choice)
                || self.b.ident(i) && self.is(i + 1, "=>") && i + 1 < hi);
        if function || arrow {
            let c = if arrow {
                self.arrow(i, hi, at)
            } else {
                let home = match (own, id) {
                    (Some(own), _) => own.this,
                    (None, Some(id)) if self.uppercase(id) => self.function_home(id),
                    _ => NONE,
                };
                self.function(i, hi, at, home)
            };
            v.next = c.next;
            if arrow || self.ends(c.next, hi) {
                v.what = What::Function;
                v.args = Some(c.args);
                v.head = c.head;
                v.ty = c.ty;
                return v;
            }
        } else if self.any(i, &["class", "@"]) {
            let mut k = i;
            while self.is(k, "@") && k < hi {
                k = self.decorator(k, hi, at);
            }
            if self.is(k, "class") {
                let class = self.class(k, hi, at, id);
                if self.ends(class.next, hi) {
                    return class;
                }
                v.next = class.next;
            }
        } else if let Some(open) = self.object_value(i, hi) {
            let home = id.map(|id| self.home(id));
            let next = self.object(open, hi, at, home);
            // `Object.freeze({ … })`
            v.next = if self.is(open - 1, "(") && open > i {
                next + 1
            } else {
                next
            };
            v.head = self.upto(open, hi);
            let kept = self.is(v.next, "as") && self.is(v.next + 1, "const")
                || self.is(v.next, "satisfies");
            if kept || self.ends(v.next, hi) {
                v.what = What::Object;
                v.ty = home.map_or("".into(), |h| self.owner(h));
            }
        }
        if v.next == i {
            v.next = self.expr(i, hi, at, false);
            v.ty = self.infer(i, v.next, at);
        } else if !self.ends(v.next, hi) {
            v.next = self.expr_from(v.next, hi, at, false, false);
        }
        v.head = v.head.max(self.upto(v.next.max(1) - 1, hi));
        v
    }
    fn uppercase(&self, id: usize) -> bool {
        let s = &self.b.file.symbols[id];
        s.name.starts_with(char::is_uppercase) && matches!(s.kind, Kind::Constant | Kind::Variable)
    }
    /// The `{` of a value that is an object literal: by itself, in
    /// `Object.freeze(…)`, or as a fallback in `a.b || { … }`.
    fn object_value(&self, i: usize, hi: usize) -> Option<usize> {
        if self.is(i, "{") {
            return Some(i);
        }
        if self.is(i, "Object")
            && self.any(i + 2, &["freeze", "seal"])
            && self.is(i + 3, "(")
            && self.is(i + 4, "{")
        {
            return Some(i + 4).filter(|&k| self.close(k, hi) + 1 == self.close(i + 3, hi));
        }
        let mut k = i;
        while self.b.ident(k) && self.is(k + 1, ".") {
            k += 2;
        }
        (self.word(k) && self.any(k + 1, &["||", "??"]) && self.is(k + 2, "{") && k + 2 < hi)
            .then_some(k + 2)
    }

    /// The type of the expression `lo..hi`, as far as its form tells.
    fn infer(&self, lo: usize, hi: usize, at: At) -> Box<str> {
        let mut i = lo;
        if self.is(i, "await") {
            i += 1;
        }
        if i >= hi {
            return "".into();
        }
        // `… as T` with nothing that binds more loosely before it.
        let mut cast = None;
        let mut k = i;
        while k < hi && k < i + 200 {
            if self.is(k, "as") && k > i && !self.any(k - 1, &[".", "?."]) {
                cast = Some(k + 1);
            } else if self.any(k, &["||", "&&", "??", "?", ","]) {
                cast = None;
                break;
            }
            k = self.over(k, hi);
        }
        if let Some(k) = cast {
            return if self.is(k, "const") {
                "".into()
            } else {
                self.type_name(k, hi)
            };
        }
        if self.string(i) && self.template_end(i, hi) == hi {
            let regex = self.text(i).starts_with('/');
            return if regex { "RegExp" } else { "string" }.into();
        }
        if self.is(i, "[") && self.close(i, hi) + 1 == hi {
            return "Array".into();
        }
        if hi == i + 1 {
            if self.b.kind(i) == Some(Tk::Number) {
                return "number".into();
            }
            return match self.text(i) {
                "true" | "false" => "boolean".into(),
                "this" if at.this != NONE => self.owner(at.this),
                name if self.b.ident(i) => match self.find(at.scope, name) {
                    Some(id) => {
                        let s = &self.b.file.symbols[id];
                        let value = s.kind.is_value() && !s.ty.ends_with("()");
                        s.ty.chars().filter(|_| value).collect::<String>().into()
                    }
                    _ => "".into(),
                },
                _ => "".into(),
            };
        }
        let new = self.is(i, "new");
        let mut n = i + usize::from(new);
        let first = n;
        while new && self.b.ident(n) && self.is(n + 1, ".") {
            n += 2;
        }
        if !self.b.ident(n) {
            return "".into();
        }
        let mut k = n + 1;
        if self.is(k, "<") {
            match self.skip_type_args(k, hi) {
                Some(next) => k = next,
                None => return "".into(),
            }
        }
        let called = self.is(k, "(") && self.close(k, hi) + 1 == hi;
        if new && (called || k == hi) {
            return self.text(n).into();
        }
        if called && n == first {
            return format!("{}()", self.text(n)).into();
        }
        "".into()
    }
    fn template_end(&self, i: usize, hi: usize) -> usize {
        let mut k = i + 1;
        while self.text(i).starts_with('`') && self.is(k, "${") && k < hi {
            k = self.close(k, hi) + 1;
            k += usize::from(self.string(k) && self.start(k) == self.b.end(k - 1));
        }
        k
    }

    // ----- assignments that declare --------------------------------------

    /// The tokens of `a.b.c` before the equals sign at `eq`.
    fn target(&self, eq: usize, lo: usize) -> Vec<usize> {
        let mut out = Vec::new();
        let mut k = eq;
        while k > lo && self.word(k - 1) && out.len() < 5 {
            out.push(k - 1);
            if k < lo + 2 || !self.is(k - 2, ".") {
                out.reverse();
                return out;
            }
            k -= 2;
        }
        Vec::new()
    }
    /// Members come into being by assignment: `this.x = …`, `exports.x = …`,
    /// `F.prototype.x = …`, `F.x = …`. Returns None for any other target.
    fn assignment(&mut self, eq: usize, lo: usize, hi: usize, at: At) -> Option<usize> {
        let parts = self.target(eq, lo);
        let texts: Vec<&str> = parts.iter().map(|&p| self.text(p)).collect();
        let last = *parts.last()?;
        let start = self.start(parts[0]);
        match texts[..] {
            ["this", name] if at.this != NONE => {
                let home = at.this;
                if self.known.contains_key(&(home, name)) {
                    return None;
                }
                self.promote(home);
                Some(self.assigned(home, last, start, eq, hi, at, Some(at)))
            }
            ["module", "exports"] if self.find(at.scope, "module").is_none() => {
                Some(self.export_whole(eq, last, start, hi, at))
            }
            ["exports", name] | ["module", "exports", name]
                if self.find(at.scope, "exports").is_none() =>
            {
                if self.is(eq + 1, "void") || self.known.contains_key(&(self.exports, name)) {
                    return None;
                }
                if let Some(next) = self.export_alias(last, eq + 1, hi) {
                    return Some(next);
                }
                let id = self.declare(self.exports, Kind::Constant, last);
                let v = self.value(eq + 1, hi, at, Some(id), None);
                let next = v.next;
                let end = self.upto(next.max(1) - 1, hi);
                self.describe(id, start, v, end);
                Some(next)
            }
            [name, "prototype", "constructor"] | [name, "constructor"] if !name.is_empty() => None,
            [name, "prototype"] if self.is(eq + 1, "{") => {
                let home = self.prototype(name, at);
                Some(self.object(eq + 1, hi, at, Some(home)))
            }
            [name, "prototype", _] => {
                let home = self.prototype(name, at);
                let own = At { this: home, ..at };
                Some(self.assigned(home, last, start, eq, hi, at, Some(own)))
            }
            ["window" | "globalThis" | "global" | "self", name]
                if self.b.ident(last)
                    && !self.known.contains_key(&(0, name))
                    && self.find(at.scope, texts[0]).is_none() =>
            {
                let id = self.declare(0, Kind::Variable, last);
                let v = self.value(eq + 1, hi, at, Some(id), None);
                let next = v.next;
                let end = self.upto(next.max(1) - 1, hi);
                self.describe(id, start, v, end);
                Some(next)
            }
            [name, member] if member != "prototype" => {
                let id = self.find(at.scope, name)?;
                let s = &self.b.file.symbols[id];
                let home = match s.kind {
                    Kind::Class => self.home(id),
                    Kind::Function => self.function_home(id),
                    // An object literal.
                    _ => *self.homes.get(&id)?,
                };
                if self.known.contains_key(&(home, member)) {
                    return None;
                }
                let own = At { this: home, ..at };
                Some(self.assigned(home, last, start, eq, hi, at, Some(own)))
            }
            _ => None,
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn assigned(
        &mut self,
        home: u32,
        name: usize,
        start: u32,
        eq: usize,
        hi: usize,
        at: At,
        own: Option<At>,
    ) -> usize {
        if self.known.contains_key(&(home, self.text(name))) {
            return self.value(eq + 1, hi, at, None, own).next;
        }
        let id = self.declare(home, Kind::Field, name);
        let mut v = self.value(eq + 1, hi, at, Some(id), own);
        if v.what == What::Object || v.head.saturating_sub(start) > 300 {
            v.head = self.b.end(name);
        }
        if first_value(&v.ty) {
            v.ty = "".into();
        }
        let next = v.next;
        let end = self.upto(next.max(1) - 1, hi);
        self.describe(id, start, v, end);
        next
    }
    /// The members of `name`, a constructor function or a type from elsewhere.
    fn prototype(&mut self, name: &'a str, at: At) -> u32 {
        if let Some(id) = self.find(at.scope, name) {
            let kind = self.b.file.symbols[id].kind;
            if matches!(kind, Kind::Function | Kind::Class) {
                let home = self.function_home(id);
                if kind == Kind::Function {
                    self.promote(home);
                }
                return home;
            }
        }
        if let Some(&home) = self.foreign.get(name) {
            return home;
        }
        let home = self.empty_scope(name, 0, 0);
        self.foreign.insert(name, home);
        home
    }
}
