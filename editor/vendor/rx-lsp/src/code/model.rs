//! What the language parsers produce: tokens, scopes and declarations.
use crate::scan::Lang;
use std::collections::HashMap;

pub type Span = (u32, u32);
pub const NONE: u32 = u32::MAX;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tk {
    Comment,
    /// A string, character or regex literal, or a piece of one between
    /// interpolations. Interpolated code is emitted as ordinary tokens.
    Str,
    Number,
    /// Identifiers and keywords alike.
    Ident,
    Op,
}

#[derive(Clone, Copy, Debug)]
pub struct Token {
    pub kind: Tk,
    pub start: u32,
    pub end: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Module,
    Class,
    Struct,
    Interface,
    Enum,
    EnumMember,
    TypeAlias,
    TypeParam,
    Function,
    Method,
    Constructor,
    Field,
    Variable,
    Constant,
    Parameter,
    Macro,
    Import,
    /// A JSON key, or an HTML element with an id.
    Key,
    /// A CSS class, id or custom property.
    Style,
}

impl Kind {
    pub fn is_type(self) -> bool {
        use Kind::*;
        matches!(self, Class | Struct | Interface | Enum | TypeAlias)
    }
    pub fn is_callable(self) -> bool {
        use Kind::*;
        matches!(self, Function | Method | Constructor | Macro)
    }
    pub fn is_value(self) -> bool {
        use Kind::*;
        matches!(self, Variable | Constant | Parameter | Field)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Import {
    /// The module as written: `./util`, `crate::scan`, `os.path`, `fmt`.
    pub module: Box<str>,
    /// The name inside the module, or empty when the module itself is bound.
    pub name: Box<str>,
}

#[derive(Clone, Debug)]
pub struct Symbol {
    pub name: Box<str>,
    pub kind: Kind,
    /// The identifier itself, the part that a rename replaces.
    pub at: Span,
    /// The whole declaration, including its body.
    pub full: Span,
    /// The declaration without its body, shown on hover.
    pub head: Span,
    /// The scope in which the name is declared.
    pub scope: u32,
    /// First offset from which a local name is visible. `let x = x + 1` sets
    /// it to the end of the statement, so the right-hand `x` is the older one.
    pub from: u32,
    /// Name of the owning type or namespace, or empty.
    pub container: Box<str>,
    /// Simple name of the value's type, or of what a function returns.
    /// `f()` stands for "whatever `f` returns". Empty when unknown.
    pub ty: Box<str>,
    /// The parameter list between its parentheses, exclusive.
    pub args: Option<Span>,
    /// Base classes, implemented interfaces, embedded types.
    /// For an extension method, the type it extends.
    pub bases: Vec<Box<str>>,
    pub import: Option<Import>,
    /// Never meant by a name in another file: `static` in C, `private` in Java.
    pub private: bool,
    /// Generated names can be navigated but cannot be renamed as an isolated spelling.
    pub rename_unsafe: bool,
}

impl Symbol {
    /// A constructor that is spelled like its type and renamed with it.
    pub fn repeats_type(&self) -> bool {
        self.kind == Kind::Constructor && self.name == self.container
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScopeKind {
    File,
    Type,
    Function,
    Block,
}

#[derive(Clone, Debug)]
pub struct Scope {
    pub kind: ScopeKind,
    pub span: Span,
    pub parent: u32,
    /// For a type scope, the name of the type its members belong to, or `?`
    /// where `this` is not known although a type is further outside.
    pub owner: Box<str>,
}

/// How to treat an identifier that is not simply a variable reference.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    /// Names a member without a receiver: `Point { x: 1 }`, `f(x=1)`, `{x: 1}`.
    Member,
    /// Names a member and a variable at once: `{ x }` in JS, `Point { x }` in
    /// Rust. Renaming either one has to spell out both.
    Shorthand,
    /// Names a type or namespace, whatever else has that name: `Color Color;`.
    Type,
    /// Not a reference to anything we track: labels, attributes, tag names.
    Ignore,
    /// A dynamic reference with no known target. Same-spelled edits must refuse.
    Uncertain,
    /// Names a function where a variable of the same name is something else:
    /// a command in a shell script.
    Call,
}

pub struct HtmlFragment {
    pub at: Span,
    /// Empty for a fragment in the current document.
    pub module: Box<str>,
    pub name: Box<str>,
}

/// The analysis of one source file.
pub struct File {
    pub lang: Lang,
    /// Explicit source namespace/package, not inferred from a filename.
    pub namespace: Box<str>,
    /// Runtime-computed identifiers may hide references from the static
    /// analysis. Read-only navigation remains available; editing does not.
    pub rename_incomplete: bool,
    /// Computed property access can conceal runtime member references.
    pub rename_member_incomplete: bool,
    /// Every token except comments.
    pub tokens: Vec<Token>,
    pub comments: Vec<Span>,
    /// Index of the partner bracket, or NONE.
    pub mate: Vec<u32>,
    pub roles: HashMap<u32, Role>,
    /// Token ranges whose binding identities are not established well enough
    /// for editing. Unlike Role::Uncertain, these do not affect navigation.
    rename_opaque: Vec<(usize, usize)>,
    /// The type whose member a `Role::Member` token names, where the parser
    /// can tell and the resolver cannot: `struct P p = { .x = 1 }`.
    pub owners: HashMap<u32, Box<str>>,
    /// Tokens that name what an import with an alias refers to: the `a` in
    /// `import { a as b }`, mapped to the symbol `b`. For any other symbol, the
    /// token is a reference to it that scopes alone would not reveal.
    pub aliased: HashMap<u32, u32>,
    /// Further foldable regions; brackets and scopes fold by themselves.
    pub folds: Vec<Span>,
    pub symbols: Vec<Symbol>,
    pub scopes: Vec<Scope>,
    /// String literals that name another file: imports and includes.
    pub links: Vec<(Span, Box<str>)>,
    /// HTML hyperlinks to an element ID, separate from file/module links.
    pub html_fragments: Vec<HtmlFragment>,
    /// Fragment identities may be generated or entity-encoded.
    pub html_anchor_incomplete: bool,
    /// HTML markup path targets, exact relative file names (not module guesses).
    pub html_links: Vec<(Span, Box<str>)>,
    /// Modules whose names are all in scope: `from m import *`, `use m::*`.
    pub globs: Vec<Box<str>>,
    /// Name bound to a default export, as in `export default Foo`.
    pub default_export: Box<str>,
    pub errors: Vec<(Span, String)>,
    /// Embedded languages, such as scripts in HTML.
    pub regions: Vec<(Span, Lang)>,
    /// Innermost scope of each token.
    pub scope_of: Vec<u32>,
    by_name: HashMap<Box<str>, Vec<u32>>,
    declared_at: HashMap<u32, u32>,
}

/// Collects declarations while a language parser walks the tokens.
pub struct Builder<'a> {
    pub src: &'a str,
    pub lang: Lang,
    pub toks: Vec<Token>,
    pub mate: Vec<u32>,
    pub file: File,
    keywords: &'static [&'static str],
}

impl<'a> Builder<'a> {
    pub fn new(
        src: &'a str,
        lang: Lang,
        tokens: Vec<Token>,
        keywords: &'static [&'static str],
    ) -> Self {
        let mut comments = Vec::new();
        let mut toks = Vec::with_capacity(tokens.len());
        for t in tokens {
            if t.kind == Tk::Comment {
                comments.push((t.start, t.end));
            } else {
                toks.push(t);
            }
        }
        let mut b = Self {
            src,
            lang,
            mate: Vec::new(),
            file: File {
                lang,
                namespace: "".into(),
                rename_incomplete: false,
                rename_member_incomplete: false,
                tokens: Vec::new(),
                comments,
                mate: Vec::new(),
                roles: HashMap::new(),
                rename_opaque: Vec::new(),
                owners: HashMap::new(),
                aliased: HashMap::new(),
                folds: Vec::new(),
                symbols: Vec::new(),
                scopes: vec![Scope {
                    kind: ScopeKind::File,
                    span: (0, src.len() as u32 + 1),
                    parent: NONE,
                    owner: "".into(),
                }],
                links: Vec::new(),
                html_fragments: Vec::new(),
                html_anchor_incomplete: false,
                html_links: Vec::new(),
                globs: Vec::new(),
                default_export: "".into(),
                errors: Vec::new(),
                regions: Vec::new(),
                scope_of: Vec::new(),
                by_name: HashMap::new(),
                declared_at: HashMap::new(),
            },
            toks,
            keywords,
        };
        b.pair();
        b
    }

