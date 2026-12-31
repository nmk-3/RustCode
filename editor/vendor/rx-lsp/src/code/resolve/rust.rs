//! Paths in Rust: `crate::a::b`, `super::x`, `Type::new`, `use` trees.
//!
//! Which module a file is follows from its place in the source tree, so
//! paths resolve exactly. What leads outside the workspace has no answer.
use super::{Def, Entry, Found, Receiver, Resolver};
use crate::code::model::{Import, Kind, Role, ScopeKind, Symbol, Tk, NONE};
use std::collections::HashSet;

/// Paths longer than this are not followed.
const LENGTH: usize = 64;

/// Where a file stands: the root of its crate and its path from there.
struct Place<'a> {
    root: &'a str,
    path: Vec<&'a str>,
    /// Outside of `src`, where every top-level file may be its own crate.
    loose: bool,
}

fn place(key: &str) -> Place<'_> {
    let body = key.strip_suffix(".rs").unwrap_or(key);
    let mut loose = true;
    let cut = body.rfind("/src/bin/").map(|n| n + 9).or_else(|| {
        let n = body.rfind("/src/")?;
        loose = false;
        Some(n + 5)
    });
    let cut = cut
        .or_else(|| {
            ["/tests/", "/examples/", "/benches/"]
                .iter()
                .find_map(|d| body.rfind(d).map(|n| n + d.len()))
        })
        .or_else(|| body.rfind('/').map(|n| n + 1))
        .unwrap_or(0);
    let mut path: Vec<&str> = body[cut..].split('/').collect();
    let last = path[path.len() - 1];
    if last == "mod" || path.len() == 1 && matches!(last, "lib" | "main") {
        path.pop();
    } else if loose && path.len() == 2 && last == "main" {
        path.clear();
    }
    Place {
        root: &body[..cut],
        path,
        loose,
    }
}

fn crate_name(dir: &str) -> String {
    dir.rsplit('/').next().unwrap_or("").replace('-', "_")
}

/// Where the module that `from` calls `module` may be within its crate.
fn candidates(from: &str, module: &str) -> Vec<String> {
    let f = place(from);
    let mut parts = module.split("::").peekable();
    let mut base = f.path.clone();
    // A file that may be the root of a crate has its modules beside it.
    let own = f.path.len() <= usize::from(f.loose);
    match parts.peek().copied() {
        Some("crate") => {
            parts.next();
            base.clear();
        }
        Some("self") => {
            parts.next();
            if parts.peek().is_none() {
                return vec![from.to_owned()];
            }
        }
        Some("super") => {
            while parts.next_if_eq(&"super").is_some() {
                if base.pop().is_none() {
                    return Vec::new();
                }
            }
        }
        _ => {}
    }
    let rest: Vec<&str> = parts.collect();
    if rest.is_empty() && base.is_empty() {
        if own {
            return vec![from.to_owned()];
        }
        return ["lib.rs", "main.rs", "mod.rs"]
            .map(|n| format!("{}{n}", f.root))
            .into();
    }
    let mut out = Vec::new();
    let mut add = |base: &[&str]| {
        let path = [base, &rest].concat().join("/");
        for tail in [".rs", "/mod.rs", "/main.rs"] {
            if f.loose || tail != "/main.rs" {
                out.push(format!("{}{path}{tail}", f.root));
            }
        }
    };
    add(&base);
    if f.loose && own && !base.is_empty() {
        add(&[]);
    }
    out
}

/// Whether a module is declared as `mod name;`, without a body.
fn in_file(s: &Symbol) -> bool {
    s.full.1 <= s.at.1 + 1
}

