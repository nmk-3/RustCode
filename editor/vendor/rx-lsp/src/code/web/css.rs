//! CSS, tolerating the nesting, variables and mixins of SCSS.
//!
//! Classes and ids keep their `.` and `#` as part of the token and the name,
//! which tells `.main`, `#main` and `@keyframes main` apart.
use crate::code::{
    lex::Lexer,
    model::{Builder, File, Kind, Role, ScopeKind, Tk, Token},
};
use crate::scan::Lang;
use std::collections::HashSet;

const OPS: &[&str] = &[
    "~=", "|=", "^=", "$=", "*=", "==", "!=", "<=", ">=", "::", "&&", "||", "#{",
];
/// Words in `animation` that cannot name the keyframes.
const TIMING: &[&str] = &[
    "alternate",
    "alternate-reverse",
    "auto",
    "backwards",
    "both",
    "cubic-bezier",
    "ease",
    "ease-in",
    "ease-in-out",
    "ease-out",
    "forwards",
    "important",
    "infinite",
    "inherit",
    "initial",
    "linear",
    "none",
    "normal",
    "paused",
    "reverse",
    "revert",
    "running",
    "scroll",
    "step-end",
    "step-start",
    "steps",
    "unset",
    "view",
];

fn name_start(c: char) -> bool {
    c == '_' || c == '\\' || c.is_alphabetic() || !c.is_ascii()
}

/// Tokens of `src` from the offset `from` on.
pub fn tokens(src: &str, from: usize) -> Vec<Token> {
    let mut l = Lexer::new(src);
    l.pos = from;
    loop {
        l.space();
        let Some(c) = l.peek() else { break };
        let mut ahead = l.rest().chars().skip(1);
        let next = ahead.next().unwrap_or(' ');
        let named =
            |c: char, after: char| name_start(c) || c == '-' && (name_start(after) || after == '-');
        let after = ahead.next().unwrap_or(' ');
        match c {
            _ if l.at("/*") => l.block_comment("/*", "*/", false),
            _ if l.at("//") => l.line_comment(),
            '"' => l.quoted("\"", "\"", true, false),
            '\'' => l.quoted("'", "'", true, false),
            '0'..='9' => l.number(),
            '.' if next.is_ascii_digit() => l.number(),
            '#' if next == '{' => l.op(OPS),
            '.' | '@' | '$' | '%' if named(next, after) => name(&mut l),
            // Colors and ids look the same.
            '#' if named(next, after) || next.is_alphanumeric() || next == '-' => name(&mut l),
            _ if named(c, next) => {
                name(&mut l);
                if l.last().is_some_and(|(_, t)| t.eq_ignore_ascii_case("url")) && l.at("(") {
                    l.op(OPS);
                    l.space();
                    if !matches!(l.byte(0), b'"' | b'\'' | b'$' | b'#') {
                        let start = l.pos;
                        l.pos += l.rest().find([')', '\n']).unwrap_or(l.rest().len());
                        l.push(Tk::Str, start);
                    }
                }
            }
            _ => l.op(OPS),
        }
    }
    l.out
}
/// A name with its sigil; backslashes escape any character.
fn name(l: &mut Lexer) {
    let start = l.pos;
    let mut first = true;
    while let Some(c) = l.peek() {
        if c == '\\' && !l.rest()[1..].starts_with(['\n', '\r']) {
            l.pos += 1;
            l.bump();
        } else if first || c == '-' || c == '_' || c.is_alphanumeric() || !c.is_ascii() {
            l.bump();
        } else {
            break;
        }
        first = false;
    }
    l.push(Tk::Ident, start);
}

pub fn parse(src: &str) -> File {
    let mut b = Builder::new(src, Lang::Css, tokens(src, 0), &[]);
    let n = b.len();
    rules(&mut b, 0, n, 0);
    b.finish()
}

struct Css<'a, 'b> {
    b: &'b mut Builder<'a>,
    scope: u32,
    /// Holds the rules, which appear in the outline but name nothing.
    outline: u32,
    /// Whether a rule or variable with this name was declared.
    declared: HashSet<&'a str>,
    /// Where names occur that may lack a declaration.
    seen: Vec<usize>,
}

/// Read the style sheet in the tokens `lo..hi`, declaring into `scope`.
pub fn rules(b: &mut Builder, lo: usize, hi: usize, scope: u32) {
    let start = b.file.scopes[scope as usize].span.0;
    let outline = b.type_scope("rule", (start, start), scope);
    let mut css = Css {
        b,
        scope,
        outline,
        declared: HashSet::new(),
        seen: Vec::new(),
    };
    css.block(lo, hi);
    css.missing();
}