    /// Match brackets. An inner mismatch must not derail everything after
    /// it, so a closer looks further down the stack before giving up.
    fn pair(&mut self) {
        self.mate = vec![NONE; self.toks.len()];
        // Each bracket kind remembers its nearest opener. Unmatched closers
        // do not scan the entire stack; each opener is pushed/popped once.
        let mut open: Vec<(u8, usize, Option<usize>)> = Vec::new();
        let mut top = [None; 3];
        let slot = |c| match c {
            b'(' => 0,
            b'[' => 1,
            _ => 2,
        };
        let mut errors = Vec::new();
        for i in 0..self.toks.len() {
            let t = self.toks[i];
            if t.kind != Tk::Op {
                continue;
            }
            // The last byte: `${`, `#{` and `\(` open like a plain bracket.
            let c = self.src.as_bytes()[t.end as usize - 1];
            match c {
                b'(' | b'[' | b'{' => {
                    let k = slot(c);
                    open.push((c, i, top[k]));
                    top[k] = Some(open.len() - 1);
                }
                b')' | b']' | b'}' => {
                    let want = match c {
                        b')' => b'(',
                        b']' => b'[',
                        _ => b'{',
                    };
                    if let Some(k) = top[slot(want)] {
                        while open.len() > k + 1 {
                            let (o, j, previous) = open.pop().unwrap();
                            top[slot(o)] = previous;
                            errors.push((j, o));
                        }
                        let (o, j, previous) = open.pop().unwrap();
                        top[slot(o)] = previous;
                        self.mate[i] = j as u32;
                        self.mate[j] = i as u32;
                    } else {
                        errors.push((i, c));
                    }
                }
                _ => {}
            }
        }
        errors.extend(open.iter().map(|&(o, j, _)| (j, o)));
        errors.sort_unstable();
        for (i, c) in errors {
            let t = self.toks[i];
            let message = match c {
                b'(' | b'[' | b'{' => format!("「{}」が閉じられていません", c as char),
                _ => format!("対応する開き括弧がない「{}」です", c as char),
            };
            self.file.errors.push(((t.start, t.end), message));
        }
    }

