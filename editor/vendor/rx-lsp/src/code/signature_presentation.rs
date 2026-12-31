//! Signature presentation only: distinguish an implicit receiver from an
//! actual argument. This does not affect indexing, diagnostics or rename.
use super::super::{
    index::Source,
    model::{Kind, ScopeKind, Symbol, Tk, NONE},
    resolve::Resolver,
};
use crate::scan::Lang;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PythonCall {
    Class,
    Instance,
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Decorator {
    Plain,
    Static,
    Class,
    Unknown,
}

/// The parser retains the decorators in full.0..head.0. Only an exact,
/// unshadowed builtin decorator is positive binding evidence; decorated
/// callables may otherwise change how arguments are bound.
fn python_decorator(s: &Source, method: &Symbol) -> Decorator {
    if method.full.0 == method.head.0 {
        return Decorator::Plain;
    }
    let f = &s.file;
    let start = f.tokens.partition_point(|t| t.start < method.full.0);
    let end = f.tokens.partition_point(|t| t.start < method.head.0);
    if end != start + 2 || f.text(&s.text, start) != "@" {
        return Decorator::Unknown;
    }
    let name = f.text(&s.text, start + 1);
    let Some(t) = f.tokens.get(start + 1) else {
        return Decorator::Unknown;
    };
    if t.kind != Tk::Ident || f.lookup(name, method.scope, t.start, |_| true).is_some() {
        return Decorator::Unknown;
    }
    match name {
        "staticmethod" => Decorator::Static,
        "classmethod" => Decorator::Class,
        _ => Decorator::Unknown,
    }
}

fn exact_python_class(r: &Resolver<'_>, i: usize, name: &str) -> bool {
    let found = r.resolve(i);
    found.certain
        && matches!(found.defs.as_slice(),
        [d] if d.symbol.as_ref().is_some_and(|s| s.kind==Kind::Class && s.name.as_ref()==name))
}

/// In Python the first parameter of a plain method is implicit only on
/// an instance call. A class-qualified ordinary method still receives
/// the instance explicitly. No guesses for unresolved aliases.
pub(super) fn python_call(s: &Source, r: &Resolver<'_>, open: usize) -> PythonCall {
    let f = &s.file;
    let Some(receiver) = open.checked_sub(3) else {
        return PythonCall::Unknown;
    };
    if f.text(&s.text, receiver + 1) != "." {
        return PythonCall::Unknown;
    }
    let Some(t) = f.tokens.get(receiver) else {
        return PythonCall::Unknown;
    };
    if t.kind == Tk::Ident {
        let written = f.text(&s.text, receiver);
        if exact_python_class(r, receiver, written) {
            return PythonCall::Class;
        }
        let found = r.resolve(receiver);
        let [d] = found.defs.as_slice() else {
            return PythonCall::Unknown;
        };
        let Some(value) = d.symbol.as_ref() else {
            return PythonCall::Unknown;
        };
        if !found.certain || !matches!(value.kind, Kind::Parameter | Kind::Variable) {
            return PythonCall::Unknown;
        }
        // An actual first parameter's containing method tells whether
        // the caller is itself a class or instance, independent of its name.
        if value.kind == Kind::Parameter && d.key == s.key {
            if let Some(method) = f.symbols.iter().find(|m| {
                matches!(m.kind, Kind::Method | Kind::Constructor)
                    && m.args.is_some_and(|a| {
                        a.0 <= value.at.0
                            && value.at.1 <= a.1
                            && f.tokens
                                .get(f.tokens.partition_point(|t| t.start < a.0))
                                .is_some_and(|t| (t.start, t.end) == value.at)
                    })
            }) {
                match python_decorator(s, method) {
                    Decorator::Class => return PythonCall::Class,
                    Decorator::Plain => return PythonCall::Instance,
                    Decorator::Unknown => return PythonCall::Unknown,
                    Decorator::Static => {}
                }
            }
        }
        // A known ordinary declared/inferred instance type is useful for
        // presentation, but do not follow callable result or alias markers.
        if !value.ty.is_empty() && !value.ty.contains("::") && !value.ty.contains("()") {
            let types = r.types(&value.ty);
            if matches!(types.as_slice(),[ty] if ty.symbol.as_ref().is_some_and(|s|s.kind==Kind::Class))
            {
                return PythonCall::Instance;
            }
        }
    } else if f.text(&s.text, receiver) == ")" && f.mate[receiver] != NONE {
        let start = f.mate[receiver] as usize;
        if let Some(callee) = start.checked_sub(1) {
            let name = f.text(&s.text, callee);
            if f.tokens[callee].kind == Tk::Ident
                && f.mate.get(start) == Some(&(receiver as u32))
                && callee
                    .checked_sub(1)
                    .is_none_or(|i| f.text(&s.text, i) != ".")
                && exact_python_class(r, callee, name)
            {
                return PythonCall::Instance;
            }
        }
    }
    PythonCall::Unknown
}

fn ordinary_name(text: &str) -> bool {
    let mut chars = text.chars();
    chars.next().is_some_and(|c| c == '_' || c.is_alphabetic())
        && chars.all(|c| c == '_' || c.is_alphanumeric())
}

fn python_plain_first(p: &str) -> bool {
    let name = p.split([':', '=']).next().unwrap_or("").trim();
    ordinary_name(name)
}

fn rust_self(p: &str) -> bool {
    let text = p.trim();
    if let Some((name, ty)) = text.split_once(':') {
        return matches!(name.trim(), "self" | "mut self") && !ty.trim().is_empty();
    }
    if matches!(text, "self" | "mut self") {
        return true;
    }
    let Some(mut rest) = text.strip_prefix('&').map(str::trim_start) else {
        return false;
    };
    if let Some(lifetime) = rest.strip_prefix('\'') {
        let Some(split) = lifetime.find(char::is_whitespace) else {
            return false;
        };
        if !ordinary_name(&lifetime[..split]) {
            return false;
        }
        rest = lifetime[split..].trim_start();
    }
    matches!(rest, "self" | "mut self")
}

fn typescript_this(s: &Source, p: &str) -> bool {
    [".ts", ".tsx", ".mts", ".cts"]
        .iter()
        .any(|ext| s.key.ends_with(ext))
        && p.split_once(':')
            .is_some_and(|(name, ty)| name.trim() == "this" && !ty.trim().is_empty())
}

pub(super) fn implicit_parameter(
    declaration: &Source,
    method: &Symbol,
    first: &str,
    caller: &Source,
    open: usize,
    python: PythonCall,
) -> bool {
    let lang = declaration.file.lang;
    match lang {
        // JavaScript/TypeScript names self and cls are explicit, while
        // TypeScript's special typed this parameter is never an argument.
        Lang::JS | Lang::Jsx => typescript_this(declaration, first),
        Lang::Rust => {
            !method.container.is_empty()
                && rust_self(first)
                && open
                    .checked_sub(2)
                    .is_some_and(|i| caller.file.text(&caller.text, i) == ".")
        }
        Lang::Python => {
            if method.container.is_empty() || !python_plain_first(first) {
                return false;
            }
            match python_decorator(declaration, method) {
                Decorator::Static | Decorator::Unknown => false,
                Decorator::Class => python != PythonCall::Unknown,
                Decorator::Plain => python == PythonCall::Instance,
            }
        }
        // Existing presentation behavior for unreviewed language-specific
        // receiver forms is intentionally not changed in this stage.
        _ => {
            let p = first
                .trim_start_matches(['&', '*'])
                .trim_start_matches("mut ");
            !method.container.is_empty()
                && (p == "self" || p == "cls" || p.starts_with("self:") || p.starts_with('\''))
        }
    }
}

// This narrowly recognizes a complete, top-level numeric literal comparison
// as a default expression. In particular, factory<A,B>() remains generic.
pub(super) fn numeric_comparison_default(s: &Source, i: usize, from: u32, end: u32) -> bool {
    let f = &s.file;
    if !matches!(f.lang, Lang::JS | Lang::Jsx) {
        return false;
    }
    let Some(eq) = i.checked_sub(2) else {
        return false;
    };
    let Some(right) = f.tokens.get(i + 1) else {
        return false;
    };
    let digits = |at: usize| {
        f.tokens[at].kind == Tk::Number && f.text(&s.text, at).bytes().all(|c| c.is_ascii_digit())
    };
    f.tokens[eq].start >= from
        && f.text(&s.text, eq) == "="
        && right.end <= end
        && digits(i - 1)
        && digits(i + 1)
        && f.tokens.get(i + 2).is_none_or(|next| {
            next.start >= end || (next.kind == Tk::Op && f.text(&s.text, i + 2) == ",")
        })
}

// Only a complete rest parameter which absorbs positional arguments. The
// raw declaration slice is used, not a possibly truncated display label.
// Destructured, defaulted, keyword-rest and mixed Python separators are not
// proof here; the outer caller uses this only for the final displayed slot.
pub(super) fn terminal_positional_rest(s: &Source, raw: &str) -> bool {
    let raw = raw.trim();
    let name = match s.file.lang {
        Lang::JS | Lang::Jsx => raw.strip_prefix("..."),
        Lang::Python => raw.strip_prefix('*'),
        _ => None,
    };
    let Some(name) = name.map(str::trim) else {
        return false;
    };
    if let Some((name, ty)) = name.split_once(':') {
        let ty = ty.trim();
        // A simple qualified Python annotation or a single-dimensional
        // TypeScript array type. Complex tuple/generic annotations retain
        // their labels but are not used for variadic indexing here.
        let valid_type = if s.file.lang == Lang::Python {
            ty.split('.').all(ordinary_name)
        } else if [".ts", ".tsx", ".mts", ".cts"]
            .iter()
            .any(|ext| s.key.ends_with(ext))
        {
            ty.strip_suffix("[]")
                .is_some_and(|ty| ty.trim().split('.').all(ordinary_name))
        } else {
            false
        };
        ordinary_name(name.trim()) && valid_type
    } else {
        ordinary_name(name)
    }
}

// This is an adjustment to signature presentation only. The backward
// scanner counts commas inside angle arguments because they have no mate.
// Subtract only proven generic arguments of a complete direct nested call;
// leave every ordinary, uncertain or unsupported expression unchanged.
const MAX_GENERIC_SCAN: usize = 256;
const MAX_SIMPLE_GENERICS: usize = 8;

fn simple_angle_names(
    s: &Source,
    open: usize,
    end: usize,
    accepts: impl Fn(&str) -> bool,
) -> Option<(usize, usize)> {
    let f = &s.file;
    if open >= end || f.text(&s.text, open) != "<" {
        return None;
    }
    let mut at = open + 1;
    let mut count = 0;
    while at < end && count < MAX_SIMPLE_GENERICS {
        let t = f.tokens[at];
        let name = f.text(&s.text, at);
        if t.kind != Tk::Ident || !accepts(name) {
            return None;
        }
        count += 1;
        at += 1;
        if at >= end {
            return None;
        }
        match f.text(&s.text, at) {
            ">" => return Some((at, count)),
            "," => at += 1,
            _ => return None,
        }
    }
    None
}

fn intrinsic_type_argument(lang: Lang, name: &str) -> bool {
    match lang {
        Lang::Rust => matches!(
            name,
            "bool"
                | "char"
                | "i8"
                | "i16"
                | "i32"
                | "i64"
                | "i128"
                | "isize"
                | "u8"
                | "u16"
                | "u32"
                | "u64"
                | "u128"
                | "usize"
                | "f32"
                | "f64"
        ),
        Lang::JS | Lang::Jsx => matches!(
            name,
            "string"
                | "number"
                | "boolean"
                | "bigint"
                | "symbol"
                | "unknown"
                | "any"
                | "never"
                | "void"
                | "undefined"
                | "null"
                | "object"
        ),
        _ => false,
    }
}

fn exact_local_generic_function(s: &Source, r: &Resolver<'_>, callee: usize, count: usize) -> bool {
    let f = &s.file;
    let t = f.tokens[callee];
    let name = f.text(&s.text, callee);
    // The local lexical witness must be unique, including possible
    // shadowing bindings. Never use workspace/global name guessing.
    let mut named = f.named(name);
    let Some(id) = named.next() else { return false };
    if named.next().is_some() || f.lookup(name, f.scope_of[callee], t.start, |_| true) != Some(id) {
        return false;
    }
    let symbol = &f.symbols[id];
    if symbol.kind != Kind::Function
        || !symbol.container.is_empty()
        || f.scopes[symbol.scope as usize].kind != ScopeKind::File
    {
        return false;
    }
    let Some(args) = symbol.args else {
        return false;
    };
    // The declaration must explicitly contain the same number of simple
    // formal type parameters and an ordinary parameter group.
    let angle = f.tokens.partition_point(|t| t.start < symbol.at.1);
    let end = f.tokens.partition_point(|t| t.start < args.0);
    let Some((close, formals)) = simple_angle_names(s, angle, end, ordinary_name) else {
        return false;
    };
    if formals != count
        || close + 1 >= end
        || f.text(&s.text, close + 1) != "("
        || f.tokens[close + 1].end != args.0
    {
        return false;
    }
    for i in 0..formals {
        for j in 0..i {
            if f.text(&s.text, angle + 1 + i * 2) == f.text(&s.text, angle + 1 + j * 2) {
                return false;
            }
        }
    }
    // Rust's existing full path resolver can decline a turbofish callee.
    // The exact unqualified lexical declaration is sufficient for this
    // presentation adjustment, not a navigation/rename proof. For TS, also
    // require the current resolver's exact local declaration.
    if matches!(f.lang, Lang::JS | Lang::Jsx) {
        let found = r.resolve(callee);
        if !found.certain
            || !matches!(found.defs.as_slice(), [d]
            if d.key == s.key && d.symbol.as_ref().is_some_and(|sym| sym.at == symbol.at))
        {
            return false;
        }
    }
    true
}

fn closed_call_before(s: &Source, open: usize, end: usize, offset: u32) -> Option<usize> {
    let f = &s.file;
    if open >= end || f.text(&s.text, open) != "(" {
        return None;
    }
    let close = *f.mate.get(open)? as usize;
    (close > open
        && close < end
        && f.mate.get(close) == Some(&(open as u32))
        && f.text(&s.text, close) == ")"
        && f.tokens[close].end <= offset)
        .then_some(close)
}

pub(super) fn nested_generic_argument_slots(
    s: &Source,
    r: &Resolver<'_>,
    open: usize,
    offset: u32,
    commas: usize,
) -> usize {
    let f = &s.file;
    let rust = f.lang == Lang::Rust;
    let ts = matches!(f.lang, Lang::JS | Lang::Jsx)
        && [".ts", ".tsx", ".mts", ".cts"]
            .iter()
            .any(|ext| s.key.ends_with(ext));
    if commas == 0 || !(rust || ts) {
        return commas;
    }
    let end = f.tokens.partition_point(|t| t.start < offset);
    if end.saturating_sub(open) > MAX_GENERIC_SCAN {
        return commas;
    }
    let mut i = open + 1;
    let mut deducted = 0;
    let mut checked = 0;
    while i < end {
        if f.tokens[i].kind == Tk::Ident && (i == open + 1 || f.text(&s.text, i - 1) == ",") {
            let angle = i + if rust { 2 } else { 1 };
            let adjacent = if rust {
                angle < end
                    && f.text(&s.text, i + 1) == "::"
                    && f.tokens[i].end == f.tokens[i + 1].start
                    && f.tokens[i + 1].end == f.tokens[angle].start
            } else {
                angle < end && f.tokens[i].end == f.tokens[angle].start
            };
            let exact = adjacent
                .then(|| {
                    let (gt, count) = simple_angle_names(s, angle, end, |name| {
                        intrinsic_type_argument(f.lang, name)
                    })?;
                    if count <= 1 {
                        return None;
                    }
                    let close = closed_call_before(s, gt + 1, end, offset)?;
                    (close + 1 == end || f.text(&s.text, close + 1) == ",")
                        .then_some((close, count))
                })
                .flatten();
            if let Some((close, count)) = exact {
                checked += 1;
                if checked > MAX_SIMPLE_GENERICS {
                    return commas;
                }
                if exact_local_generic_function(s, r, i, count) {
                    deducted += count - 1;
                    i = close + 1;
                    continue;
                }
            }
        }
        // Skip ordinary complete nested groups. Do not inspect deeper
        // expressions, count their commas, or infer from unfinished groups.
        let mate = f.mate[i] as usize;
        if matches!(f.text(&s.text, i), "(" | "[" | "{") {
            if mate <= i || mate >= end || f.mate.get(mate) != Some(&(i as u32)) {
                return commas;
            }
            i = mate;
        }
        i += 1;
    }
    commas.checked_sub(deducted).unwrap_or(commas)
}

// Named argument presentation is deliberately separate from semantic
// argument binding. Only an ordinary current name= prefix is considered.
const MAX_NAMED_TOKENS: usize = 256;
const MAX_NAMED_FORMALS: usize = 64;

fn argument_name(s: &Source, start: usize, end: usize, offset: u32) -> Option<&str> {
    let f = &s.file;
    if start + 1 >= end
        || f.tokens[start].kind != Tk::Ident
        || f.tokens[start + 1].kind != Tk::Op
        || f.text(&s.text, start + 1) != "="
        || f.tokens[start + 1].end > offset
    {
        return None;
    }
    let name = f.text(&s.text, start);
    (name.len() <= 128 && ordinary_name(name)).then_some(name)
}

pub(super) fn named_argument(s: &Source, open: usize, offset: u32) -> Option<&str> {
    let f = &s.file;
    if !matches!(f.lang, Lang::Python | Lang::Kotlin) {
        return None;
    }
    let end = f.tokens.partition_point(|t| t.start < offset);
    if end.saturating_sub(open) > MAX_NAMED_TOKENS {
        return None;
    }
    let mut start = open + 1;
    let mut i = start;
    let mut earlier = Vec::new();
    while i < end {
        let text = f.text(&s.text, i);
        // Lambda commas, unpacking and unfinished groups need a fuller
        // argument grammar. No named-slot guess for these cases.
        if f.tokens[i].kind == Tk::Comment
            || (f.lang == Lang::Python
                && (text == "lambda" || (i == start && matches!(text, "*" | "**"))))
            || (f.lang == Lang::Kotlin && matches!(text, "<" | ">"))
        {
            return None;
        }
        match text {
            "(" | "[" | "{" => {
                let mate = f.mate[i] as usize;
                if mate <= i
                    || mate >= end
                    || f.mate.get(mate) != Some(&(i as u32))
                    || f.tokens[mate].end > offset
                    || !matches!(
                        (text, f.text(&s.text, mate)),
                        ("(", ")") | ("[", "]") | ("{", "}")
                    )
                {
                    return None;
                }
                i = mate;
            }
            "," => {
                if let Some(name) = argument_name(s, start, i, offset) {
                    earlier.push(name);
                }
                start = i + 1;
            }
            ")" | "]" | "}" | ";" => return None,
            _ => {}
        }
        i += 1;
    }
    let name = argument_name(s, start, end, offset)?;
    (!earlier.contains(&name)).then_some(name)
}

pub(super) fn named_callable(s: &Source, symbol: &Symbol, python: PythonCall) -> bool {
    match s.file.lang {
        Lang::Python => match symbol.kind {
            Kind::Function => python_decorator(s, symbol) == Decorator::Plain,
            Kind::Method => {
                python != PythonCall::Unknown && python_decorator(s, symbol) != Decorator::Unknown
            }
            _ => false,
        },
        Lang::Kotlin => {
            let f = &s.file;
            let first = f.tokens.partition_point(|t| t.start < symbol.full.0);
            symbol.kind == Kind::Function
                && symbol.container.is_empty()
                && f.scopes[symbol.scope as usize].kind == ScopeKind::File
                && f.text(&s.text, first) == "fun"
                && f.tokens
                    .get(first + 1)
                    .is_some_and(|t| (t.start, t.end) == symbol.at)
                && f.text(&s.text, first + 2) == "("
        }
        _ => false,
    }
}

pub(super) fn complete_formals(s: &Source, args: (u32, u32)) -> bool {
    let f = &s.file;
    let first = f.tokens.partition_point(|t| t.start < args.0);
    let Some(open) = first.checked_sub(1) else {
        return false;
    };
    let mate = f.mate[open] as usize;
    f.text(&s.text, open) == "("
        && f.tokens[open].end == args.0
        && mate > open
        && mate < f.tokens.len()
        && f.mate.get(mate) == Some(&(open as u32))
        && f.text(&s.text, mate) == ")"
        && f.tokens[mate].start == args.1
        && mate - open <= MAX_NAMED_TOKENS
}

pub(super) struct NamedFormals<'a> {
    lang: Lang,
    name: &'a str,
    seen: Vec<String>,
    index: Option<usize>,
    slash: bool,
    star: bool,
    keyword_rest: bool,
    bare_star_pending: bool,
    valid: bool,
}

