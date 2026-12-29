use super::infer::{Ty, Types};
use crate::code::{
    lex::{ident_start, Lexer},
    model::{Builder, File, Kind, Role, ScopeKind, Tk, Token},
};
use crate::scan::Lang;
use std::collections::{HashMap, HashSet};

pub const KEYWORDS: &[&str] = &[
    "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "goto", "if", "in",
    "local", "nil", "not", "or", "repeat", "return", "then", "true", "until", "while",
];
pub const BUILTINS: &[&str] = &[
    "_ENV",
    "_G",
    "_VERSION",
    "arg",
    "assert",
    "bit",
    "bit32",
    "collectgarbage",
    "coroutine",
    "debug",
    "dofile",
    "error",
    "getfenv",
    "getmetatable",
    "io",
    "ipairs",
    "jit",
    "load",
    "loadfile",
    "loadstring",
    "math",
    "module",
    "next",
    "os",
    "package",
    "pairs",
    "pcall",
    "print",
    "rawequal",
    "rawget",
    "rawlen",
    "rawset",
    "require",
    "select",
    "self",
    "setfenv",
    "setmetatable",
    "string",
    "table",
    "tonumber",
    "tostring",
    "type",
    "unpack",
    "utf8",
    "warn",
    "xpcall",
];
const OPS: &[&str] = &["...", "..", "::", "==", "~=", "<=", ">=", "//", "<<", ">>"];

fn tokens(src: &str) -> Vec<Token> {
    let mut l = Lexer::new(src);
    if l.at("\u{feff}") {
        l.bump();
    }
    if l.at("#") {
        l.line_comment();
    }
    loop {
        l.space();
        let Some(c) = l.peek() else { break };
        match c {
            '-' if l.at("--") => match long(&l, 2) {
                Some((open, close)) => l.block_comment(&open, &close, false),
                None => l.line_comment(),
            },
            '[' => match long(&l, 0) {
                Some((open, close)) => l.quoted(&open, &close, false, true),
                None => l.op(OPS),
            },
            '"' | '\'' => string(&mut l, c),
            '0'..='9' => l.number(),
            '.' if l.byte(1).is_ascii_digit() => l.number(),
            _ if ident_start(c) => l.ident(""),
            _ => l.op(OPS),
        }
    }
    l.out
}

/// `[[` or `[==[` at `skip` bytes from here, with the matching end.
fn long(l: &Lexer, skip: usize) -> Option<(String, String)> {
    let s = l.rest()[skip..].strip_prefix('[')?;
    let level = s.len() - s.trim_start_matches('=').len();
    s[level..].starts_with('[').then(|| {
        let open = l.rest()[..skip + level + 2].to_owned();
        (open, format!("]{}]", "=".repeat(level)))
    })
}

fn string(l: &mut Lexer, quote: char) {
    let start = l.pos;
    l.pos += 1;
    while let Some(c) = l.peek() {
        match c {
            '\n' | '\r' => break,
            '\\' if l.byte(1) == b'z' => {
                l.pos += 2;
                l.space();
            }
            '\\' if l.at("\\\r\n") => l.pos += 3,
            '\\' => {
                l.pos += 1;
                l.bump();
            }
            _ => {
                l.bump();
                if c == quote {
                    break;
                }
            }
        }
    }
    l.push(Tk::Str, start);
}

pub fn parse(src: &str) -> File {
    let mut b = Builder::new(src, Lang::Lua, tokens(src), KEYWORDS);
    let Some(ends) = blocks(&b) else {
        // Keep bracket diagnostics on pathological nesting, but do not guess
        // symbol targets after discarding the scope structure.
        for i in 0..b.len() {
            if b.kind(i) == Some(Tk::Ident) {
                b.mark(i, Role::Uncertain);
            }
        }
        return b.finish();
    };
    let mut p = Lua {
        b,
        ends,
        names: HashMap::new(),
        types: Types::default(),
        open: Vec::new(),
        owners: HashMap::new(),
        members: HashMap::new(),
        origin: HashMap::new(),
        classes: HashSet::new(),
        scopes: HashMap::new(),
        loops: HashMap::new(),
        tables: HashMap::new(),
        line: (0, 1),
    };
    p.run();
    p.b.finish()
}

/// The token that ends the block which each token opens, for `function`,
/// `do`, `then`, `else` and `repeat`.
fn blocks(b: &Builder) -> Option<HashMap<usize, usize>> {
    const MAX_NESTING: usize = 256;
    let mut ends = HashMap::new();
    let mut open: Vec<usize> = Vec::new();
    for i in 0..b.len() {
        if b.kind(i) == Some(Tk::Str) || i > 0 && b.any(i - 1, &[".", ":"]) {
            continue;
        }
        match b.text(i) {
            "(" | "[" | "{" if b.close(i) < b.len() => open.push(i),
            ")" | "]" | "}" => {
                // Whatever is still open inside the brackets ends with them.
                if let Some(k) = open.iter().rposition(|&o| b.mate[o] == i as u32) {
                    for o in open.drain(k..).skip(1) {
                        ends.insert(o, i);
                    }
                }
            }
            "function" | "do" | "then" | "repeat" => open.push(i),
            "elseif" | "else" | "end" | "until" => {
                let fits = |&o: &usize| match b.text(i) {
                    "until" => b.is(o, "repeat"),
                    "end" => b.any(o, &["function", "do", "then", "else"]),
                    _ => b.is(o, "then"),
                };
                if open.last().is_some_and(fits) {
                    ends.insert(open.pop().unwrap(), i);
                }
                if b.is(i, "else") {
                    open.push(i);
                }
            }
            _ => {}
        }
        if open.len() > MAX_NESTING {
            return None;
        }
    }
    for o in open {
        ends.entry(o).or_insert(b.len());
    }
    Some(ends)
}