    pub fn len(&self) -> usize {
        self.toks.len()
    }
    /// Token text, or "" beyond the end, so lookahead needs no bounds checks.
    pub fn text(&self, i: usize) -> &'a str {
        self.toks
            .get(i)
            .map_or("", |t| &self.src[t.start as usize..t.end as usize])
    }
    pub fn is(&self, i: usize, s: &str) -> bool {
        self.text(i) == s && self.toks[i].kind != Tk::Str
    }
    pub fn any(&self, i: usize, options: &[&str]) -> bool {
        self.toks.get(i).is_some_and(|t| t.kind != Tk::Str) && options.contains(&self.text(i))
    }
    pub fn kind(&self, i: usize) -> Option<Tk> {
        self.toks.get(i).map(|t| t.kind)
    }
    pub fn keyword(&self, i: usize) -> bool {
        self.kind(i) == Some(Tk::Ident) && self.keywords.contains(&self.text(i))
    }
    /// An identifier that is not a reserved word.
    pub fn ident(&self, i: usize) -> bool {
        self.kind(i) == Some(Tk::Ident) && !self.keywords.contains(&self.text(i))
    }
    pub fn start(&self, i: usize) -> u32 {
        self.toks.get(i).map_or(self.src.len() as u32, |t| t.start)
    }
    pub fn end(&self, i: usize) -> u32 {
        self.toks.get(i).map_or(self.src.len() as u32, |t| t.end)
    }
    /// Index of the closing bracket for the opening one at `i`, or the
    /// number of tokens if it is never closed.
    pub fn close(&self, i: usize) -> usize {
        match self.mate.get(i) {
            Some(&m) if m != NONE && m as usize > i => m as usize,
            _ => self.toks.len(),
        }
    }
    /// Whether a line break separates token `i` from the one before it.
    pub fn newline_before(&self, i: usize) -> bool {
        if i == 0 || i >= self.toks.len() {
            return true;
        }
        self.src[self.toks[i - 1].end as usize..self.toks[i].start as usize].contains(['\n', '\r'])
    }
    pub fn scope(&mut self, kind: ScopeKind, span: Span, parent: u32) -> u32 {
        self.file.scopes.push(Scope {
            kind,
            span,
            parent,
            owner: "".into(),
        });
        self.file.scopes.len() as u32 - 1
    }
    /// A scope whose declarations are members of the type `owner`.
    pub fn type_scope(&mut self, owner: &str, span: Span, parent: u32) -> u32 {
        let id = self.scope(ScopeKind::Type, span, parent);
        self.file.scopes[id as usize].owner = owner.into();
        id
    }

    /// Declare the identifier at token `i`. The leading `$` of PHP is not part of
    /// the name. Declarations in a type scope belong to that type.
    pub fn declare(&mut self, scope: u32, kind: Kind, i: usize) -> usize {
        let text = self.text(i);
        let skip = (text.len() - bare(self.lang, text).len()) as u32;
        self.declare_span(scope, kind, (self.start(i) + skip, self.end(i)))
    }
    pub fn declare_span(&mut self, scope: u32, kind: Kind, at: Span) -> usize {
        let owner = &self.file.scopes[scope as usize];
        let container = if owner.kind == ScopeKind::Type {
            owner.owner.clone()
        } else {
            "".into()
        };
        self.file.symbols.push(Symbol {
            name: self.src[at.0 as usize..at.1 as usize].into(),
            kind,
            at,
            full: at,
            head: at,
            scope,
            from: at.0,
            container,
            ty: "".into(),
            args: None,
            bases: Vec::new(),
            import: None,
            private: false,
            rename_unsafe: false,
        });
        self.file.symbols.len() - 1
    }
    pub fn sym(&mut self, id: usize) -> &mut Symbol {
        &mut self.file.symbols[id]
    }
    pub fn import(&mut self, scope: u32, i: usize, module: &str, name: &str) -> usize {
        let id = self.declare(scope, Kind::Import, i);
        self.sym(id).import = Some(Import {
            module: module.into(),
            name: name.into(),
        });
        id
    }
    /// `import { a as b }`: token `i` is `a`, `id` the symbol `b`.
    pub fn alias_of(&mut self, i: usize, id: usize) {
        self.file.aliased.insert(i as u32, id as u32);
    }
    /// Token `i` refers to symbol `id`, whatever the scopes say.
    pub fn bind(&mut self, i: usize, id: usize) {
        self.file.aliased.insert(i as u32, id as u32);
    }
    pub fn mark(&mut self, i: usize, role: Role) {
        self.file.roles.insert(i as u32, role);
    }
    /// Record an unsupported edit scope without changing read-only roles.
    pub fn mark_rename_opaque(&mut self, lo: usize, hi: usize) {
        let hi = hi.min(self.len());
        if lo < hi {
            self.file.rename_opaque.push((lo, hi));
        }
    }

    /// Token `i` names a member of the type `owner`.
    pub fn member_of(&mut self, i: usize, owner: &str) {
        self.mark(i, Role::Member);
        if !owner.is_empty() {
            self.file.owners.insert(i as u32, owner.into());
        }
    }

    /// The simple type name in tokens `lo..hi`: the last path segment before
    /// any type arguments, looking through references and smart pointers.
    pub fn type_name(&self, lo: usize, hi: usize) -> Box<str> {
        const WRAPPERS: [&str; 12] = [
            "Box",
            "Rc",
            "Arc",
            "RefCell",
            "Cell",
            "Mutex",
            "unique_ptr",
            "shared_ptr",
            "Promise",
            "Task",
            "Optional",
            "Awaitable",
        ];
        const QUALIFIERS: [&str; 14] = [
            "const", "mut", "dyn", "impl", "final", "readonly", "ref", "struct", "class", "enum",
            "volatile", "typename", "static", "inline",
        ];
        let mut found = "";
        let mut i = lo;
        while i < hi.min(self.len()) {
            let s = self.text(i);
            match self.toks[i].kind {
                Tk::Ident if QUALIFIERS.contains(&s) => {}
                Tk::Ident if matches!(s, "func" | "fn" | "function" | "chan") => break,
                Tk::Ident => {
                    if !found.is_empty() && !self.any(i - 1, &["::", ".", "\\"]) {
                        break;
                    }
                    found = s;
                }
                Tk::Op if s == "<" && WRAPPERS.contains(&found) => found = "",
                Tk::Op if s == "[" && WRAPPERS.contains(&found) => found = "",
                Tk::Op if matches!(s, "::" | "." | "\\") => {}
                Tk::Op if found.is_empty() && matches!(s, "&" | "*" | "?" | "(" | "&&") => {}
                // A lifetime or anything else ends a complete name.
                _ if found.is_empty() && s.starts_with('\'') => {}
                _ => break,
            }
            i += 1;
        }
        found.trim_start_matches('$').into()
    }

    /// Finish: index names and record the innermost scope of every token.
    pub fn finish(mut self) -> File {
        let f = &mut self.file;
        for (i, s) in f.symbols.iter().enumerate() {
            f.by_name.entry(s.name.clone()).or_default().push(i as u32);
            f.declared_at.entry(s.at.0).or_insert(i as u32);
        }
        // Later scopes are nested deeper when they start at the same offset.
        let mut order: Vec<u32> = (0..f.scopes.len() as u32).collect();
        order.sort_by_key(|&i| (f.scopes[i as usize].span.0, i));
        let mut next = 0;
        let mut stack: Vec<u32> = Vec::new();
        for t in &self.toks {
            while let Some(&id) = order.get(next) {
                if f.scopes[id as usize].span.0 > t.start {
                    break;
                }
                stack.push(id);
                next += 1;
            }
            while stack.len() > 1 && f.scopes[*stack.last().unwrap() as usize].span.1 <= t.start {
                stack.pop();
            }
            f.scope_of.push(*stack.last().unwrap());
        }
        // Merge overlapping token intervals so checks are logarithmic and
        // nested scopes do not retain duplicate records.
        f.rename_opaque.sort_unstable();
        let mut ranges: Vec<(usize, usize)> = Vec::new();
        for (lo, hi) in std::mem::take(&mut f.rename_opaque) {
            if let Some(last) = ranges.last_mut().filter(|last| lo <= last.1) {
                last.1 = last.1.max(hi);
            } else {
                ranges.push((lo, hi));
            }
        }
        f.rename_opaque = ranges;
        f.tokens = self.toks;
        f.mate = self.mate;
        self.file
    }
}

