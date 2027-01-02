//! Java and C# share declaration shapes, not a type checker. Do not guess at
//! expression types, overload resolution or pattern-variable flow.
use super::common::{angle, declare, find, scope, split, statement_end, type_scope, DEPTH};
use crate::{
    code::{
        lex::{ident_start, Lexer},
        model::{Builder, File, Kind, Role, ScopeKind, Tk},
    },
    scan::Lang,
};

const OPS: &[&str] = &[
    "...", "?.", "::", "=>", "->", "??", "++", "--", "==", "!=", "<=", ">=", "&&", "||", "+=",
    "-=", "*=", "/=", "%=", "&=", "|=", "^=", "..",
];
const MODS: &[&str] = &[
    "public",
    "private",
    "protected",
    "internal",
    "abstract",
    "static",
    "final",
    "sealed",
    "native",
    "strictfp",
    "synchronized",
    "transient",
    "volatile",
    "readonly",
    "virtual",
    "override",
    "extern",
    "unsafe",
    "partial",
    "async",
    "required",
    "file",
    "const",
    "event",
];
const PRIMITIVES: &[&str] = &[
    "void", "bool", "boolean", "byte", "sbyte", "char", "short", "ushort", "int", "uint", "long",
    "ulong", "float", "double", "decimal", "string", "object", "nint", "nuint", "var", "dynamic",
];
const CONTROL: &[&str] = &[
    "if",
    "while",
    "for",
    "foreach",
    "switch",
    "catch",
    "using",
    "lock",
    "fixed",
    "synchronized",
    "try",
];

fn lex(src: &str, cs: bool) -> (Vec<crate::code::model::Token>, bool) {
    let mut l = Lexer::new(src);
    let mut conditional = !cs && src.contains("\\u");
    while l.pos < src.len() {
        l.space();
        if l.pos == src.len() {
            break;
        }
        if cs && l.byte(0) == b'#' {
            let at = l.pos;
            // A directive's braces are not code. Conditional branches may
            // independently open/close scopes; do not report false diagnostics.
            l.to_eol();
            let directive = src[at + 1..l.pos].trim_start();
            conditional |= directive.starts_with("if")
                || directive.starts_with("else")
                || directive.starts_with("elif");
            l.push(Tk::Comment, at);
        } else {
            token(&mut l, cs, 0);
        }
    }
    (l.out, conditional)
}

fn count(l: &Lexer, c: u8) -> usize {
    l.rest().bytes().take_while(|&b| b == c).count()
}

fn token(l: &mut Lexer, cs: bool, depth: usize) {
    let Some(c) = l.peek() else { return };
    if l.at("//") {
        l.line_comment();
    } else if l.at("/*") {
        l.block_comment("/*", "*/", false);
    } else if cs && string_start(l, depth) {
    } else if !cs && l.at("\"\"\"") {
        l.quoted("\"\"\"", "\"\"\"", true, true);
    } else if c == '"' {
        l.quoted("\"", "\"", true, false);
    } else if c == '\'' {
        l.quoted("'", "'", true, false);
    } else if c.is_ascii_digit() {
        l.number();
    } else if c == '.' && l.byte(1).is_ascii_digit() {
        let at = l.pos;
        l.pos += 1;
        l.number();
        if let Some(t) = l.out.last_mut() {
            t.start = at as u32;
        }
    } else if ident_start(c) || !cs && c == '$' {
        l.ident(if cs { "" } else { "$" });
    } else {
        l.op(OPS);
    }
}

// C# quoted, verbatim, raw and interpolated forms. The literal delimiter is
// not a code bracket; the braces of interpolation are, with balanced tokens.
fn string_start(l: &mut Lexer, depth: usize) -> bool {
    let start = l.pos;
    let dollar = count(l, b'$');
    let mut prefix = dollar;
    let mut verbatim = false;
    if l.at("@$\"") {
        prefix = 2;
        verbatim = true;
    } else if l.byte(prefix) == b'@' {
        verbatim = true;
        prefix += 1;
    }
    let interpolated = dollar > 0 || l.at("@$\"");
    if l.byte(prefix) != b'"' {
        if dollar > 0 {
            // Invalid dollar run: consume it once instead of rescanning suffixes.
            l.pos += dollar;
            l.push(Tk::Op, start);
            return true;
        }
        return false;
    }
    let quote_count = l.rest().as_bytes()[prefix..]
        .iter()
        .take_while(|&&b| b == b'"')
        .count();
    let raw = !verbatim && quote_count >= 3;
    if !raw && !verbatim && !interpolated {
        return false; // ordinary quote
    }
    let q = if raw { quote_count } else { 1 };
    l.pos += prefix + q;
    let mut literal = start;
    while l.pos < l.src.len() {
        if l.byte(0) == b'"' {
            if verbatim && l.byte(1) == b'"' {
                l.pos += 2;
                continue;
            }
            let run = count(l, b'"');
            if run >= q {
                l.pos += q;
                break;
            }
            l.pos += run;
            continue;
        }
        if !raw && !verbatim && l.byte(0) == b'\\' {
            l.pos += 1;
            l.bump();
            continue;
        }
        if !raw && !verbatim && matches!(l.byte(0), b'\n' | b'\r') {
            break;
        }
        if interpolated && depth < 24 && l.byte(0) == b'{' {
            let n = if raw { dollar.max(1) } else { 1 };
            let run = count(l, b'{');
            if !raw && run >= 2 {
                l.pos += run - run % 2;
                continue;
            }
            if run >= n {
                l.pos += run - n;
                l.push(Tk::Str, literal);
                let opening = l.pos;
                l.pos += n;
                l.push(Tk::Op, opening);
                interpolation(l, n, depth + 1);
                literal = l.pos;
                continue;
            }
            l.pos += run;
            continue;
        }
        l.bump();
    }
    l.push(Tk::Str, literal);
    true
}