struct Lua<'a> {
    b: Builder<'a>,
    ends: HashMap<usize, usize>,
    /// The latest declaration of a name in each scope.
    names: HashMap<(u32, &'a str), usize>,
    types: Types,
    open: Vec<Context>,
    /// Variables that hold a table, and the name under which its members are
    /// kept: `M`, `M.sub`, or `M@12` for a second table called M.
    owners: HashMap<usize, Box<str>>,
    /// The variable that each table was first assigned to.
    origin: HashMap<Box<str>, usize>,
    members: HashMap<(Box<str>, &'a str), usize>,
    /// Tables with methods.
    classes: HashSet<Box<str>>,
    /// The scope in which the members of a table are declared.
    scopes: HashMap<Box<str>, u32>,
    /// Scopes of loop bodies, created with the loop variables.
    loops: HashMap<usize, u32>,
    /// Table constructors whose keys are members of a known table.
    tables: HashMap<usize, Box<str>>,
    line: (usize, usize),
}

struct Context {
    /// The token after it.
    end: usize,
    scope: u32,
    kind: In,
}

#[derive(Clone, PartialEq)]
enum In {
    Block,
    /// A function; `self` belongs to the named table.
    Function(Option<Box<str>>),
    Bracket,
    /// A table constructor, of a known table or not.
    Table(Option<Box<str>>),
}

/// What an expression evaluates to.
#[derive(Default)]
struct Value {
    /// A new table that needs a name.
    table: Option<usize>,
    /// The table it is an instance of or derived from.
    base: Option<(usize, usize)>,
    derived: bool,
    function: bool,
    module: Option<(usize, usize)>,
}

impl<'a> Lua<'a> {
    fn run(&mut self) {
        // The locals of a file are invisible to others.
        let all = (0, self.b.src.len() as u32 + 1);
        let chunk = self.b.scope(ScopeKind::Block, all, 0);
        self.open.push(Context {
            end: usize::MAX,
            scope: chunk,
            kind: In::Block,
        });
        let mut i = 0;
        while i < self.b.len() {
            while self.open.len() > 1 && self.open.last().unwrap().end <= i {
                self.open.pop();
            }
            i = self.token(i).max(i + 1);
        }
        self.types.apply(&mut self.b.file);
        for (&id, owner) in &self.owners {
            let first = self.origin.get(owner) == Some(&id);
            let s = &mut self.b.file.symbols[id];
            if first && s.kind == Kind::Variable && self.classes.contains(owner) {
                s.kind = Kind::Class;
            }
            if s.kind != Kind::Class || s.name != *owner {
                s.ty = owner.clone();
            }
        }
    }

    fn scope(&self) -> u32 {
        self.open.last().unwrap().scope
    }
    fn enter(&mut self, end: usize, scope: u32, kind: In) {
        let end = end.min(self.open.last().unwrap().end);
        self.open.push(Context { end, scope, kind });
    }
    fn after(&self, i: usize) -> usize {
        if self.b.is(i, "function") {
            return self.ends.get(&i).map_or(i, |&e| e) + 1;
        }
        match self.b.close(i) {
            c if c < self.b.len() => c + 1,
            _ => i + 1,
        }
    }
    /// The end of the expression at `i`.
    fn expression(&self, i: usize) -> usize {
        let b = &self.b;
        let n = b.len();
        let mut k = i;
        loop {
            while b.any(k, &["not", "-", "#", "~"]) {
                k += 1;
            }
            if k >= n {
                return n;
            }
            let value = b.kind(k) != Some(Tk::Op) || b.any(k, &["(", "{", "..."]);
            if !value || b.keyword(k) && !b.any(k, &["function", "nil", "true", "false"]) {
                return k.max(i);
            }
            let callable = b.ident(k) || b.is(k, "(");
            k = self.after(k);
            while callable && k < n {
                k = match b.text(k) {
                    _ if b.kind(k) == Some(Tk::Str) => k + 1,
                    "." | ":" if b.kind(k + 1) == Some(Tk::Ident) => k + 2,
                    "(" | "[" | "{" => self.after(k),
                    _ => break,
                };
            }
            const BINARY: [&str; 21] = [
                "+", "-", "*", "/", "//", "^", "%", "&", "~", "|", ">>", "<<", "..", "<", "<=",
                ">", ">=", "==", "~=", "and", "or",
            ];
            if !b.any(k, &BINARY) {
                return k.min(n);
            }
            k += 1;
        }
    }

    /// The variable called `name` as seen from here.
    fn find(&self, name: &str) -> Option<usize> {
        let scopes = self.open.iter().rev().map(|c| c.scope).chain([0]);
        let mut last = u32::MAX;
        for s in scopes {
            if s != last {
                if let Some(&id) = self.names.get(&(s, name)) {
                    return Some(id);
                }
            }
            last = s;
        }
        None
    }
    /// The table that holds the members of `a.b.c`, tokens `lo..hi`.
    fn owner(&self, lo: usize, hi: usize) -> Option<Box<str>> {
        let b = &self.b;
        if !b.ident(lo) || hi <= lo {
            return None;
        }
        let name = b.text(lo);
        let mut owner: Box<str> = match self.find(name) {
            Some(id) => match self.owners.get(&id) {
                Some(o) => o.clone(),
                // `self` as a parameter: `M.f = function(self)`
                None if name == "self" => self.me()?,
                None => return None,
            },
            None if name == "self" => self.me()?,
            // A global table from elsewhere.
            None => name.into(),
        };
        let mut i = lo + 1;
        while i + 1 < hi {
            if !b.is(i, ".") || b.kind(i + 1) != Some(Tk::Ident) {
                return None;
            }
            let member = self.members.get(&(owner.clone(), b.text(i + 1)));
            owner = match member.and_then(|id| self.owners.get(id)) {
                Some(o) => o.clone(),
                None if member.is_some() || owner.len() > 100 => return None,
                None => format!("{owner}.{}", b.text(i + 1)).into(),
            };
            i += 2;
        }
        Some(owner)
    }
    fn me(&self) -> Option<Box<str>> {
        self.open.iter().rev().find_map(|c| match &c.kind {
            In::Function(owner) => owner.clone(),
            _ => None,
        })
    }

    /// Declare a member of a table once.
    fn member(&mut self, owner: &str, i: usize, kind: Kind, full: (u32, u32)) -> usize {
        let key = (owner.into(), self.b.text(i));
        if let Some(&id) = self.members.get(&key) {
            return id;
        }
        let at = self.b.start(i);
        let scope = match self.scopes.get(owner) {
            Some(&s) => s,
            None => {
                // Empty, for nothing in it could be named without the table.
                let s = self.b.type_scope(owner, (at, at), 0);
                self.scopes.insert(owner.into(), s);
                s
            }
        };
        let id = self.b.declare(scope, kind, i);
        let s = self.b.sym(id);
        s.full = full;
        s.head = full;
        self.members.insert(key, id);
        id
    }

    fn token(&mut self, i: usize) -> usize {
        if self.b.kind(i) == Some(Tk::Str) {
            return i + 1;
        }
        let word = self.b.text(i);
        if i > 0 && self.b.any(i - 1, &[".", ":"]) {
            return i + 1;
        }
        match word {
            "local" => return self.local(i),
            "function" => return self.function(i, None, i),
            "for" => {
                let mut names = Vec::new();
                let mut k = i + 1;
                while self.b.ident(k) {
                    names.push(k);
                    k += 1;
                    if !self.b.is(k, ",") {
                        break;
                    }
                    k += 1;
                }
                let mut body = k;
                while body < self.b.len() && !self.b.any(body, &["do", "end"]) {
                    body = self.after(body);
                }
                if self.b.is(body, "do") {
                    let end = self.ends.get(&body).map_or(body, |&e| e);
                    let span = (self.b.start(body), self.b.end(end));
                    let span = self.within(span);
                    let scope = self.b.scope(ScopeKind::Block, span, self.scope());
                    let full = (self.b.start(i), self.b.end(body - 1));
                    let number = self.b.is(k, "=");
                    for n in names {
                        let id = self.declare(scope, Kind::Variable, n, full);
                        if number {
                            self.types.note(id, Ty::name("number"));
                        }
                    }
                    self.loops.insert(body, scope);
                }
                return k;
            }
            "do" | "then" | "else" | "repeat" => {
                let end = self.ends.get(&i).map_or(i, |&e| e);
                // The condition after `until` sees the locals of the loop.
                let end = match self.b.is(end, "until") {
                    true => self.expression(end + 1),
                    false => end,
                };
                let scope = match self.loops.remove(&i) {
                    Some(s) => s,
                    None => {
                        let last = self.b.end(end.max(i + 1).min(self.b.len()) - 1);
                        let span = self.within((self.b.start(i), last));
                        self.b.scope(ScopeKind::Block, span, self.scope())
                    }
                };
                self.enter(end, scope, In::Block);
            }
            "setmetatable" if self.b.is(i + 1, "(") => self.metatable(i),
            "return" if self.open.len() == 1 => self.exports(i + 1),
            "goto" if self.b.ident(i + 1) => self.b.mark(i + 1, Role::Ignore),
            "::" if self.b.is(i + 2, "::") => self.b.mark(i + 1, Role::Ignore),
            "(" | "[" => {
                let scope = self.scope();
                self.enter(self.after(i), scope, In::Bracket);
            }
            "{" => {
                let scope = self.scope();
                let owner = self.tables.remove(&i);
                self.enter(self.after(i), scope, In::Table(owner));
            }
            "=" => return self.assignment(i),
            _ => {}
        }
        i + 1
    }
    /// Keep a span within the innermost scope, for broken code.
    fn within(&self, (a, b): (u32, u32)) -> (u32, u32) {
        let outer = self.b.file.scopes[self.scope() as usize].span;
        let a = a.clamp(outer.0, outer.1);
        (a, b.clamp(a, outer.1))
    }

    fn declare(&mut self, scope: u32, kind: Kind, i: usize, full: (u32, u32)) -> usize {
        let id = self.b.declare(scope, kind, i);
        let s = self.b.sym(id);
        s.full = full;
        s.head = full;
        self.names.insert((scope, self.b.text(i)), id);
        id
    }

    /// `local function f`, or `local a <const>, b = …`
    fn local(&mut self, i: usize) -> usize {
        let scope = self.scope();
        if self.b.is(i + 1, "function") {
            if !self.b.ident(i + 2) {
                return i + 1;
            }
            let id = self.declare(scope, Kind::Function, i + 2, (0, 0));
            return self.function(i + 1, Some(id), i);
        }
        let mut names = Vec::new();
        let mut k = i + 1;
        while self.b.ident(k) {
            names.push(k);
            k += 1;
            if self.b.is(k, "<") && self.b.is(k + 2, ">") {
                self.b.mark(k + 1, Role::Ignore);
                k += 3;
            }
            if !self.b.is(k, ",") {
                break;
            }
            k += 1;
        }
        if names.is_empty() {
            return i + 1;
        }
        let mut values = Vec::new();
        let mut end = k;
        if self.b.is(k, "=") {
            values = self.values(k + 1);
            end = values.last().map_or(k + 1, |v| v.1);
        }
        let full = (self.b.start(i), self.b.end(end - 1));
        // The new names are not visible in their own values.
        let found: Vec<Value> = values.iter().map(|&(a, z)| self.value(a, z)).collect();
        let more = values.len() == names.len();
        for (n, &name) in names.iter().enumerate() {
            let Some((value, &(a, z))) = found.get(n).zip(values.get(n)) else {
                let id = self.declare(scope, Kind::Variable, name, full);
                self.b.sym(id).from = full.1;
                let ty = if values.is_empty() {
                    Ty::Nothing
                } else {
                    Ty::Unknown
                };
                self.types.note(id, ty);
                continue;
            };
            let ty = match n + 1 < values.len() || more {
                true => self.infer(a, z),
                false => Ty::Unknown,
            };
            let id = if let Some((module, member)) = value.module {
                let path = self.string(module);
                let of = if member == 0 { "" } else { self.b.text(member) };
                let id = self.b.import(scope, name, &path, of);
                self.names.insert((scope, self.b.text(name)), id);
                let s = self.b.sym(id);
                s.full = full;
                s.head = full;
                id
            } else {
                self.declare(scope, Kind::Variable, name, full)
            };
            self.b.sym(id).from = full.1;
            if value.module.is_none() {
                self.assign(id, name, value, ty, a);
            }
        }
        k
    }
    fn string(&self, i: usize) -> String {
        let s = self.b.text(i);
        let s = s
            .trim_start_matches(['[', '='])
            .trim_end_matches([']', '=']);
        s.trim_matches(['"', '\'']).to_owned()
    }

    /// The spans of the expressions in a list.
    fn values(&self, i: usize) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        let mut a = i;
        loop {
            let z = self.expression(a);
            if z > a {
                out.push((a, z));
            }
            if !self.b.is(z, ",") || z == a {
                return out;
            }
            a = z + 1;
        }
    }

    /// Give a variable or member the value it is assigned.
    fn assign(&mut self, id: usize, name: usize, value: &Value, ty: Ty, at: usize) {
        if value.function {
            let s = self.b.sym(id);
            if s.kind == Kind::Variable && s.args.is_none() {
                s.kind = Kind::Function;
            }
            let start = s.full.0;
            self.signature(id, at, start);
            return;
        }
        let base = value.base.and_then(|(a, z)| self.owner_or_import(a, z));
        if value.base.is_some() && !value.derived {
            // `setmetatable({…}, Class)`: the keys belong to the class.
            let Some(base) = base else { return };
            if let Some(t) = value.table {
                self.tables.insert(t, base.clone());
            }
            self.types.note(id, Ty::Name(base.clone()));
            self.owners.entry(id).or_insert(base);
            return;
        }
        if value.table.is_none() && !value.derived {
            self.types.note(id, ty);
            return;
        }
        let owner = match self.owners.get(&id) {
            Some(o) => o.clone(),
            None => {
                let s = &self.b.file.symbols[id];
                let mut owner: Box<str> = match s.container.is_empty() {
                    true => s.name.clone(),
                    false => format!("{}.{}", s.container, s.name).into(),
                };
                let taken =
                    self.scopes.contains_key(&owner) || self.owners.values().any(|o| *o == owner);
                if taken || owner.len() > 100 {
                    let line = self.line_of(name);
                    owner = format!("{}@{line}", self.b.text(name)).into();
                }
                self.owners.insert(id, owner.clone());
                self.origin.insert(owner.clone(), id);
                owner
            }
        };
        if let Some(t) = value.table {
            self.tables.insert(t, owner.clone());
        }
        if let Some(base) = base {
            self.inherit(&owner, base);
        }
        if value.derived {
            self.classes.insert(owner);
        }
    }
    fn line_of(&mut self, i: usize) -> usize {
        let at = (self.b.start(i) as usize).max(self.line.0);
        self.line.1 += self.b.src[self.line.0..at].matches('\n').count();
        self.line.0 = at;
        self.line.1
    }
    /// A table, or the name of an imported one.
    fn owner_or_import(&self, lo: usize, hi: usize) -> Option<Box<str>> {
        let known = self.find(self.b.text(lo)).filter(|_| hi == lo + 1);
        if known.is_some_and(|id| self.b.file.symbols[id].import.is_some()) {
            return Some(self.b.text(lo).into());
        }
        self.owner(lo, hi)
    }
    /// `owner` takes the members it lacks from `base`.
    fn inherit(&mut self, owner: &str, base: Box<str>) {
        let Some(&id) = self.origin.get(owner).filter(|_| owner != &*base) else {
            return;
        };
        let bases = &mut self.b.sym(id).bases;
        if bases.len() < 8 && !bases.contains(&base) {
            bases.push(base);
            self.classes.insert(owner.into());
        }
    }
    /// The statement `setmetatable(Derived, { __index = Base })` at `i`.
    fn metatable(&mut self, i: usize) {
        let values = self.values(i + 2);
        let (Some(&(a, z)), Some(&(lo, hi))) = (values.first(), values.get(1)) else {
            return;
        };
        let base = if self.b.is(lo, "{") {
            self.index_of(lo)
        } else {
            Some((lo, hi))
        };
        let Some((lo, hi)) = base else { return };
        // An object made in a function is no class of its own.
        if z == a + 1 && self.open.len() > 1 {
            if let Some(id) = self.find(self.b.text(a)) {
                let class = self
                    .owners
                    .get(&id)
                    .is_some_and(|o| self.classes.contains(o));
                if !class {
                    if let Some(base) = self.owner_or_import(lo, hi) {
                        self.owners.insert(id, base);
                    }
                    return;
                }
            }
        }
        if let (Some(owner), Some(base)) = (self.owner(a, z), self.owner_or_import(lo, hi)) {
            self.inherit(&owner, base);
        }
    }

    /// What kind of thing `lo..hi` is, as far as its form tells.
    fn value(&self, lo: usize, hi: usize) -> Value {
        let b = &self.b;
        let mut v = Value::default();
        if b.is(lo, "function") && self.after(lo) == hi {
            v.function = true;
            return v;
        }
        // `{…}`, or `x or {…}`
        let mut table = lo;
        if hi > lo + 2 && b.is(hi - 1, "}") {
            let open = b.mate[hi - 1] as usize;
            if open > lo && open < hi && b.is(open - 1, "or") {
                table = open;
            }
        }
        if b.is(table, "{") && self.after(table) == hi {
            v.table = Some(table);
            return v;
        }
        if !b.ident(lo) {
            return v;
        }
        let word = b.text(lo);
        if word == "require" {
            let path = if b.is(lo + 1, "(") { lo + 2 } else { lo + 1 };
            let end = if path == lo + 2 { lo + 4 } else { lo + 2 };
            if b.kind(path) == Some(Tk::Str) {
                if end == hi {
                    v.module = Some((path, 0));
                } else if b.is(end, ".") && end + 2 == hi {
                    v.module = Some((path, end + 1));
                }
            }
            return v;
        }
        // The last call: `a.b.c(…)`
        let Some(open) = (b.is(hi - 1, ")")).then(|| b.mate[hi - 1] as usize) else {
            return v;
        };
        if open <= lo || open >= hi || !(lo..open).all(|k| b.any(k, &[".", ":"]) || b.ident(k)) {
            return v;
        }
        let first = self.values(open + 1);
        let path = |&(a, z): &(usize, usize)| {
            let plain = (a..z).all(|k| {
                if (k - a) % 2 == 0 {
                    b.ident(k)
                } else {
                    b.is(k, ".")
                }
            });
            (plain && z > a).then_some((a, z))
        };
        if word == "setmetatable" && open == lo + 1 {
            let (Some(&(a, z)), Some(second)) = (first.first(), first.get(1)) else {
                return v;
            };
            if b.is(a, "{") && self.after(a) == z {
                v.table = Some(a);
            } else {
                return v;
            }
            if b.is(second.0, "{") {
                // `{ __index = Base }`
                v.base = self.index_of(second.0);
                v.derived = v.base.is_some();
            } else if let Some(p) = path(second) {
                v.base = Some(p);
                // Whether this makes an instance or a subclass.
                v.derived = self.open.len() == 1;
            }
            return v;
        }
        let last = b.text(open - 1);
        let makes = matches!(last, "extend" | "subclass" | "derive" | "inherit");
        if makes && open >= lo + 3 {
            v.base = Some((lo, open - 2));
            v.derived = true;
        } else if matches!(last, "class" | "Class" | "newclass") && open == lo + 1 {
            v.base = first.iter().filter_map(path).next();
            v.derived = true;
        }
        v
    }
    /// The value of `__index` in the table constructor at `open`.
    fn index_of(&self, open: usize) -> Option<(usize, usize)> {
        let b = &self.b;
        let close = b.close(open).min(b.len());
        let mut k = open + 1;
        while k < close {
            if b.is(k, "__index") && b.is(k + 1, "=") {
                let end = self.expression(k + 2);
                return b.ident(k + 2).then_some((k + 2, end));
            }
            k = self.after(k);
        }
        None
    }

    /// The type of the expression `lo..hi`.
    fn infer(&self, lo: usize, hi: usize) -> Ty {
        let b = &self.b;
        if lo + 1 == hi {
            match b.kind(lo) {
                Some(Tk::Str) => return Ty::name("string"),
                Some(Tk::Number) => return Ty::name("number"),
                _ => {}
            }
            match b.text(lo) {
                "nil" => return Ty::Nothing,
                "true" | "false" => return Ty::name("boolean"),
                _ => {}
            }
        }
        if !b.ident(lo) {
            return Ty::Unknown;
        }
        let name = b.text(lo);
        let known = self.find(name);
        let base = match known {
            None if name == "self" => self.me().map_or(Ty::Unknown, Ty::Name),
            None => Ty::name(name),
            Some(id) => match self.owners.get(&id) {
                Some(o) => Ty::Name(o.clone()),
                None if self.b.file.symbols[id].import.is_some() => Ty::name(name),
                None => Ty::Same(id),
            },
        };
        if lo + 1 == hi {
            return if known.is_some() || name == "self" {
                base
            } else {
                Ty::Unknown
            };
        }
        if !b.any(lo + 1, &[".", ":"]) || b.kind(lo + 2) != Some(Tk::Ident) {
            return Ty::Unknown;
        }
        let member = b.text(lo + 2);
        let called = lo + 3 < hi && self.after(lo + 3) == hi;
        let arguments = b.any(lo + 3, &["(", "{"]) || b.kind(lo + 3) == Some(Tk::Str);
        if called && arguments {
            // By convention `X.new()` and `X:new()` make an X.
            let class = matches!(base, Ty::Name(_)) && name != "self";
            return match member {
                "new" if class => base,
                _ => Ty::Member(base.into(), member.into(), true),
            };
        }
        if lo + 3 == hi {
            return Ty::Member(base.into(), member.into(), false);
        }
        Ty::Unknown
    }

    /// `a, b.c = …` at the equals sign `i`, or a key in a table.
    fn assignment(&mut self, i: usize) -> usize {
        if i == 0 {
            return i + 1;
        }
        match self.open.last().unwrap().kind.clone() {
            In::Bracket => return i + 1,
            In::Table(owner) => {
                if self.b.kind(i - 1) != Some(Tk::Ident)
                    || !self.b.any(i.max(2) - 2, &["{", ",", ";"])
                {
                    return i + 1;
                }
                match owner {
                    Some(owner) => {
                        let end = self.expression(i + 1).max(i + 1);
                        let full = (self.b.start(i - 1), self.b.end(end - 1));
                        self.store(&owner, i - 1, i + 1, end, full);
                    }
                    None => self.b.mark(i - 1, Role::Ignore),
                }
                return i + 1;
            }
            _ => {}
        }
        // Targets, from the last to the first.
        let mut targets = Vec::new();
        let mut end = i;
        loop {
            let mut start = end;
            while start > 0 {
                let k = start - 1;
                let suffix = self.b.any(k, &["]", ")"]);
                let open = if suffix { self.b.mate[k] as usize } else { k };
                if suffix && open >= start || !suffix && self.b.kind(k) != Some(Tk::Ident) {
                    break;
                }
                start = open;
                if self.b.any(start.max(1) - 1, &[".", ":"]) && start > 0 {
                    start -= 1;
                } else if !suffix {
                    break;
                }
            }
            if start >= end {
                break;
            }
            targets.push((start, end));
            if start == 0 || !self.b.is(start - 1, ",") || targets.len() > 100 {
                break;
            }
            end = start - 1;
        }
        targets.reverse();
        let values = self.values(i + 1);
        let Some(first) = targets.first() else {
            return i + 1;
        };
        let last = values.last().map_or(i + 1, |v| v.1);
        let full = (self.b.start(first.0), self.b.end(last - 1));
        for (n, &(a, z)) in targets.iter().enumerate() {
            let value = values.get(n).copied().unwrap_or((last, last));
            if z == a + 1 && self.b.ident(a) {
                let name = self.b.text(a);
                let found = self.value(value.0, value.1);
                let ty = match value.0 < value.1 {
                    true => self.infer(value.0, value.1),
                    false => Ty::Unknown,
                };
                let id = match self.find(name) {
                    Some(id) => id,
                    None if name == "_" => continue,
                    None => {
                        if let Some((module, member)) = found.module {
                            let path = self.string(module);
                            let of = if member == 0 { "" } else { self.b.text(member) };
                            let id = self.b.import(0, a, &path, of);
                            let s = self.b.sym(id);
                            s.full = full;
                            s.head = full;
                            self.names.insert((0, name), id);
                            continue;
                        }
                        self.declare(0, Kind::Variable, a, full)
                    }
                };
                if self.b.file.symbols[id].import.is_none() {
                    self.assign(id, a, &found, ty, value.0);
                }
            } else if z >= a + 3 && self.b.is(z - 2, ".") {
                if let Some(owner) = self.owner(a, z - 2) {
                    self.store(&owner, z - 1, value.0, value.1, full);
                }
            }
        }
        i + 1
    }
    /// `owner.name = value`
    fn store(&mut self, owner: &str, name: usize, lo: usize, hi: usize, full: (u32, u32)) {
        let value = self.value(lo, hi);
        let kind = match value.function {
            true if self.b.is(lo + 2, "self") => Kind::Method,
            true => Kind::Function,
            false => Kind::Field,
        };
        let ty = if lo < hi {
            self.infer(lo, hi)
        } else {
            Ty::Unknown
        };
        if self.b.is(name, "__index") {
            self.classes.insert(owner.into());
        }
        let new = !self
            .members
            .contains_key(&(owner.into(), self.b.text(name)));
        let id = self.member(owner, name, kind, full);
        if value.function && !new {
            return;
        }
        self.assign(id, name, &value, ty, lo);
        if value.function {
            // `self` in it is the table.
            self.scopes.entry(owner.into()).or_insert(0);
            self.loops.insert(lo, id as u32);
        }
    }

    /// The table that a file returns is what `require` yields.
    fn exports(&mut self, i: usize) {
        let end = self.expression(i);
        let mut value = self.value(i, end);
        let mut path = (i, end);
        if self.b.is(i, "setmetatable") && self.b.ident(i + 2) {
            path = (i + 2, self.expression(i + 2));
            value.table = None;
        }
        let owner = match value.table {
            Some(t) => {
                self.tables.insert(t, "return {}".into());
                Some("return {}".into())
            }
            None => self
                .owner(path.0, path.1)
                .filter(|o| self.scopes.contains_key(o)),
        };
        if let Some(owner) = owner {
            self.b.file.default_export = owner;
        }
    }

    /// Set what is known from the parameter list of the function at `i`.
    fn signature(&mut self, id: usize, i: usize, start: u32) {
        let mut open = i + 1;
        while self.b.ident(open) || self.b.any(open, &[".", ":"]) {
            open += 1;
        }
        if !self.b.is(open, "(") {
            return;
        }
        let close = self.b.close(open).min(self.b.len() - 1).max(open);
        let args = (self.b.end(open), self.b.start(close).max(self.b.end(open)));
        let head = (start, self.b.end(close));
        let s = self.b.sym(id);
        s.args = Some(args);
        s.head = head;
    }

    /// The function at `i`. `local` is its symbol if already declared.
    fn function(&mut self, i: usize, local: Option<usize>, start: usize) -> usize {
        let end = self.ends.get(&i).copied().unwrap_or(i).min(self.b.len());
        let last = self.b.end(end.min(self.b.len() - 1));
        let full = (self.b.start(start), last);
        let mut open = i + 1;
        while self.b.kind(open) == Some(Tk::Ident) || self.b.any(open, &[".", ":"]) {
            open += 1;
        }
        let mut me = None;
        if let Some(id) = local {
            let s = self.b.sym(id);
            s.full = full;
            s.head = full;
            self.signature(id, i, full.0);
        } else if open == i + 2 {
            // A global, unless there is a local of that name.
            let id = match self.find(self.b.text(i + 1)) {
                Some(id) => id,
                None => self.declare(0, Kind::Function, i + 1, full),
            };
            let s = self.b.sym(id);
            if s.kind == Kind::Variable {
                s.kind = Kind::Function;
            }
            if s.args.is_none() && s.kind == Kind::Function {
                self.signature(id, i, full.0);
            }
        } else if open > i + 3 {
            let method = self.b.is(open - 2, ":");
            if let Some(owner) = self.owner(i + 1, open - 2) {
                let kind = if method { Kind::Method } else { Kind::Function };
                if method {
                    self.classes.insert(owner.clone());
                }
                let new = !self
                    .members
                    .contains_key(&(owner.clone(), self.b.text(open - 1)));
                let id = self.member(&owner, open - 1, kind, full);
                if new {
                    self.signature(id, i, full.0);
                }
                me = Some(owner);
            }
        } else if let Some(id) = self.loops.remove(&i) {
            // The value of a member.
            me = Some(self.b.file.symbols[id as usize].container.clone());
        }
        if !self.b.is(open, "(") {
            return i + 1;
        }
        let span = self.within((self.b.start(open), last));
        let mut parent = self.scope();
        if let Some(owner) = &me {
            parent = self.b.type_scope(owner, span, parent);
        }
        let scope = self.b.scope(ScopeKind::Function, span, parent);
        let close = self.b.close(open);
        let parameter_end = if close < end { close } else { open + 1 };
        for k in open + 1..parameter_end {
            if self.b.ident(k) {
                let at = (self.b.start(k), self.b.end(k));
                let id = self.declare(scope, Kind::Parameter, k, at);
                self.types.note(id, Ty::Unknown);
            }
        }
        self.enter(end, scope, In::Function(me));
        open + 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code::testing::{goto, no_errors, outline, refs, robust, Project};

    const SAMPLE: &str = r##"#!/usr/bin/env lua
--[==[ A block comment ]] with
   function end inside ]==]