/// A name without the sigil that is not part of it.
pub fn bare(lang: Lang, text: &str) -> &str {
    match lang {
        Lang::Php | Lang::Css => text.strip_prefix('$').filter(|s| !s.is_empty()),
        _ => None,
    }
    .unwrap_or(text)
}

/// Whether a member can be named inside its type without a receiver.
fn implicit_receiver(lang: Lang) -> bool {
    use Lang::*;
    matches!(lang, Java | CSharp | Cpp | C | Kotlin | Swift | Ruby)
}

/// Whether a declaration in a type scope is part of a TypeScript namespace,
/// whose code names it plainly. Members of classes have other kinds.
fn namespace_member(lang: Lang, kind: Kind) -> bool {
    use Kind::*;
    matches!(lang, Lang::JS | Lang::Jsx)
        && matches!(kind, Function | Variable | Constant | Module | Import)
}

/// Whether a local may be used above the line that declares it.
fn hoists(lang: Lang) -> bool {
    use Lang::*;
    matches!(lang, JS | Jsx | Html | Python | Php | Bash)
}

impl File {
    pub fn rename_opaque(&self, token: usize) -> bool {
        self.rename_opaque
            .get(self.rename_opaque.partition_point(|&(_, hi)| hi <= token))
            .is_some_and(|&(lo, _)| lo <= token)
    }

