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
    "animation-play-state",
    "animation-range",
    "animation-timeline",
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
    "background-origin",
    "background-attachment",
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
    "border-block",
    "border-inline",
    "border-block-start",
    "border-block-end",
    "border-inline-start",
    "border-inline-end",
    "border-start-start-radius",
    "border-start-end-radius",
    "border-end-start-radius",
    "border-end-end-radius",
    "bottom",
    "box-shadow",
    "box-sizing",
    "clip-path",
    "color",
    "color-scheme",
    "column-gap",
    "container",
    "container-type",
    "container-name",
    "contain",
    "content-visibility",
    "contain-intrinsic-size",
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
    "grid-auto-columns",
    "grid-auto-rows",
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
    "inset-block",
    "inset-inline",
    "inset-block-start",
    "inset-block-end",
    "inset-inline-start",
    "inset-inline-end",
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
    "margin-block-start",
    "margin-block-end",
    "margin-inline-start",
    "margin-inline-end",
    "margin-left",
    "margin-right",
    "margin-top",
    "max-height",
    "max-width",
    "max-block-size",
    "max-inline-size",
    "min-height",
    "min-width",
    "min-block-size",
    "min-inline-size",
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
    "padding-block-start",
    "padding-block-end",
    "padding-inline-start",
    "padding-inline-end",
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
    "scroll-snap-align",
    "scroll-snap-stop",
    "scroll-margin",
    "scroll-padding",
    "overscroll-behavior",
    "stroke",
    "stroke-width",
    "table-layout",
    "text-align",
    "text-decoration",
    "text-decoration-color",
    "text-decoration-line",
    "text-decoration-style",
    "text-decoration-thickness",
    "text-underline-offset",
    "text-overflow",
    "text-shadow",
    "text-transform",
    "text-wrap",
    "top",
    "transform",
    "transform-origin",
    "transition",
    "transition-property",
    "transition-delay",
    "transition-duration",
    "transition-timing-function",
    "transition-behavior",
    "translate",
    "user-select",
    "vertical-align",
    "visibility",
    "white-space",
    "width",
    "will-change",
    "word-break",
    "writing-mode",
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

/// Practical, non-exhaustive single-keyword CSS values. Do not infer the
/// type of a variable, a custom property, a computed value or a function.
fn property_values(name: &str) -> Option<&'static [&'static str]> {
    Some(match name {
        "display" => &[
            "none",
            "contents",
            "block",
            "inline",
            "inline-block",
            "flex",
            "inline-flex",
            "grid",
            "inline-grid",
            "flow-root",
            "list-item",
            "table",
            "inline-table",
            "table-row",
            "table-cell",
            "table-row-group",
            "table-header-group",
            "table-footer-group",
            "table-column",
            "table-column-group",
            "table-caption",
            "ruby",
            "ruby-base",
            "ruby-text",
        ],
        "position" => &["static", "relative", "absolute", "fixed", "sticky"],
        "text-align" => &[
            "start",
            "end",
            "left",
            "right",
            "center",
            "justify",
            "match-parent",
        ],
        "visibility" => &["visible", "hidden", "collapse"],
        "overflow" | "overflow-x" | "overflow-y" => {
            &["visible", "hidden", "clip", "scroll", "auto"]
        }
        "box-sizing" => &["content-box", "border-box"],
        "white-space" => &[
            "normal",
            "nowrap",
            "pre",
            "pre-wrap",
            "pre-line",
            "break-spaces",
        ],
        // CSS Text Level 3 and CSS UI Level 3 single-keyword values.
        "overflow-wrap" | "word-wrap" => &["normal", "break-word", "anywhere"],
        "word-break" => &["normal", "break-all", "keep-all"],
        "line-break" => &["auto", "loose", "normal", "strict", "anywhere"],
        "hyphens" => &["none", "manual", "auto"],
        "text-overflow" => &["clip", "ellipsis"],
        "text-align-last" => &["auto", "start", "end", "left", "right", "center", "justify"],
        "flex-direction" => &["row", "row-reverse", "column", "column-reverse"],
        "flex-wrap" => &["nowrap", "wrap", "wrap-reverse"],
        "object-fit" => &["fill", "contain", "cover", "none", "scale-down"],
        "text-transform" => &[
            "none",
            "capitalize",
            "uppercase",
            "lowercase",
            "full-width",
            "full-size-kana",
        ],
        "font-style" => &["normal", "italic", "oblique"],
        "resize" => &["none", "both", "horizontal", "vertical", "block", "inline"],
        "pointer-events" => &["auto", "none"],
        "align-items" => &[
            "normal",
            "stretch",
            "center",
            "start",
            "end",
            "self-start",
            "self-end",
            "flex-start",
            "flex-end",
            "baseline",
        ],
        "justify-content" => &[
            "normal",
            "stretch",
            "center",
            "start",
            "end",
            "left",
            "right",
            "flex-start",
            "flex-end",
            "space-between",
            "space-around",
            "space-evenly",
        ],
        _ => return None,
    })
}