impl<'a> NamedFormals<'a> {
    pub(super) fn new(lang: Lang, name: &'a str) -> Self {
        Self {
            lang,
            name,
            seen: Vec::new(),
            index: None,
            slash: false,
            star: false,
            keyword_rest: false,
            bare_star_pending: false,
            valid: true,
        }
    }

    pub(super) fn decline(&mut self) {
        self.valid = false;
    }

    pub(super) fn push(&mut self, raw: &str, display_index: usize) {
        if !self.valid {
            return;
        }
        if display_index >= MAX_NAMED_FORMALS || raw.len() > 4096 || self.keyword_rest {
            self.valid = false;
            return;
        }
        let raw = raw.trim();
        if self.lang == Lang::Python && raw == "/" {
            self.valid = !self.slash && !self.star && display_index > 0;
            self.slash = true;
            // Earlier formals are positional-only, even if spelling matches.
            self.index = None;
            return;
        }
        if self.lang == Lang::Python && raw == "*" {
            self.valid = !self.star;
            self.star = true;
            self.bare_star_pending = true;
            return;
        }
        let (parameter, rest) = if self.lang == Lang::Python {
            if let Some(p) = raw.strip_prefix("**") {
                self.keyword_rest = true;
                (p.trim_start(), true)
            } else if let Some(p) = raw.strip_prefix('*') {
                if self.star {
                    self.valid = false;
                    return;
                }
                self.star = true;
                (p.trim_start(), true)
            } else {
                (raw, false)
            }
        } else {
            (raw, false)
        };
        let end = parameter
            .find(|c: char| !c.is_alphanumeric() && c != '_')
            .unwrap_or(parameter.len());
        let name = &parameter[..end];
        let suffix = parameter[end..].trim_start();
        // The declaration's actual raw first identifier must be ordinary,
        // with a complete ordinary suffix. Never use a truncated label.
        let suffix_ok = if self.lang == Lang::Kotlin {
            suffix
                .strip_prefix(':')
                .is_some_and(|tail| !tail.trim().is_empty())
        } else {
            suffix.is_empty()
                || suffix
                    .strip_prefix(':')
                    .is_some_and(|tail| !tail.trim().is_empty())
                || (!rest
                    && suffix
                        .strip_prefix('=')
                        .is_some_and(|tail| !tail.trim().is_empty()))
        };
        if name.len() > 128
            || !ordinary_name(name)
            || !suffix_ok
            || self.seen.iter().any(|seen| seen == name)
        {
            self.valid = false;
            return;
        }
        self.seen.push(name.to_owned());
        if !rest {
            self.bare_star_pending = false;
            if name == self.name {
                self.index = Some(display_index);
            }
        }
    }