    pub fn text<'s>(&self, src: &'s str, i: usize) -> &'s str {
        self.tokens
            .get(i)
            .map_or("", |t| &src[t.start as usize..t.end as usize])
    }
    /// The identifier at or just before a byte offset.
    pub fn token_at(&self, offset: u32) -> Option<usize> {
        let n = self.tokens.partition_point(|t| t.start <= offset);
        (n.saturating_sub(2)..n).rev().find(|&i| {
            let t = self.tokens[i];
            t.kind == Tk::Ident && t.start <= offset && offset <= t.end
        })
    }
    pub fn scope_at(&self, offset: u32) -> u32 {
        // Scopes nest, so the innermost is the one that starts last.
        let inside = |s: &&(usize, &Scope)| s.1.span.0 <= offset && offset < s.1.span.1;
        self.scopes
            .iter()
            .enumerate()
            .filter(|s| inside(&s))
            .max_by_key(|(i, s)| (s.span.0, *i))
            .map_or(0, |(i, _)| i as u32)
    }
    pub fn declaration(&self, token: usize) -> Option<usize> {
        let t = self.tokens.get(token)?;
        // `at` excludes a leading `$`.
        self.declared_at
            .get(&t.start)
            .or_else(|| self.declared_at.get(&(t.start + 1)))
            .map(|&i| i as usize)
            .filter(|&i| self.symbols[i].at.1 == t.end)
    }
    /// The first symbol declared at an offset.
    pub fn first_at(&self, offset: u32) -> Option<usize> {
        self.declared_at.get(&offset).map(|&i| i as usize)
    }
    pub fn named(&self, name: &str) -> impl Iterator<Item = usize> + '_ {
        self.by_name
            .get(name)
            .into_iter()
            .flatten()
            .map(|&i| i as usize)
    }
    pub fn lang_at(&self, offset: u32) -> Lang {
        self.regions
            .iter()
            .find(|(s, _)| s.0 <= offset && offset <= s.1)
            .map_or(self.lang, |r| r.1)
    }
    /// The type whose members are declared around a scope, if any.
    pub fn enclosing_type(&self, scope: u32) -> Option<&str> {
        self.enclosing_types(scope)
            .next()
            .filter(|owner| *owner != "?")
    }
    /// All types and namespaces around a scope, from the inside out.
    pub fn enclosing_types(&self, scope: u32) -> impl Iterator<Item = &str> {
        let up = |&s: &u32| Some(self.scopes[s as usize].parent).filter(|&p| p != NONE);
        std::iter::successors(Some(scope), up)
            .map(|s| &self.scopes[s as usize])
            .filter(|s| s.kind == ScopeKind::Type && !s.owner.is_empty())
            .take_while(|s| &*s.owner != "?")
            .map(|s| &*s.owner)
    }

    /// Whether symbol `id` can be named plainly at `offset` in `scope`.
    pub fn visible(&self, id: usize, offset: u32, innermost: bool) -> bool {
        let s = &self.symbols[id];
        let scope = &self.scopes[s.scope as usize];
        match scope.kind {
            ScopeKind::File => true,
            // The body of a class runs from top to bottom.
            ScopeKind::Type if self.lang == Lang::Python => {
                s.kind == Kind::TypeParam || innermost && s.from <= offset
            }
            // Here members always need a receiver or a path.
            ScopeKind::Type if matches!(self.lang, Lang::Rust | Lang::Go) => {
                s.kind == Kind::TypeParam
            }
            ScopeKind::Type => {
                s.kind == Kind::TypeParam
                    || s.kind.is_type()
                    || innermost
                    || implicit_receiver(self.lang)
                    || namespace_member(self.lang, s.kind)
            }
            _ => {
                s.from <= offset
                    || s.at.0 <= offset && offset <= s.at.1
                    || hoists(self.lang_at(offset))
                    // Lua's parser can promote a local to a callable, class
                    // or import after inspecting its initializer. Its
                    // lexical visibility still starts at the recorded
                    // from offset. A local function declaration sets from
                    // at its name, so ordinary recursion is unaffected.
                    || self.lang != Lang::Lua && !s.kind.is_value()
            }
        }
    }

    /// Resolve a plain name by walking outwards from `scope`.
    pub fn lookup(
        &self,
        name: &str,
        scope: u32,
        offset: u32,
        accept: impl Fn(&Symbol) -> bool,
    ) -> Option<usize> {
        let found: Vec<usize> = self
            .named(name)
            .filter(|&i| !self.symbols[i].repeats_type() && accept(&self.symbols[i]))
            .collect();
        if found.is_empty() {
            return None;
        }
        let mut at = scope;
        // Python: a comprehension or a default value inside a class body still
        // sees the names of the class, a function does not.
        let mut direct = true;
        while at != NONE {
            let here = found
                .iter()
                .copied()
                .filter(|&i| self.symbols[i].scope == at && self.visible(i, offset, direct));
            let local = matches!(
                self.scopes[at as usize].kind,
                ScopeKind::Function | ScopeKind::Block
            );
            // The nearest preceding declaration shadows earlier ones.
            let best = if local {
                here.clone()
                    .filter(|&i| self.symbols[i].from <= offset)
                    .max_by_key(|&i| self.symbols[i].from)
                    .or_else(|| here.clone().next())
            } else {
                here.clone().next()
            };
            if best.is_some() {
                return best;
            }
            direct &=
                self.lang == Lang::Python && self.scopes[at as usize].kind == ScopeKind::Block;
            at = self.scopes[at as usize].parent;
        }
        None
    }
}