/// Whether the file `key` is the module that `from` calls `module`.
pub fn is_module(key: &str, from: &str, module: &str) -> bool {
    // Most files are ruled out by their name alone.
    let last = module.rsplit("::").next().unwrap_or("");
    let stem = key.strip_suffix(".rs").unwrap_or(key);
    let named = |s: &str| stem.ends_with(s);
    if !matches!(last, "crate" | "self" | "super")
        && !named(last)
        && !["/mod", "/lib", "/main"].iter().any(|s| named(s))
    {
        return false;
    }
    let (k, f) = (place(key), place(from));
    let same = from.is_empty() || k.root == f.root;
    let mut parts = module.split("::").filter(|s| !s.is_empty()).peekable();
    let own = f.path.len() <= usize::from(f.loose);
    let mut base = f.path.clone();
    match parts.peek().copied() {
        Some("crate") => {
            parts.next();
            base.clear();
        }
        Some("self") => {
            parts.next();
            if parts.peek().is_none() {
                return key == from;
            }
        }
        Some("super") => {
            while parts.next_if_eq(&"super").is_some() {
                if base.pop().is_none() {
                    return false;
                }
            }
        }
        Some(first) => {
            // Another crate of the workspace, unless it is a child module.
            let dir = k.root.strip_suffix("/src/").unwrap_or("");
            let name = dir.rsplit('/').next().unwrap_or("");
            let rest = parts.clone().skip(1);
            if !k.loose
                && name.replace('-', "_") == first
                && k.path.iter().copied().eq(rest)
                && !key.ends_with("/main.rs")
            {
                return true;
            }
        }
        None => return false,
    }
    if !same {
        return false;
    }
    let rest: Vec<&str> = parts.collect();
    if rest.is_empty() && base.is_empty() {
        // `main.rs` and `lib.rs` are two crates in one directory.
        return if own { key == from } else { k.path.is_empty() };
    }
    let is = |base: &[&str]| {
        k.path.len() == base.len() + rest.len()
            && k.path.starts_with(base)
            && k.path.ends_with(&rest)
    };
    is(&base) || f.loose && own && is(&[])
}

/// Spell a path from within inline modules as the file itself would.
pub fn rebase(path: &str, inline: &[&str]) -> String {
    if inline.is_empty() {
        return path.to_owned();
    }
    let mut parts = path.split("::").peekable();
    let mut left = inline.to_vec();
    match parts.peek() {
        Some(&"self") => {
            parts.next();
        }
        Some(&"super") => {
            while !left.is_empty() && parts.next_if_eq(&"super").is_some() {
                left.pop();
            }
            if parts.peek() == Some(&"super") {
                return parts.collect::<Vec<_>>().join("::");
            }
        }
        _ => return path.to_owned(),
    }
    let mut out = vec!["self"];
    out.extend(left);
    out.extend(parts);
    out.join("::")
}

/// A module: the file it is in and, for an inline module, its name.
type Home = (String, Box<str>);

/// What a path leads to when more of it follows.
enum Step {
    /// A module. `cfg` may select one of several files.
    Module(Vec<Home>),
    /// A type, and the file that declares it.
    Type(Box<str>, String),
    Unknown,
}

/// Longest chain of re-exports to follow.
const CHAIN: usize = 64;
/// Which re-exports were looked at already, as they may form a circle.
type Seen = HashSet<String>;

/// Something that may contain what the rest of a path names.
fn holds(s: &Symbol) -> bool {
    s.kind == Kind::Module || s.kind.is_type()
}

impl<'a> Resolver<'a> {
    fn at_paths(&self, keys: Vec<String>) -> Vec<(&'a String, &'a Entry)> {
        let entries = &self.index.entries;
        let mut out: Vec<(&String, &Entry)> = Vec::new();
        for key in keys {
            out.extend(
                entries
                    .get_key_value(&key)
                    .filter(|(k, _)| !out.iter().any(|o| o.0 == *k)),
            );
        }
        out
    }

    /// The modules that the file `from` calls `module`.
    fn rust_homes(&self, from: &str, module: &str) -> Vec<Home> {
        let files = |module: &str| {
            let mut found = self.at_paths(candidates(from, module));
            let head = module.split("::").next().unwrap_or("");
            if found.is_empty() && !matches!(head, "crate" | "self" | "super" | "") {
                // Another crate of the workspace.
                let roots = self.index.entries.range::<str, _>(..);
                let root = roots.map(|(k, _)| k).find(|k| {
                    k.strip_suffix("/src/lib.rs")
                        .is_some_and(|dir| crate_name(dir) == head)
                });
                if let Some(root) = root {
                    let path = module[head.len()..].to_owned();
                    found = self.at_paths(candidates(root, &format!("crate{path}")));
                }
            }
            found
        };
        let found = files(module);
        let last = module.rsplit("::").next().unwrap_or("");
        if !found.is_empty() || matches!(last, "crate" | "self" | "super" | "") {
            return found
                .into_iter()
                .map(|(k, _)| (k.clone(), "".into()))
                .collect();
        }
        // An inline module, perhaps nested. Declarations only record the
        // innermost name, which is enough to tell them apart in practice.
        let mut outer = module;
        for _ in 0..4 {
            let cut = outer.rfind("::");
            outer = cut.map_or("self", |n| &outer[..n]);
            let mut found = files(outer);
            found.retain(|(_, e)| {
                e.symbols
                    .iter()
                    .any(|s| s.kind == Kind::Module && *s.name == *last && !in_file(s))
            });
            if !found.is_empty() {
                return found
                    .into_iter()
                    .map(|(k, _)| (k.clone(), last.into()))
                    .collect();
            }
            if cut.is_none() {
                break;
            }
        }
        Vec::new()
    }