/// Only ordinary ASCII CSS identifiers, not escapes, interpolation,
/// variables, or custom property names. Group support is deliberately
/// narrower than the existing flat-rule completion.
fn group_word(s: &str) -> bool {
    !s.starts_with("--")
        && s.as_bytes()
            .first()
            .is_some_and(|&b| b.is_ascii_alphabetic() || matches!(b, b'_' | b'-'))
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        && s != "-"
}

/// A bounded plain positive CSS number with an optional alphabetic unit.
/// Exponential notation and more complex measurements are left unsupported.
fn group_number(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut i = 0;
    while bytes.get(i).is_some_and(u8::is_ascii_digit) {
        i += 1;
    }
    if i == 0 {
        return false;
    }
    if bytes.get(i) == Some(&b'.') {
        i += 1;
        let decimal = i;
        while bytes.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        if i == decimal {
            return false;
        }
    }
    bytes[i..].iter().all(u8::is_ascii_alphabetic)
}

/// Proven literal conditional group headers. No selector(), function
/// conditions, escaped words, templates, or unknown at-rules are inferred.
/// The condition need not be evaluated: only the rule-list context matters.
fn literal_group(file: &File, src: &str, start: usize, end: usize) -> bool {
    if end <= start + 1 || end - start > 64 {
        return false;
    }
    let t = |i| file.text(src, i);
    let is = |i, word: &str| i < end && t(i).eq_ignore_ascii_case(word);
    let media = is(start, "@media");
    if !media && !is(start, "@supports") {
        return false;
    }
    let Some(raw) = src.get(file.tokens[start].start as usize..file.tokens[end].start as usize)
    else {
        return false;
    };
    if !raw.bytes().all(|b| {
        b.is_ascii_alphanumeric()
            || b.is_ascii_whitespace()
            || matches!(b, b'@' | b'(' | b')' | b':' | b'-' | b'_' | b'.')
    }) {
        return false;
    }
    let condition = |i: usize| -> Option<usize> {
        if i + 2 >= end || t(i) != "(" {
            return None;
        }
        let close = file.mate[i] as usize;
        if close <= i || close >= end || t(close) != ")" || file.mate[close] as usize != i {
            return None;
        }
        if file.tokens[i + 1].kind != Tk::Ident || !group_word(t(i + 1)) {
            return None;
        }
        if media && close == i + 2 {
            return Some(close + 1);
        }
        if close != i + 4 || t(i + 2) != ":" {
            return None;
        }
        let value = t(i + 3);
        let literal = file.tokens[i + 3].kind == Tk::Ident && group_word(value)
            || file.tokens[i + 3].kind == Tk::Number && group_number(value);
        literal.then_some(close + 1)
    };
    let mut i = start + 1;
    let negated = is(i, "not");
    let only = media && is(i, "only");
    if negated || only {
        i += 1;
    }
    let media_type = media && ["all", "screen", "print"].iter().any(|w| is(i, w));
    if media_type {
        i += 1;
        if i == end {
            return true;
        }
        if !is(i, "and") {
            return false;
        }
        i += 1;
    } else if only {
        return false;
    }
    let Some(next) = condition(i) else {
        return false;
    };
    i = next;
    // A lone `not (feature)` is supported, not a mixed logical expression.
    if i == end {
        return true;
    }
    if negated && !media_type {
        return false;
    }
    let and = is(i, "and");
    if !and && (media_type || !is(i, "or")) {
        return false;
    }
    while i < end {
        if !is(i, if and { "and" } else { "or" }) {
            return false;
        }
        let Some(next) = condition(i + 1) else {
            return false;
        };
        i = next;
    }
    true
}

