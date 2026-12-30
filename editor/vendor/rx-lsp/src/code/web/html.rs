//! HTML: elements with ids, and the scripts and style sheets inside.
use super::{
    css,
    js::Js,
    jslex::{lex, Lexed},
    minified,
};
use crate::code::{
    index::decode,
    model::{File, HtmlFragment, Kind, Role, Span, Tk, Token},
};
use crate::scan::Lang;
use std::collections::{HashMap, HashSet};

const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

struct Element {
    name: String,
    start: usize,
    /// Index into `ids`.
    id: Option<usize>,
}

enum Part {
    Script(Span),
    Style(Span),
    Handler(Span),
}

struct Html<'a> {
    src: &'a str,
    pos: usize,
    out: Lexed,
    parts: Vec<Part>,
    /// Where an id stands, and its element: the start tag and the end.
    ids: Vec<(Span, Span, u32)>,
    open: Vec<Element>,
    /// Open-stack positions for each name; closing an element/popping its
    /// children never searches the historical ID list.
    positions: HashMap<String, Vec<usize>>,
    /// Positions of currently open template elements, whose contents are inert.
    templates: Vec<usize>,
    folds: Vec<Span>,
    links: Vec<(Span, String)>,
    fragments: Vec<HtmlFragment>,
    has_base_href: bool,
    html_anchor_incomplete: bool,
    globs: Vec<String>,
}

struct Attribute {
    name: String,
    value: Span,
}

pub fn parse(src: &str) -> File {
    let mut h = Html {
        src,
        pos: 0,
        out: Lexed::default(),
        parts: Vec::new(),
        ids: Vec::new(),
        open: Vec::new(),
        positions: HashMap::new(),
        templates: Vec::new(),
        folds: Vec::new(),
        links: Vec::new(),
        fragments: Vec::new(),
        has_base_href: false,
        html_anchor_incomplete: has_template_markup(src),
        globs: Vec::new(),
    };
    while h.pos < src.len() {
        h.next();
    }
    h.close_down_to(0, src.len(), None);
    let Html {
        out,
        parts,
        ids,
        folds,
        links,
        fragments,
        has_base_href,
        html_anchor_incomplete,
        globs,
        ..
    } = h;
    let mut js = Js::new(src, Lang::Html, out);
    let home = js.b.type_scope("", (0, 0), 0);
    for (at, full, head) in ids {
        let id = js.b.declare_span(home, Kind::Key, at);
        let s = js.b.sym(id);
        s.full = full;
        s.head = (full.0, head);
    }
    // Template languages put anything into scripts.
    let plain = |s: Span| {
        let text = &src[s.0 as usize..s.1 as usize];
        !has_template_markup(text)
    };
    let mut sound = Vec::new();
    for part in parts {
        let (span, lang) = match part {
            Part::Script(s) | Part::Handler(s) => (s, Lang::JS),
            Part::Style(s) => (s, Lang::Css),
        };
        if !plain(span) {
            continue;
        }
        let lo = js.b.toks.partition_point(|t| t.start < span.0);
        let hi = js.b.toks.partition_point(|t| t.start < span.1);
        match part {
            Part::Script(_) if minified(&src[span.0 as usize..span.1 as usize]) => {}
            Part::Script(_) => js.program(lo, hi),
            Part::Handler(_) => js.handler(lo, hi, span),
            Part::Style(_) => css::embedded(&mut js.b, lo, hi, span),
        }
        js.b.file.regions.push((span, lang));
        if plain(span) {
            sound.push(span);
        }
    }
    js.settle();
    let f = &mut js.b.file;
    f.errors
        .retain(|(e, _)| sound.iter().any(|s| s.0 <= e.0 && e.1 <= s.1));
    f.folds = folds;
    // The browser base URL may differ from the local document directory.
    // Until it can be proven, neither fragment nor path fallback is safe.
    f.html_anchor_incomplete = html_anchor_incomplete;
    if !has_base_href && !has_template_markup(src) {
        f.html_links = links.into_iter().map(|(s, m)| (s, m.into())).collect();
        f.html_fragments = fragments;
        f.globs = globs.into_iter().map(Into::into).collect();
    }
    js.b.finish()
}