    /// What is called `name` right inside of `at`, following re-exports.
    fn export(
        &self,
        at: &Step,
        name: &str,
        accept: &dyn Fn(&Symbol) -> bool,
        seen: &mut Seen,
    ) -> Vec<Def> {
        let homes = match at {
            Step::Unknown => return Vec::new(),
            Step::Type(ty, home) => {
                let mut found = self.members_at(ty, home, name);
                found.retain(|d| accept(d.symbol.as_ref().unwrap()));
                return found;
            }
            Step::Module(homes) => homes,
        };
        let entry = |(k, c): &'_ Home| self.index.entries.get_key_value(k).map(|e| (e, c.clone()));
        let homes: Vec<_> = homes.iter().filter_map(entry).collect();
        let mut out = Vec::new();
        for ((key, e), container) in &homes {
            for (i, s) in e.symbols.iter().enumerate() {
                if *s.name == *name && s.container == *container && accept(s) {
                    out.push(Self::global(key, e, i));
                }
            }
        }
        if !out.is_empty() {
            return out;
        }
        for ((key, e), container) in &homes {
            for (inside, bound, import) in &e.rust_imports {
                if inside != container
                    || **bound != *name
                    || seen.len() >= CHAIN
                    || !seen.insert(format!("{key} {inside} {name} {}", import.module))
                {
                    continue;
                }
                let found = self.target(key, import, accept, seen);
                if !found.is_empty() {
                    return found;
                }
            }
        }
        for ((key, e), _) in &homes {
            for glob in &e.globs {
                if seen.len() >= CHAIN || !seen.insert(format!("{key} {glob} * {name}")) {
                    continue;
                }
                let step = self.enter_path(key, glob, seen);
                let found = self.export(&step, name, accept, seen);
                if !found.is_empty() {
                    return found;
                }
            }
        }
        out
    }

    /// Where an import in the file `from` leads.
    fn target(
        &self,
        from: &str,
        import: &Import,
        accept: &dyn Fn(&Symbol) -> bool,
        seen: &mut Seen,
    ) -> Vec<Def> {
        if import.name.is_empty() || import.module.is_empty() {
            let name = if import.name.is_empty() {
                &import.module
            } else {
                &import.name
            };
            return self.rust_whole(&self.rust_homes(from, name));
        }
        let step = self.enter_path(from, &import.module, seen);
        let found = self.export(&step, &import.name, accept, seen);
        if found.is_empty() {
            // The module needs no declaration that we know of.
            return self.rust_whole(
                &self.rust_homes(from, &format!("{}::{}", import.module, import.name)),
            );
        }
        found
    }