/// Simple qualified selectors in a literal group. Pseudo-classes, attribute
/// selectors, escapes and nesting are intentionally not guessed here.
fn literal_group_selector(file: &File, src: &str, start: usize, end: usize) -> bool {
    if start >= end || end - start > 64 {
        return false;
    }
    let Some(raw) = src.get(file.tokens[start].start as usize..file.tokens[end].start as usize)
    else {
        return false;
    };
    if !raw.bytes().all(|b| {
        b.is_ascii_alphanumeric()
            || b.is_ascii_whitespace()
            || matches!(
                b,
                b'.' | b'#' | b'-' | b'_' | b'>' | b'+' | b'~' | b',' | b'*'
            )
    }) {
        return false;
    }
    let mut needs_name = true;
    for i in start..end {
        let word = file.text(src, i);
        let sigil = word.starts_with(['.', '#']);
        if file.tokens[i].kind == Tk::Ident
            && group_word(word.strip_prefix(['.', '#']).unwrap_or(word))
            || word == "*"
        {
            if !needs_name && !sigil && i > start && file.tokens[i - 1].end == file.tokens[i].start
            {
                // Two type selectors cannot form the same compound.
                return false;
            }
            needs_name = false;
        } else if !needs_name && matches!(word, ">" | "+" | "~" | ",") {
            needs_name = true;
        } else {
            return false;
        }
    }
    !needs_name
}

/// The active ancestry must be one or more literal conditional groups
/// followed by a single ordinary qualified rule. Skip only paired earlier
/// complete blocks. Do not enter a nested style/declaration/custom value.
fn grouped_declaration(
    file: &File,
    src: &str,
    lo: usize,
    hi: usize,
    boundary: usize,
    region: (u32, u32),
) -> bool {
    let text = |i| file.text(src, i);
    // CSS lexing accepts SCSS // comments for recovery. That is not proof
    // of an ordinary CSS grouped rule. Region bounds keep HTML/JS comments
    // outside an embedded stylesheet from vetoing the local group.
    if file.comments.iter().any(|&(a, b)| {
        region.0 <= a
            && b <= region.1
            && src
                .get(a as usize..b as usize)
                .is_some_and(|s| s.starts_with("//"))
    }) {
        return false;
    }
    // The lexer also tolerates SCSS. Do not extend grouped completion
    // to an explicitly non-CSS region, including skipped blocks or strings
    // containing interpolated expressions outside literal tokens.
    if (lo..hi).any(|i| {
        let t = file.tokens[i];
        let word = text(i);
        t.kind == Tk::Str && word.contains("#{")
            || t.kind != Tk::Str
                && (word.starts_with('$')
                    || word.contains('\\')
                    || matches!(
                        word,
                        "#{" | "@mixin"
                            | "@include"
                            | "@function"
                            | "@extend"
                            | "@return"
                            | "@each"
                            | "@for"
                            | "@while"
                            | "@if"
                            | "@else"
                            | "@use"
                            | "@forward"
                    ))
    }) {
        return false;
    }
    let mut i = lo;
    let mut head = lo;
    let mut groups = 0usize;
    let mut rule = false;
    while i <= boundary {
        let t = file.tokens[i];
        let word = text(i);
        if t.kind == Tk::Op {
            match word {
                "(" | "[" => {
                    let close = file.mate[i] as usize;
                    if close <= i || close >= boundary || file.mate[close] as usize != i {
                        return false;
                    }
                    i = close + 1;
                    continue;
                }
                "{" => {
                    if rule {
                        return false;
                    }
                    let close = file.mate[i];
                    if close != crate::code::model::NONE {
                        let close = close as usize;
                        if close <= i
                            || close >= hi
                            || text(close) != "}"
                            || file.mate[close] as usize != i
                        {
                            return false;
                        }
                        if close < boundary {
                            i = close + 1;
                            head = i;
                            continue;
                        }
                    }
                    if literal_group(file, src, head, i) {
                        groups += 1;
                        if groups > 16 {
                            return false;
                        }
                    } else if groups > 0 && literal_group_selector(file, src, head, i) {
                        rule = true;
                    } else {
                        return false;
                    }
                    head = i + 1;
                }
                ";" => {
                    if !rule && groups > 0 && i != head {
                        return false;
                    }
                    head = i + 1;
                }
                ")" | "]" | "}" | "#{" => return false,
                _ => {}
            }
        } else if rule && t.kind != Tk::Str && (word.starts_with(['$', '@']) || word.contains('\\'))
        {
            return false;
        }
        i += 1;
    }
    groups > 0 && rule
}