local util = require("lib.util")
local trim, split = require "lib.util".trim, util.split
local M = { VERSION = "1.0", count = 0, nested = { deep = 1, [1] = 2, ["key"] = 3 } }

---@class Shape
local Shape = {}
Shape.__index = Shape
M.Shape = Shape

function Shape.new(x, y, ...)
  local self = setmetatable({ x = x, y = y }, Shape)
  self.name, self.tags = "shape", {}
  self.extra = select("#", ...)
  return self
end

function Shape:area() return 0 end
function Shape:move(dx, dy)
  self.x = self.x + dx; self.y = self.y + (dy or 0)
  return self
end
Shape.describe = function(self, prefix)
  return (prefix or "") .. self.name .. ":" .. self:area()
end

local Circle = setmetatable({}, { __index = Shape })
Circle.__index = Circle
Circle.PI = 3.14159

function Circle.new(r)
  local o = Shape.new(0, 0)
  setmetatable(o, Circle)
  o.r = r
  return o
end
function Circle:area() return self.PI * self.r ^ 2 // 1 end

local function fact(n) if n <= 1 then return 1 end return n * fact(n - 1) end
local memo <const>, handle <close> = {}, nil

function M.run(list, cb)
  local total, i = 0
  for i = 1, #list, 2 do total = total + i end
  for k, v in pairs(list) do
    if type(v) == 'table' then goto continue
    elseif v == nil then break
    else
      local n = v; total = total + n
    end
    ::continue::
  end
  while true do local x = 1; if x then break end end
  repeat
    local done = total > 10
    total = total + 1
  until done
  do local total = 5; print(total) end
  local c = Circle.new(2)
  print(c:area(), c.r, c:move(1, 2), c.name, Shape.new(1, 2):describe("a"))
  cb(function(a, b) return a + b end, [[long
  string function end]], "esc \" \z
     aped", '\065\x41\u{48}', 0x1p4, 3..2, 1e-5)
  M.count = M.count + 1
  return total, i, fact(total)
end

M.helper = fact
M.sub = {}
function M.sub.deep(a) return M.sub.other(a) end
M.sub.other = function(b) return b end
local t = {}
t.a, t.b = 1, 2
t["c"] = 3
local g = { on = function(e) return e.x end, "list"; key = M }
g.on { x = 1 }
g.on "str"
config = config or {}
config.level = 3
function setup(opts) counter = (counter or 0) + 1; return opts.level end
setup(config)
return M
"##;

    #[test]
    fn declarations() {
        no_errors(Lang::Lua, SAMPLE);
        robust(Lang::Lua, SAMPLE);
        assert_eq!(
            outline(Lang::Lua, SAMPLE),
            [
                "Import util",
                "Import trim",
                "Variable split: util::split",
                "Variable M: M",
                "Field M.VERSION: string",
                "Field M.count",
                "Field M.nested: M.nested",
                "Field M.nested.deep: number",
                "Class Shape",
                "Field Shape.__index: Shape",
                "Field M.Shape: Shape",
                "Function Shape.new",
                "Parameter x",
                "Parameter y",
                "Variable self: Shape",
                "Field Shape.x",
                "Field Shape.y",
                "Field Shape.name: string",
                "Field Shape.tags: Shape.tags",
                "Field Shape.extra",
                "Method Shape.area",
                "Method Shape.move",
                "Parameter dx",
                "Parameter dy",
                "Method Shape.describe",
                "Parameter self",
                "Parameter prefix",
                "Class Circle",
                "Field Circle.__index: Circle",
                "Field Circle.PI: number",
                "Function Circle.new",
                "Parameter r",
                "Variable o: Circle",
                "Field Circle.r",
                "Method Circle.area",
                "Function fact",
                "Parameter n",
                "Variable memo: memo",
                "Variable handle",
                "Function M.run",
                "Parameter list",
                "Parameter cb",
                "Variable total",
                "Variable i",
                "Variable i: number",
                "Variable k",
                "Variable v",
                "Variable n",
                "Variable x: number",
                "Variable done",
                "Variable total: number",
                "Variable c: Circle",
                "Parameter a",
                "Parameter b",
                "Field M.helper",
                "Field M.sub: M.sub",
                "Function M.sub.deep",
                "Parameter a",
                "Function M.sub.other",
                "Parameter b",
                "Variable t: t",
                "Field t.a: number",
                "Field t.b: number",
                "Variable g: g",
                "Function g.on",
                "Parameter e",
                "Field g.key: M",
                "Variable config: config",
                "Field config.level: number",
                "Function setup",
                "Parameter opts",
                "Variable counter",
            ]
        );
    }

    fn lua(marked: &str) {
        goto(&[("a.lua", marked)]);
    }

    #[test]
    fn scopes() {
        lua("local x = 1; local ¤x = x + 1; print(§x)");
        lua("local ¤x = 1; local x = §x + 1");
        lua("local ¤x = 1; do local x = 2 end print(§x)");
        lua("local x = 1; do local ¤x = 2; print(§x) end");
        lua("local x = 1; function f(¤x) return §x end");
        lua("local ¤x = 1; function f(y) x = 2 return §x end");
        lua("local function ¤f(n) return §f(n - 1) end");
        lua("repeat local ¤x = f() until §x");
        lua("local ¤x repeat local x = f() until x; print(§x)");
        lua("for i, ¤v in ipairs(t) do print(§v) end");
        lua("local ¤v; for i, v in ipairs(§v) do print(v) end");
        lua("for ¤i = 1, 10 do print(§i) end");
        lua("local ¤i; for i = §i, 10 do end");
        lua("if a then local x = 1 elseif b then local ¤x = 2; print(§x) else local x end");
        lua("local x; if a then local ¤x = 1; if b then else end print(§x) end");
        lua("function f() ¤g = 1 end function h() return §g end");
        lua("local ¤x <const>, y <close> = 1; f(function() return §x end)");
        lua("local ¤x = [==[ ]] ]=] ]==] --[[ local x = 1 ]] ; print(§x)");
        lua("local ¤x = 'a\\'' .. \"\\\"b\\\n\" --x\nprint(§x)");
        lua("local ¤x = t.end_ or t['end']; if t.x then print(§x) end");
        lua("local ¤t = { x = 1, ['a'] = 2 } return §t");
        let p = Project::new(&[(
            "a.lua",
            "local §n = 1\nlocal t = { n = n }\nfunction f(n) return n end\nprint(n, t.n, \"n\") -- n\ngoto n ::n::",
        )]);
        assert_eq!(
            p.rename("m").unwrap(),
            ["local m = 1\nlocal t = { n = m }\nfunction f(n) return n end\nprint(m, t.n, \"n\") -- n\ngoto n ::n::"]
        );
        let p = Project::new(&[("a.lua", "local §x = 1\nlocal y = 2\nreturn x + y")]);
        assert!(p.rename("y").is_err());
        let p = Project::new(&[(
            "a.lua",
            "local alpha = 1\nlocal function beta(gamma)\n  §\nend\n",
        )]);
        let labels = p.labels();
        for name in ["alpha", "beta", "gamma"] {
            assert!(labels.iter().any(|l| l == name), "{name} in {labels:?}");
        }
        // The locals of other files are their own.
        let p = Project::new(&[("a.lua", "§"), ("b.lua", "local secret = 1 shared = 2")]);
        let labels = p.labels();
        assert!(labels.iter().any(|l| l == "shared") && !labels.iter().any(|l| l == "secret"));
    }

    #[test]
    fn members() {
        lua("local M = {} function M.¤f() end M.§f()");
        lua("local M = {} function M:¤f() end M:§f()");
        lua("local M = {} function M:f() self.¤x = 1 end function M:g() return self.§x end");
        lua("local M = { ¤f = function() end } function M.g() M.§f() end");
        lua("local M = {} M.a = {} function M.a.¤f() end M.a.§f()");
        lua("local M = {} M.a = { ¤f = 1 } print(M.a.§f)");
        lua("local A = {} local B = {} function A.f() end function B.¤f() end B.§f()");
        lua("local A = {} A.__index = A function A.new() return setmetatable({}, A) end function A:¤go() end local a = A.new() a:§go()");
        lua("local A = {} A.__index = A function A.new() local o = {} setmetatable(o, A) o:§go() return o end function A:¤go() end");
        lua("local A = {} function A:¤go() end local B = setmetatable({}, { __index = A }) function B:run() self:§go() end");
        lua("local A = {} function A:¤go() end local B = {} setmetatable(B, { __index = A }) function B:run() self:§go() end");
        lua("local A = class() function A:¤go() end local B = class(A) function B:run() self:§go() end");
        lua("local A = Object:extend() function A:¤go() end local B = A:extend() function B:run() self:§go() end");
        lua("function f() local t = { ¤x = 1 } return t.§x end function g() local t = { x = 1 } end");
        lua("function f() local t = { x = 1 } end function g() local t = { ¤x = 1 } return t.§x end");
        let p = Project::new(&[(
            "a.lua",
            "local A = {} function A:one() end A.two = 2 local x = 1 A.§",
        )]);
        assert_eq!(p.labels(), ["one", "two"]);
        let p = Project::new(&[(
            "a.lua",
            "local A = { §size = 1 }\nlocal size = A.size\nfunction A:get(size) return self.size + size end",
        )]);
        assert_eq!(
            p.rename("len").unwrap(),
            ["local A = { len = 1 }\nlocal size = A.len\nfunction A:get(size) return self.len + size end"]
        );
    }

    #[test]
    fn modules() {
        goto(&[
            ("a.lua", "local m = require('lib.m') m.§run()"),
            (
                "lib/m.lua",
                "local M = {} function M.¤run() end function M.stop() end return M",
            ),
            ("lib/n.lua", "local M = {} function M.run() end return M"),
        ]);
        goto(&[
            ("a.lua", "local m = require 'm' m.§run()"),
            ("m.lua", "return { ¤run = function() end }"),
        ]);
        goto(&[
            ("a.lua", "local run = require('m').§run"),
            ("m/init.lua", "local M = {} M.¤run = 1 return M"),
        ]);
        goto(&[
            ("a.lua", "local Rect = require('rect') local r = Rect.new(1) r:§area()"),
            ("rect.lua", "local R = {} R.__index = R function R.new() return setmetatable({}, R) end function R:¤area() end return R"),
        ]);
        goto(&[("a.lua", "§shared()"), ("b.lua", "function ¤shared() end")]);
        refs(&[
            (
                "a.lua",
                "local m = require('m') m.¤run() local t = {} t.run() run()",
            ),
            (
                "m.lua",
                "local M = {} function M.¤§run() end function go() M.¤run() end return M",
            ),
        ]);
        // Nothing is said about what the workspace does not have.
        goto(&[
            ("a.lua", "local ¤x = require('socket') §x.tcp()"),
            ("b.lua", "function tcp() end"),
        ]);
    }

    #[test]
    fn deep_nesting() {
        for unit in [
            "(",
            "[",
            "{",
            "function() ",
            "if a then ",
            "repeat ",
            "for i=1,2 do ",
            "a=",
            "a.b",
            "local a=",
            "{a={",
            "f(function() local x = ",
            "else ",
            "end ",
            "until x ",
            "[[",
            "a.b,",
            "a={b=",
            "function a.b.c:d() ",
            "setmetatable({",
            "a[a",
            "local function f() ",
            "(f)",
        ] {
            for n in [1000, 100_000] {
                let now = std::time::Instant::now();
                let _ = parse(&unit.repeat(n));
                assert!(
                    now.elapsed().as_secs() < 15,
                    "{unit:?} {n} took {:?}",
                    now.elapsed()
                );
            }
        }
    }
}