fn has_template_markup(s: &str) -> bool {
    ["{{", "{%", "<%", "<?"].iter().any(|m| s.contains(m))
}

fn classic_script_type(kind: &str) -> bool {
    // Only statically known classic scripts share the document global scope.
    // Modules and non-JS data blocks cannot contribute classic JS bindings.
    matches!(
        kind,
        "" | "text/javascript"
            | "application/javascript"
            | "application/ecmascript"
            | "text/ecmascript"
            | "text/jscript"
            | "application/x-javascript"
            | "text/x-javascript"
            | "application/x-ecmascript"
            | "text/x-ecmascript"
            | "text/javascript1.0"
            | "text/javascript1.1"
            | "text/javascript1.2"
            | "text/javascript1.3"
            | "text/javascript1.4"
            | "text/javascript1.5"
            | "text/livescript"
    )
}

fn html_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c')
}

fn trim_url(s: &str) -> &str {
    s.trim_matches(|c: char| c <= '\x20')
}

/// Only exact, statically spelled local relative URLs. Decode each component
/// independently so percent-encoded path separators cannot be reinterpreted.
fn local_path(raw: &str) -> Option<String> {
    if raw.starts_with('/')
        || raw.contains([':', '{', '<', '*', '\\', '&'])
        || raw.chars().any(char::is_control)
    {
        return None;
    }
    if raw.is_empty() {
        return Some(String::new());
    }
    let mut parts = Vec::new();
    for part in raw.split('/') {
        let decoded = decode(part)?;
        if decoded.contains(['/', '\\', ':', '{', '<', '*', '&'])
            || decoded.chars().any(char::is_control)
        {
            return None;
        }
        parts.push(decoded);
    }
    Some(parts.join("/"))
}