impl Css<'_, '_> {
    /// The statements in `lo..hi`. Each ends with `;`, or opens a block that
    /// is then read in place, so nesting needs no recursion.
    fn block(&mut self, lo: usize, hi: usize) {
        let mut ends: Vec<(usize, bool)> = Vec::new();
        let mut frames = false;
        let mut i = lo;
        while i < hi {
            while let Some(&(end, outer)) = ends.last().filter(|e| e.0 <= i) {
                ends.pop();
                frames = outer;
                i = i.max(end + 1);
            }
            if i >= hi {
                break;
            }
            let limit = ends.last().map_or(hi, |e| e.0);
            if self.b.any(i, &[";", "}", ")", "]"]) {
                i += 1;
                continue;
            }
            let mut k = i;
            // `--x: { … }` and `$map: ( … )` hold values.
            let variable = self.b.text(i).starts_with("--") && self.b.is(i + 1, ":");
            while k < limit && !self.b.any(k, &[";", "}"]) && (variable || !self.b.is(k, "{")) {
                k = if self.b.any(k, &["(", "[", "#{", "{"]) {
                    self.b.close(k).min(limit) + 1
                } else {
                    k + 1
                };
            }
            let k = k.min(limit);
            if k < limit && self.b.is(k, "{") {
                let end = self.b.close(k).min(limit);
                self.rule(i, k, end, frames);
                ends.push((end, frames));
                frames = self.b.text(i).ends_with("keyframes");
            } else {
                self.declaration(i, k);
            }
            i = k + 1;
        }
    }

    /// `selector { … }` or `@name … { … }` with the braces at `open`, `end`.
    fn rule(&mut self, i: usize, open: usize, end: usize, frames: bool) {
        let full = (self.b.start(i), self.b.end(end));
        let head = (full.0, self.b.end(open.max(1) - 1).max(full.0));
        let word = self.b.text(i);
        if open == i {
            return;
        }
        if word.ends_with("keyframes") && word.starts_with('@') {
            self.ignore(i, open);
            let name = i + 1;
            if name < open {
                self.b.file.roles.remove(&(name as u32));
                self.declare(name, full, head, Kind::Style);
            }
            return;
        }
        if frames {
            // `from`, `to` and `50%`
            self.ignore(i, open);
            return;
        }
        match word {
            "@property" if self.b.text(i + 1).starts_with("--") => {
                self.ignore(i, i + 1);
                self.declare(i + 1, full, head, Kind::Style);
                return;
            }
            "@mixin" | "@function" if self.b.kind(i + 1) == Some(Tk::Ident) => {
                self.ignore(i, i + 1);
                self.declare(i + 1, full, head, Kind::Function);
                self.variables(i + 2, open);
                return;
            }
            "@include" => {
                self.ignore(i, i + 1);
                self.values(i + 2, open);
                return;
            }
            _ => {}
        }
        if word.starts_with('@') && word != "@scope" {
            self.values(i, open);
        } else {
            self.names(i, open);
        }
        if open == i + 1 && self.b.text(i).starts_with(['.', '#']) {
            self.declare(i, full, head, Kind::Style);
            return;
        }
        // The outline entry reaches to the brace, so that it is not mistaken
        // for the declaration of a name.
        let at = (full.0, self.b.end(open));
        let id = self.b.declare_span(self.outline, Kind::Key, at);
        let text = &self.b.src[head.0 as usize..head.1 as usize];
        let mut name = String::new();
        for part in text.split_whitespace() {
            if name.len() > 120 {
                name.push('…');
                break;
            }
            if !name.is_empty() {
                name.push(' ');
            }
            name.push_str(part);
        }
        let s = self.b.sym(id);
        s.name = name.into();
        s.full = full;
        s.head = head;
    }

    fn declare(&mut self, i: usize, full: (u32, u32), head: (u32, u32), kind: Kind) {
        if self.b.kind(i) != Some(Tk::Ident) {
            return;
        }
        let id = self.b.declare(self.scope, kind, i);
        self.declared.insert(self.b.text(i));
        let s = self.b.sym(id);
        s.full = (full.0.min(s.at.0), full.1.max(s.at.1));
        s.head = (s.full.0, head.1.clamp(s.at.1, s.full.1));
    }