    /// Follow a module path, as an import in the file `from` has it.
    fn enter_path(&self, from: &str, path: &str, seen: &mut Seen) -> Step {
        let parts: Vec<&str> = path.split("::").collect();
        if parts.len() > LENGTH {
            return Step::Unknown;
        }
        // The longest part that is a module in its own right …
        for n in (1..=parts.len()).rev() {
            let homes = self.rust_homes(from, &parts[..n].join("::"));
            if !homes.is_empty() {
                return parts[n..]
                    .iter()
                    .fold(Step::Module(homes), |s, name| self.enter(&s, name, seen));
            }
        }
        // … or else a name that this file declares or imports.
        let own = Step::Module(vec![(from.to_owned(), "".into())]);
        if matches!(parts[0], "crate" | "self" | "super") {
            return Step::Unknown;
        }
        parts.iter().fold(own, |s, name| self.enter(&s, name, seen))
    }
    fn enter(&self, at: &Step, name: &str, seen: &mut Seen) -> Step {
        if let Step::Type(..) = at {
            // An associated type stands for something we do not know.
            return Step::Unknown;
        }
        self.step(self.export(at, name, &holds, seen))
    }
    fn step(&self, found: Vec<Def>) -> Step {
        let Some(d) = found.into_iter().next() else {
            return Step::Unknown;
        };
        match d.symbol {
            None => Step::Module(vec![(d.key, "".into())]),
            Some(s) if s.kind.is_type() => Step::Type(s.name, d.key),
            Some(s) if s.kind == Kind::Module && !in_file(&s) => {
                Step::Module(vec![(d.key, s.name)])
            }
            Some(s) if s.kind == Kind::Module => Step::Module(self.file_of(&d.key, &s)),
            _ => Step::Unknown,
        }
    }
    /// The file that `mod name;` stands for.
    fn file_of(&self, key: &str, s: &Symbol) -> Vec<Home> {
        let path = match &*s.container {
            "" => format!("self::{}", s.name),
            outer => format!("self::{outer}::{}", s.name),
        };
        self.rust_homes(key, &path)
    }