impl Html<'_> {
    fn rest(&self) -> &str {
        &self.src[self.pos..]
    }
    fn push(&mut self, kind: Tk, start: usize, end: usize) {
        if start < end {
            self.out.tokens.push(Token {
                kind,
                start: start as u32,
                end: end as u32,
            });
        }
    }
    fn ignored(&mut self, start: usize, end: usize) {
        self.push(Tk::Ident, start, end);
        self.out.roles.push((start as u32, Role::Ignore));
    }
    /// Step to just behind `end`, or to the end of the file.
    fn skip_to(&mut self, end: &str) {
        let n = self.rest().find(end).map(|n| n + end.len());
        self.pos += n.unwrap_or(self.rest().len());
    }

    fn next(&mut self) {
        let start = self.pos;
        let rest = self.rest();
        if !rest.starts_with('<') {
            let len = rest.find('<').unwrap_or(rest.len());
            let text = rest[..len].trim_end();
            let skip = text.len() - text.trim_start().len();
            let end = start + text.len();
            self.pos += len;
            return self.push(Tk::Str, start + skip, end);
        }
        if rest.starts_with("<!--") {
            self.skip_to("-->");
            return self.push(Tk::Comment, start, self.pos);
        }
        for (open, close) in [("<?", "?>"), ("<%", "%>"), ("<![CDATA[", "]]>")] {
            if rest.starts_with(open) {
                self.skip_to(close);
                return self.push(Tk::Str, start, self.pos);
            }
        }
        if rest.starts_with("<!") {
            self.skip_to(">");
            return self.push(Tk::Str, start, self.pos);
        }
        let closing = rest.starts_with("</");
        let name = start + if closing { 2 } else { 1 };
        let tail = &self.src[name..];
        if !tail.starts_with(|c: char| c.is_ascii_alphabetic()) {
            self.pos = name;
            return self.push(Tk::Op, start, name);
        }
        let len = tail
            .find(|c: char| html_space(c) || matches!(c, '>' | '/' | '<'))
            .unwrap_or(tail.len());
        let lower = tail[..len].to_ascii_lowercase();
        self.push(Tk::Op, start, name);
        self.ignored(name, name + len);
        self.pos = name + len;
        if closing {
            // Even invalid end-tag attributes are tokenized by HTML. A '>'
            // inside a quoted value cannot start new document markup.
            let mut quote = None;
            let n = self
                .rest()
                .char_indices()
                .find_map(|(i, c)| {
                    if let Some(q) = quote {
                        if c == q {
                            quote = None;
                        }
                    } else if matches!(c, '"' | '\'') {
                        quote = Some(c);
                    } else if c == '>' {
                        return Some(i);
                    }
                    None
                })
                .unwrap_or(self.rest().len());
            self.pos += n;
            if self.rest().starts_with('>') {
                self.pos += 1;
                self.push(Tk::Op, self.pos - 1, self.pos);
            }
            if let Some(n) = self.positions.get(&lower).and_then(|v| v.last()).copied() {
                // An end tag inside an inert template cannot close an element
                // belonging to the outside document.
                if self.templates.last().is_none_or(|&t| n >= t) {
                    self.close_down_to(n, start, Some(self.pos));
                }
            }
            return;
        }
        self.start_tag(start, lower);
    }

    /// End the elements from the stack index `n` on at the offset `end`.
    fn close_down_to(&mut self, n: usize, end: usize, exact_end: Option<usize>) {
        for (offset, e) in self.open.drain(n..).enumerate().rev() {
            self.positions.get_mut(&e.name).unwrap().pop();
            if e.name == "template" {
                self.templates.pop();
            }
            if let Some(id) = e.id {
                self.ids[id].1 .1 = if offset == 0 {
                    exact_end.unwrap_or(end)
                } else {
                    end
                } as u32;
            }
            if self.folds.len() < 20_000 {
                self.folds.push((e.start as u32, end as u32));
            }
        }
    }

    fn start_tag(&mut self, start: usize, name: String) {
        let mut attributes = Vec::new();
        let mut seen = HashSet::new();
        let inert = !self.templates.is_empty();
        let mut closed = false;
        let mut terminated = false;
        loop {
            let rest = self.rest();
            let blank = rest.len() - rest.trim_start_matches(html_space).len();
            self.pos += blank;
            let at = self.pos;
            let rest = self.rest();
            if rest.is_empty() {
                break;
            }
            if rest.starts_with('<') && !rest.starts_with("<%") {
                // A malformed embedded '<' in a tag is not the start of
                // a new independent element. Omit the incomplete tag.
                let from = self.pos;
                let mut quote = None;
                let len = rest
                    .char_indices()
                    .find_map(|(i, c)| {
                        if let Some(q) = quote {
                            if c == q {
                                quote = None;
                            }
                        } else if matches!(c, '"' | '\'') {
                            quote = Some(c);
                        } else if c == '>' {
                            return Some(i + 1);
                        }
                        None
                    })
                    .unwrap_or(rest.len());
                self.pos += len;
                self.push(Tk::Str, from, self.pos);
                return;
            }
            if rest.starts_with("/>") || rest.starts_with('>') {
                closed = rest.starts_with('/');
                terminated = true;
                self.pos += if closed { 2 } else { 1 };
                self.push(Tk::Op, at, self.pos);
                break;
            }
            if rest.starts_with("<%") {
                self.skip_to("%>");
                continue;
            }
            let len = rest
                .char_indices()
                .find(|&(i, c)| i > 0 && (html_space(c) || matches!(c, '=' | '>' | '/' | '"')))
                .map_or(rest.len(), |(i, _)| i);
            let attribute = rest[..len].to_ascii_lowercase();
            self.pos += len;
            if attribute
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_".contains(c))
            {
                self.ignored(at, at + len);
            } else {
                self.push(Tk::Str, at, at + len);
            }
            let first = seen.insert(attribute.clone());
            let rest = self.rest();
            let blank = rest.len() - rest.trim_start_matches(html_space).len();
            if rest[blank..].starts_with('=') {
                self.pos += blank + 1;
                self.push(Tk::Op, self.pos - 1, self.pos);
                let value = self.value(if first && !inert { &attribute } else { "" });
                if first {
                    attributes.push(Attribute {
                        name: attribute,
                        value,
                    });
                }
            } else if first {
                let empty = self.pos as u32;
                attributes.push(Attribute {
                    name: attribute,
                    value: (empty, empty),
                });
            }
        }
        if !terminated {
            return;
        }
        let tag_end = self.pos as u32;
        let get = |n: &str| {
            let a = attributes.iter().find(|a| a.name == n)?;
            Some(&self.src[a.value.0 as usize..a.value.1 as usize])
        };
        self.has_base_href |= !inert && name == "base" && get("href").is_some();
        let kind = get("type")
            .unwrap_or("")
            .trim_matches(html_space)
            .to_ascii_lowercase();
        let classic = if get("type").is_some() {
            classic_script_type(&kind)
        } else {
            get("language").is_none_or(|v| {
                let v = v.trim_matches(html_space).to_ascii_lowercase();
                v.is_empty() || classic_script_type(&format!("text/{v}"))
            })
        };
        let sheet = name == "link"
            && get("rel").is_some_and(|r| {
                r.split(html_space)
                    .any(|v| v.eq_ignore_ascii_case("stylesheet"))
            });
        if !inert {
            for a in &attributes {
                let value = &self.src[a.value.0 as usize..a.value.1 as usize];
                // Ordinary IDREF / IDREFS attributes name elements in this
                // same document, not URLs. Keep each whitespace-delimited
                // literal target's source span; entity-encoded or dynamic
                // values cannot be resolved safely by this lexical parser.
                let idrefs = match (name.as_str(), a.name.as_str()) {
                    ("label", "for")
                    | ("input", "list")
                    | (
                        "button" | "fieldset" | "input" | "object" | "output" | "select"
                        | "textarea",
                        "form",
                    )
                    | ("button", "popovertarget")
                    | (_, "aria-activedescendant" | "aria-errormessage" | "aria-details") => {
                        Some(false)
                    }
                    ("input", "popovertarget")
                        if get("type")
                            .is_some_and(|value| value.eq_ignore_ascii_case("button")) =>
                    {
                        Some(false)
                    }
                    ("output", "for")
                    | ("th" | "td", "headers")
                    | (
                        _,
                        "aria-labelledby" | "aria-describedby" | "aria-controls" | "aria-owns"
                        | "aria-flowto",
                    ) => Some(true),
                    _ => None,
                };
                if let Some(multiple) = idrefs {
                    if !value.contains(['&', '{', '<'])
                        && !value.chars().any(|c| c.is_control() && !html_space(c))
                    {
                        let pieces = value.split(html_space).filter(|p| !p.is_empty());
                        let mut offset = 0;
                        for piece in pieces.take(128) {
                            if self.fragments.len() >= 20_000 {
                                break;
                            }
                            if !multiple && value != piece {
                                break;
                            }
                            let Some(start) = value[offset..].find(piece) else {
                                break;
                            };
                            let start = offset + start;
                            offset = start + piece.len();
                            self.fragments.push(HtmlFragment {
                                at: (a.value.0 + start as u32, a.value.0 + offset as u32),
                                module: "".into(),
                                name: piece.into(),
                            });
                        }
                    }
                }
                if !matches!(&*a.name, "src" | "href") || name == "link" && !sheet {
                    continue;
                }
                let raw_path = trim_url(value).split(['?', '#']).next().unwrap_or("");
                let Some(module) = local_path(raw_path) else {
                    continue;
                };
                if a.name == "href" && matches!(&*name, "a" | "area") {
                    if let Some(hash) = value.find('#') {
                        let fragment =
                            decode(value[hash + 1..].trim_end_matches(|c: char| c <= '\x20'))
                                .filter(|id| {
                                    !id.contains(['&', '{', '<'])
                                        && !id.contains(":~:")
                                        && !id.chars().any(char::is_control)
                                })
                                .unwrap_or_default();
                        self.fragments.push(HtmlFragment {
                            at: (a.value.0 + hash as u32, a.value.1),
                            module: module.as_str().into(),
                            name: fragment.into(),
                        });
                    }
                }
                if module.is_empty() {
                    continue;
                }
                if name == "script" && a.name == "src" && classic {
                    self.globs.push(format!("./{module}"));
                }
                self.links.push((a.value, module));
            }
        }
        // Omitting an encoded ID alone would make a later literal duplicate
        // look unique. Withhold fragment resolution for this document.
        self.html_anchor_incomplete |= !inert
            && get("id")
                .is_some_and(|v| v.contains(['&', '<', '{']) || v.chars().any(char::is_control));
        let id = attributes
            .iter()
            .find(|a| !inert && a.name == "id" && a.value.0 < a.value.1)
            .filter(|a| {
                let v = &self.src[a.value.0 as usize..a.value.1 as usize];
                !v.contains(['{', '<', '&']) && !v.chars().any(char::is_control) && !v.is_empty()
            });
        let mut index = None;
        if let Some(a) = id {
            index = Some(self.ids.len());
            self.ids.push((a.value, (start as u32, tag_end), tag_end));
        }
        let raw = matches!(
            &*name,
            "script"
                | "style"
                | "textarea"
                | "title"
                | "xmp"
                | "iframe"
                | "noembed"
                | "noframes"
                | "noscript"
                | "plaintext"
        );
        // HTML does not honor self-closing slashes on raw-text/template tags.
        if VOID.contains(&&*name) || closed && !raw && name != "template" {
            return;
        }
        if raw {
            self.raw(
                &name,
                &kind,
                inert || name == "script" && (!classic || get("src").is_some()),
            );
        }
        let n = self.open.len();
        self.positions.entry(name.clone()).or_default().push(n);
        if name == "template" {
            self.templates.push(n);
        }
        self.open.push(Element {
            name,
            start,
            id: index,
        });
    }

    /// The value after `=`, without its quotes.
    fn value(&mut self, name: &str) -> Span {
        let rest = self.rest();
        self.pos += rest.len() - rest.trim_start_matches(html_space).len();
        let start = self.pos;
        let rest = self.rest();
        let (from, len, close) = match rest.chars().next() {
            Some(q @ ('"' | '\'')) => match rest[1..].find(q) {
                Some(n) => (start + 1, n, 1),
                // An unterminated quoted HTML attribute consumes the
                // remainder; do not infer IDs out of its literal text.
                None => (start + 1, rest.len() - 1, 0),
            },
            _ => {
                let end = |c: char| html_space(c) || c == '>';
                (start, rest.find(end).unwrap_or(rest.len()), 0)
            }
        };
        let end = from + len;
        let text = &self.src[from..end];
        self.pos = end + close;
        let span = (from as u32, end as u32);
        let code = name.len() > 3
            && name.starts_with("on")
            && name.bytes().all(|b| b.is_ascii_alphabetic())
            && !text.trim().is_empty()
            && !["&", "{{", "<%", "<?"].iter().any(|m| text.contains(m));
        if code {
            lex(&self.src[..end], from, false, &mut self.out);
            self.parts.push(Part::Handler(span));
        } else {
            self.push(Tk::Str, start, self.pos);
        }
        span
    }

    /// The contents of an element that holds no other elements.
    fn raw(&mut self, name: &str, kind: &str, inert: bool) {
        let start = self.pos;
        let mut end = self.src.len();
        let mut from = start;
        if name != "plaintext" {
            while let Some(n) = self.src[from..].find("</") {
                let at = from + n + 2;
                let tag = self.src.as_bytes().get(at..at + name.len());
                let boundary = self
                    .src
                    .as_bytes()
                    .get(at + name.len())
                    .is_some_and(|&b| b == b'>' || b == b'/' || html_space(b as char));
                if boundary && tag.is_some_and(|t| t.eq_ignore_ascii_case(name.as_bytes())) {
                    end = from + n;
                    break;
                }
                from = at;
            }
        }
        // The legacy HTML script-escaped/double-escaped states can make the
        // first apparent </script> literal. We don't model that legacy grammar:
        // if a nested opening script occurs after an HTML-comment opener,
        // withhold semantic analysis rather than misidentify document markup.
        if name == "script"
            && self.src[start..end].find("<!--").is_some_and(|n| {
                self.src[start + n..end].match_indices('<').any(|(at, _)| {
                    let tail = &self.src[start + n + at..end];
                    tail.get(..7)
                        .is_some_and(|v| v.eq_ignore_ascii_case("<script"))
                        && tail
                            .as_bytes()
                            .get(7)
                            .is_some_and(|&b| b == b'>' || b == b'/' || html_space(b as char))
                })
            })
        {
            self.pos = self.src.len();
            self.push(Tk::Str, start, self.pos);
            return;
        }
        self.pos = end;
        if self.src[start..end].trim().is_empty() {
            return;
        }
        let span = (start as u32, end as u32);
        let plain = !has_template_markup(&self.src[start..end]);
        match name {
            "script" if !inert && plain => {
                lex(&self.src[..end], start, false, &mut self.out);
                self.parts.push(Part::Script(span));
            }
            "style" if !inert && plain && matches!(kind, "" | "text/css") => {
                let tokens = css::tokens(&self.src[..end], start);
                self.out.tokens.extend(tokens);
                self.parts.push(Part::Style(span));
            }
            _ => self.push(Tk::Str, start, end),
        }
    }
}

