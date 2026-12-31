//! Which declaration does a name refer to?
//!
//! Plain names follow scopes and imports and are reliable. Members depend on
//! the receiver's type, which is known only from annotations, constructor
//! calls and declared return types. When it is not known, every member with
//! that name is a candidate and the answer is marked as uncertain.
use super::{
    family,
    index::{go_test_file, same_go_package, Entry, Index, Source},
    keywords, kotlin_origin,
    model::{bare, Import, Kind, Role, ScopeKind, Span, Symbol, Tk, NONE},
};
use crate::scan::Lang;
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
};

mod php_static;
pub mod rust;

/// The path of a static HTML hyperlink is not a language module name.
/// Resolve only against the source's exact decoded directory, never by
/// suffix, extension substitution, default index, web-root guessing or IO.
pub(super) fn html_path_key(from: &str, relative: &str) -> Option<String> {
    let path = from.strip_prefix("file:///")?;
    if relative.is_empty() || relative.starts_with('/') || relative.ends_with('/') {
        return None;
    }
    let mut parts: Vec<&str> = path.split('/').collect();
    parts.pop()?;
    if parts
        .iter()
        .any(|p| p.is_empty() || matches!(*p, "." | ".."))
    {
        return None;
    }
    // A Windows drive prefix is not a directory that can be traversed up.
    let minimum = usize::from(parts.first().is_some_and(|p| p.ends_with(':')));
    for component in relative.split('/') {
        match component {
            "" => return None,
            "." => {}
            ".." if parts.len() > minimum => {
                parts.pop();
            }
            ".." => return None,
            p => parts.push(p),
        }
    }
    Some(format!("file:///{}", parts.join("/")))
}

// Internal Ruby class-object receiver marker, not a valid constant path.
pub(super) const RUBY_SINGLETON: &str = "::<singleton>";
fn ruby_owner(s: &Symbol) -> Box<str> {
    if s.container.is_empty() {
        s.name.clone()
    } else {
        format!("{}::{}", s.container, s.name).into()
    }
}

const DEPTH: usize = 8;

fn script(lang: Lang) -> bool {
    matches!(lang, Lang::JS | Lang::Jsx | Lang::Html)
}

/// A declaration, together with where it is.
#[derive(Clone, Debug)]
pub struct Def {
    pub key: String,
    pub uri: String,
    pub range: [u32; 4],
    /// None stands for a whole file, the target of a module import.
    pub symbol: Option<Symbol>,
    /// Declared inside a function, thus invisible to other files.
    pub local: bool,
}

impl Def {
    pub fn same(&self, other: &Def) -> bool {
        self.key == other.key
            && self.symbol.as_ref().map(|s| s.at) == other.symbol.as_ref().map(|s| s.at)
    }
    pub fn kind(&self) -> Option<Kind> {
        self.symbol.as_ref().map(|s| s.kind)
    }
}

#[derive(Default, Debug)]
pub struct Found {
    pub defs: Vec<Def>,
    pub certain: bool,
    /// A deferred initializer or relative static call is navigation-only. Even
    /// an empty result must veto a potential same-name partial member rename.
    pub call_derived: bool,
}

impl Found {
    fn sure(defs: Vec<Def>) -> Self {
        Self {
            defs,
            certain: true,
            call_derived: false,
        }
    }
    fn maybe(defs: Vec<Def>) -> Self {
        Self {
            defs,
            certain: false,
            call_derived: false,
        }
    }
    fn derived(defs: Vec<Def>) -> Self {
        Self {
            defs,
            certain: false,
            call_derived: true,
        }
    }
}

/// Exact nominal identity for a proven read-only initializer call.
#[derive(Debug, Clone)]
pub struct CallType {
    key: String,
    nominal: Span,
    name: Box<str>,
}

/// What stands before a member operator.
#[derive(Debug, Clone)]
pub enum Receiver {
    Types(Vec<Box<str>>),
    Module(Box<str>),
    /// An ordinary call-derived receiver with a proven nominal
    /// type, or an intentionally unresolved call. Neither is a rename proof.
    CallDerived(Option<CallType>),
    Unknown,
}

/// Whether a declaration can be meant where only a type is possible.
fn names_type(s: &Symbol) -> bool {
    s.kind.is_type() || matches!(s.kind, Kind::TypeParam | Kind::Import | Kind::Module)
}

pub struct Resolver<'a> {
    pub index: &'a Index,
    pub source: &'a Source,
    /// Files by the module that names them and the file it is named in.
    files: RefCell<HashMap<(String, String), Files<'a>>>,
}

type Files<'a> = Vec<(&'a String, &'a Entry)>;

/// Languages that declare a type in one place. Elsewhere it may be reopened
/// or extended in other files.
fn closed_types(lang: Lang) -> bool {
    matches!(lang, Lang::Python | Lang::Php | Lang::Lua)
}

/// Languages where declarations of other files are in scope without imports.
pub fn shares_globals(lang: Lang) -> bool {
    use Lang::*;
    matches!(
        lang,
        Go | Java | Kotlin | CSharp | Swift | C | Cpp | Php | Ruby | Lua | Css
    )
}

pub fn member_op(lang: Lang, op: &str) -> bool {
    use Lang::*;
    match op {
        "." => !matches!(lang, Php | Bash | Css | Json),
        "?." => matches!(lang, JS | Jsx | Html | Swift | Kotlin | CSharp),
        "!." => matches!(lang, JS | Jsx | Swift | CSharp),
        // `map(&:name)` calls `name` on something.
        "&." | "&:" => lang == Ruby,
        "->" => matches!(lang, C | Cpp | Php),
        "?->" => lang == Php,
        "::" => matches!(lang, Rust | Cpp | Php | Ruby | Java | Kotlin | CSharp),
        ":" => lang == Lua,
        _ => false,
    }
}

/// Whether a file's importers see `s` as a member of the module. In Lua the
/// module is the table that the file returns.
pub fn exports(e: &Entry, s: &Symbol) -> bool {
    match e.lang {
        Lang::Lua if !e.default_export.is_empty() => s.container == e.default_export,
        _ => s.container.is_empty(),
    }
}

/// Split a module path as written into comparable segments.
pub fn segments(module: &str) -> Vec<&str> {
    let mut parts: Vec<&str> = module
        .split(['/', '\\', '.', ':'])
        .filter(|s| !matches!(*s, "" | "crate" | "self" | "super" | "@" | "~"))
        .collect();
    let extension = |s: &str| {
        matches!(
            s,
            "js" | "jsx"
                | "ts"
                | "tsx"
                | "mjs"
                | "cjs"
                | "h"
                | "hpp"
                | "hh"
                | "css"
                | "php"
                | "sh"
                | "lua"
                | "rb"
        )
    };
    if parts.len() > 1 && module.contains('.') && extension(parts[parts.len() - 1]) {
        parts.pop();
    }
    parts
}

/// The path of a file without its extension.
fn stem(key: &str) -> &str {
    let name = key.rfind('/').map_or(0, |n| n + 1);
    key[name..].find('.').map_or(key, |n| &key[..name + n])
}

/// The path relative to the directory of `from` as an absolute one.
fn join(from: &str, relative: &str) -> String {
    let mut at: Vec<&str> = from.split('/').collect();
    at.pop();
    for part in relative.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                at.pop();
            }
            p => at.push(p),
        }
    }
    at.join("/")
}