    /// Classes, ids and variables in `lo..hi` refer to something; other
    /// words, such as elements and keywords, do not.
    fn names(&mut self, lo: usize, hi: usize) {
        for i in lo..hi {
            if self.b.kind(i) != Some(Tk::Ident) {
                continue;
            }
            let t = self.b.text(i);
            if t.starts_with(['.', '#']) {
                self.seen.push(i);
            } else if !t.starts_with("--") && !t.starts_with('$') {
                self.b.mark(i, Role::Ignore);
            }
        }
    }
    fn ignore(&mut self, lo: usize, hi: usize) {
        for i in lo..hi {
            if self.b.kind(i) == Some(Tk::Ident) {
                self.b.mark(i, Role::Ignore);
            }
        }
    }
    /// Like `names`, for values, where `#fff` is a color.
    fn values(&mut self, lo: usize, hi: usize) {
        for i in lo..hi {
            let t = self.b.text(i);
            if self.b.kind(i) == Some(Tk::Ident) && !t.starts_with("--") && !t.starts_with('$') {
                self.b.mark(i, Role::Ignore);
            }
        }
    }
    /// Declare the parameters of a mixin like variables.
    fn variables(&mut self, lo: usize, hi: usize) {
        self.values(lo, hi);
        for i in lo..hi {
            if self.b.text(i).starts_with('$') && !self.declared.contains(self.b.text(i)) {
                let at = (self.b.start(i), self.b.end(i));
                self.declare(i, at, at, Kind::Variable);
            }
        }
    }

    /// `name: value`, `@import …` and the like in `i..end`.
    fn declaration(&mut self, i: usize, end: usize) {
        if i >= end {
            return;
        }
        let word = self.b.text(i);
        let full = (self.b.start(i), self.b.end(end - 1));
        if matches!(word, "@import" | "@use" | "@forward") {
            self.ignore(i, end);
            for k in i + 1..end {
                if self.b.kind(k) == Some(Tk::Str) {
                    self.link(k);
                    break;
                }
            }
            return;
        }
        if word == "@extend" {
            self.names(i, end);
            return;
        }
        if word == "@include" {
            self.ignore(i, i + 1);
            self.values(i + 2, end);
            return;
        }
        if word.starts_with('@') || !self.b.is(i + 1, ":") {
            self.values(i, end);
            return;
        }
        self.values(i + 2, end);
        // A terminated ordinary CSS property with no component value is
        // necessarily dropped by CSS parsing. Custom properties may legally
        // be empty; SCSS/interpolated properties and open-ended statements
        // are also excluded from this deliberately small proof.
        if end == i + 2
            && self.b.any(end, &[";", "}"])
            && self.b.kind(i) == Some(Tk::Ident)
            && [
                "color",
                "background",
                "background-color",
                "display",
                "width",
                "height",
                "margin",
                "padding",
                "opacity",
                "font-size",
                "border",
                "position",
            ]
            .iter()
            .any(|property| property.eq_ignore_ascii_case(word))
            && self.b.file.errors.len() < 20
        {
            self.b.file.errors.push((
                (self.b.start(i + 1), self.b.end(i + 1)),
                "Expected a CSS property value.".into(),
            ));
        }
        if word.starts_with("--") {
            self.declare(i, full, full, Kind::Style);
        } else if word.starts_with('$') {
            if !self.declared.contains(word) {
                self.declare(i, full, full, Kind::Variable);
            }
        } else {
            self.b.mark(i, Role::Ignore);
            if word.ends_with("animation") || word.ends_with("animation-name") {
                self.animation(i + 2, end);
            }
        }
    }
    fn animation(&mut self, lo: usize, hi: usize) {
        let mut i = lo;
        while i < hi {
            let t = self.b.text(i);
            if self.b.is(i, "(") {
                i = self.b.close(i);
            } else if self.b.kind(i) == Some(Tk::Ident)
                && !t.starts_with(['-', '$', '#', '.', '%'])
                && !TIMING.contains(&t)
                && !self.b.is(i + 1, "(")
            {
                self.b.file.roles.remove(&(i as u32));
            }
            i += 1;
        }
    }
    fn link(&mut self, i: usize) {
        let path = self.b.text(i).trim_matches(['"', '\'']).trim();
        if path.is_empty() || path.contains(':') || path.starts_with("//") {
            return;
        }
        let module = if path.starts_with(['.', '/']) {
            path.to_owned()
        } else {
            format!("./{path}")
        };
        let span = (self.b.start(i), self.b.end(i));
        self.b.file.links.push((span, module.into()));
    }