    /// Outer None means unproven; Some(None) is a complete, known formal
    /// list with no eligible matching name. Do not guess a positional slot.
    pub(super) fn finish(self) -> Option<Option<usize>> {
        (self.valid && !self.bare_star_pending).then_some(self.index)
    }
}

// C# named slots: a deliberately small ordinary static-method subset. The
// underlying signature and semantic resolver are unchanged when unproven.
pub(super) fn csharp_named_slot(
    s: &Source,
    symbol: &Symbol,
    open: usize,
    offset: u32,
    display_count: usize,
) -> Option<Option<usize>> {
    let f = &s.file;
    let txt = |i| f.text(&s.text, i);
    if f.lang != Lang::CSharp
        || symbol.kind != Kind::Method
        || !symbol.private
        || open < 2
        || !matches!(txt(open - 2), "{" | ";" | "}" | "return")
        || txt(open - 1) != symbol.name.as_ref()
        || f.named(&symbol.name).take(2).count() != 1
        || display_count == 0
        || display_count > MAX_NAMED_FORMALS
    {
        return None;
    }

    // Prove the unqualified call and declaration share the same actual
    // containing type scope, not just a spelling or imported type alias.
    let mut scope = f.scope_at(f.tokens[open - 1].start);
    let mut inside_function = false;
    while scope != 0 {
        let current = &f.scopes[scope as usize];
        if current.kind == ScopeKind::Type {
            break;
        }
        inside_function |= current.kind == ScopeKind::Function;
        scope = current.parent;
    }
    if !inside_function
        || scope == 0
        || scope != symbol.scope
        || f.scopes[scope as usize].owner != symbol.container
    {
        return None;
    }
    let owner = f.scopes[scope as usize].span;
    let mut classes = f.named(&symbol.container);
    let class = &f.symbols[classes.next()?];
    if classes.next().is_some()
        || class.kind != Kind::Class
        || class.at.0 != owner.0
        || class.full.1 != owner.1
        || !class.bases.is_empty()
    {
        return None;
    }
    let class_head = f.tokens.partition_point(|t| t.start < class.head.0);
    let class_name = f.tokens.partition_point(|t| t.start < class.at.0);
    if class_name <= class_head
        || class_name - class_head > 5
        || txt(class_name - 1) != "class"
        || txt(class_name + 1) != "{"
        || (class_head..class_name - 1)
            .any(|i| !matches!(txt(i), "public" | "internal" | "sealed" | "static"))
    {
        return None;
    }

    let args = symbol.args?;
    if !complete_formals(s, args) {
        return None;
    }
    let head = f.tokens.partition_point(|t| t.start < symbol.head.0);
    let name = f.tokens.partition_point(|t| t.start < symbol.at.0);
    if name <= head + 1
        || name - head > 4
        || !matches!(
            txt(name - 1),
            "void"
                | "bool"
                | "int"
                | "long"
                | "string"
                | "float"
                | "double"
                | "decimal"
                | "char"
                | "uint"
                | "ulong"
        )
        || !(head..name - 1).any(|i| txt(i) == "static")
        || (head..name - 1).any(|i| !matches!(txt(i), "private" | "static"))
        || txt(name + 1) != "("
        || f.tokens[name + 1].end != args.0
    {
        return None;
    }

    // Raw exact formals are primitive Type Ident with optional literal
    // defaults. In particular no attributes, ref/out/in, params, aliases
    // or generic types. The formal name is never taken from a display label.
    let first = name + 2;
    let end = f.tokens.partition_point(|t| t.start < args.1);
    let mut formals = Vec::new();
    let mut i = first;
    while i < end {
        if i + 1 >= end
            || !matches!(
                txt(i),
                "bool"
                    | "byte"
                    | "sbyte"
                    | "short"
                    | "ushort"
                    | "int"
                    | "uint"
                    | "long"
                    | "ulong"
                    | "float"
                    | "double"
                    | "decimal"
                    | "char"
                    | "string"
            )
            || f.tokens[i + 1].kind != Tk::Ident
            || !ordinary_name(txt(i + 1))
            || txt(i + 1).len() > 128
            || formals.contains(&txt(i + 1))
            || formals.len() == MAX_NAMED_FORMALS
        {
            return None;
        }
        formals.push(txt(i + 1));
        i += 2;
        if txt(i) == "=" {
            i += 1;
            if i >= end || !csharp_literal(s, i) {
                return None;
            }
            i += 1;
        }
        if i == end {
            break;
        }
        if txt(i) != "," || i + 1 == end {
            return None;
        }
        i += 1;
    }
    if formals.len() != display_count {
        return None;
    }

    // Require a reciprocal outer call and inspect every supplied argument,
    // including text after the cursor. This avoids guessing for a dynamic
    // or out-of-order argument that is present later in the same call.
    // A single current named prefix may have an empty value while editing.
    let end = f.mate[open] as usize;
    if end <= open
        || end >= f.tokens.len()
        || f.mate.get(end) != Some(&(open as u32))
        || txt(end) != ")"
        || f.tokens[end].start < offset
        || end - open > MAX_NAMED_TOKENS
    {
        return None;
    }
    let mut start = open + 1;
    let mut j = start;
    let mut used = Vec::new();
    let mut position = 0;
    let mut out_of_position = false;
    let mut active = None;
    while j <= end {
        match txt(j) {
            "(" => {
                let mate = f.mate[j] as usize;
                if mate <= j
                    || mate >= end
                    || f.mate.get(mate) != Some(&(j as u32))
                    || txt(mate) != ")"
                {
                    return None;
                }
                j = mate;
            }
            "," | ")" if j == end || txt(j) == "," => {
                let current =
                    start < j && f.tokens[start].start <= offset && offset <= f.tokens[j].start;
                let (named, value) = csharp_argument_prefix(s, start, j);
                let slot = if let Some(named) = named {
                    let slot = formals.iter().position(|n| *n == named);
                    out_of_position |= slot != Some(position);
                    slot
                } else {
                    if out_of_position || position >= formals.len() {
                        return None;
                    }
                    Some(position)
                };
                if !(csharp_literal_group(s, value, j) || current && named.is_some() && value == j)
                {
                    return None;
                }
                let unused_slot = slot.filter(|slot| !used.contains(slot));
                if current && named.is_some() {
                    if f.tokens[start + 1].end > offset {
                        return None;
                    }
                    active = Some(unused_slot);
                } else if unused_slot.is_none() {
                    return None;
                }
                if let Some(slot) = unused_slot {
                    used.push(slot);
                }
                position += 1;
                start = j + 1;
            }
            ")" | "[" | "]" | "{" | "}" | ";" | "<" | ">" | "=>" => return None,
            _ => {}
        }
        j += 1;
    }
    active
}