/// `is_module` for JavaScript, where names are exact but for the extension.
/// A name without a path is a package, which a file in the workspace is not.
fn script_module(key: &str, from: &str, module: &str) -> bool {
    let base = match key.rsplit_once('.') {
        Some((base, "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "mts" | "cts")) => {
            base.strip_suffix(".d").unwrap_or(base)
        }
        _ => key,
    };
    if module.starts_with("file://") {
        return module == key || module == base;
    }
    let relative =
        matches!(module, "." | "..") || module.starts_with("./") || module.starts_with("../");
    let path = if relative {
        join(from, module)
    } else {
        // `@/lib/util`, `~/lib/util`, `@app/lib/util`, `src/lib/util`
        let rooted = module.strip_prefix(['@', '~']).unwrap_or(module);
        let rest = match rooted.strip_prefix('/') {
            Some(rest) => rest,
            None if module.starts_with('@') => module.split_once('/').map_or("", |m| m.1),
            None => module,
        };
        if rest.is_empty() || !rooted.starts_with('/') && !rest.contains('/') {
            return false;
        }
        format!("/{}", rest.trim_end_matches('/'))
    };
    let is = |file: &str, path: &str| {
        if relative {
            file == path
        } else {
            file.ends_with(path)
        }
    };
    is(key, &path)
        || is(base, &path)
        || is(base, &format!("{path}/index"))
        // `./util.js` commonly names util.ts.
        || [".js", ".jsx", ".mjs", ".cjs"]
            .iter()
            .any(|e| path.strip_suffix(e).is_some_and(|p| is(base, p)))
}

/// Whether the file `key` may be the module that `from` calls `module`.
pub fn is_module(key: &str, from: &str, module: &str, lang: Lang) -> bool {
    if script(lang) {
        return script_module(key, from, module);
    }
    if module.starts_with("file://") {
        return stem(key) == module;
    }
    if matches!(lang, Lang::C | Lang::Cpp) && !module.starts_with('.') {
        // An include names a whole file, relative to some directory.
        return key.strip_suffix(module).is_some_and(|k| k.ends_with('/'));
    }
    if module.contains("://") {
        // A file that is already known.
        let path = stem(key);
        return path == module || path.strip_suffix("/__init__") == Some(module);
    }
    if module.starts_with("./") || module.starts_with("../") || module == "." || module == ".." {
        // Exact: relative to the importing file.
        let path = join(from, module);
        return key == path
            || key
                .strip_prefix(&path)
                .is_some_and(|tail| {
                    tail.starts_with('.') && !tail[1..].contains('/')
                        || tail
                            .strip_prefix("/index.")
                            .or_else(|| tail.strip_prefix("/__init__."))
                            .is_some_and(|t| !t.contains('/'))
                })
            // `./util.js` commonly names util.ts.
            || path.ends_with(".js") && stem(key) == path.trim_end_matches(".js");
    }
    if lang == Lang::Rust {
        return rust::is_module(key, from, module);
    }
    let want = segments(module);
    let Some(last) = want.last() else {
        return false;
    };
    let file: Vec<&str> = stem(key).split('/').collect();
    let (name, dir) = file.split_last().unwrap();
    let ends = |path: &[&str]| {
        path.ends_with(&want)
            // The first part of a Go or PHP path names the project itself.
            || matches!(lang, Lang::Go | Lang::Php) && want.len() > 1 && path.last() == Some(last)
    };
    ends(&file)
        || match lang {
            Lang::Python => *name == "__init__",
            Lang::Lua => *name == "init",
            Lang::Ruby | Lang::Bash => false,
            _ => matches!(
                *name,
                "index" | "mod" | "__init__" | "lib" | "main" | "init"
            ),
        } && ends(dir)
        || matches!(lang, Lang::Go | Lang::Java | Lang::Kotlin | Lang::Php) && ends(dir)
}

impl<'a> Resolver<'a> {
    pub fn new(index: &'a Index, source: &'a Source) -> Self {
        Self {
            index,
            source,
            files: RefCell::default(),
        }
    }
    fn lang(&self) -> Lang {
        self.source.file.lang
    }
    fn text(&self, i: usize) -> &'a str {
        self.source.file.text(&self.source.text, i)
    }

    /// Entries this file could refer to, itself included, in a fixed order.
    pub fn related(&self) -> impl Iterator<Item = (&'a String, &'a Entry)> + 'a {
        let mine = family(self.lang());
        self.index
            .entries
            .iter()
            .filter(move |(_, e)| family(e.lang) == mine)
    }
    pub fn global(key: &str, e: &Entry, i: usize) -> Def {
        Def {
            key: key.to_owned(),
            uri: e.uri.clone(),
            range: e.ranges[i],
            symbol: Some(e.symbols[i].clone()),
            local: false,
        }
    }
    /// Shared declarations called `name` that pass `accept`.
    fn globals(&self, name: &str, accept: impl Fn(&str, &Symbol) -> bool) -> Vec<Def> {
        let mine = family(self.lang());
        let mut out = Vec::new();
        for key in self.index.files_with(name) {
            let e = &self.index.entries[key];
            if family(e.lang) != mine {
                continue;
            }
            for (i, s) in e.symbols.iter().enumerate() {
                if *s.name == *name && self.reaches(key, s) && accept(key, s) {
                    out.push(Self::global(key, e, i));
                }
            }
        }
        out
    }
    /// Whether code in this file can refer to a declaration in file `key`.
    pub fn reaches(&self, key: &str, s: &Symbol) -> bool {
        !s.private || key == self.source.key
    }
    pub fn types(&self, name: &str) -> Vec<Def> {
        if self.lang() == Lang::Ruby {
            let owner = name.strip_suffix(RUBY_SINGLETON).unwrap_or(name);
            let last = owner.rsplit("::").next().unwrap_or(owner);
            return self.globals(last, |_, s| {
                self.is_type(s) && ruby_owner(s).as_ref() == owner
            });
        }
        self.globals(name, |_, s| self.is_type(s))
    }
    /// Ruby's modules have members and ancestors like a class.
    fn is_type(&self, s: &Symbol) -> bool {
        s.kind.is_type() || s.kind == Kind::Module && self.lang() == Lang::Ruby
    }
    /// The name under which the members of a type are kept.
    pub(super) fn type_of(&self, s: &Symbol) -> Box<str> {
        match self.lang() {
            Lang::Ruby => ruby_owner(s),
            Lang::Lua if !s.ty.is_empty() => s.ty.clone(),
            _ => s.name.clone(),
        }
    }
    fn namespace(&self, key: &str) -> &'a str {
        (self.index.entries.get(key).into_iter())
            .flat_map(|e| &e.symbols)
            .find(|s| s.kind == Kind::Module)
            .map_or("", |s| &s.name)
    }
    /// A symbol of the current file as a definition.
    pub fn own(&self, id: usize) -> Def {
        let s = &self.source.file.symbols[id];
        let a = self.source.lines.position(&self.source.text, s.at.0);
        let b = self.source.lines.position(&self.source.text, s.at.1);
        let kind = self.source.file.scopes[s.scope as usize].kind;
        Def {
            key: self.source.key.clone(),
            uri: self.source.uri.clone(),
            range: [a.0, a.1, b.0, b.1],
            symbol: Some(s.clone()),
            local: !matches!(kind, ScopeKind::File | ScopeKind::Type)
                || matches!(s.kind, Kind::Import | Kind::TypeParam),
        }
    }
    /// All declarations that are one entity to a reader: overloads, partial
    /// types, and a C or C++ prototype with its definition.
    fn group(&self, id: usize) -> Vec<Def> {
        let me = self.own(id);
        let f = &self.source.file;
        let s = &f.symbols[id];
        // `constructor(private x: T)` declares a parameter and a field.
        let twin = f
            .named(&s.name)
            .find(|&o| o != id && f.symbols[o].at == s.at);
        if let Some(twin) = twin {
            return vec![me, self.own(twin)];
        }
        // `const A = 1; type A = typeof A`, `var a; var a`, overloads
        let merged = f.named(&s.name).filter(|&o| {
            let other = &f.symbols[o];
            script(self.lang()) && other.scope == s.scope && other.kind != Kind::Import
        });
        let merged: Vec<Def> = merged.map(|o| self.own(o)).collect();
        if merged.len() > 1 {
            return merged;
        }
        if me.local || self.ambiguous_clike_symbol(s) {
            return vec![me];
        }
        let c = matches!(self.lang(), Lang::C | Lang::Cpp | Lang::Css);
        // The other parts of a C# namespace or partial type.
        let parts = |key: &str| {
            let owners = self.types(&s.container);
            self.lang() == Lang::CSharp
                && (s.kind.is_type()
                    || s.kind == Kind::Module
                    || owners.iter().filter(|a| a.key == self.source.key).any(|a| {
                        let space = |d: &Def| d.symbol.as_ref().unwrap().container.clone();
                        owners.iter().any(|b| b.key == key && space(a) == space(b))
                    }))
        };
        let c = c || self.lang() == Lang::CSharp && s.kind == Kind::Module;
        // A getter and setter, or a field set in several places.
        let field = s.kind == Kind::Field && !s.container.is_empty();
        let mut out = vec![me];
        if s.kind.is_callable() || s.kind.is_type() || c || field {
            for d in self.globals(&s.name, |key, o| {
                o.container == s.container
                    && o.kind.is_callable() == s.kind.is_callable()
                    && o.kind.is_type() == s.kind.is_type()
                    && !(o.kind == Kind::Constructor && s.kind != Kind::Constructor)
                    && (c || key == self.source.key || parts(key))
                    && (!matches!(self.lang(), Lang::Python | Lang::Php) || o.scope == s.scope)
            }) {
                if !out[0].same(&d) {
                    out.push(d);
                }
            }
        }
        out
    }

    pub fn files_of(&self, module: &str) -> Files<'a> {
        // Classic HTML script sources are literal URLs, not JS module guesses.
        if self.lang() == Lang::Html && self.source.file.globs.iter().any(|m| m.as_ref() == module)
        {
            return html_path_key(
                &self.source.key,
                module.strip_prefix("./").unwrap_or(module),
            )
            .and_then(|k| self.index.entries.get_key_value(&k))
            .filter(|(_, e)| matches!(e.lang, Lang::JS | Lang::Jsx))
            .into_iter()
            .collect();
        }
        self.files_from(&self.source.key, module)
    }
    /// The files that `module` means when `from` names it.
    fn files_from(&self, from: &str, module: &str) -> Files<'a> {
        let id = (from.to_owned(), module.to_owned());
        if let Some(known) = self.files.borrow().get(&id) {
            return known.clone();
        }
        let lang = self.lang();
        if matches!(lang, Lang::Kotlin | Lang::Java) {
            let (package, owner) = module.rsplit_once('.').unwrap_or(("", module));
            return self
                .related()
                .filter(|(_, e)| {
                    !module.is_empty()
                        && (e.namespace.as_ref() == module
                            || lang == Lang::Java
                                && e.namespace.as_ref() == package
                                && e.symbols.iter().any(|s| {
                                    s.kind.is_type()
                                        && s.container.is_empty()
                                        && s.name.as_ref() == owner
                                }))
                })
                .collect();
        }
        if module.is_empty() && script(lang) {
            return self.index.entries.get_key_value(from).into_iter().collect();
        }
        let mut found: Files = Vec::new();
        if lang == Lang::Php {
            // Exact, if the namespace is declared somewhere.
            for key in self.index.files_with(module.trim_start_matches('\\')) {
                let e = &self.index.entries[key];
                let declares = |s: &Symbol| {
                    s.kind == Kind::Module && *s.name == *module.trim_start_matches('\\')
                };
                if e.lang == lang && e.symbols.iter().any(declares) {
                    let key = self.index.entries.get_key_value(key).unwrap().0;
                    found.push((key, e));
                }
            }
        }
        if found.is_empty() {
            let mine = family(lang);
            let css = module.ends_with(".css");
            found = self
                .index
                .entries
                .iter()
                .filter(|(_, e)| family(e.lang) == mine || css && e.lang == Lang::Css)
                .filter(|(k, e)| {
                    (lang != Lang::Go || !go_test_file(k) && e.go_package.is_some())
                        && is_module(k, from, module, lang)
                })
                .collect();
        }
        if matches!(lang, Lang::C | Lang::Cpp) {
            let near = format!("{}/{module}", &from[..from.rfind('/').unwrap_or(0)]);
            if found.iter().any(|(k, _)| **k == near) {
                found.retain(|(k, _)| **k == near);
            }
        }
        let searched = matches!(lang, Lang::Python | Lang::Lua | Lang::Ruby | Lang::Bash);
        if searched && !module.starts_with('.') {
            let folder = |k: &str| k.rfind('/').map_or(0, |n| n + 1);
            let depth = segments(module).len();
            if lang == Lang::Python {
                // `import json` does not mean pkg/json.py inside a package.
                found.retain(|(k, _)| {
                    let mut root = stem(k).trim_end_matches("/__init__");
                    for _ in 0..depth {
                        root = &root[..root.rfind('/').unwrap_or(0)];
                    }
                    let package = ["py", "pyi"].iter().any(|x| {
                        self.index
                            .entries
                            .contains_key(&format!("{root}/__init__.{x}"))
                    });
                    !package || from[..folder(from)].trim_end_matches('/') == root
                });
            }
            // Of several, the one closest to the file that asks.
            let shared = |k: &str| {
                let same = k.bytes().zip(from.bytes()).take_while(|(a, b)| a == b);
                same.filter(|(a, _)| *a == b'/').count()
            };
            let best = found.iter().map(|(k, _)| shared(k)).max();
            found.retain(|(k, _)| Some(shared(k)) == best);
        }
        self.files.borrow_mut().insert(id, found.clone());
        found
    }

    /// What `name` means to those who import it from the file `key`, which
    /// may itself have imported it from elsewhere.
    fn exported(
        &self,
        (key, e): (&str, &'a Entry),
        name: &str,
        seen: &mut HashSet<(String, String)>,
    ) -> Vec<Def> {
        if seen.len() > 128 || !seen.insert((key.to_owned(), name.to_owned())) {
            return Vec::new();
        }
        let own = |(_, s): &(usize, &Symbol)| *s.name == *name && exports(e, s);
        let mut out: Vec<Def> = (e.symbols.iter().enumerate())
            .filter(own)
            .map(|(i, _)| Self::global(key, e, i))
            .collect();
        for s in e.imports.iter().filter(|s| *s.name == *name) {
            if !out.is_empty() {
                break;
            }
            out = self.import_from(key, s.import.as_ref().unwrap(), seen);
        }
        for module in &e.globs {
            if !out.is_empty() {
                break;
            }
            for (k, e) in self.files_from(key, module) {
                out.extend(self.exported((k, e), name, seen));
            }
        }
        out
    }
    fn whole(&self, files: Files) -> Vec<Def> {
        files
            .into_iter()
            .map(|(k, e)| Def {
                key: k.clone(),
                uri: e.uri.clone(),
                range: [0; 4],
                symbol: None,
                local: false,
            })
            .collect()
    }
    fn ambient(&self, module: &str) -> bool {
        !script(self.lang())
            || !self
                .globals(module, |_, s| s.kind == Kind::Module)
                .is_empty()
    }
    /// The target of an import that is written in the file `from`.
    fn import_from(
        &self,
        from: &str,
        import: &Import,
        seen: &mut HashSet<(String, String)>,
    ) -> Vec<Def> {
        let files = self.files_from(from, &import.module);
        if import.name.is_empty() {
            return self.whole(files);
        }
        let mut out = Vec::new();
        for (k, e) in files {
            out.extend(self.exported((k, e), &import.name, seen));
        }
        if out.is_empty() {
            let inner = format!("{}/{}", import.module, import.name);
            out = self.whole(self.files_from(from, &inner));
        }
        out
    }

    /// Where an import leads, or nothing for a module outside the workspace.
    pub fn follow(&self, s: &Symbol) -> Vec<Def> {
        if self.lang() == Lang::Rust {
            return self.rust_follow(s);
        }
        let Some(import) = &s.import else {
            return Vec::new();
        };
        let web_out = if script(self.lang()) {
            self.imported(import, &self.source.key, &mut Vec::new())
        } else {
            Vec::new()
        };
        if script(self.lang())
            && (import.name.is_empty() || !web_out.is_empty() || !self.ambient(&import.module))
        {
            return web_out;
        }
        let files = self.files_of(&import.module);
        if import.name.is_empty() {
            return self.whole(files);
        }
        let mut out = Vec::new();
        for (key, e) in &files {
            let name = if &*import.name == "default" {
                &e.default_export
            } else {
                &import.name
            };
            for (i, o) in e.symbols.iter().enumerate() {
                if o.name == *name && exports(e, o) {
                    out.push(Self::global(key, e, i));
                }
            }
        }
        if out.is_empty() && &*import.name != "default" {
            let mut seen = HashSet::new();
            for (key, e) in &files {
                out.extend(self.exported((key, e), &import.name, &mut seen));
            }
        }
        if matches!(self.lang(), Lang::Kotlin | Lang::Java) {
            // Import only from the declared package, never an unrelated file
            // with a similarly named class or package directory.
            if out.is_empty() {
                if let Some((package, owner)) = import.module.rsplit_once('.') {
                    for (key, e) in self
                        .related()
                        .filter(|(_, e)| e.namespace.as_ref() == package)
                    {
                        for (i, o) in e.symbols.iter().enumerate() {
                            if o.name == import.name && o.container.as_ref() == owner {
                                out.push(Self::global(key, e, i));
                            }
                        }
                    }
                }
            }
            return out;
        }
        if out.is_empty() && self.lang() != Lang::Python {
            // `use model::Kind::Class`, or a nested class.
            if let Some(owner) = segments(&import.module).last() {
                out = self.globals(&import.name, |_, o| *o.container == **owner);
            }
        }
        if out.is_empty() {
            // `from package import module`
            let whole = format!("{}/{}", import.module, import.name);
            out = self.whole(self.files_of(&whole));
        }
        if out.is_empty() && shares_globals(self.lang()) {
            out = self.globals(&import.name, |_, o| o.container.is_empty());
            if self.lang() == Lang::Php {
                out.retain(|d| self.namespace(&d.key) == &*import.module);
            }
        }
        if out.is_empty() && import.module.starts_with("crate") {
            // Re-exported from the module that was named.
            out = self.globals(&import.name, |_, o| o.container.is_empty());
            if out.len() > 1 {
                out.clear();
            }
        }
        out
    }

    /// What `import` in the file `from` names, through any re-exports.
    fn imported(
        &self,
        import: &Import,
        from: &str,
        seen: &mut Vec<(&'a String, Box<str>)>,
    ) -> Vec<Def> {
        let whole = |(k, e): &(&String, &Entry)| Def {
            key: (*k).clone(),
            uri: e.uri.clone(),
            range: [0; 4],
            symbol: None,
            local: false,
        };
        let files = self.files_from(from, &import.module);
        if import.name.is_empty() {
            return files.iter().map(whole).collect();
        }
        let mut out: Vec<Def> = Vec::new();
        for file @ (key, e) in &files {
            let name = if &*import.name == "default" {
                &e.default_export
            } else {
                &import.name
            };
            if name.is_empty() && script(e.lang) {
                // `module.exports = { … }`: the module is what is imported.
                out.push(whole(file));
                continue;
            }
            let before = out.len();
            for (i, o) in e.symbols.iter().enumerate() {
                if o.name == *name && o.container.is_empty() {
                    out.push(Self::global(key, e, i));
                }
            }
            if out.len() > before || seen.len() > 200 || seen.contains(&(*key, name.clone())) {
                continue;
            }
            seen.push((*key, name.clone()));
            for (_, next) in e.reexports.iter().filter(|(n, _)| n == name) {
                out.extend(self.imported(next, key, seen));
            }
            if out.len() == before {
                for module in &e.globs {
                    let next = Import {
                        module: module.clone(),
                        name: name.clone(),
                    };
                    out.extend(self.imported(&next, key, seen));
                }
            }
        }
        let mut n = 0;
        while n < out.len() {
            if out[..n].iter().any(|d| d.same(&out[n])) {
                out.remove(n);
            } else {
                n += 1;
            }
        }
        out
    }

    /// Declarations that the identifier at token `i` refers to.
    pub fn resolve(&self, i: usize) -> Found {
        self.resolve_at(i, 0)
    }
    fn resolve_at(&self, i: usize, depth: usize) -> Found {
        let f = &self.source.file;
        if depth > DEPTH || f.tokens.get(i).is_none_or(|t| t.kind != Tk::Ident) {
            return Found::default();
        }
        let rust = self.lang() == Lang::Rust;
        if let Some(id) = f.declaration(i) {
            let s = &f.symbols[id];
            if rust && s.kind == Kind::Module {
                return self.rust_module(id);
            }
            if s.kind == Kind::Import {
                let target = self.follow(s);
                if !target.is_empty() {
                    return Found::sure(target);
                }
            }
            let mut found = self.group(id);
            if s.repeats_type() {
                let ty = f.lookup(&s.name, s.scope, s.at.0, |s| s.kind.is_type());
                found.extend(match ty {
                    Some(id) => self.group(id),
                    None => self.types(&s.name),
                });
            }
            return Found::sure(found);
        }
        if let Some(&id) = f.aliased.get(&(i as u32)) {
            let s = &f.symbols[id as usize];
            return Found::sure(match s.import {
                Some(_) => self.follow(s),
                None => self.group(id as usize),
            });
        }
        let role = f.roles.get(&(i as u32));
        if matches!(role, Some(Role::Ignore | Role::Uncertain)) {
            return Found::default();
        }
        let text = self.text(i);
        let bare = bare(self.lang(), text);
        if role == Some(&Role::Member) {
            return self.keyed(i, bare, depth);
        }
        let mut found = if i > 0
            && member_op(self.lang(), self.text(i - 1))
            && f.tokens[i - 1].kind == Tk::Op
        {
            if rust && self.text(i - 1) == "::" {
                return self.rust_path(i);
            }
            if self.lang() == Lang::Ruby && self.text(i + 1) == "=" {
                self.member(i, &format!("{bare}="), depth)
            } else {
                self.member(i, bare, depth)
            }
        } else {
            if rust {
                return self.rust_plain(i, bare);
            }
            self.plain(i, text, bare)
        };
        if role == Some(&Role::Type) {
            found
                .defs
                .retain(|d| d.symbol.as_ref().is_none_or(names_type));
        } else if self.lang() == Lang::CSharp && member_op(Lang::CSharp, self.text(i + 1)) {
            // `Color.Red` beside a property `Color Color`: either may be meant.
            let twin = |d: &Def| {
                let s = d.symbol.as_ref();
                s.is_some_and(|s| s.kind.is_value() && s.ty == s.name)
            };
            if found.defs.iter().any(twin) {
                found.certain = false;
                found.defs.extend(self.types(bare));
            }
        }
        found
    }

    fn plain(&self, i: usize, text: &str, bare: &str) -> Found {
        let f = &self.source.file;
        let offset = f.tokens[i].start;
        let scope = f.scope_of[i];
        let typed = f.roles.get(&(i as u32)) == Some(&Role::Type);
        let call = f.roles.get(&(i as u32)) == Some(&Role::Call);
        let accept = |s: &Symbol| !typed || names_type(s);
        let accept = |s: &Symbol| {
            accept(s)
                && match self.lang() {
                    // `$x` and `x` live in separate namespaces in PHP.
                    Lang::Php => {
                        (text.len() > bare.len())
                            == matches!(s.kind, Kind::Variable | Kind::Parameter | Kind::Field)
                    }
                    Lang::Bash => call == s.kind.is_callable(),
                    Lang::Ruby => {
                        (!call || s.kind.is_callable())
                            && (!(s.kind.is_callable() || s.kind == Kind::Field)
                                || s.container.is_empty()
                                || f.enclosing_type(scope)
                                    .is_some_and(|owner| owner == s.container.as_ref()))
                    }
                    _ => true,
                }
        };
        if let Some(id) = f.lookup(bare, scope, offset, accept) {
            // One token may declare two names, such as a parameter that is
            // also a property. The first one stands for both.
            let id = f.first_at(f.symbols[id].at.0).unwrap_or(id);
            let s = &f.symbols[id];
            if s.kind == Kind::Import {
                let target = self.follow(s);
                if !target.is_empty() {
                    return Found::sure(target);
                }
                return Found::sure(vec![self.own(id)]);
            }
            return Found::sure(self.group(id));
        }
        if text.len() > bare.len() {
            // `global $x`: every other variable of a function is declared in it.
            let found = self.globals(bare, |_, s| s.kind == Kind::Variable);
            let certain = self.one_entity(&found);
            return Found {
                defs: found,
                certain,
                call_derived: false,
            };
        }
        // Inherited members named without a receiver.
        if matches!(
            self.lang(),
            Lang::Java | Lang::CSharp | Lang::Cpp | Lang::Kotlin | Lang::Swift | Lang::Ruby
        ) {
            for owner in f.enclosing_types(scope) {
                let mut found = self.members(&[owner.into()], Some(bare));
                found.retain(|d| d.symbol.as_ref().is_some_and(accept));
                if !found.is_empty() {
                    let certain = self.lang() != Lang::Ruby || self.one_entity(&found);
                    return Found {
                        defs: found,
                        certain,
                        call_derived: false,
                    };
                }
                if self.lang() == Lang::Ruby {
                    break;
                }
            }
        }
        // `export * from "m"` brings nothing into scope.
        let globs = !matches!(self.lang(), Lang::JS | Lang::Jsx);
        for module in f.globs.iter().filter(|_| globs) {
            let files = self.files_of(module);
            let last = segments(module).last().copied().unwrap_or("");
            let mut found = self.globals(bare, |k, s| {
                (s.container.is_empty() && files.iter().any(|f| *f.0 == *k)
                    || *s.container == *last
                        && !last.is_empty()
                        && !script(self.lang())
                        && !matches!(self.lang(), Lang::Kotlin | Lang::Java))
                    && accept(s)
            });
            let mut seen = HashSet::new();
            for (k, e) in &files {
                if found.is_empty() {
                    found = self.exported((k, e), bare, &mut seen);
                    found.retain(|d| d.symbol.as_ref().is_none_or(accept));
                }
            }
            if !found.is_empty() {
                return Found::sure(found);
            }
        }
        if !shares_globals(self.lang()) {
            return Found::default();
        }
        let mut found = self.globals(bare, |_, s| {
            (s.container.is_empty() || self.lang() != Lang::Ruby && self.is_type(s)) && accept(s)
        });
        if self.lang() == Lang::Php && (i == 0 || self.text(i - 1) != "\\") {
            // Names without a path belong to the namespace of the file.
            // Functions and constants may also be global.
            let mine = self.namespace(&self.source.key);
            let near = |d: &Def| self.namespace(&d.key) == mine;
            if found.iter().any(near) {
                found.retain(near);
            } else {
                found.retain(|d| self.namespace(&d.key).is_empty() && !d.kind().unwrap().is_type());
            }
        }
        if self.lang() == Lang::Go {
            found.retain(|d| {
                self.index.entries.get(&d.key).is_some_and(|e| {
                    same_go_package(self.source, &d.key, e)
                        && (go_test_file(&self.source.key) || !go_test_file(&d.key))
                })
            });
        }
        if matches!(self.lang(), Lang::Kotlin | Lang::Java) {
            found.retain(|d| {
                self.index
                    .entries
                    .get(&d.key)
                    .is_some_and(|e| e.namespace == f.namespace)
            });
        }
        let certain = self.one_entity(&found);
        Found {
            defs: found,
            certain,
            call_derived: false,
        }
    }

    /// Whether all candidates are declarations of the same thing.
    fn one_entity(&self, defs: &[Def]) -> bool {
        if self.lang() == Lang::Ruby {
            return defs.len() <= 1;
        }
        let c = matches!(self.lang(), Lang::C | Lang::Cpp | Lang::Css);
        defs.windows(2).all(|w| {
            let (Some(a), Some(b)) = (&w[0].symbol, &w[1].symbol) else {
                return false;
            };
            let part = self.lang() == Lang::CSharp && (a.kind.is_type() || a.kind == Kind::Module);
            a.container == b.container && (c || part || w[0].key == w[1].key)
        })
    }

    /// `Point { x: 1 }`, `f(x=1)` and plain object keys.
    pub fn keyed(&self, i: usize, name: &str, depth: usize) -> Found {
        if self.lang() == Lang::Rust {
            return self.rust_keyed(i, name, depth);
        }
        let f = &self.source.file;
        if let Some(owner) = f.owners.get(&(i as u32)) {
            let mut found = self.members(std::slice::from_ref(owner), Some(name));
            if found.is_empty() {
                let inner = self.field_type(owner, depth);
                found = self.members(inner.as_slice(), Some(name));
            }
            if found.is_empty() {
                // A base class in a C++ initializer list.
                let mut found = self.plain(i, name, name);
                let ty = |d: &Def| d.symbol.as_ref().is_some_and(names_type);
                found.defs.retain(ty);
                return found;
            }
            return Found::sure(found);
        }
        let mut open = i;
        while open > 0 {
            open -= 1;
            let m = f.mate[open];
            if m != NONE && (m as usize) < open {
                open = m as usize;
            } else if matches!(self.text(open).as_bytes().last(), Some(b'(' | b'{' | b'[')) {
                break;
            }
        }
        if self.lang() == Lang::Php && self.text(open + 2) == "::" {
            // `[Foo::class, 'method']`
            let class = self.resolve_at(open + 1, depth + 1);
            let types: Vec<_> = (class.defs.iter())
                .filter_map(|d| Some(d.symbol.as_ref()?.name.clone()))
                .collect();
            let mut found = self.members(&types, Some(name));
            found.retain(|d| d.symbol.as_ref().unwrap().kind.is_callable());
            let certain = self.one_type(&found);
            return Found {
                defs: found,
                certain,
                call_derived: false,
            };
        }
        if open > 0
            && f.tokens[open - 1].kind == Tk::Ident
            && (!script(self.lang()) || self.text(open) != "(")
        {
            let mut callee = self.resolve_at(open - 1, depth + 1);
            if callee.call_derived || callee.defs.iter().any(|d| self.modern_marker(d)) {
                // An unresolved derived receiver must also keep a named
                // argument unresolved, rather than losing the rename veto.
                return Found::derived(Vec::new());
            }
            if matches!(self.lang(), Lang::Swift | Lang::Kotlin)
                && (!callee.certain || callee.defs.len() != 1)
            {
                return Found::default();
            }
            if self.lang() == Lang::Ruby && open > 2 && self.text(open - 1) == "new" {
                callee = self.resolve_at(open - 3, depth + 1);
            }
            let mut defs = callee.defs.clone();
            for s in callee.defs.iter().filter_map(|d| d.symbol.as_ref()) {
                if self.is_type(s) {
                    // `Point(x=1)` calls the constructor.
                    let owner = if self.lang() == Lang::Ruby {
                        self.type_of(s)
                    } else {
                        s.name.clone()
                    };
                    let mut up = self.members(std::slice::from_ref(&owner), Some("__init__"));
                    for name in ["__construct", "initialize"] {
                        up.extend(self.members(std::slice::from_ref(&owner), Some(name)));
                    }
                    up.extend(defs);
                    defs = up;
                }
            }
            for d in &defs {
                let Some(s) = &d.symbol else { continue };
                if s.kind.is_type() && self.text(open) == "(" {
                    // `new Point(x: 1)` names a parameter of a constructor.
                    let own = f.symbols.iter().filter(|c| {
                        c.kind == Kind::Constructor && c.container == s.name && c.args.is_some()
                    });
                    let mut spans = own.map(|c| c.args.unwrap());
                    let hit = spans.find_map(|a| {
                        f.named(name)
                            .find(|&p| a.0 <= f.symbols[p].at.0 && f.symbols[p].at.1 <= a.1)
                    });
                    if let Some(p) = hit {
                        return Found::sure(vec![self.own(p)]);
                    }
                }
                if s.kind == Kind::Constructor {
                    // A parameter that is also a property can be seen from here.
                    let mut found = self.members(std::slice::from_ref(&s.container), Some(name));
                    found.retain(|p| {
                        let at = p.symbol.as_ref().unwrap().at;
                        p.key == d.key && s.args.is_some_and(|a| a.0 <= at.0 && at.1 <= a.1)
                    });
                    if !found.is_empty() {
                        return Found::sure(found);
                    }
                }
                let primary = self.lang() == Lang::CSharp && self.text(open) == "(";
                if self.is_type(s)
                    && (!primary || s.args.is_some())
                    && defs.len() == callee.defs.len()
                {
                    let found = self.members(std::slice::from_ref(&s.name), Some(name));
                    if !found.is_empty() {
                        return Found::sure(found);
                    }
                }
                // A named argument: the parameter of a function we can see.
                if d.key == self.source.key {
                    if let Some(args) = s.args {
                        let hit = f.named(name).find(|&p| {
                            let p = &f.symbols[p];
                            args.0 <= p.at.0 && p.at.1 <= args.1
                        });
                        if let Some(p) = hit {
                            return Found {
                                defs: vec![self.own(p)],
                                certain: callee.certain,
                                call_derived: false,
                            };
                        }
                    }
                }
            }
            // A named argument of something unknown is unknown.
            if !callee.defs.is_empty() || self.text(open) == "(" {
                return Found::default();
            }
        }
        Found::maybe(self.any_member(name))
    }

    /// The type of `Outer.field`, which may itself be a longer path.
    fn field_type(&self, path: &str, depth: usize) -> Option<Box<str>> {
        let (outer, field) = path.rsplit_once('.').filter(|_| depth <= DEPTH)?;
        let mut found = self.members(&[outer.into()], Some(field));
        if found.is_empty() {
            found = self.members(&[self.field_type(outer, depth + 1)?], Some(field));
        }
        self.value_type_def(found.first()?, depth + 1)
    }

    fn any_member(&self, name: &str) -> Vec<Def> {
        self.globals(name, |_, s| !s.container.is_empty())
    }

    /// JavaScript files do not share names. If several files have a type
    /// with the same name, the one meant is declared or imported here.
    fn nearest(&self, defs: Vec<Def>) -> Vec<Def> {
        if !script(self.lang()) || defs.windows(2).all(|w| w[0].key == w[1].key) {
            return defs;
        }
        let near: Vec<&String> = if defs.iter().any(|d| d.key == self.source.key) {
            vec![&self.source.key]
        } else {
            let links = self.source.file.links.iter();
            links
                .flat_map(|(_, m)| self.files_of(m))
                .map(|f| f.0)
                .collect()
        };
        if defs.iter().any(|d| near.contains(&&d.key)) {
            return defs
                .into_iter()
                .filter(|d| near.contains(&&d.key))
                .collect();
        }
        defs
    }

    /// The name under which a type imported here as `name` was declared.
    fn original(&self, name: &str) -> Box<str> {
        let f = &self.source.file;
        let import = f.named(name).find(|&i| f.symbols[i].import.is_some());
        let Some(import) = import.filter(|_| script(self.lang())) else {
            return name.into();
        };
        let found = self.follow(&f.symbols[import]);
        let mut symbols = found.into_iter().filter_map(|d| d.symbol);
        let found = symbols.find(|s| s.kind.is_type());
        found.map_or(name.into(), |s| s.name)
    }

    /// Members of the given types, including inherited ones. With a name,
    /// the search stops at the nearest type that declares it.
    pub fn members(&self, types: &[Box<str>], name: Option<&str>) -> Vec<Def> {
        if closed_types(self.lang()) {
            return self.members_at_home(types, name);
        }
        if matches!(
            self.lang(),
            Lang::Kotlin | Lang::Java | Lang::C | Lang::Cpp | Lang::CSharp
        ) && types.iter().any(|t| self.types(t).len() > 1)
        {
            return Vec::new();
        }
        let mut out: Vec<Def> = Vec::new();
        let mut seen: Vec<Box<str>> = Vec::new();
        let mut next: Vec<Box<str>> = types.iter().map(|t| self.original(t)).collect();
        for _ in 0..DEPTH {
            next.retain(|t| !t.is_empty() && !seen.contains(t));
            if next.is_empty() {
                break;
            }
            seen.extend(next.iter().cloned());
            let belongs = |s: &Symbol| {
                if self.lang() == Lang::Ruby {
                    let namespace_member = self.is_type(s) || s.kind == Kind::Constant;
                    return next.iter().any(|owner| {
                        if let Some(class) = owner.strip_suffix(RUBY_SINGLETON) {
                            s.container == *owner
                                || namespace_member && s.container.as_ref() == class
                        } else {
                            !namespace_member && s.container == *owner
                        }
                    });
                }
                next.contains(&s.container)
                    // `Color::RED` also works where plain `RED` does.
                    || s.kind == Kind::EnumMember && next.contains(&s.ty)
                    || s.kind.is_callable() && s.bases.iter().any(|b| next.contains(b))
            };
            match name {
                Some(name) => {
                    let found = self.globals(name, |_, s| belongs(s) && !s.repeats_type());
                    out.extend(self.nearest(found));
                }
                None => {
                    let mut found = Vec::new();
                    for (key, e) in self.related() {
                        for (i, s) in e.symbols.iter().enumerate() {
                            if belongs(s) && self.reaches(key, s) {
                                found.push(Self::global(key, e, i));
                            }
                        }
                    }
                    out.extend(self.nearest(found));
                }
            }
            if name.is_some() && !out.is_empty() {
                break;
            }
            let mut up = Vec::new();
            for owner in &next {
                for d in self.nearest(self.types(owner)) {
                    let s = d.symbol.unwrap();
                    if self.lang() == Lang::Ruby && owner.ends_with(RUBY_SINGLETON) {
                        up.extend(
                            s.bases
                                .iter()
                                .map(|b| format!("{b}{RUBY_SINGLETON}").into()),
                        );
                    } else {
                        up.extend(s.bases);
                    }
                    if s.kind == Kind::TypeAlias && !s.ty.is_empty() {
                        up.push(s.ty);
                    }
                }
            }
            next = up;
        }
        out
    }
    /// `members` where a type is declared in one file: that of the scope the
    /// type is named in, or the one it is imported from.
    fn members_at_home(&self, types: &[Box<str>], name: Option<&str>) -> Vec<Def> {
        let mut out: Vec<Def> = Vec::new();
        let mut seen: HashSet<(String, Box<str>)> = HashSet::new();
        let here = &self.source.key;
        let mut next: Vec<_> = (types.iter()).flat_map(|t| self.homes(here, t)).collect();
        for _ in 0..DEPTH {
            next.retain(|t| seen.insert(t.clone()));
            let mut up = Vec::new();
            for (key, owner) in &next {
                let Some(e) = self.index.entries.get(key) else {
                    continue;
                };
                for (i, s) in e.symbols.iter().enumerate() {
                    if s.container == *owner && name.is_none_or(|n| *s.name == *n) {
                        out.push(Self::global(key, e, i));
                    }
                }
                for s in e.symbols.iter().chain(&e.hidden) {
                    if s.kind.is_type() && self.type_of(s) == *owner {
                        let alias =
                            (s.kind == Kind::TypeAlias && !s.ty.is_empty()).then_some(&s.ty);
                        up.extend(
                            s.bases
                                .iter()
                                .chain(alias)
                                .map(|b| (key.clone(), b.clone())),
                        );
                    }
                }
            }
            if up.is_empty() || name.is_some() && !out.is_empty() {
                break;
            }
            next = up.iter().flat_map(|(key, b)| self.homes(key, b)).collect();
        }
        out
    }
    /// Files that may declare the type `name` as seen from the file `from`, and
    /// what it is called there.
    fn homes(&self, from: &str, name: &str) -> Vec<(String, Box<str>)> {
        if name.is_empty() {
            return Vec::new();
        }
        if let Some(e) = self.index.entries.get(from) {
            let declares =
                |s: &Symbol| s.kind.is_type() && *s.name == *name || *s.container == *name;
            if e.symbols.iter().any(declares) {
                return vec![(from.to_owned(), name.into())];
            }
            let imports = e.imports.iter().filter(|s| *s.name == *name);
            let found: Vec<_> = imports
                .flat_map(|s| {
                    self.import_from(from, s.import.as_ref().unwrap(), &mut HashSet::new())
                })
                .filter_map(|d| {
                    let name = match d.symbol {
                        Some(s) => self.type_of(&s),
                        // The table that a Lua file returns.
                        None => self.index.entries.get(&d.key)?.default_export.clone(),
                    };
                    Some((d.key, name)).filter(|f| !f.1.is_empty())
                })
                .collect();
            if !found.is_empty() {
                return found;
            }
        }
        let mut found: Vec<(String, Box<str>)> = Vec::new();
        for d in self.globals(name, |_, s| s.kind.is_type()) {
            if found.last().is_none_or(|f| f.0 != d.key) {
                found.push((d.key, name.into()));
            }
        }
        if self.lang() == Lang::Php && found.len() > 1 {
            let near = |f: &(String, Box<str>)| self.namespace(&f.0) == self.namespace(from);
            if found.iter().any(near) {
                found.retain(near);
            }
        }
        found
    }
    /// Whether members found by the name of their type are really the same.
    fn one_type(&self, found: &[Def]) -> bool {
        if !closed_types(self.lang()) {
            return true;
        }
        let Some((key, s)) = found
            .first()
            .and_then(|d| Some((&d.key, d.symbol.as_ref()?)))
        else {
            return true;
        };
        let e = &self.index.entries[key];
        self.one_entity(found)
            && (e.symbols.iter())
                .filter(|t| t.name == s.container && t.kind.is_type())
                .count()
                < 2
    }

    /// Whether only one type has this name. Languages where several files
    /// may declare parts of one type do not count.
    fn unique(&self, ty: &str) -> bool {
        !matches!(
            self.lang(),
            Lang::Rust | Lang::Go | Lang::Kotlin | Lang::Swift | Lang::C | Lang::Cpp
        ) || self.types(ty).len() < 2
    }

    /// C/C++ and C# store simple receiver type names. If more than one
    /// definition has that spelling, we cannot distinguish separate
    /// namespaces from partial C# types. Do not merge them for rename.
    pub(super) fn ambiguous_clike_symbol(&self, s: &Symbol) -> bool {
        matches!(self.lang(), Lang::C | Lang::Cpp | Lang::CSharp)
            && (s.kind.is_type() && self.types(&s.name).len() > 1
                || !s.container.is_empty() && self.types(&s.container).len() > 1)
    }

    /// Whether a type and all its ancestors are declared in the workspace,
    /// so that a member we cannot find really does not exist here.
    fn fully_known(&self, types: &[Box<str>]) -> bool {
        let mut next = types.to_vec();
        let mut seen: Vec<Box<str>> = Vec::new();
        while let Some(t) = next.pop() {
            if seen.contains(&t) {
                continue;
            }
            let found = self.types(&t);
            if found.is_empty() || seen.len() > 32 {
                return false;
            }
            next.extend(found.into_iter().flat_map(|d| d.symbol.unwrap().bases));
            seen.push(t);
        }
        true
    }

    fn member(&self, i: usize, name: &str, depth: usize) -> Found {
        let mut found = self.member_of(i, name, depth);
        if self.lang() == Lang::Rust {
            // Fields and methods are told apart by the call.
            let call = matches!(self.text(i + 1), "(" | "::");
            let callable = |d: &Def| d.kind().is_some_and(Kind::is_callable);
            found.defs.retain(|d| callable(d) == call);
        }
        found
    }
    fn member_of(&self, i: usize, name: &str, depth: usize) -> Found {
        if i < 2 {
            return Found::default();
        }
        match self.receiver(i - 2, depth) {
            Receiver::CallDerived(ty) => {
                let mut found =
                    ty.map_or_else(Vec::new, |t| self.modern_call_members(&t, Some(name)));
                self.by_syntax(i, &mut found);
                Found::derived(found)
            }
            Receiver::Types(types) => {
                let mut found = self.members(&types, Some(name));
                self.by_syntax(i, &mut found);
                if !found.is_empty() {
                    let certain = if script(self.lang()) {
                        self.one_entity(&found)
                    } else {
                        self.one_type(&found) && types.iter().all(|t| self.unique(t))
                    };
                    return Found {
                        defs: found,
                        certain,
                        call_derived: false,
                    };
                }
                if self.lang() == Lang::CSharp {
                    // An extension method for some type we cannot relate.
                    return Found::maybe(
                        self.globals(name, |_, s| s.kind.is_callable() && !s.bases.is_empty()),
                    );
                }
                // A nested type or an item of a module with that name.
                if self.fully_known(&types) {
                    return Found::default();
                }
                Found::maybe(Vec::new())
            }
            Receiver::Module(module) if script(self.lang()) => {
                let import = Import {
                    module: module.clone(),
                    name: name.into(),
                };
                let mut found = self.imported(&import, &self.source.key, &mut Vec::new());
                if found.is_empty() && self.ambient(&module) {
                    let last = segments(&module).last().copied().unwrap_or("");
                    found = self.globals(name, |_, s| *s.container == *last);
                }
                Found::sure(found)
            }
            Receiver::Module(module) => {
                let files = self.files_of(&module);
                let last = segments(&module).last().copied().unwrap_or("");
                let mut found = self.globals(name, |k, s| {
                    files.iter().any(|(f, e)| **f == *k && exports(e, s))
                        || *s.container == *last && !last.is_empty()
                });
                if found.is_empty() {
                    let mut seen = HashSet::new();
                    for (k, e) in files {
                        found.extend(self.exported((k, e), name, &mut seen));
                    }
                }
                if found.is_empty() && self.lang() == Lang::Python {
                    found = self.whole(self.files_of(&format!("{module}/{name}")));
                }
                Found::sure(found)
            }
            Receiver::Unknown if self.lang() == Lang::Ruby => Found::maybe(Vec::new()),
            Receiver::Unknown => {
                let mut found = self.any_member(name);
                self.by_syntax(i, &mut found);
                Found::maybe(found)
            }
        }
    }
    /// PHP tells `->x`, `->x()`, `::X` and `::$x` apart by how they are written.
    fn by_syntax(&self, i: usize, found: &mut Vec<Def>) {
        if self.lang() == Lang::Ruby {
            let constant = self.text(i - 1) == "::" && self.text(i).starts_with(char::is_uppercase);
            found.retain(|d| {
                d.symbol.as_ref().is_some_and(|s| {
                    if constant {
                        self.is_type(s) || s.kind == Kind::Constant
                    } else {
                        s.kind.is_callable()
                    }
                })
            });
            return;
        }
        if self.lang() != Lang::Php {
            return;
        }
        let (op, call) = (self.text(i - 1), self.text(i + 1) == "(");
        let dollar = self.text(i).starts_with('$');
        found.retain(|d| {
            let kind = d.symbol.as_ref().unwrap().kind;
            match () {
                _ if dollar => kind == Kind::Field,
                _ if call => kind.is_callable(),
                _ if op == "::" => kind != Kind::Field && !kind.is_callable(),
                _ => kind == Kind::Field,
            }
        });
    }

    /// What the expression ending at token `r` is.
    pub fn receiver(&self, r: usize, depth: usize) -> Receiver {
        let f = &self.source.file;
        let Some(token) = f.tokens.get(r).filter(|_| depth <= DEPTH) else {
            return Receiver::Unknown;
        };
        let text = self.text(r);
        if self.lang() == Lang::Rust && self.text(r + 1) == "::" {
            return self.rust_receiver(r);
        }
        if token.kind == Tk::Op {
            if matches!(text, "?" | "!" | "!!") && r > 0 {
                return self.receiver(r - 1, depth + 1);
            }
            if text == ")" && f.mate[r] != NONE && f.mate[r] > 0 {
                let callee = f.mate[r] as usize - 1;
                if self.lang() == Lang::Php {
                    if let Some(derived) = self.php_static_group(callee + 1, r, depth) {
                        return derived;
                    }
                }
                if let Some(derived) = self.modern_group(callee + 1, r, depth) {
                    return derived;
                }
                if self.lang() == Lang::Php && self.text(callee + 2) == "new" {
                    // `(new Foo(…))->x`
                    let mut k = callee + 3;
                    while self.text(k + 1) == "\\" || self.text(k) == "\\" {
                        k += 1;
                    }
                    let end = match self.text(k + 1) {
                        "(" if f.mate[k + 1] != NONE => f.mate[k + 1] as usize + 1,
                        _ => k + 1,
                    };
                    if end == r && f.tokens[k].kind == Tk::Ident {
                        return self.receiver(k, depth + 1);
                    }
                }
                if f.tokens[callee].kind == Tk::Ident
                    && (!keywords(self.lang()).contains(&self.text(callee))
                        || matches!(self.lang(), Lang::Lua | Lang::Python))
                {
                    if self.lang() == Lang::Lua && self.text(callee) == "require" {
                        let path = self.text(callee + 2).trim_matches(['"', '\'']);
                        return Receiver::Module(path.into());
                    }
                    if self.lang() == Lang::Python && self.text(callee) == "super" {
                        return self.receiver(callee, depth + 1);
                    }
                    return self.result_of(callee, depth);
                }
                return self.grouped(callee + 1, r, depth);
            }
            if text == "]" && f.mate[r] != NONE && f.mate[r] > 0 {
                return self.element(f.mate[r] as usize - 1, depth);
            }
            return Receiver::Unknown;
        }
        if self.lang() == Lang::Lua && token.kind == Tk::Str && r > 0 {
            // `require "module"`
            if self.text(r - 1) == "require" {
                return Receiver::Module(text.trim_matches(['"', '\'']).into());
            }
        }
        if token.kind != Tk::Ident {
            return Receiver::Unknown;
        }
        let member = r > 0 && member_op(self.lang(), self.text(r - 1));
        if text == "exports" && script(self.lang()) {
            // Our own exports, or `module.exports`.
            if f.lookup(text, f.scope_of[r], token.start, |_| true)
                .is_none()
            {
                return Receiver::Module("".into());
            }
        }
        if member && r > 1 && text == "this" {
            // `Outer.this`
            return self.receiver(r - 2, depth + 1);
        }
        if !member {
            let own = || f.enclosing_type(f.scope_of[r]);
            match text {
                "self" | "this" | "$this" | "Self" | "static" | "cls" => {
                    if let Some(t) = own() {
                        return Receiver::Types(vec![t.into()]);
                    }
                    return Receiver::Unknown;
                }
                "super" | "parent" | "base" => {
                    let bases: Vec<Box<str>> = own()
                        .map(|t| self.types(t))
                        .unwrap_or_default()
                        .into_iter()
                        .flat_map(|d| d.symbol.unwrap().bases)
                        .collect();
                    if !bases.is_empty() {
                        return Receiver::Types(bases);
                    }
                    return Receiver::Unknown;
                }
                _ => {}
            }
            // A module import is a receiver in its own right.
            if let Some(id) = f.lookup(text, f.scope_of[r], token.start, |_| true) {
                if let Some(import) = &f.symbols[id].import {
                    if import.name.is_empty() {
                        return Receiver::Module(import.module.clone());
                    }
                }
            }
        }
        if member && self.lang() == Lang::Ruby && text == "new" && r > 1 {
            let Receiver::Types(classes) = self.receiver(r - 2, depth + 1) else {
                return Receiver::Unknown;
            };
            if classes.len() != 1 || !self.members(&classes, Some("new")).is_empty() {
                return Receiver::Unknown;
            }
            return classes[0]
                .strip_suffix(RUBY_SINGLETON)
                .map_or(Receiver::Unknown, |owner| {
                    Receiver::Types(vec![owner.into()])
                });
        }
        let found = self.resolve_at(r, depth + 1);
        if found.call_derived {
            // A further member's declared type is not a fresh proof of its
            // initializer call; conservatively retain the provenance.
            return Receiver::CallDerived(None);
        }
        if self.lang() == Lang::Php && found.defs.iter().any(|d| self.php_static_marker(d)) {
            let ty = match found.defs.as_slice() {
                [d] if found.certain => self.php_static_initializer(d, r, depth + 1),
                _ => None,
            };
            return Receiver::CallDerived(ty);
        }
        if found.defs.iter().any(|d| self.modern_marker(d)) {
            let ty = match found.defs.as_slice() {
                [d] if found.certain => self.modern_call_type(d, depth + 1),
                _ => None,
            };
            return Receiver::CallDerived(ty);
        }
        let mut types: Vec<Box<str>> = Vec::new();
        for d in found.defs.iter().take(16) {
            match &d.symbol {
                None if script(self.lang()) => return Receiver::Module((*d.key).into()),
                None => return Receiver::Module(stem(&d.key).trim_end_matches("/__init__").into()),
                Some(s) if self.is_type(s) => {
                    let owner = self.type_of(s);
                    types.push(if self.lang() == Lang::Ruby {
                        format!("{owner}{RUBY_SINGLETON}").into()
                    } else {
                        owner
                    });
                }
                Some(s) if s.kind == Kind::Module => return Receiver::Module(s.name.clone()),
                Some(s) if s.kind == Kind::Import => {
                    // Outside the workspace; its members are unknown to us.
                    return Receiver::Types(vec![s.name.clone()]);
                }
                Some(s)
                    if s.kind.is_value()
                        || s.kind == Kind::EnumMember
                        || self.lang() == Lang::Ruby =>
                {
                    match self.value_type_def(d, depth) {
                        Some(t) => {
                            if self.lang() == Lang::Lua {
                                // `local r = Rect.new()` where Rect is a module.
                                let id = f.lookup(&t, f.scope_of[r], token.start, |_| true);
                                let import = id.and_then(|id| f.symbols[id].import.as_ref());
                                if let Some(i) = import.filter(|i| i.name.is_empty()) {
                                    return Receiver::Module(i.module.clone());
                                }
                            }
                            types.push(t)
                        }
                        None => return Receiver::Unknown,
                    }
                }
                _ => return Receiver::Unknown,
            }
        }
        if types.is_empty() {
            if self.lang() == Lang::Lua && !member {
                // A table that is never assigned in the workspace.
                return Receiver::Types(vec![text.into()]);
            }
            if member && found.certain {
                // Part of a module outside the workspace.
                return Receiver::Types(Vec::new());
            }
            return Receiver::Unknown;
        }
        types.dedup();
        if found.certain || types.len() == 1 {
            Receiver::Types(types)
        } else {
            Receiver::Unknown
        }
    }
    /// `((Foo) x)`, `(x as Foo)`, `(await x)`, `(*x)`: what is in parentheses.
    fn grouped(&self, open: usize, close: usize, depth: usize) -> Receiver {
        use Lang::*;
        let f = &self.source.file;
        if !matches!(self.lang(), C | Cpp | Java | CSharp) || close < open + 2 {
            return Receiver::Unknown;
        }
        if close - open == 2 || close - open == 3 && self.text(open + 1) == "*" {
            return self.receiver(close - 1, depth + 1);
        }
        if self.text(open + 1) == "await" {
            return self.receiver(close - 1, depth + 1);
        }
        let ident = |i: usize| f.tokens[i].kind == Tk::Ident;
        if self.text(close - 2) == "as" && ident(close - 1) {
            return Receiver::Types(vec![self.text(close - 1).into()]);
        }
        let end = f.mate[open + 1] as usize;
        if self.text(open + 1) != "(" || end >= close - 1 {
            return Receiver::Unknown;
        }
        // Nothing but a name and pointers makes a cast; `(f)(x)` has no
        // operand of its own.
        let mut last = open + 2;
        while last < end && (ident(last) || self.text(last) == "." || self.text(last) == "::") {
            last += 1;
        }
        let operand = ident(end + 1) || f.tokens[end + 1].kind == Tk::Str;
        let known = last > open + 2 && !self.types(self.text(last - 1)).is_empty();
        let whole = (end + 2..close).all(|i| {
            ident(i)
                || member_op(self.lang(), self.text(i))
                || matches!(self.text(i), "(" | ")" | "[" | "]" | ",")
        });
        if operand && known && whole && (last..end).all(|i| self.text(i) == "*") {
            return Receiver::Types(vec![self.text(last - 1).into()]);
        }
        Receiver::Unknown
    }
    /// An element of the array that ends at token `r`.
    fn element(&self, r: usize, depth: usize) -> Receiver {
        let types = match self.receiver(r, depth + 1) {
            Receiver::Types(types) => types,
            Receiver::CallDerived(_) => return Receiver::CallDerived(None),
            _ => return Receiver::Unknown,
        };
        if matches!(self.lang(), Lang::C | Lang::Cpp) {
            // Arrays and pointers have the type of what they hold.
            return match types.iter().all(|t| {
                !self.types(t).is_empty()
                    && self
                        .members(std::slice::from_ref(t), Some("operator[]"))
                        .is_empty()
            }) {
                true => Receiver::Types(types),
                false => Receiver::Unknown,
            };
        }
        let inner: Option<Vec<Box<str>>> = types
            .iter()
            .map(|t| t.strip_suffix("[]").map(Into::into))
            .collect();
        inner.map_or(Receiver::Unknown, Receiver::Types)
    }
    fn result_of(&self, callee: usize, depth: usize) -> Receiver {
        if self.lang() == Lang::Ruby && self.text(callee) == "new" {
            return self.receiver(callee, depth + 1);
        }
        let found = self.resolve_at(callee, depth + 1);
        if found.call_derived || found.defs.iter().any(|d| self.modern_marker(d)) {
            return Receiver::CallDerived(None);
        }
        if self.lang() == Lang::Php
            && (found.defs.iter().any(|d| self.php_static_marker(d))
                || !found.certain && self.php_static_named_candidate(self.text(callee)))
        {
            return Receiver::CallDerived(self.php_static_call(callee, &found, depth + 1));
        }
        let mut types: Vec<Box<str>> = Vec::new();
        for d in &found.defs {
            match &d.symbol {
                Some(s) if self.is_type(s) => types.push(self.type_of(s)),
                Some(s) if s.kind == Kind::Constructor => types.push(s.container.clone()),
                Some(s) if s.kind.is_callable() => match self.value_type_def(d, depth) {
                    Some(t) => types.push(t),
                    None => return Receiver::Unknown,
                },
                _ => return Receiver::Unknown,
            }
        }
        types.dedup();
        match types.len() {
            1 => Receiver::Types(types),
            _ => Receiver::Unknown,
        }
    }
    /// Only actual members of the proven type identity. Inherited and
    /// extension candidates need more than an exact nominal return proof.
    pub(super) fn modern_call_members(&self, ty: &CallType, name: Option<&str>) -> Vec<Def> {
        if self.lang() == Lang::Php {
            return self.php_static_members(ty, name);
        }
        let f = &self.source.file;
        if ty.key == self.source.key {
            return self
                .members(std::slice::from_ref(&ty.name), name)
                .into_iter()
                .filter(|d| {
                    d.key == self.source.key
                        && d.symbol.as_ref().is_some_and(|s| {
                            s.container == ty.name
                                && f.first_at(s.at.0).is_some_and(|i| {
                                    let own = &f.symbols[i];
                                    let scope = &f.scopes[own.scope as usize];
                                    scope.kind == ScopeKind::Type && scope.owner == ty.name
                                })
                        })
                })
                .collect();
        }
        let Some(entry) = self.index.entries.get(&ty.key) else {
            return Vec::new();
        };
        let mut owners = entry.symbols.iter().filter(|s| {
            s.kind.is_type() && s.name == ty.name && s.at == ty.nominal && s.container.is_empty()
        });
        let Some(owner) = owners.next() else {
            return Vec::new();
        };
        if entry.lang != Lang::Kotlin || owners.next().is_some() {
            return Vec::new();
        }
        // Only declarations physically within this exact indexed nominal
        // declaration. Top-level extension methods and inherited names are
        // not positive type/member evidence.
        entry
            .symbols
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                !s.repeats_type()
                    && s.container == ty.name
                    && owner.full.0 <= s.at.0
                    && s.at.1 <= owner.full.1
                    && entry.witnessed_kotlin_member(s.at)
                    && name.is_none_or(|n| s.name.as_ref() == n)
            })
            .map(|(i, _)| Self::global(&ty.key, entry, i))
            .collect()
    }

    fn modern_marker(&self, d: &Def) -> bool {
        matches!(self.lang(), Lang::Kotlin | Lang::Swift)
            && d.symbol
                .as_ref()
                .is_some_and(|s| s.kind.is_value() && s.ty.ends_with("()"))
    }

    /// Def-aware modern initializer call proof. Other languages and plain
    /// explicit type annotations continue through the original resolver.
    /// A foreign source's shortened Symbol::ty is never a call-site proof.
    pub fn value_type_def(&self, d: &Def, depth: usize) -> Option<Box<str>> {
        if self.lang() == Lang::Php && self.php_static_marker(d) {
            // No receiver/call-site origin is available in this API.
            return None;
        }
        if self.modern_marker(d) {
            return self.modern_call_type(d, depth + 1).map(|t| t.name);
        }
        self.value_type(d.symbol.as_ref()?, depth)
    }

    fn modern_ident(&self, i: usize) -> bool {
        let f = &self.source.file;
        let Some(tok) = f.tokens.get(i) else {
            return false;
        };
        let word = self.text(i);
        let mut bytes = word.bytes();
        tok.kind == Tk::Ident
            && bytes
                .next()
                .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
            && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
            && !keywords(self.lang()).contains(&word)
            && self
                .source
                .text
                .as_bytes()
                .get(tok.start.saturating_sub(1) as usize)
                != Some(&b'`')
            && self.source.text.as_bytes().get(tok.end as usize) != Some(&b'`')
    }

    fn modern_pair(&self, open: usize, a: &str, b: &str) -> Option<usize> {
        let f = &self.source.file;
        let end = *f.mate.get(open)? as usize;
        (end > open
            && self.text(open) == a
            && self.text(end) == b
            && f.mate.get(end).copied() == Some(open as u32))
        .then_some(end)
    }

    /// Only the simple grouping of an already call-derived receiver (possibly
    /// followed by ordinary member/index/call postfixes). Do not turn a
    /// grouping or an invocation in normal code into a new inference.
    fn modern_group(&self, open: usize, close: usize, depth: usize) -> Option<Receiver> {
        if !matches!(self.lang(), Lang::Kotlin | Lang::Swift)
            || depth >= DEPTH
            || close.saturating_sub(open) > 128
            || self.modern_pair(open, "(", ")") != Some(close)
            || open.checked_sub(1).is_some_and(|i| {
                !matches!(
                    self.text(i),
                    "=" | "(" | "[" | "{" | "," | ";" | "return" | "->"
                )
            })
        {
            return None;
        }
        let first = open + 1;
        let inner = if self.modern_ident(first) {
            first
        } else if self.text(first) == "(" {
            self.modern_pair(first, "(", ")")?
        } else {
            return None;
        };
        if inner >= close {
            return None;
        }
        let Receiver::CallDerived(ty) = self.receiver(inner, depth + 1) else {
            return None;
        };
        let mut i = inner + 1;
        if i == close {
            return Some(Receiver::CallDerived(ty));
        }
        while i < close {
            if member_op(self.lang(), self.text(i)) && self.modern_ident(i + 1) {
                i += 2;
            } else if matches!(self.text(i), "!" | "!!" | "?") {
                i += 1;
            } else if self.text(i) == "(" {
                i = self.modern_pair(i, "(", ")")? + 1;
            } else if self.text(i) == "[" {
                i = self.modern_pair(i, "[", "]")? + 1;
            } else {
                return None;
            }
        }
        (i == close).then_some(Receiver::CallDerived(None))
    }

    fn modern_atom_count(&self, mut i: usize, z: usize) -> Option<usize> {
        let f = &self.source.file;
        let mut count = 0;
        while i < z {
            let token = f.tokens.get(i)?;
            if !matches!(token.kind, Tk::Ident | Tk::Number | Tk::Str) {
                return None;
            }
            count += 1;
            i += 1;
            if i < z {
                if self.text(i) != "," {
                    return None;
                }
                i += 1;
                if i == z {
                    return None;
                }
            }
        }
        Some(count)
    }

    /// Exact spelling of an explicit Kotlin import alias. The shortened
    /// Import object alone is not evidence of the path tokens.
    fn kotlin_alias(&self, id: usize, at: u32) -> Option<(&str, &str)> {
        let f = &self.source.file;
        let alias = f.symbols.get(id)?;
        let imp = alias.import.as_ref()?;
        if alias.kind != Kind::Import
            || f.scopes[alias.scope as usize].kind != ScopeKind::File
            || imp.module.is_empty()
            || imp.name.is_empty()
            || alias.rename_unsafe
            || f.named(&alias.name)
                .filter(|&i| f.symbols[i].scope == alias.scope && f.visible(i, at, true))
                .take(2)
                .count()
                != 1
        {
            return None;
        }
        let n = f
            .tokens
            .binary_search_by_key(&alias.at.0, |t| t.start)
            .ok()?;
        let start = f
            .tokens
            .binary_search_by_key(&alias.full.0, |t| t.start)
            .ok()?;
        if self.text(start) != "import"
            || f.declaration(n) != Some(id)
            || !self.modern_ident(n)
            || f.tokens[n].end != alias.full.1
            || n.checked_sub(1).is_none_or(|i| self.text(i) != "as")
        {
            return None;
        }
        let mut i = start + 1;
        for (number, part) in imp.module.split('.').enumerate() {
            if number >= 32
                || !self.modern_ident(i)
                || self.text(i) != part
                || self.text(i + 1) != "."
            {
                return None;
            }
            i += 2;
        }
        if !self.modern_ident(i) || self.text(i) != imp.name.as_ref() || i + 2 != n {
            return None;
        }
        Some((&imp.module, &imp.name))
    }

    /// Preflight the ordinary name-index lookup before collecting Defs or
    /// resolving the alias. No unbounded same-name candidate allocation.
    fn bounded_kotlin_name(&self, name: &str) -> bool {
        let mut scanned = 0usize;
        for (n, k) in self.index.files_with(name).enumerate() {
            if n >= 64 {
                return false;
            }
            let Some(e) = self.index.entries.get(k) else {
                return false;
            };
            scanned = scanned.saturating_add(e.symbols.len());
            if scanned > 8192 {
                return false;
            }
        }
        true
    }

    /// Exact package plus explicit import/lexical context has already been
    /// proved by the caller. This is a bounded uniqueness check, not an
    /// arbitrary global search or a fallback to a similarly named function.
    fn kotlin_package_candidate(&self, package: &str, name: &str) -> Option<Option<Def>> {
        if !self.bounded_kotlin_name(name) {
            return None;
        }
        let mut result = None;
        for k in self.index.files_with(name) {
            let e = self.index.entries.get(k)?;
            if e.lang != Lang::Kotlin || e.namespace.as_ref() != package {
                continue;
            }
            for (i, _) in e
                .symbols
                .iter()
                .enumerate()
                .filter(|(_, s)| s.name.as_ref() == name && s.container.is_empty())
            {
                // A second declaration, including a noncallable/type, is
                // ambiguity rather than a candidate to guess between.
                if result.is_some() {
                    return None;
                }
                result = Some(Self::global(k, e, i));
            }
        }
        Some(result)
    }

    /// Foreign Kotlin call result only when the actual resolved top-level
    /// function has a sparse, current-open-source return witness. The
    /// complete registered index is used for identity/uniqueness, not for
    /// reading foreign files or inferring a callable from its spelling.
    fn kotlin_foreign_call(
        &self,
        callee: usize,
        import: Option<usize>,
        arity: usize,
        depth: usize,
    ) -> Option<CallType> {
        let f = &self.source.file;
        let at = f.tokens.get(callee)?.start;
        if self.lang() != Lang::Kotlin
            || depth > DEPTH
            || !self.source.key.ends_with(".kt")
            || !self.index.complete_for_semantic()
            || f.enclosing_type(f.scope_of[callee]).is_some()
            || !f.errors.is_empty()
            || !kotlin_origin::exact_package(self.source)
        {
            return None;
        }
        let root = self.index.semantic_root_of(&self.source.key)?;
        let written = self.text(callee);
        let (package, name) = if let Some(id) = import {
            self.kotlin_alias(id, at)?
        } else {
            (f.namespace.as_ref(), written)
        };
        if package.is_empty() {
            return None;
        }
        // The alias spelling must not also name a declaration in the caller's
        // package. No speculative overload or import-priority decisions.
        if import.is_some()
            && !matches!(
                self.kotlin_package_candidate(&f.namespace, written),
                Some(None)
            )
        {
            return None;
        }
        let d = self.kotlin_package_candidate(package, name)??;
        // For an ordinary same-package reference, also verify the actual
        // plain resolver chose this exact candidate. For an explicit alias,
        // the already verified lexical Import binding and exact package path
        // identify it directly, avoiding the generic all-package follow scan.
        if import.is_none() {
            let found = self.resolve_at(callee, depth + 1);
            let [actual] = found.defs.as_slice() else {
                return None;
            };
            if !found.certain || !actual.same(&d) {
                return None;
            }
        }
        let target = d.symbol.as_ref()?;
        if d.local
            || d.key == self.source.key
            || !d.key.ends_with(".kt")
            || target.kind != Kind::Function
            || !target.container.is_empty()
            || target.name.as_ref() != name
            || self.index.semantic_root_of(&d.key) != Some(root)
        {
            return None;
        }
        let e = self.index.entries.get(&d.key)?;
        if e.lang != Lang::Kotlin || e.namespace.as_ref() != package {
            return None;
        }
        let proof = self.index.current_kotlin_return(&d.key, target.at)?;
        if proof.arity as usize != arity {
            return None;
        }
        let mut nominals = e
            .symbols
            .iter()
            .filter(|s| s.at == proof.nominal && s.kind.is_type() && s.container.is_empty());
        let nominal = nominals.next()?;
        if nominals.next().is_some() || nominal.name != target.ty {
            return None;
        }
        // The return identity is proven in its own source. Keep the existing
        // legacy simple-name type API from silently choosing a different
        // type when another package has the same nominal spelling.
        if !self.bounded_kotlin_name(&nominal.name) {
            return None;
        }
        let types = self.types(&nominal.name);
        let [known] = types.as_slice() else {
            return None;
        };
        if known.key != d.key || known.symbol.as_ref()?.at != nominal.at {
            return None;
        }
        Some(CallType {
            key: d.key.clone(),
            nominal: nominal.at,
            name: nominal.name.clone(),
        })
    }

    /// A bounded exact ordinary call initializer, actual lexical callable,
    /// and explicit simple nominal return in the current document, or an
    /// exact Kotlin foreign open-source witness. Calls through fields,
    /// closures, constructors, overloads and complex returns are declined.
    fn modern_call_type(&self, d: &Def, depth: usize) -> Option<CallType> {
        let f = &self.source.file;
        let s = d.symbol.as_ref()?;
        if depth > DEPTH
            || d.key != self.source.key
            || !d.local
            || !matches!(s.kind, Kind::Variable | Kind::Constant)
            || f.rename_incomplete
            || f.rename_member_incomplete
            || s.rename_unsafe
            || !f.globs.is_empty()
            || self.lang() == Lang::Swift && self.source.text.contains("#if")
        {
            return None;
        }
        let name = f.tokens.binary_search_by_key(&s.at.0, |t| t.start).ok()?;
        let ident = f.declaration(name)?;
        if f.symbols[ident].at != s.at
            || f.symbols[ident].ty != s.ty
            || f.scope_of.get(name).copied() != Some(s.scope)
            || !self.modern_ident(name)
            || s.from != s.full.1
        {
            return None;
        }
        let kw = name.checked_sub(1)?;
        let callee = name + 2;
        let open = callee + 1;
        let close = self.modern_pair(open, "(", ")")?;
        if f.tokens[kw].start != s.full.0
            || !matches!(self.text(kw), "let" | "val" | "var")
            || self.text(name + 1) != "="
            || !self.modern_ident(callee)
            || self.text(callee) != s.ty.strip_suffix("()")?
            || f.tokens[close].end != s.full.1
            || close.saturating_sub(open) > 128
        {
            return None;
        }
        let actual_arity = self.modern_atom_count(open + 1, close)?;
        let call_scope = f.scope_of[callee];
        let at = f.tokens[callee].start;
        let local = f.lookup(self.text(callee), call_scope, at, |_| true);
        // Never fall back past an existing lexical binding. Only an exact
        // explicit import alias, or an absent lexical binding in the same
        // declared Kotlin package, can obtain a foreign return witness.
        if self.lang() == Lang::Kotlin && local.is_none_or(|id| f.symbols[id].kind == Kind::Import)
        {
            return self.kotlin_foreign_call(callee, local, actual_arity, depth + 1);
        }
        let id = local?;
        let target = &f.symbols[id];
        let scope = &f.scopes[target.scope as usize];
        // Local function names can shadow globals; do not use only group(),
        // which deliberately returns a singleton for a local declaration.
        if target.kind != Kind::Function
            || !target.container.is_empty()
            || target.at.0 >= at
            || target.import.is_some()
            || target.rename_unsafe
            || f.named(self.text(callee))
                .filter(|&o| {
                    let other = &f.symbols[o];
                    other.scope == target.scope && f.visible(o, at, true)
                })
                .take(2)
                .count()
                != 1
        {
            return None;
        }
        if scope.kind == ScopeKind::File {
            // Top-level overloads can live in other files. A complete
            // registered snapshot is required; only use other entries as
            // a veto, never as a source of a returned type.
            if !self.index.complete_for_semantic()
                || self.index.semantic_root_of(&self.source.key).is_none()
            {
                return None;
            }
            let mut inspected = 0usize;
            for key in self.index.files_with(self.text(callee)).take(65) {
                if key == &self.source.key {
                    continue;
                }
                let e = self.index.entries.get(key)?;
                if e.lang != self.lang()
                    || self.lang() == Lang::Kotlin && e.namespace != f.namespace
                {
                    continue;
                }
                inspected = inspected.checked_add(e.symbols.len())?;
                if inspected > 8192
                    || e.symbols
                        .iter()
                        .any(|o| o.name == target.name && o.container.is_empty())
                {
                    return None;
                }
            }
            if self.index.files_with(self.text(callee)).take(65).count() > 64 {
                return None;
            }
        } else if !matches!(scope.kind, ScopeKind::Function | ScopeKind::Block) {
            return None;
        }
        let found = self.resolve_at(callee, depth + 1);
        let [actual] = found.defs.as_slice() else {
            return None;
        };
        if !found.certain
            || actual.key != self.source.key
            || actual.symbol.as_ref()?.at != target.at
        {
            return None;
        }

        // Re-read the actual declaration's explicit result instead of
        // trusting a shortened type name from an arbitrary indexed symbol.
        let fn_name = f
            .tokens
            .binary_search_by_key(&target.at.0, |t| t.start)
            .ok()?;
        let fn_kw = fn_name.checked_sub(1)?;
        if self.text(fn_kw)
            != if self.lang() == Lang::Kotlin {
                "fun"
            } else {
                "func"
            }
            || f.tokens[fn_kw].start != target.full.0
            || !self.modern_ident(fn_name)
        {
            return None;
        }
        let params = fn_name + 1;
        let param_close = self.modern_pair(params, "(", ")")?;
        let ret = param_close + 2;
        if self.text(param_close + 1)
            != if self.lang() == Lang::Kotlin {
                ":"
            } else {
                "->"
            }
            || !self.modern_ident(ret)
            || target.ty.as_ref() != self.text(ret)
            || !matches!(self.text(ret + 1), "{" | "=")
            || f.tokens.get(ret + 1)?.start != target.head.1
            || param_close.saturating_sub(params) > 128
        {
            return None;
        }

        // Match the already checked actual argument count against ordinary
        // typed parameters, with no defaults or variadic arguments.
        let mut p = params + 1;
        let mut count = 0usize;
        while p < param_close {
            if self.lang() == Lang::Swift {
                if self.text(p) != "_" {
                    return None;
                }
                p += 1;
            }
            if !self.modern_ident(p) || self.text(p + 1) != ":" || !self.modern_ident(p + 2) {
                return None;
            }
            count += 1;
            p += 3;
            if p < param_close {
                if self.text(p) != "," {
                    return None;
                }
                p += 1;
                if p == param_close {
                    return None;
                }
            }
        }
        if actual_arity != count {
            return None;
        }

        // The return name must denote an actual local file-level nominal
        // declaration, not an alias, type parameter or external same name.
        let ty = self.text(ret);
        let tid = f.lookup(ty, f.scope_of[ret], f.tokens[ret].start, names_type)?;
        let nominal = &f.symbols[tid];
        if !matches!(
            nominal.kind,
            Kind::Class | Kind::Struct | Kind::Interface | Kind::Enum
        ) || f.scopes[nominal.scope as usize].kind != ScopeKind::File
            || f.named(ty)
                .filter(|&n| names_type(&f.symbols[n]))
                .take(2)
                .count()
                != 1
        {
            return None;
        }
        let found_type = self.resolve_at(ret, depth + 1);
        let [actual_type] = found_type.defs.as_slice() else {
            return None;
        };
        if !found_type.certain
            || actual_type.key != self.source.key
            || actual_type.symbol.as_ref()?.at != nominal.at
        {
            return None;
        }
        // Until member indexing carries qualified type identities, a duplicate
        // nominal name anywhere in the workspace must remain unproven.
        let types = self.types(ty);
        let [known] = types.as_slice() else {
            return None;
        };
        if known.key != self.source.key || known.symbol.as_ref()?.at != nominal.at {
            return None;
        }
        Some(CallType {
            key: self.source.key.clone(),
            nominal: nominal.at,
            name: ty.into(),
        })
    }

    /// The declared type of a symbol; `Self` means its container.
    fn value_type(&self, s: &Symbol, depth: usize) -> Option<Box<str>> {
        if self.lang() == Lang::Ruby {
            let ty = &*s.ty;
            if ty.is_empty()
                || self.types(ty).is_empty()
                || !self
                    .members(&[format!("{ty}{RUBY_SINGLETON}").into()], Some("new"))
                    .is_empty()
            {
                return None;
            }
            return Some(ty.into());
        }
        if matches!(self.lang(), Lang::Kotlin | Lang::Swift)
            && s.kind.is_value()
            && s.ty.ends_with("()")
        {
            return None;
        }
        self.named_type(&s.ty, &s.container, depth)
    }
    /// `A::b` is the type of a member of A, `A::b()` what it returns.
    fn named_type(&self, ty: &str, container: &str, depth: usize) -> Option<Box<str>> {
        if ty.is_empty() || depth > DEPTH {
            return None;
        }
        if let Some((of, name)) = ty.rsplit_once("::") {
            let of = self.named_type(of, container, depth + 1)?;
            let called = name.ends_with("()");
            if self.lang() == Lang::Rust && called && self.types(&of).is_empty() {
                return Some(of);
            }
            let mut found = self.members(&[of], Some(name.trim_end_matches("()")));
            found.retain(|d| d.kind().is_some_and(|k| k.is_callable() == called));
            let mut types = found.iter().map(|d| self.value_type_def(d, depth + 1));
            let first = types.next()??;
            return types.all(|t| t.as_ref() == Some(&first)).then_some(first);
        }
        if let Some(f) = ty.strip_suffix("()") {
            // `Type::f()` is the result of a function that belongs to a type.
            let found = match f.split_once("::") {
                // `String::new()` leads out of the workspace, most likely
                // to an instance of the same type.
                Some((owner, _)) if self.types(owner).is_empty() => return Some(owner.into()),
                Some((owner, f)) => self.members(&[owner.into()], Some(f)),
                None => self.globals(f, |_, o| {
                    o.kind.is_callable() && (!script(self.lang()) || o.container.is_empty())
                }),
            };
            let mut types = found.iter().map(|d| self.value_type_def(d, depth + 1));
            let first = types.next()??;
            return types.all(|t| t.as_ref() == Some(&first)).then_some(first);
        }
        if ty == "static" && self.lang() == Lang::Php {
            return None;
        }
        if matches!(ty, "Self" | "self" | "static" | "this") {
            return (!container.is_empty()).then(|| container.into());
        }
        Some(ty.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_paths() {
        let is = |file, from, module, lang| is_module(file, from, module, lang);
        let here = "file:///w/src/app/main.ts";
        assert!(is("file:///w/src/app/util.ts", here, "./util", Lang::JS));
        assert!(is("file:///w/src/app/util.ts", here, "./util.js", Lang::JS));
        assert!(is("file:///w/src/lib/index.ts", here, "../lib", Lang::JS));
        assert!(!is("file:///w/src/util.ts", here, "./util", Lang::JS));
        assert!(!is(
            "file:///w/src/app/utility.ts",
            here,
            "./util",
            Lang::JS
        ));
        assert!(is("file:///w/pkg/a/__init__.py", "", "pkg.a", Lang::Python));
        assert!(!is("file:///w/utils/path.py", "", "os.path", Lang::Python));
        assert!(is("file:///w/src/scan.rs", "", "crate::scan", Lang::Rust));
        assert!(is(
            "file:///w/util/a.go",
            "",
            "example.com/x/util",
            Lang::Go
        ));
        assert!(is("file:///w/com/foo/Bar.java", "", "com.foo", Lang::Java));
    }
}