    /// Names of the inline modules around a scope, outermost first.
    fn inline(&self, mut scope: u32) -> Vec<&'a str> {
        let mut out = Vec::new();
        while scope != NONE && scope != 0 {
            let s = &self.source.file.scopes[scope as usize];
            if s.kind == ScopeKind::File {
                out.push(&*s.owner);
            }
            scope = s.parent;
        }
        out.reverse();
        out
    }

    /// Follow a path up to and including its last part.
    fn walk(&self, path: &[&str], scope: u32, offset: u32, import: bool) -> Step {
        let Some((&head, rest)) = path.split_first() else {
            return Step::Unknown;
        };
        let seen = &mut Seen::new();
        if path.len() > LENGTH {
            return Step::Unknown;
        }
        let f = &self.source.file;
        let me = &*self.source.key;
        if matches!(head, "crate" | "self" | "super") {
            let whole = rebase(&path.join("::"), &self.inline(scope));
            return self.enter_path(me, &whole, seen);
        }
        if import {
            return self.enter_path(me, &path.join("::"), seen);
        }
        let first = if head == "Self" {
            f.enclosing_type(scope)
                .map_or(Step::Unknown, |t| Step::Type(t.into(), self.home(t)))
        } else {
            let found = f.lookup(head, scope, offset, |s| {
                holds(s) || matches!(s.kind, Kind::Import | Kind::TypeParam)
            });
            match found.map(|i| &f.symbols[i]) {
                Some(s) => match (&s.import, s.kind) {
                    (Some(import), _) => self.step(self.target(me, import, &holds, seen)),
                    (_, Kind::Module) if in_file(s) => {
                        let mut inline = self.inline(s.scope);
                        inline.push(head);
                        Step::Module(self.rust_homes(me, &format!("self::{}", inline.join("::"))))
                    }
                    (_, Kind::Module) => Step::Module(vec![(me.to_owned(), head.into())]),
                    (_, Kind::TypeParam) if s.ty.is_empty() => Step::Unknown,
                    (_, Kind::TypeParam) => Step::Type(s.ty.clone(), self.home(&s.ty)),
                    _ => Step::Type(s.name.clone(), me.to_owned()),
                },
                // From a glob import, or another crate.
                None => match self.enter(&self.here(), head, seen) {
                    Step::Unknown => self.enter_path(me, head, seen),
                    step => step,
                },
            }
        };
        rest.iter()
            .fold(first, |s, name| self.enter(&s, name, seen))
    }
    /// The current file as a module.
    fn here(&self) -> Step {
        Step::Module(vec![(self.source.key.clone(), "".into())])
    }

    /// The file that declares the type `name` as this file sees it.
    fn home(&self, name: &str) -> String {
        let all = self.types(name);
        if let [only] = &all[..] {
            return only.key.clone();
        }
        match self.enter(&self.here(), name, &mut Seen::new()) {
            Step::Type(_, key) => key,
            _ => String::new(),
        }
    }

    /// Members of one type. Another type may have the same name; what is
    /// declared next to that one does not count.
    fn members_at(&self, ty: &str, home: &str, name: &str) -> Vec<Def> {
        let (mut ty, mut home) = (Box::<str>::from(ty), home.to_owned());
        let mut all = self.types(&ty);
        // `type Error = other::Error<Rich>;` declares nothing itself.
        for _ in 0..8 {
            let alias = all.iter().find(|d| d.key == home).and_then(|d| {
                let s = d.symbol.as_ref()?;
                (s.kind == Kind::TypeAlias && !s.ty.is_empty()).then(|| s.ty.clone())
            });
            let Some(to) = alias else { break };
            if to == ty {
                all.retain(|d| d.key != home);
                match &all[..] {
                    [one] => home = one.key.clone(),
                    _ => return Vec::new(),
                }
            } else {
                let from = Step::Module(vec![(home, "".into())]);
                match self.enter(&from, &to, &mut Seen::new()) {
                    Step::Type(t, h) => (ty, home) = (t, h),
                    _ => return Vec::new(),
                }
                all = self.types(&ty);
            }
        }
        let ty = &*ty;
        let mut found = self.members(&[ty.into()], Some(name));
        let homes: Vec<String> = all.into_iter().map(|d| d.key).collect();
        if homes.iter().any(|h| *h != home) {
            found.retain(|d| {
                let direct = d.symbol.as_ref().is_some_and(|s| *s.container == *ty);
                !direct || d.key == home || !homes.contains(&d.key)
            });
        }
        found
    }

    /// The parts of the path that ends at token `i`, and whether they are in
    /// a `use` declaration.
    fn path_to(&self, i: usize) -> (Vec<&'a str>, bool) {
        let f = &self.source.file;
        let import = f.roles.get(&(i as u32)) == Some(&Role::Member) || {
            f.declaration(i)
                .is_some_and(|d| f.symbols[d].kind == Kind::Import)
        };
        let mut out = vec![self.text(i)];
        let mut at = i;
        while at > 0 && out.len() <= LENGTH {
            let mut before = at - 1;
            if import && matches!(self.text(before), "{" | ",") {
                // On to what the braces belong to.
                while before > 0 && self.text(before) != "{" {
                    before = match self.text(before) {
                        "}" if f.mate[before] != NONE => f.mate[before] as usize,
                        ";" => return (out, import),
                        _ => before,
                    };
                    before -= usize::from(before > 0);
                }
                before = before.saturating_sub(1);
            }
            if self.text(before) != "::" || before == 0 {
                break;
            }
            let mut p = before - 1;
            if self.text(p) == ">" {
                let mut depth = 0;
                while p > 0 {
                    match self.text(p) {
                        ">" => depth += 1,
                        "<" => depth -= 1,
                        ")" | "]" | "}" if f.mate[p] != NONE => p = f.mate[p] as usize,
                        ";" | "{" => break,
                        _ => {}
                    }
                    if depth == 0 {
                        break;
                    }
                    p -= 1;
                }
                let named = |p: usize| f.tokens[p].kind == Tk::Ident;
                if p > 1 && self.text(p - 1) == "::" && named(p - 2) {
                    p -= 2;
                } else if p > 0 && named(p - 1) && self.text(p - 1) != "return" {
                    p -= 1;
                } else {
                    // `<T as Trait>::item`
                    let end = before - 1;
                    match (p..end).find(|&k| self.text(k) == "as") {
                        Some(k) => p = k + 1,
                        None => p += 1,
                    }
                    while p + 1 < end && self.text(p + 1) == "::" {
                        p += 2;
                    }
                }
            }
            if f.tokens[p].kind != Tk::Ident {
                // `::name` starts at the crates.
                out.push("");
                break;
            }
            out.push(self.text(p));
            at = p;
        }
        out.reverse();
        (out, import)
    }
    fn path_step(&self, i: usize) -> Step {
        let (path, import) = self.path_to(i);
        let token = self.source.file.tokens[i].start;
        self.walk(&path, self.source.file.scope_of[i], token, import)
    }

    /// The meaning of token `i` as a part, but not the first, of a path.
    pub(super) fn rust_path(&self, i: usize) -> Found {
        let f = &self.source.file;
        let (mut path, import) = self.path_to(i);
        if path.len() < 2 || self.text(i + 1) == "::" {
            return Found::sure(self.defs_of(self.path_step(i), i));
        }
        let name = path.pop().unwrap_or("");
        let step = self.walk(&path, f.scope_of[i], f.tokens[i].start, import);
        let call = self.text(i + 1) == "!";
        // Fields are never named by a path.
        let accept =
            |s: &Symbol| import || (s.kind == Kind::Macro) == call && s.kind != Kind::Field;
        let found = self.export(&step, name, &accept, &mut Seen::new());
        if found.is_empty() {
            return Found::sure(self.defs_of(self.path_step(i), i));
        }
        Found::sure(self.opened(found))
    }
    /// The declarations behind a step; for a type, only those token `i` names.
    fn defs_of(&self, step: Step, i: usize) -> Vec<Def> {
        match step {
            Step::Unknown => {
                // An associated type, or something that is no type at all.
                let (path, import) = self.path_to(i);
                let Some((name, outer)) = path.split_last().filter(|p| !p.1.is_empty()) else {
                    return Vec::new();
                };
                let f = &self.source.file;
                match self.walk(outer, f.scope_of[i], f.tokens[i].start, import) {
                    Step::Type(ty, home) => {
                        let mut found = self.members_at(&ty, &home, name);
                        found.retain(|d| d.kind() != Some(Kind::Field));
                        found
                    }
                    _ => Vec::new(),
                }
            }
            Step::Type(ty, home) => {
                let mut found = self.types(&ty);
                found.retain(|d| d.key == home);
                found
            }
            Step::Module(homes) => self.rust_whole(&homes),
        }
    }
    /// `mod name;` leads on to the file.
    fn opened(&self, found: Vec<Def>) -> Vec<Def> {
        let open = |d: Def| match &d.symbol {
            Some(s) if s.kind == Kind::Module && in_file(s) => {
                self.rust_whole(&self.file_of(&d.key, s))
            }
            _ => vec![d],
        };
        found.into_iter().flat_map(open).collect()
    }
    /// The file of a module, or the declaration of an inline one.
    fn rust_whole(&self, homes: &[Home]) -> Vec<Def> {
        let mut out = Vec::new();
        for (key, inline) in homes {
            let Some(e) = self.index.entries.get(key) else {
                continue;
            };
            if inline.is_empty() {
                out.push(Def {
                    key: key.clone(),
                    uri: e.uri.clone(),
                    range: [0; 4],
                    symbol: None,
                    local: false,
                });
            } else {
                let at = |s: &Symbol| s.kind == Kind::Module && s.name == *inline;
                out.extend(
                    e.symbols
                        .iter()
                        .position(at)
                        .map(|i| Self::global(key, e, i)),
                );
            }
        }
        out
    }
    /// The declaration `mod name;` or `mod name { … }`.
    pub(super) fn rust_module(&self, id: usize) -> Found {
        Found::sure(self.opened(vec![self.own(id)]))
    }

    /// What the path before `::` is, for the names that may follow it.
    pub(super) fn rust_receiver(&self, r: usize) -> Receiver {
        let mut end = r;
        if self.text(r) == ">" {
            // `Vec::<u8>::new`
            while end > 0 && self.source.file.tokens[end].kind != Tk::Ident {
                end -= 1;
            }
        }
        match self.path_step(end) {
            Step::Module(homes) => match homes.first() {
                Some((key, inline)) => {
                    let p = place(key);
                    let own = place(&self.source.key).root == p.root;
                    let dir = p.root.trim_end_matches("/src/").rsplit('/').next();
                    let mut path = vec![match dir {
                        Some(dir) if !own => dir.replace('-', "_"),
                        _ => "crate".into(),
                    }];
                    if key == &self.source.key {
                        path = vec!["self".into()];
                    } else {
                        path.extend(p.path.iter().map(|s| s.to_string()));
                    }
                    if !inline.is_empty() {
                        path.push(inline.to_string());
                    }
                    Receiver::Module(path.join("::").into())
                }
                None => Receiver::Unknown,
            },
            Step::Type(t, _) => Receiver::Types(vec![t]),
            Step::Unknown => Receiver::Unknown,
        }
    }

    /// Where an import leads.
    pub(super) fn rust_follow(&self, s: &Symbol) -> Vec<Def> {
        let Some(import) = &s.import else {
            return Vec::new();
        };
        self.opened(self.target(&self.source.key, import, &|_| true, &mut Seen::new()))
    }

    /// A name without a path or receiver.
    pub(super) fn rust_plain(&self, i: usize, name: &str) -> Found {
        let f = &self.source.file;
        let (scope, offset) = (f.scope_of[i], f.tokens[i].start);
        if name == "Self" {
            let own = f.enclosing_type(scope);
            let step = own.map_or(Step::Unknown, |t| Step::Type(t.into(), self.home(t)));
            return Found::sure(self.defs_of(step, i));
        }
        if self.text(i + 1) == "::" {
            // Only modules and types have something inside.
            let known = |s: &Symbol| holds(s) || matches!(s.kind, Kind::Import | Kind::TypeParam);
            let own = f.lookup(name, scope, offset, known);
            if let Some(id) = own.filter(|&id| f.symbols[id].kind == Kind::TypeParam) {
                return Found::sure(vec![self.own(id)]);
            }
            let found = self.defs_of(self.path_step(i), i);
            if found.is_empty() {
                let import = own.filter(|&id| f.symbols[id].kind == Kind::Import);
                return Found::sure(import.map(|id| self.own(id)).into_iter().collect());
            }
            return Found::sure(found);
        }
        let call = self.text(i + 1) == "!" && matches!(self.text(i + 2), "(" | "[" | "{");
        let accept = |s: &Symbol| match s.kind {
            Kind::Import => true,
            Kind::Module => false,
            k => (k == Kind::Macro) == call,
        };
        if let Some(id) = f.lookup(name, scope, offset, accept) {
            let s = &f.symbols[id];
            if s.kind == Kind::Import {
                let target = self.rust_follow(s);
                if !target.is_empty() {
                    return Found::sure(target);
                }
                return Found::sure(vec![self.own(id)]);
            }
            return Found::sure(self.group(id));
        }
        let mut seen = Seen::new();
        for glob in &f.globs {
            let step = self.enter_path(&self.source.key, glob, &mut seen);
            let found = self.export(&step, name, &accept, &mut seen);
            if !found.is_empty() {
                return Found::sure(found);
            }
        }
        if call {
            // `#[macro_use]` and textual scope reach across files.
            let found = self.globals(name, |_, s| s.kind == Kind::Macro);
            let certain = found.len() == 1;
            return Found {
                defs: found,
                certain,
                call_derived: false,
            };
        }
        Found::default()
    }

    /// A field in a struct literal or pattern, or a part of a `use` tree.
    pub(super) fn rust_keyed(&self, i: usize, name: &str, depth: usize) -> Found {
        let f = &self.source.file;
        let mut open = i;
        while open > 0 {
            open -= 1;
            let m = f.mate[open];
            if m != NONE && (m as usize) < open {
                open = m as usize;
            } else if m != NONE || self.text(open) == "{" || self.text(open) == "use" {
                break;
            }
        }
        if open == 0 && self.text(0) != "use" {
            return Found::default();
        }
        if self.text(open) == "use" || matches!(self.text(open - 1), "::" | "use") {
            return self.rust_path(i);
        }
        let mut at = open - 1;
        if self.text(at) == ">" {
            let mut angle = 0;
            while at > 0 {
                angle += i32::from(self.text(at) == ">") - i32::from(self.text(at) == "<");
                if angle == 0 {
                    break;
                }
                at -= 1;
            }
            at = at.saturating_sub(if at > 0 && self.text(at - 1) == "::" {
                2
            } else {
                1
            });
        }
        for d in self.resolve_at(at, depth + 1).defs {
            let Some(s) = d.symbol else { continue };
            let found = if s.kind == Kind::EnumMember {
                self.members_at(&format!("{}::{}", s.container, s.name), &d.key, name)
            } else if s.kind.is_type() {
                self.members_at(&s.name, &d.key, name)
            } else {
                continue;
            };
            let fields = |d: &Def| d.kind() == Some(Kind::Field);
            let found: Vec<Def> = found.into_iter().filter(fields).collect();
            if !found.is_empty() {
                return Found::sure(found);
            }
        }
        Found::default()
    }
}