/// A local, bounded declaration context. None means normal CSS name
/// completion can continue. Some(empty) means a declaration value was
/// recognized but specific hints would be unsupported or ambiguous.
pub(super) fn value_completion(
    file: &File,
    src: &str,
    offset: u32,
) -> Option<super::ContextCompletion<'static>> {
    let region = if file.lang == Lang::Css {
        (0, src.len() as u32)
    } else {
        file.regions
            .iter()
            .find(|(span, lang)| *lang == Lang::Css && span.0 <= offset && offset <= span.1)?
            .0
    };
    if !src.is_char_boundary(offset as usize) {
        return None;
    }
    let lo = file.tokens.partition_point(|t| t.start < region.0);
    let hi = file.tokens.partition_point(|t| t.start < region.1);
    let n = file.tokens.partition_point(|t| t.start < offset);
    let text = |i| file.text(src, i);
    let boundary = (lo.max(n.saturating_sub(256))..n)
        .rev()
        .find(|&i| file.tokens[i].kind == Tk::Op && matches!(text(i), "{" | ";" | "}"))?;
    if text(boundary) == "}" {
        return None;
    }
    let property = boundary + 1;
    let colon = property + 1;
    let value = colon + 1;
    if colon >= hi
        || file.tokens[property].kind != Tk::Ident
        || text(colon) != ":"
        || file.tokens[colon].end > offset
    {
        return None;
    }
    let empty = || super::ContextCompletion {
        start: offset,
        end: offset,
        candidates: Vec::new(),
        kind: 12,
        detail: Some("CSS property value candidate"),
    };
    // Preserve the existing lexical/resolver completion for an explicit
    // custom-property name (notably var(--prefix)). Its sigil filter is
    // independent of this static enum catalog, and it may resolve a real
    // declared symbol. Unknown properties likewise keep existing name
    // completion, but never produce a new property-specific enum hint.
    if n.checked_sub(1)
        .and_then(|i| file.tokens.get(i))
        .is_some_and(|t| {
            t.kind == Tk::Ident
                && t.start < offset
                && offset <= t.end
                && src
                    .get(t.start as usize..offset as usize)
                    .is_some_and(|name| name.starts_with("--"))
        })
    {
        return None;
    }
    let values = property_values(&text(property).to_ascii_lowercase())?;
    if region.1 - region.0 > 256 * 1024
        || hi.saturating_sub(lo) > 32_768
        || file
            .comments
            .iter()
            .any(|&(a, b)| a <= offset && b >= file.tokens[property].start)
    {
        return Some(empty());
    }

    // Only a flat qualified-rule declaration block (not an at-rule,
    // SCSS interpolation, nested rule or a custom-property brace value).
    // Prior complete blocks may be skipped only when their pairing is exact.
    let mut i = lo;
    let mut selector = false;
    let mut at_rule = false;
    let mut flat = false;
    let mut depth = 0u32;
    while i <= boundary {
        let s = text(i);
        if file.tokens[i].kind == Tk::Op {
            match s {
                "(" | "[" => {
                    let mate = file.mate[i];
                    if mate == crate::code::model::NONE
                        || mate as usize <= i
                        || mate as usize >= boundary
                    {
                        return Some(empty());
                    }
                    i = mate as usize + 1;
                    continue;
                }
                ")" | "]" | "#{" => return Some(empty()),
                "{" if depth == 0 => {
                    flat = selector && !at_rule;
                    depth = 1;
                }
                "{" => depth += 1,
                "}" if depth > 0 => {
                    depth -= 1;
                    if depth == 0 {
                        selector = false;
                        at_rule = false;
                        flat = false;
                    }
                }
                "}" => return Some(empty()),
                ";" if depth == 0 => {
                    selector = false;
                    at_rule = false;
                }
                _ if depth == 0 => selector = true,
                _ => {}
            }
        } else if depth == 0 {
            if s.starts_with('@') || s.starts_with('$') || s.contains('\\') {
                at_rule = true;
            }
            selector = true;
        }
        i += 1;
    }
    if (depth != 1 || !flat) && !grouped_declaration(file, src, lo, hi, boundary, region) {
        return Some(empty());
    }

    let (start, end, next) =
        if let Some(tok) = file.tokens.get(value).filter(|t| t.start < region.1) {
            if tok.start <= offset
                && offset <= tok.end
                && tok.kind == Tk::Ident
                && text(value)
                    .bytes()
                    .all(|b| b.is_ascii_alphabetic() || b == b'-')
            {
                (tok.start, tok.end, value + 1)
            } else if offset <= tok.start && matches!(text(value), ";" | "}") {
                (offset, offset, value)
            } else {
                return Some(empty());
            }
        } else {
            (offset, offset, value)
        };
    if next < hi && !matches!(text(next), ";" | "}") {
        return Some(empty());
    }
    let prefix = src.get(start as usize..offset as usize)?;
    let candidates = values
        .iter()
        .chain(["initial", "inherit", "unset", "revert", "revert-layer"].iter())
        .copied()
        .filter(|s| {
            s.get(..prefix.len())
                .is_some_and(|p| p.eq_ignore_ascii_case(prefix))
        })
        .collect();
    Some(super::ContextCompletion {
        start,
        end,
        candidates,
        kind: 12,
        detail: Some("CSS property value candidate"),
    })
}