#[cfg(test)]
mod pair_tests {
    use super::*;

    fn brackets(src: &str) -> Builder<'_> {
        let tokens = src
            .bytes()
            .enumerate()
            .map(|(i, _)| Token {
                kind: Tk::Op,
                start: i as u32,
                end: i as u32 + 1,
            })
            .collect();
        Builder::new(src, Lang::Go, tokens, &[])
    }

    #[test]
    fn pair_recovers_with_nearest_matching_kind() {
        let b = brackets("([)[]{]");
        assert_eq!(b.mate, vec![2, NONE, 0, 4, 3, NONE, NONE]);
        assert_eq!(
            b.file.errors.iter().map(|(at, _)| *at).collect::<Vec<_>>(),
            vec![(1, 2), (5, 6), (6, 7)]
        );
    }

    #[test]
    fn pair_many_unmatched_closers_and_deep_nesting() {
        let malformed = "(".repeat(100_000) + &"]".repeat(100_000);
        let b = brackets(&malformed);
        assert_eq!(b.file.errors.len(), 200_000);
        assert!(b.mate.iter().all(|&m| m == NONE));
        let nested = "{".repeat(100_000) + &"}".repeat(100_000);
        let b = brackets(&nested);
        assert!(b.file.errors.is_empty());
        assert_eq!(b.mate[0], 199_999);
        assert_eq!(b.mate[99_999], 100_000);
    }
}