fn interpolation(l: &mut Lexer, braces: usize, depth: usize) {
    let (mut nested, mut ternary) = (Vec::new(), false);
    while l.pos < l.src.len() {
        l.space();
        if l.pos == l.src.len() {
            break;
        }
        match l.byte(0) {
            b'}' if nested.is_empty() && count(l, b'}') >= braces => {
                let at = l.pos;
                l.pos += braces;
                l.push(Tk::Op, at);
                return;
            }
            b':' if nested.is_empty() && !ternary && l.byte(1) != b':' => {
                // Format strings are literal, not references.
                let at = l.pos;
                while l.pos < l.src.len() && !(l.byte(0) == b'}' && count(l, b'}') >= braces) {
                    l.bump();
                }
                l.push(Tk::Str, at);
                continue;
            }
            b'?' if nested.is_empty() && !matches!(l.byte(1), b'.' | b'?') => ternary = true,
            b':' if nested.is_empty() => ternary = false,
            b'(' => nested.push(b')'),
            b'[' => nested.push(b']'),
            b'{' => nested.push(b'}'),
            c if nested.last() == Some(&c) => {
                nested.pop();
            }
            _ => {}
        }
        token(l, true, depth);
    }
}

pub fn parse(src: &str, lang: Lang, keywords: &'static [&'static str]) -> File {
    let cs = lang == Lang::CSharp;
    let (tokens, uncertain) = lex(src, cs);
    let mut p = Parser {
        b: Builder::new(src, lang, tokens, keywords),
        cs,
        interfaces: std::collections::HashSet::new(),
    };
    if uncertain {
        p.b.file.errors.clear();
    }
    let end = p.b.len();
    p.walk(0, end, 0, Context::File, 0);
    p.withhold_pattern_names();
    p.b.finish()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Context {
    File,
    Type,
    Block,
}

struct Parser<'a> {
    b: Builder<'a>,
    cs: bool,
    interfaces: std::collections::HashSet<u32>,
}