    /// Declare classes that never have a rule of their own where they first
    /// occur. Only a declaration with a body is listed in the outline.
    fn missing(&mut self) {
        for i in std::mem::take(&mut self.seen) {
            if !self.declared.contains(self.b.text(i)) {
                let at = (self.b.start(i), self.b.end(i));
                self.declare(i, at, at, Kind::Style);
            }
        }
        if self.scope == 0 {
            return;
        }
        // Within HTML, other names would be looked up among the scripts'.
        let span = self.b.file.scopes[self.scope as usize].span;
        let lo = self.b.toks.partition_point(|t| t.start < span.0);
        let hi = self.b.toks.partition_point(|t| t.start < span.1);
        for i in lo..hi {
            if self.b.kind(i) == Some(Tk::Ident) && !self.declared.contains(self.b.text(i)) {
                self.b.file.roles.entry(i as u32).or_insert(Role::Ignore);
            }
        }
    }
}

/// A style sheet inside a document, with names of its own.
pub fn embedded(b: &mut Builder, lo: usize, hi: usize, span: (u32, u32)) {
    let scope = b.scope(ScopeKind::Block, span, 0);
    rules(b, lo, hi, scope);
}

pub const BUILTINS: &[&str] = &[
    "align-content",
    "align-items",
    "align-self",
    "animation",
    "animation-delay",
    "animation-direction",
    "animation-duration",
    "animation-fill-mode",
    "animation-iteration-count",
    "animation-name",
    "animation-timing-function",
    "appearance",
    "aspect-ratio",
    "backdrop-filter",
    "background",
    "background-clip",
    "background-color",
    "background-image",
    "background-position",
    "background-repeat",
    "background-size",
    "block-size",
    "border",
    "border-bottom",
    "border-collapse",
    "border-color",
    "border-left",
    "border-radius",
    "border-right",
    "border-style",
    "border-top",
    "border-width",
    "bottom",
    "box-shadow",
    "box-sizing",
    "clip-path",
    "color",
    "color-scheme",
    "column-gap",
    "container",
    "container-type",
    "content",
    "cursor",
    "direction",
    "display",
    "fill",
    "filter",
    "flex",
    "flex-basis",
    "flex-direction",
    "flex-grow",
    "flex-shrink",
    "flex-wrap",
    "float",
    "font",
    "font-family",
    "font-size",
    "font-style",
    "font-variant",
    "font-weight",
    "gap",
    "grid",
    "grid-area",
    "grid-auto-flow",
    "grid-column",
    "grid-gap",
    "grid-row",
    "grid-template",
    "grid-template-areas",
    "grid-template-columns",
    "grid-template-rows",
    "height",
    "inline-size",
    "inset",
    "justify-content",
    "justify-items",
    "justify-self",
    "left",
    "letter-spacing",
    "line-height",
    "list-style",
    "margin",
    "margin-block",
    "margin-bottom",
    "margin-inline",
    "margin-left",
    "margin-right",
    "margin-top",
    "max-height",
    "max-width",
    "min-height",
    "min-width",
    "mix-blend-mode",
    "object-fit",
    "object-position",
    "opacity",
    "order",
    "outline",
    "outline-offset",
    "overflow",
    "overflow-wrap",
    "overflow-x",
    "overflow-y",
    "padding",
    "padding-block",
    "padding-bottom",
    "padding-inline",
    "padding-left",
    "padding-right",
    "padding-top",
    "place-items",
    "pointer-events",
    "position",
    "resize",
    "right",
    "rotate",
    "row-gap",
    "scale",
    "scroll-behavior",
    "scroll-snap-type",
    "stroke",
    "stroke-width",
    "table-layout",
    "text-align",
    "text-decoration",
    "text-overflow",
    "text-shadow",
    "text-transform",
    "text-wrap",
    "top",
    "transform",
    "transform-origin",
    "transition",
    "translate",
    "user-select",
    "vertical-align",
    "visibility",
    "white-space",
    "width",
    "will-change",
    "word-break",
    "z-index",
    "absolute",
    "auto",
    "block",
    "calc",
    "center",
    "clamp",
    "fixed",
    "flex-start",
    "flex-end",
    "hidden",
    "important",
    "inherit",
    "initial",
    "inline-block",
    "inline-flex",
    "linear-gradient",
    "none",
    "nowrap",
    "pointer",
    "relative",
    "repeat",
    "rgba",
    "solid",
    "space-between",
    "sticky",
    "transparent",
    "unset",
    "var",
];