fn csharp_argument_prefix(s: &Source, start: usize, end: usize) -> (Option<&str>, usize) {
    let f = &s.file;
    if start + 1 < end
        && f.tokens[start].kind == Tk::Ident
        && ordinary_name(f.text(&s.text, start))
        && f.text(&s.text, start + 1) == ":"
    {
        (Some(f.text(&s.text, start)), start + 2)
    } else {
        (None, start)
    }
}

fn csharp_literal(s: &Source, i: usize) -> bool {
    let f = &s.file;
    let text = f.text(&s.text, i);
    match f.tokens[i].kind {
        Tk::Number => !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()),
        Tk::Str => {
            (text.starts_with('"') && text.ends_with('"')
                || text.starts_with('\'') && text.ends_with('\''))
                && text.len() >= 2
        }
        Tk::Ident => matches!(text, "true" | "false" | "null"),
        _ => false,
    }
}

fn csharp_literal_group(s: &Source, mut start: usize, mut end: usize) -> bool {
    let f = &s.file;
    while start + 1 < end
        && f.text(&s.text, start) == "("
        && f.text(&s.text, end - 1) == ")"
        && f.mate[start] as usize == end - 1
        && f.mate[end - 1] as usize == start
    {
        start += 1;
        end -= 1;
    }
    start + 1 == end && csharp_literal(s, start)
}