impl Parser<'_> {
    // We do not model flow-sensitive pattern-variable scopes or tuple
    // deconstruction. In particular, an identifier in such a binding must
    // not be mistaken for a same-spelled field. Collect the possible binders
    // once and withhold references to their names until we have real flow
    // analysis. This also makes rename's existing uncertainty check fail closed.
    fn withhold_pattern_names(&mut self) {
        let mut names = std::collections::HashSet::new();
        let n = self.b.len();
        let mut i = 0;
        while i < n {
            if self
                .b
                .any(i, if self.cs { &["is"] } else { &["instanceof"] })
            {
                if let Some((end, _)) = self.ty(i + 1, n.min(i + 128)) {
                    if let Some(name) = self.name(end) {
                        // A C# contextual pattern operator is not a binder.
                        if !self.b.any(name, &["and", "or", "not", "when"]) {
                            names.insert(self.b.text(name));
                        }
                    }
                }
            }
            if self.cs && self.b.is(i, "var") && self.b.is(i + 1, "(") {
                let end = self.b.close(i + 1);
                if end < n && self.b.is(end + 1, "=") {
                    for k in i + 2..end {
                        if self.b.ident(k) {
                            names.insert(self.b.text(k));
                        }
                    }
                    i = end;
                }
            }
            i += 1;
        }
        if !names.is_empty() {
            for i in 0..n {
                if self.b.ident(i) && names.contains(self.b.text(i)) {
                    self.b.mark(i, Role::Uncertain);
                }
            }
        }
    }

    fn modifiers(&mut self, mut i: usize, hi: usize) -> usize {
        while i < hi {
            if self.b.any(i, MODS) || self.cs && self.b.is(i, "new") {
                i += 1;
            } else if !self.cs && self.b.is(i, "@") && !self.b.is(i + 1, "interface") {
                i += 1;
                while self.b.kind(i) == Some(Tk::Ident) {
                    self.b.mark(i, Role::Ignore);
                    // A custom annotation is a type reference even when
                    // its identity cannot be resolved by the current parser.
                    self.b.mark_rename_opaque(i, i + 1);
                    i += 1;
                    if !self.b.is(i, ".") {
                        break;
                    }
                    i += 1;
                }
                if self.b.is(i, "(") {
                    i = (self.b.close(i) + 1).min(hi);
                }
            } else if self.cs && self.b.is(i, "[") {
                // Only at a declaration boundary; no attributes are resolved.
                let e = self.b.close(i).min(hi);
                for k in i + 1..e {
                    if self.b.kind(k) == Some(Tk::Ident) {
                        self.b.mark(k, Role::Ignore);
                    }
                }
                i = (e + 1).min(hi);
            } else {
                break;
            }
        }
        i
    }

    fn name(&self, i: usize) -> Option<usize> {
        if self.b.ident(i) {
            Some(i)
        } else if self.cs && self.b.is(i, "@") && self.b.ident(i + 1) {
            Some(i + 1)
        } else {
            None
        }
    }

    // A type must have the declaration shape, with bounded generic suffix.
    fn ty(&self, start: usize, hi: usize) -> Option<(usize, String)> {
        let mut i = start;
        while self.b.any(
            i,
            &["ref", "out", "in", "params", "scoped", "final", "readonly"],
        ) {
            i += 1;
        }
        if i >= hi || !(self.b.ident(i) || self.b.any(i, PRIMITIVES)) {
            return None;
        }
        let mut name = self.b.text(i).to_owned();
        let mut count = 0;
        loop {
            i += 1;
            if self.b.is(i, "<") {
                i = angle(&self.b, i).filter(|&e| e < hi)? + 1;
            }
            if self.b.any(i, &[".", "::"]) && self.b.ident(i + 1) {
                count += 1;
                if count > 20 {
                    return None;
                }
                i += 1;
                name = self.b.text(i).to_owned();
            } else {
                break;
            }
        }
        while i < hi {
            if self.b.is(i, "?") && self.cs {
                i += 1;
            } else if self.b.is(i, "[") {
                let end = self.b.close(i);
                if end >= hi || (i + 1..end).any(|k| !self.b.is(k, ",")) {
                    break;
                }
                i = end + 1;
                name.clear(); // an array is not an element's type
            } else {
                break;
            }
        }
        if matches!(name.as_str(), "var" | "dynamic") {
            name.clear();
        }
        Some((i, name))
    }

    fn span(&self, lo: usize, hi: usize) -> (u32, u32) {
        (
            self.b.start(lo),
            if hi > lo {
                self.b.end(hi - 1)
            } else {
                self.b.start(lo)
            },
        )
    }

    fn decl(
        &mut self,
        s: u32,
        kind: Kind,
        name: usize,
        shape: (usize, usize, usize),
        ty: &str,
        private: bool,
    ) -> usize {
        let (lo, end, head) = shape;
        let full = self.span(lo, end);
        let head = self.span(lo, head);
        let id = declare(&mut self.b, s, kind, name, full, head, ty);
        self.b.sym(id).private = private;
        id
    }

    fn import(&mut self, lo: usize, hi: usize, s: u32) -> usize {
        let e = find(&self.b, lo, hi, &[";"]);
        let mut i = lo + 1;
        let static_import = self.b.is(i, "static");
        if static_import {
            i += 1;
        }
        let mut names = Vec::new();
        let mut alias = None;
        if self.cs && self.b.ident(i) && self.b.is(i + 1, "=") {
            alias = Some(i);
            i += 2;
        }
        while i < e {
            if self.b.ident(i) || self.b.is(i, "*") {
                names.push(i);
            } else if !self.b.any(i, &[".", "::"]) {
                return (e + 1).min(hi);
            }
            i += 1;
        }
        let Some(&last) = names.last() else {
            return (e + 1).min(hi);
        };
        let module = names
            .iter()
            .map(|&k| self.b.text(k))
            .collect::<Vec<_>>()
            .join(".");
        for &k in &names {
            self.b.mark(k, Role::Ignore);
        }
        if self.b.is(lo, "package") {
            self.b.file.namespace = module.into();
        } else if let Some(a) = alias {
            let owner = module
                .rsplit_once('.')
                .map_or(module.as_str(), |(owner, _)| owner);
            let id = self.b.import(s, a, owner, self.b.text(last));
            self.b.alias_of(last, id);
        } else if self.cs || self.b.is(last, "*") {
            let glob = module.trim_end_matches(".*");
            if !glob.is_empty() {
                self.b.file.globs.push(glob.into());
            }
        } else {
            let owner = if static_import {
                module
                    .rsplit_once('.')
                    .map_or(module.as_str(), |(owner, _)| owner)
            } else {
                module.as_str()
            };
            self.b.import(s, last, owner, self.b.text(last));
        }
        (e + 1).min(hi)
    }

    fn walk(&mut self, mut i: usize, hi: usize, s: u32, ctx: Context, depth: usize) {
        if depth >= DEPTH {
            return;
        }
        while i < hi {
            if self.b.any(i, &[";", "}", ")", "]"]) {
                i += 1;
                continue;
            }
            if ctx != Context::Block
                && (self.b.any(i, &["package", "import"])
                    || self.cs && self.b.is(i, "using") && !self.b.is(i + 1, "("))
            {
                i = self.import(i, hi, s);
                continue;
            }
            if self.cs && ctx != Context::Block && self.b.is(i, "namespace") {
                let mut k = i + 1;
                let mut last = k;
                while self.b.ident(k) {
                    last = k;
                    if !self.b.is(k + 1, ".") {
                        break;
                    }
                    self.b.mark(k, Role::Ignore);
                    k += 2;
                }
                if self.b.ident(last) && self.b.any(last + 1, &["{", ";"]) {
                    let body = last + 1;
                    let close = if self.b.is(body, "{") {
                        self.b.close(body).min(hi)
                    } else {
                        hi
                    };
                    let end = if close < hi { close + 1 } else { close };
                    self.decl(s, Kind::Module, last, (i, end, body), "", false);
                    let owner = self.b.text(last).to_owned();
                    let range = self.span(body, end);
                    let ns = type_scope(&mut self.b, &owner, range, s);
                    self.walk(body + 1, close, ns, Context::File, depth + 1);
                    i = end;
                    continue;
                }
            }
            // Control and label handling before modifiers (e.g. synchronized).
            if ctx == Context::Block && self.b.any(i, CONTROL) && self.b.is(i + 1, "(") {
                i = self.control(i, hi, s, depth);
                continue;
            }
            if self.b.is(i, "{") {
                let e = self.b.close(i).min(hi);
                let span = self.span(i, (e + 1).min(hi));
                let inner = scope(&mut self.b, ScopeKind::Block, span, s);
                self.walk(i + 1, e, inner, Context::Block, depth + 1);
                i = (e + 1).min(hi);
                continue;
            }
            if ctx == Context::Block && self.b.any(i, &["case", "default"]) {
                let label = find(&self.b, i + 1, hi, &[":", "->", "=>", ";"]);
                for k in i + 1..label {
                    if self.b.ident(k) {
                        self.b.mark(k, Role::Ignore);
                    }
                }
                i = (label + 1).min(hi);
                continue;
            }
            if ctx == Context::Block && self.b.ident(i) && self.b.is(i + 1, ":") {
                self.b.mark(i, Role::Ignore);
                i += 2;
                continue;
            }
            if ctx == Context::Block && self.b.any(i, &["else", "do", "try", "finally"]) {
                i += 1;
                continue;
            }
            let start = i;
            let k = self.modifiers(i, hi);
            if k < hi {
                if let Some(end) = self.class(start, k, hi, s, depth) {
                    i = end;
                    continue;
                }
                if let Some(end) = self.declaration(start, k, hi, s, ctx, depth) {
                    i = end;
                    continue;
                }
            }
            // Expressions or incomplete declarations. Skip one statement,
            // looking for lambda bodies only; don't mistake calls for declarations.
            let end = (find(&self.b, i, hi, &[";", "{"]) + 1).min(hi);
            if self.b.is(end.saturating_sub(1), "{") {
                self.expression(i, end.saturating_sub(1), s, depth + 1);
                i = end - 1;
            } else {
                self.expression(i, end, s, depth + 1);
                i = end;
            }
            if i <= start {
                i = start + 1;
            }
        }
    }

    fn mark_type(&mut self, lo: usize, hi: usize) {
        for k in lo..hi {
            if self.b.ident(k) {
                self.b.mark(k, Role::Type);
            }
        }
    }

    fn type_params(&mut self, lo: usize, hi: usize, s: u32) {
        for (a, z) in split(&self.b, lo, hi) {
            let a = a + usize::from(self.b.any(a, &["in", "out"]));
            if self.b.ident(a) {
                self.b.declare(s, Kind::TypeParam, a);
                self.mark_type(a + 1, z);
            }
        }
    }

    fn class(
        &mut self,
        start: usize,
        mut k: usize,
        hi: usize,
        s: u32,
        depth: usize,
    ) -> Option<usize> {
        if !self.cs && self.b.is(k, "@") && self.b.is(k + 1, "interface") {
            k += 1;
        }
        let kind = match self.b.text(k) {
            "class" | "record" => Kind::Class,
            "struct" if self.cs => Kind::Struct,
            "interface" => Kind::Interface,
            "enum" => Kind::Enum,
            _ => return None,
        };
        let record = self.b.is(k, "record");
        let mut k = k + 1;
        let mut kind = kind;
        if self.cs && record && self.b.any(k, &["class", "struct"]) {
            if self.b.is(k, "struct") {
                kind = Kind::Struct;
            }
            k += 1;
        }
        let name = self.name(k)?;
        let owner = self.b.text(name).to_owned();
        k = name + 1;
        let generic = if self.b.is(k, "<") {
            let close = angle(&self.b, k).filter(|&e| e < hi)?;
            let range = (k + 1, close);
            k = close + 1;
            Some(range)
        } else {
            None
        };
        let params = if self.b.is(k, "(") {
            let e = self.b.close(k).min(hi);
            let out = (k + 1, e);
            k = (e + 1).min(hi);
            Some(out)
        } else {
            None
        };
        let base_start = k;
        let body = find(&self.b, k, hi, &["{", ";"]);
        if !self.b.any(body, &["{", ";"]) {
            return None;
        }
        let close = if self.b.is(body, "{") {
            self.b.close(body).min(hi)
        } else {
            body
        };
        let end = (close + 1).min(hi);
        let private = (start..name).any(|a| self.b.is(a, "private"));
        let id = self.decl(s, kind, name, (start, end, body), "", private);
        let range = self.span(name, end);
        let inner = type_scope(&mut self.b, &owner, range, s);
        if kind == Kind::Interface {
            self.interfaces.insert(inner);
        }
        if let Some((a, z)) = generic {
            self.type_params(a, z, inner);
        }
        if let Some((a, z)) = params {
            self.params(
                a,
                z,
                inner,
                if record { Kind::Field } else { Kind::Parameter },
            );
        }
        let mut bases = Vec::new();
        let mut k = base_start;
        while k < body {
            if self.b.any(k, &[":", "extends", "implements", ","]) {
                k += 1;
                if let Some((e, ty)) = self.ty(k, body) {
                    self.mark_type(k, e);
                    if !ty.is_empty() && bases.len() < 32 {
                        bases.push(ty.into());
                    }
                    k = e;
                    continue;
                }
            }
            if self.b.any(k, &["where", "permits"]) {
                break;
            }
            k += 1;
        }
        self.b.sym(id).bases = bases;
        if body < close {
            let mut start = body + 1;
            if kind == Kind::Enum {
                let stop = find(&self.b, start, close, &[";"]);
                for (a, z) in split(&self.b, start, stop) {
                    let a = self.modifiers(a, z);
                    if let Some(n) = self.name(a) {
                        self.decl(inner, Kind::EnumMember, n, (a, z, z), &owner, false);
                    }
                }
                start = (stop + 1).min(close);
            }
            self.walk(start, close, inner, Context::Type, depth + 1);
        }
        Some(end.max(start + 1))
    }

    fn params(&mut self, lo: usize, hi: usize, s: u32, kind: Kind) {
        if lo > hi {
            return;
        }
        for (a, z) in split(&self.b, lo, hi) {
            let k = self.modifiers(a, z);
            let Some((e, ty)) = self.ty(k, z) else {
                continue;
            };
            let Some(name) = self.name(e + if self.b.is(e, "...") { 1 } else { 0 }) else {
                continue;
            };
            if name >= z {
                continue;
            }
            self.mark_type(k, e);
            self.decl(s, kind, name, (a, z, z), &ty, false);
        }
    }

    fn declaration(
        &mut self,
        start: usize,
        mut k: usize,
        hi: usize,
        s: u32,
        ctx: Context,
        depth: usize,
    ) -> Option<usize> {
        if k >= hi {
            return None;
        }
        if ctx == Context::Block
            && matches!(
                self.b.text(k),
                "return" | "throw" | "new" | "yield" | "await"
            )
        {
            return None;
        }
        let owner = self.b.file.scopes[s as usize].owner.clone();
        let generic = if !self.cs && self.b.is(k, "<") {
            let e = angle(&self.b, k).filter(|&e| e < hi)?;
            let g = (k + 1, e);
            k = e + 1;
            Some(g)
        } else {
            None
        };
        let ctor =
            ctx == Context::Type && self.b.text(k) == owner.as_ref() && self.b.is(k + 1, "(");
        let (e, ty, name) = if ctor {
            (k, owner.to_string(), k)
        } else {
            let (e, ty) = self.ty(k, hi)?;
            let name = self.name(e)?;
            (e, ty, name)
        };
        if name >= hi {
            return None;
        }
        let mut at = name + 1;
        let mut generic = generic;
        if self.cs && self.b.is(at, "<") {
            let z = angle(&self.b, at).filter(|&z| z < hi)?;
            generic = Some((at + 1, z));
            at = z + 1;
        }
        let private = (start..name).any(|a| self.b.is(a, "private"))
            || self.cs
                && ctx == Context::Type
                && !self.interfaces.contains(&s)
                && !(start..name).any(|a| self.b.any(a, &["public", "protected", "internal"]));
        if self.b.is(at, "(") && (ctx != Context::Block || self.cs) {
            let close = self.b.close(at).min(hi);
            if close >= hi {
                return None;
            }
            let mut body = close + 1;
            if self.b.any(body, &["throws", "where", ":"]) {
                body = find(&self.b, body, hi, &["{", ";", "=>"]);
            }
            if !self.b.any(body, &["{", ";", "=>"]) {
                return None;
            }
            // At a Java/C# member boundary, typed declarations are methods.
            // Local declarations need a body, not an invocation-shaped prefix.
            if ctx == Context::Block && self.b.is(body, ";") {
                return None;
            }
            let (end, body_end) = if self.b.is(body, "{") {
                let z = self.b.close(body).min(hi);
                ((z + 1).min(hi), z)
            } else if self.b.is(body, "=>") {
                let z = find(&self.b, body + 1, hi, &[";"]);
                ((z + 1).min(hi), z)
            } else {
                ((body + 1).min(hi), body)
            };
            if !ctor {
                self.mark_type(k, e);
            }
            let kind = if ctor {
                Kind::Constructor
            } else if ctx == Context::Type {
                Kind::Method
            } else {
                Kind::Function
            };
            let id = self.decl(s, kind, name, (start, end, body), &ty, private);
            self.b.sym(id).args = Some((self.b.end(at), self.b.start(close)));
            let range = self.span(start, end);
            let fs = scope(&mut self.b, ScopeKind::Function, range, s);
            if let Some((a, z)) = generic {
                self.type_params(a, z, fs);
            }
            self.params(at + 1, close, fs, Kind::Parameter);
            if self.b.is(body, "{") {
                self.walk(body + 1, body_end, fs, Context::Block, depth + 1);
            } else if self.b.is(body, "=>") {
                self.expression(body + 1, body_end, fs, depth + 1);
            }
            return Some(end);
        }
        if ctor || ctx == Context::File && !self.cs {
            return None;
        }
        if generic.is_some() {
            return None;
        }
        let local = ctx != Context::Type;
        let constant = (start..name).any(|t| self.b.any(t, &["const", "final"]));
        let kind = if local {
            if constant {
                Kind::Constant
            } else {
                Kind::Variable
            }
        } else if constant {
            Kind::Constant
        } else {
            Kind::Field
        };
        if !local && self.cs && self.b.any(at, &["{", "=>"]) {
            let (end, body_end) = if self.b.is(at, "{") {
                let z = self.b.close(at).min(hi);
                ((z + 1).min(hi), z)
            } else {
                let z = find(&self.b, at + 1, hi, &[";"]);
                ((z + 1).min(hi), z)
            };
            self.mark_type(k, e);
            self.decl(s, kind, name, (start, end, at), &ty, private);
            if self.b.is(at, "{") {
                // Accessor keywords are contextual and not member references.
                let mut a = at + 1;
                while a < body_end {
                    if self.b.any(a, &["get", "set", "init", "add", "remove"]) {
                        self.b.mark(a, Role::Ignore);
                    }
                    if self.b.is(a, "{") {
                        let close = self.b.close(a).min(body_end);
                        let span = self.span(a, (close + 1).min(body_end));
                        let block = scope(&mut self.b, ScopeKind::Block, span, s);
                        self.walk(a + 1, close, block, Context::Block, depth + 1);
                        a = close;
                    }
                    a += 1;
                }
            } else {
                self.expression(at + 1, body_end, s, depth + 1);
            }
            return Some(end);
        }
        // Old-style Java array suffix, or an ordinary declarator.
        let mut ty = ty;
        while self.b.is(at, "[") && self.b.is(at + 1, "]") {
            at += 2;
            ty.clear();
        }
        if !self.b.any(at, &["=", ",", ";", ")", ":", "in"]) && at != hi {
            return None;
        }
        if self.b.any(at, &[":", "in", ")"]) && ctx != Context::Block {
            return None;
        }
        self.mark_type(k, e);
        let mut n = name;
        let mut next = at;
        while n < hi {
            let init = self.b.is(next, "=");
            let finish = if init {
                self.initializer_end(next + 1, hi)
            } else {
                next.min(hi)
            };
            let mut actual = ty.clone();
            if actual.is_empty() && init {
                if self.b.is(next + 1, "new") {
                    if let Some((after, inferred)) = self.ty(next + 2, finish) {
                        if self.b.is(after, "(") {
                            actual = inferred;
                        }
                    }
                } else if self.b.ident(next + 1)
                    && self.b.is(next + 2, "(")
                    && self.b.close(next + 2) + 1 == finish
                {
                    actual = format!("{}()", self.b.text(next + 1));
                }
            }
            self.decl(
                s,
                kind,
                n,
                (
                    if n == name { start } else { n },
                    finish.max(n + 1),
                    finish.max(n + 1),
                ),
                &actual,
                private,
            );
            if init {
                self.expression(next + 1, finish, s, depth + 1);
            }
            if !self.b.is(finish, ",") {
                return Some(
                    (finish + usize::from(self.b.is(finish, ";")))
                        .min(hi)
                        .max(name + 1),
                );
            }
            let Some(n2) = self.name(finish + 1) else {
                return Some((finish + 1).min(hi));
            };
            if n2 >= hi {
                return Some(hi);
            }
            n = n2;
            next = n + 1;
            if !self.b.any(next, &["=", ",", ";"]) && next != hi {
                return Some(next);
            }
        }
        Some(hi)
    }

    fn initializer_end(&self, lo: usize, hi: usize) -> usize {
        let mut i = lo;
        while i < hi {
            if self.b.any(i, &[",", ";", ")", "]", "}"]) {
                return i;
            }
            if self.b.any(i, &["(", "[", "{"]) {
                i = (self.b.close(i) + 1).min(hi);
            } else if self.b.is(i, "<") {
                i = angle(&self.b, i)
                    .filter(|&z| z < hi)
                    .map_or(i + 1, |z| z + 1);
            } else {
                i += 1;
            }
        }
        hi
    }

    fn control(&mut self, i: usize, hi: usize, s: u32, depth: usize) -> usize {
        let open = i + 1;
        let close = self.b.close(open).min(hi);
        let mut body = (close + 1).min(hi);
        if self.cs && self.b.is(i, "catch") && self.b.is(body, "when") && self.b.is(body + 1, "(") {
            body = (self.b.close(body + 1) + 1).min(hi);
        }
        let end = if body < hi && self.b.is(body, "{") {
            (self.b.close(body) + 1).min(hi)
        } else {
            statement_end(&self.b, body, hi)
        };
        let range = self.span(i, end);
        let inner = scope(&mut self.b, ScopeKind::Block, range, s);
        if self.b.is(i, "catch") {
            // Java multi-catch's exact type is a union; don't infer a single one.
            let lo = open + 1;
            if (lo..close).any(|k| self.b.is(k, "|")) {
                if close > lo && self.b.ident(close - 1) {
                    self.mark_type(lo, close - 1);
                    self.decl(
                        inner,
                        Kind::Parameter,
                        close - 1,
                        (lo, close, close),
                        "",
                        false,
                    );
                }
            } else {
                self.params(lo, close, inner, Kind::Parameter);
            }
            if close + 1 < body {
                self.expression(close + 1, body, inner, depth + 1);
            }
        } else if self.b.any(i, &["for", "foreach", "try", "using", "fixed"]) {
            let mut k = open + 1;
            while k < close {
                let boundary = if self.b.any(i, &["foreach", "for", "catch"]) {
                    find(&self.b, k, close, &[";", ":", "in"])
                } else {
                    find(&self.b, k, close, &[";"])
                };
                let a = self.modifiers(k, boundary);
                if let Some(stop) =
                    self.declaration(k, a, boundary, inner, Context::Block, depth + 1)
                {
                    if stop < boundary {
                        self.expression(stop, boundary, inner, depth + 1);
                    }
                } else {
                    self.expression(k, boundary, inner, depth + 1);
                }
                if self.b.any(i, &["foreach", "catch"]) || self.b.any(boundary, &[":", "in"]) {
                    self.expression((boundary + 1).min(close), close, inner, depth + 1);
                    break;
                }
                k = (boundary + 1).min(close);
            }
        } else {
            self.expression(open + 1, close, inner, depth + 1);
        }
        if self.b.is(body, "{") {
            self.walk(
                body + 1,
                end.saturating_sub(1).max(body + 1).min(hi),
                inner,
                Context::Block,
                depth + 1,
            );
        } else {
            self.walk(body, end, inner, Context::Block, depth + 1);
        }
        end.max(i + 1)
    }

    fn expression(&mut self, mut i: usize, hi: usize, s: u32, depth: usize) {
        if depth >= DEPTH {
            return;
        }
        while i < hi {
            if self.b.is(i, "switch") {
                let body = if self.b.is(i + 1, "(") {
                    self.b.close(i + 1).saturating_add(1)
                } else {
                    i + 1
                };
                if body < hi && self.b.is(body, "{") {
                    // A switch-expression arm's arrow is not a lambda.
                    i = (self.b.close(body) + 1).min(hi);
                    continue;
                }
            }
            let arrow = if self.cs { "=>" } else { "->" };
            let (params, after) = if self.b.ident(i) && self.b.is(i + 1, arrow) {
                (Some((i, i + 1, false)), i + 2)
            } else if self.b.is(i, "(") {
                let z = self.b.close(i).min(hi);
                if z < hi && self.b.is(z + 1, arrow) {
                    (Some((i + 1, z, true)), z + 2)
                } else {
                    (None, i)
                }
            } else {
                (None, i)
            };
            if let Some((a, z, list)) = params {
                if after > hi {
                    return;
                }
                let end = if self.b.is(after, "{") {
                    (self.b.close(after) + 1).min(hi)
                } else {
                    self.initializer_end(after, hi)
                };
                let span = self.span(i, end);
                let fs = scope(&mut self.b, ScopeKind::Function, span, s);
                if list {
                    for (a, z) in split(&self.b, a, z) {
                        if z == a + 1 && self.b.ident(a) {
                            self.b.declare(fs, Kind::Parameter, a);
                        } else {
                            self.params(a, z, fs, Kind::Parameter);
                        }
                    }
                } else {
                    self.b.declare(fs, Kind::Parameter, a);
                }
                if self.b.is(after, "{") {
                    self.walk(
                        after + 1,
                        self.b.close(after).min(hi),
                        fs,
                        Context::Block,
                        depth + 1,
                    );
                } else {
                    self.expression(after, end, fs, depth + 1);
                }
                i = end.max(after);
                continue;
            }
            if self.cs
                && self.b.ident(i)
                && self.b.is(i + 1, ":")
                && (i == 0 || self.b.any(i - 1, &["(", ","]))
            {
                self.b.mark(i, Role::Member);
            }
            if self.b.is(i, "new") {
                if let Some((end, owner)) = self.ty(i + 1, hi) {
                    self.mark_type(i + 1, end);
                    if self.cs {
                        let body = if self.b.is(end, "(") {
                            self.b.close(end) + 1
                        } else {
                            end
                        };
                        if body < hi && self.b.is(body, "{") {
                            let close = self.b.close(body).min(hi);
                            for (a, _) in split(&self.b, body + 1, close) {
                                if self.b.ident(a) && self.b.is(a + 1, "=") {
                                    if owner.is_empty() {
                                        self.b.mark(a, Role::Ignore);
                                    } else {
                                        self.b.member_of(a, &owner);
                                    }
                                }
                            }
                            // Arguments contain ordinary references/lambdas; do not skip them.
                        }
                    } else if self.b.is(end, "(") {
                        let body = self.b.close(end).saturating_add(1);
                        if body < hi && self.b.is(body, "{") {
                            // Java's anonymous class owns its declarations
                            // independently of the surrounding type. Its
                            // body is not yet modeled as a distinct owner.
                            let close = self.b.close(body).min(hi);
                            self.b.mark_rename_opaque(body + 1, close);
                        }
                    }
                }
            }
            if self.b.any(i, &["(", "[", "{"]) {
                let z = self.b.close(i).min(hi);
                self.expression(i + 1, z, s, depth + 1);
                i = (z + 1).min(hi);
            } else {
                i += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::code::testing::{no_errors, sound};
    use crate::scan::Lang;
    #[test]
    fn managed_ambiguous_pattern_and_namespace_refuse() {
        use crate::code::testing::{goto, Project};
        use serde_json::json;
        let cases = [
            ("T.java", "class T { int §name=1; void f(Object o){if(o instanceof String name){System.out.println(name);} System.out.println(name);} }"),
            ("T.cs", "class T { int §x=1; int F(){var (x,y)=(2,3); return x+y+this.x;} }"),
            ("T.cs", "class T { int §x=1; int F(object o){if(o is int x){return x;} return this.x;} }"),
            ("T.cs", "namespace A{class C{public static int §Value=1;}} namespace B{class C{public static int Value=2;}} class T{int F(){return A.C.Value+B.C.Value;}}"),
        ];
        for (file, text) in cases {
            let p = Project::new(&[(file, text)]);
            assert!(p.rename("renamed").is_err(), "{text}");
        }
        for (file, text) in [
            ("T.java", "class T { int name=1; void f(Object o){if(o instanceof String name){System.out.println(§name);} } }"),
            ("T.cs", "class T{int x=1; int F(){var (x,y)=(2,3);return §x+y+this.x;}}"),
            ("T.cs", "class T{int x=1;int F(object o){if(o is int x){return §x;}return this.x;}}"),
            ("T.cs", "namespace A{class C{public static int Value=1;}} namespace B{class C{public static int Value=2;}} class T{int F(){return B.C.§Value;}}"),
        ] {
            goto(&[(file, text)]);
            let p = Project::new(&[(file, text)]);
            assert!(p.ask("prepareRename", json!({})).unwrap().is_null(), "{text}");
        }
        // Same-name fields are not a problem when their owners are distinct
        // and unambiguous. Ordinary interpolation/lexical tests stay intact.
        goto(&[("T.cs", "class A{public static int Value;} class B{public static int ¤Value;} class T{int F(){return B.§Value;}}")]);
    }

    #[test]
    fn managed_deep_nesting_and_long_delimiters() {
        for lang in [Lang::Java, Lang::CSharp] {
            let nested = format!(
                "class C {{ void F() {{ {}{} }} }}",
                "{".repeat(100_000),
                "}".repeat(100_000)
            );
            let start = std::time::Instant::now();
            no_errors(lang, &nested);
            sound(lang, &nested);
            assert!(
                start.elapsed().as_secs() < 10,
                "nested parsing exceeded budget"
            );
        }
        let malformed = "$".repeat(100_000);
        sound(Lang::CSharp, &malformed);
        let raw = format!("{} {}{}", "\"".repeat(50_000), "\"".repeat(49_999), "x");
        sound(Lang::CSharp, &raw);
        let braces = format!("$\"{}\"", "{{".repeat(100_000));
        sound(Lang::CSharp, &braces);
    }
}