/// Tags and attributes; within scripts, those of JavaScript apply.
pub const BUILTINS: &[&str] = &[
    "a",
    "article",
    "aside",
    "audio",
    "body",
    "br",
    "button",
    "canvas",
    "code",
    "details",
    "dialog",
    "div",
    "fieldset",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "head",
    "header",
    "hr",
    "html",
    "iframe",
    "img",
    "input",
    "label",
    "legend",
    "li",
    "link",
    "main",
    "meta",
    "nav",
    "ol",
    "option",
    "p",
    "picture",
    "pre",
    "script",
    "section",
    "select",
    "source",
    "span",
    "strong",
    "style",
    "summary",
    "svg",
    "table",
    "tbody",
    "td",
    "template",
    "textarea",
    "tfoot",
    "th",
    "thead",
    "title",
    "tr",
    "ul",
    "video",
    // Attributes
    "action",
    "alt",
    "aria-label",
    "async",
    "autocomplete",
    "autofocus",
    "charset",
    "checked",
    "class",
    "colspan",
    "content",
    "controls",
    "data-",
    "defer",
    "disabled",
    "download",
    "for",
    "height",
    "hidden",
    "href",
    "id",
    "lang",
    "loading",
    "max",
    "maxlength",
    "media",
    "method",
    "min",
    "multiple",
    "name",
    "novalidate",
    "onchange",
    "onclick",
    "oninput",
    "onsubmit",
    "pattern",
    "placeholder",
    "readonly",
    "rel",
    "required",
    "role",
    "rows",
    "rowspan",
    "selected",
    "sizes",
    "src",
    "srcset",
    "step",
    "tabindex",
    "target",
    "type",
    "value",
    "width",
];
