//! Attribute-only formatting for a deliberately narrow HTML subset.
//!
//! Text nodes (including preformatted text), quoted values, comments,
//! doctypes, closing tag bytes and closing-delimiter whitespace are opaque.
//! A small, explicitly balanced HTML grammar preserves bounded raw-text and
//! RCDATA islands without interpreting their embedded source, while refusing
//! foreign content, template parsing states, and ambiguous script tokenizer
//! states. This is not an HTML validator or pretty-printer.
use super::Options;
use std::collections::HashSet;

const MAX_BYTES: usize = 1024 * 1024;
const MAX_DEPTH: usize = 128;
const MAX_ATTRS: usize = 256;

pub(super) fn format_html(src: &str, eol: &str, options: &Options) -> Option<String> {
    format_selected(src, eol, options, None)
}

/// Return the whole-document proof only if the requested bytes match an
/// ordinary or void start tag, excluding opaque tokenizer-sensitive tags.
pub(super) fn format_html_range(
    src: &str,
    eol: &str,
    options: &Options,
    selection: std::ops::Range<usize>,
) -> Option<String> {
    format_selected(src, eol, options, Some(selection))
}

fn format_selected(
    src: &str,
    eol: &str,
    options: &Options,
    selection: Option<std::ops::Range<usize>>,
) -> Option<String> {
    if src.len() > MAX_BYTES
        || src.bytes().any(|b| b < 0x20 && !space(b) || b == 0x7f)
        || [
            "{{", "}}", "{%", "%}", "<%", "%>", "${", "<?", "?>", "<#", "</#", "<@", "</@", "#{",
            "@{", "[[", "]]",
        ]
        .iter()
        .any(|marker| src.contains(marker))
        || !matches!(eol, "\n" | "\r\n")
    {
        return None;
    }
    let mut p = Parser {
        src,
        pos: 0,
        out: String::with_capacity(src.len()),
        stack: Vec::new(),
        content_seen: false,
        doctype_seen: false,
        start_seen: false,
        selection,
        matched: false,
    };
    while p.pos < src.len() {
        let tail = p.tail();
        if tail.starts_with("<!--") {
            p.comment()?;
        } else if tail
            .get(..9)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("<!doctype"))
        {
            p.doctype()?;
        } else if tail.starts_with("</") {
            p.end_tag()?;
        } else if tail.starts_with('<') {
            p.start_tag()?;
        } else {
            p.text()?;
        }
    }
    if !p.stack.is_empty() || !p.start_seen || p.selection.is_some() && !p.matched {
        return None;
    }

    // The common formatter applies these options to every output line. For
    // HTML, only return output if that postprocessing would be a no-op, not
    // an edit to literal text or a multiline attribute value.
    let text = p.out;
    if options.trim_trailing_whitespace && text.split(eol).any(|line| line.ends_with([' ', '\t']))
        || options.insert_final_newline && !text.ends_with(eol)
        || options.trim_final_newlines
            && text.ends_with(eol)
            && text[..text.len() - eol.len()].ends_with(eol)
    {
        return None;
    }
    Some(text)
}

fn space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n' | 0x0c)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TagKind {
    Void,
    Ordinary,
    Opaque,
}

/// Narrow ordinary custom-element names. HTML gives these names normal
/// data tokenization, unlike the explicitly reserved SVG/MathML names.
/// Only lowercase ASCII names with an internal hyphen are admitted here.
fn custom_element(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes.first().is_some_and(u8::is_ascii_lowercase)
        && bytes.last().is_some_and(u8::is_ascii_alphanumeric)
        && name.contains('-')
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
        && !matches!(
            name,
            "annotation-xml"
                | "color-profile"
                | "font-face"
                | "font-face-src"
                | "font-face-uri"
                | "font-face-format"
                | "font-face-name"
                | "missing-glyph"
        )
}

fn tag_kind(name: &str) -> Option<TagKind> {
    // Ordinary HTML, plus four explicitly handled opaque islands. Exclude
    // all other tokenizer-sensitive elements (notably noscript, xmp, iframe,
    // plaintext), template, foreign SVG/MathML and unknown elements.
    let lower = name.to_ascii_lowercase();
    Some(match lower.as_str() {
        "script" | "style" | "title" | "textarea" => TagKind::Opaque,
        "area" | "base" | "br" | "col" | "embed" | "hr" | "img" | "input" | "link" | "meta"
        | "source" | "track" | "wbr" => TagKind::Void,
        "html" | "head" | "body" | "main" | "header" | "footer" | "section" | "article"
        | "aside" | "nav" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "hgroup" | "address"
        | "div" | "p" | "span" | "a" | "abbr" | "b" | "bdi" | "bdo" | "cite" | "code" | "data"
        | "dfn" | "em" | "i" | "kbd" | "mark" | "q" | "rp" | "rt" | "ruby" | "s" | "samp"
        | "small" | "strong" | "sub" | "sup" | "time" | "u" | "var" | "blockquote" | "ol"
        | "ul" | "li" | "dl" | "dt" | "dd" | "figure" | "figcaption" | "menu" | "pre"
        | "button" | "label" | "fieldset" | "legend" | "form" | "datalist" | "output"
        | "progress" | "meter" | "select" | "optgroup" | "option" | "table" | "caption"
        | "colgroup" | "thead" | "tbody" | "tfoot" | "tr" | "th" | "td" | "details" | "summary"
        | "dialog" | "picture" | "audio" | "video" | "map" | "canvas" | "object" | "del"
        | "ins" => TagKind::Ordinary,
        _ if custom_element(name) => TagKind::Ordinary,
        _ => return None,
    })
}

fn boolean(name: &str) -> bool {
    matches!(
        name,
        "allowfullscreen"
            | "async"
            | "autofocus"
            | "autoplay"
            | "checked"
            | "controls"
            | "default"
            | "defer"
            | "disabled"
            | "formnovalidate"
            | "hidden"
            | "inert"
            | "ismap"
            | "itemscope"
            | "loop"
            | "multiple"
            | "muted"
            | "nomodule"
            | "novalidate"
            | "open"
            | "playsinline"
            | "readonly"
            | "required"
            | "reversed"
            | "selected"
    )
}

struct Parser<'a> {
    src: &'a str,
    pos: usize,
    out: String,
    stack: Vec<&'a str>,
    content_seen: bool,
    doctype_seen: bool,
    start_seen: bool,
    selection: Option<std::ops::Range<usize>>,
    matched: bool,
}

impl<'a> Parser<'a> {
    fn tail(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn peek(&self) -> Option<u8> {
        self.src.as_bytes().get(self.pos).copied()
    }

    fn take(&mut self, b: u8) -> bool {
        if self.peek() == Some(b) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn skip_space(&mut self) -> bool {
        let start = self.pos;
        while self.peek().is_some_and(space) {
            self.pos += 1;
        }
        self.pos != start
    }

    fn push(&mut self, text: &str) -> Option<()> {
        if text.len() > MAX_BYTES.saturating_sub(self.out.len()) {
            return None;
        }
        self.out.push_str(text);
        Some(())
    }

    fn tag_name(&mut self) -> Option<&'a str> {
        let start = self.pos;
        if !self.peek()?.is_ascii_alphabetic() {
            return None;
        }
        self.pos += 1;
        while self
            .peek()
            .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            self.pos += 1;
        }
        // Bound name normalization and the cost of the tag whitelist.
        if self.pos - start > 16 {
            return None;
        }
        Some(&self.src[start..self.pos])
    }

    fn attr_name(&mut self) -> Option<&'a str> {
        let start = self.pos;
        let first = self.peek()?;
        if !(first.is_ascii_alphabetic() || first == b'_') {
            return None;
        }
        self.pos += 1;
        while self
            .peek()
            .is_some_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            self.pos += 1;
        }
        Some(&self.src[start..self.pos])
    }

    fn text(&mut self) -> Option<()> {
        let start = self.pos;
        self.pos += self.tail().find('<').unwrap_or(self.tail().len());
        let text = &self.src[start..self.pos];
        if text.bytes().any(|b| !space(b)) {
            self.content_seen = true;
        }
        self.push(text)
    }

    fn comment(&mut self) -> Option<()> {
        let start = self.pos;
        self.pos += 4;
        let n = self.tail().find("-->")?;
        let body = &self.tail()[..n];
        // Reject ambiguous/malformed comment syntax and recognizable
        // comment-based template directives. Ordinary comments stay exact.
        let directive = body.trim_start();
        if body.contains("--")
            || body.starts_with('>')
            || body.starts_with("->")
            || directive.starts_with('#')
            || directive.starts_with("ko ")
            || directive.starts_with("/ko")
        {
            return None;
        }
        self.pos += n + 3;
        self.push(&self.src[start..self.pos])
    }

    fn doctype(&mut self) -> Option<()> {
        if self.doctype_seen || self.content_seen {
            return None;
        }
        let start = self.pos;
        self.pos += 9;
        if !self.skip_space() || !self.tag_name()?.eq_ignore_ascii_case("html") {
            return None;
        }
        self.skip_space();
        if !self.take(b'>') {
            return None;
        }
        self.doctype_seen = true;
        self.push(&self.src[start..self.pos])
    }

    fn start_tag(&mut self) -> Option<()> {
        let start = self.pos;
        if !self.take(b'<') {
            return None;
        }
        let name = self.tag_name()?;
        let kind = tag_kind(name)?;
        // Do not interpret newly admitted custom tags in special tree
        // builder insertion modes. No foreign or template context is admitted.
        if custom_element(name) && !self.custom_context() {
            return None;
        }
        self.push(&self.src[start..self.pos])?;
        let mut attrs = HashSet::new();
        loop {
            let delimiter_start = self.pos;
            let separated = self.skip_space();
            if self.take(b'>') {
                self.push(&self.src[delimiter_start..self.pos])?;
                break;
            }
            if self.take(b'/') {
                if kind != TagKind::Void || !self.take(b'>') {
                    return None;
                }
                self.push(&self.src[delimiter_start..self.pos])?;
                break;
            }
            if !separated || attrs.len() >= MAX_ATTRS {
                return None;
            }
            let attr = self.attr_name()?;
            let lower = attr.to_ascii_lowercase();
            // Namespaces, customized built-ins and duplicate attributes are
            // outside this ordinary HTML subset.
            if matches!(lower.as_str(), "xmlns" | "is") || attrs.contains(&lower) {
                return None;
            }
            let after_name = self.pos;
            self.skip_space();
            self.push(" ")?;
            self.push(attr)?;
            if self.take(b'=') {
                self.skip_space();
                let value = self.quoted()?;
                self.push("=")?;
                self.push(value)?;
            } else {
                if !boolean(&lower) {
                    return None;
                }
                // The whitespace we probed after a bare boolean belongs to
                // the separator for the next attribute or tag delimiter.
                self.pos = after_name;
            }
            attrs.insert(lower);
        }
        if kind != TagKind::Opaque
            && self
                .selection
                .as_ref()
                .is_some_and(|range| range.start == start && range.end == self.pos)
        {
            self.matched = true;
        }
        if kind != TagKind::Void {
            if self.stack.len() >= MAX_DEPTH {
                return None;
            }
            if kind == TagKind::Opaque {
                if !self.opaque_context(name) {
                    return None;
                }
                self.opaque(name)?;
            } else {
                self.stack.push(name);
            }
        }
        self.start_seen = true;
        self.content_seen = true;
        Some(())
    }

    /// Limit islands to a simple document/fragment context. In particular,
    /// the HTML tree builder can ignore otherwise valid start tags in select
    /// or table insertion modes, so a matching lexical tag alone is not
    /// enough to assume that its body uses raw-text/RCDATA tokenization.
    fn opaque_context(&self, name: &str) -> bool {
        // A custom element may attach implementation-defined shadow content.
        // Keep the new custom-tag formatting subset separate from opaque
        // embedded-source handling.
        if self.stack.iter().any(|tag| custom_element(tag)) {
            return false;
        }
        let Some(parent) = self.stack.last() else {
            return true;
        };
        if parent.eq_ignore_ascii_case("head") {
            return !name.eq_ignore_ascii_case("textarea")
                && (self.stack.len() == 1
                    || self.stack.len() == 2 && self.stack[0].eq_ignore_ascii_case("html"));
        }
        // A title is supported as a standalone fragment or directly in a
        // normal head. Avoid guessing recovery behavior for misplaced heads.
        if name.eq_ignore_ascii_case("title") || parent.eq_ignore_ascii_case("html") {
            return false;
        }
        self.stack.iter().enumerate().all(|(i, tag)| {
            if tag.eq_ignore_ascii_case("html") {
                i == 0
            } else if tag.eq_ignore_ascii_case("body") {
                i == 0 || i == 1 && self.stack[0].eq_ignore_ascii_case("html")
            } else {
                ![
                    "head", "select", "optgroup", "option", "datalist", "table", "caption",
                    "colgroup", "thead", "tbody", "tfoot", "tr", "th", "td",
                ]
                .iter()
                .any(|unknown| tag.eq_ignore_ascii_case(unknown))
            }
        })
    }

    fn custom_context(&self) -> bool {
        self.stack.iter().enumerate().all(|(i, tag)| {
            if tag.eq_ignore_ascii_case("html") {
                // A custom tag directly inside html is not a normal body child.
                i == 0
                    && self
                        .stack
                        .get(1)
                        .is_some_and(|next| next.eq_ignore_ascii_case("body"))
            } else if tag.eq_ignore_ascii_case("body") {
                i == 0 || i == 1 && self.stack[0].eq_ignore_ascii_case("html")
            } else {
                ![
                    "head", "select", "optgroup", "option", "datalist", "table", "caption",
                    "colgroup", "thead", "tbody", "tfoot", "tr", "th", "td",
                ]
                .iter()
                .any(|special| tag.eq_ignore_ascii_case(special))
            }
        })
    }

    /// Consume exactly the first appropriate HTML end-tag candidate. Unlike
    /// a JavaScript/CSS lexer, the HTML tokenizer can see an end tag even
    /// inside a JS or CSS string. Conversely, prefixes such as </stylex>
    /// are literal text, not ends. A malformed appropriate end tag or a
    /// missing close refuses the document.
    fn opaque(&mut self, name: &str) -> Option<()> {
        let start = self.pos;
        let mut at = start;
        let script = name.eq_ignore_ascii_case("script");
        while let Some(relative) = self.src[at..].find('<') {
            let candidate = at + relative;
            let tail = &self.src[candidate..];
            // Script-data escaped/double-escaped tokenizer states are not
            // implemented. Even a JS string containing <!-- would enter
            // the HTML escaped state, so refuse regardless of JS syntax.
            if script
                && (tail.starts_with("<!--")
                    || tail
                        .get(..7)
                        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("<script")))
            {
                return None;
            }
            if let Some(end_name) = tail.strip_prefix("</") {
                if end_name
                    .get(..name.len())
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case(name))
                {
                    let boundary = candidate + 2 + name.len();
                    if self
                        .src
                        .as_bytes()
                        .get(boundary)
                        .is_some_and(|&b| space(b) || matches!(b, b'/' | b'>'))
                    {
                        // The HTML tokenizer recognizes this as an
                        // appropriate end tag. Permit only its ordinary
                        // closing form, not attributes or a self-close flag.
                        self.pos = boundary;
                        self.skip_space();
                        if !self.take(b'>') {
                            return None;
                        }
                        return self.push(&self.src[start..self.pos]);
                    }
                }
            }
            // '<' is ASCII, so this resumes at a UTF-8 boundary while
            // examining disjoint spans of the input (linear in island size).
            at = candidate + 1;
        }
        None
    }

    fn quoted(&mut self) -> Option<&'a str> {
        let start = self.pos;
        let quote = self.peek()?;
        if !matches!(quote, b'"' | b'\'') {
            return None;
        }
        self.pos += 1;
        // HTML quotes are not backslash-escaped. A quoted value may contain
        // '>' and even '<'; only its original matching quote ends the token.
        self.pos += self.tail().find(quote as char)? + 1;
        Some(&self.src[start..self.pos])
    }

    fn end_tag(&mut self) -> Option<()> {
        let start = self.pos;
        self.pos += 2;
        let name = self.tag_name()?;
        self.skip_space();
        if !self.take(b'>') || !self.stack.pop()?.eq_ignore_ascii_case(name) {
            return None;
        }
        self.push(&self.src[start..self.pos])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options() -> Options {
        Options {
            tab_size: 2,
            insert_spaces: true,
            trim_trailing_whitespace: false,
            insert_final_newline: false,
            trim_final_newlines: false,
        }
    }

    fn pretty(input: &str) -> Option<String> {
        format_html(input, "\n", &options())
    }

    #[test]
    fn ordinary_custom_elements_keep_quoted_content_and_tag_spelling() {
        for (src, expected) in [
            (
                "<custom-box  id = 'a' data-label = \"日本語  🌱\"> text </custom-box>",
                "<custom-box id='a' data-label=\"日本語  🌱\"> text </custom-box>",
            ),
            (
                "<main><x-card  title = 'a > b'><x-icon  role = 'img'></x-icon></x-card></main>",
                "<main><x-card title='a > b'><x-icon role='img'></x-icon></x-card></main>",
            ),
            (
                "<html><body><custom-box  id='a'></custom-box></body></html>",
                "<html><body><custom-box id='a'></custom-box></body></html>",
            ),
        ] {
            assert_eq!(pretty(src).as_deref(), Some(expected), "{src}");
            assert_eq!(pretty(expected).as_deref(), Some(expected));
        }
        let src = "<custom-box  id = 'a'> literal </custom-box>";
        let end = src.find('>').unwrap() + 1;
        assert_eq!(
            format_html_range(src, "\n", &options(), 0..end).as_deref(),
            Some("<custom-box id='a'> literal </custom-box>")
        );
        assert!(format_html_range(src, "\n", &options(), 1..end).is_none());
    }

    #[test]
    fn preserves_inline_text_entities_comments_doctype_and_tag_case() {
        let input = "<!DoCtYpE  HTML>\n<!--  comment  -->\n<div  id = \"x\"   class='a'>A <SPAN  TITLE = \"> &amp; <\"> B &nbsp;😀 </SpAn > C</div>\n";
        let expected = "<!DoCtYpE  HTML>\n<!--  comment  -->\n<div id=\"x\" class='a'>A <SPAN TITLE=\"> &amp; <\"> B &nbsp;😀 </SpAn > C</div>\n";
        let output = pretty(input).unwrap();
        assert_eq!(output, expected);
        assert_eq!(pretty(&output).unwrap(), output);
    }

    #[test]
    fn preserves_pre_whitespace_multiline_values_and_crlf() {
        let input = "<pre  title = \"a \r\nb\">\r\n  a  b\r\n\t&lt;tag&gt;  \r\n  <code  class = 'x'>z</code>\r\n</pre>\r\n";
        let expected = "<pre title=\"a \r\nb\">\r\n  a  b\r\n\t&lt;tag&gt;  \r\n  <code class='x'>z</code>\r\n</pre>\r\n";
        let output = format_html(input, "\r\n", &options()).unwrap();
        assert_eq!(output, expected);
        assert_eq!(format_html(&output, "\r\n", &options()).unwrap(), output);
    }

    #[test]
    fn preserves_void_closing_delimiters_and_boolean_attrs() {
        let input = "<div ><input  DISABLED   checked = 'checked'  /><img  src = \"x\" alt='y'/><br  > text </div>";
        let expected =
            "<div ><input DISABLED checked='checked'  /><img src=\"x\" alt='y'/><br  > text </div>";
        assert_eq!(pretty(input).as_deref(), Some(expected));
    }

    #[test]
    fn formatting_options_never_change_protected_bytes() {
        let mut opts = options();
        opts.trim_trailing_whitespace = true;
        assert!(format_html("<p  id='x'>text \n</p>", "\n", &opts).is_none());
        assert!(format_html("<p  title='a \nb'>x</p>", "\n", &opts).is_none());
        opts.trim_trailing_whitespace = false;
        opts.insert_final_newline = true;
        assert!(format_html("<p  id='x'>x</p>", "\n", &opts).is_none());
        assert_eq!(
            format_html("<p  id='x'>x</p>\n", "\n", &opts).as_deref(),
            Some("<p id='x'>x</p>\n")
        );
        opts.trim_final_newlines = true;
        assert!(format_html("<p  id='x'>x</p>\n\n", "\n", &opts).is_none());
        opts.insert_final_newline = false;
        opts.trim_final_newlines = false;
        opts.trim_trailing_whitespace = true;
        assert!(format_html("<style  id='x'>a{color:red}  \n</style>", "\n", &opts).is_none());
        assert!(format_html("<textarea  id='x'>  a \n</textarea>", "\n", &opts).is_none());
    }

    #[test]
    fn raw_text_and_rcdata_are_exact_opaque_islands() {
        let input = concat!(
            "<!DOCTYPE html><html><head>\n",
            "<TITLE  data-x = 'x'>A &amp; <b>literal</b> </titlex></TiTlE >\n",
            "<style  type = \"text/css\">a::before { content: \"<stylex> > ;\"; } /* ^ */</STYLE\t>\n",
            "</head><body>",
            "<textarea  id = 'a'>\n  &lt;tag&gt; <b>literal</b>   \n</TEXTAREA >",
            "<SCRIPT  type = 'module'>const s='> <div>'; const other='</scriptx>'; const e='<\\/script>'; if (x < y) f();</ScRiPt >",
            "<div  class = 'ok'>After</div></body></html>\n",
        );
        let expected = concat!(
            "<!DOCTYPE html><html><head>\n",
            "<TITLE data-x='x'>A &amp; <b>literal</b> </titlex></TiTlE >\n",
            "<style type=\"text/css\">a::before { content: \"<stylex> > ;\"; } /* ^ */</STYLE\t>\n",
            "</head><body>",
            "<textarea id='a'>\n  &lt;tag&gt; <b>literal</b>   \n</TEXTAREA >",
            "<SCRIPT type='module'>const s='> <div>'; const other='</scriptx>'; const e='<\\/script>'; if (x < y) f();</ScRiPt >",
            "<div class='ok'>After</div></body></html>\n",
        );
        let output = pretty(input).unwrap();
        assert_eq!(output, expected);
        assert_eq!(pretty(&output).unwrap(), output);
    }

    #[test]
    fn standalone_islands_preserve_crlf_case_and_entities() {
        let input = concat!(
            "<title  id = 't'>A &amp; B</TITLE>\r\n",
            "<style  id = 's'>\r\n  a { content: \"</stylex>\"; } \r\n</StYlE >\r\n",
            "<textarea  name = 'x'>\r\n  literal <tag> &lt; \r\n</TeXtArEa>",
        );
        let expected = concat!(
            "<title id='t'>A &amp; B</TITLE>\r\n",
            "<style id='s'>\r\n  a { content: \"</stylex>\"; } \r\n</StYlE >\r\n",
            "<textarea name='x'>\r\n  literal <tag> &lt; \r\n</TeXtArEa>",
        );
        let output = format_html(input, "\r\n", &options()).unwrap();
        assert_eq!(output, expected);
        assert_eq!(format_html(&output, "\r\n", &options()).unwrap(), output);
    }

    #[test]
    fn ambiguous_raw_text_closes_contexts_and_script_escapes_are_refused() {
        for input in [
            "<script>const s='<!--';</script>",
            "<script><!-- <script>one</script> --></script>",
            "<script>const s='<ScRiPt>'; x();</script>",
            "<script>const s='</script>'; x();</script>",
            "<style>a{content:'</style>'}</style>",
            "<script>const x=1;</script x>",
            "<style>a{x:0}</style/>",
            "<textarea>x</textarea invalid>",
            "<title>x</title",
            "<title>x</titlex>",
            "<style>a{x:0}</stylex>",
            "<script>const x=1;</scriptx>",
            "<script/>",
            "<select><style>a{x:0}</style></select>",
            "<table><tr><td><textarea>x</textarea></td></tr></table>",
            "<head><div><script>const x=1;</script></div></head>",
            "<head><textarea>x</textarea></head>",
            "<body><title>x</title></body>",
            "<html><style>a{x:0}</style></html>",
            "<textarea>{{template}}</textarea>",
            "<script>const x=`${template}`;</script>",
            "<style>#{template}</style>",
        ] {
            assert!(pretty(input).is_none(), "{input:?}");
        }
    }

    #[test]
    fn unsupported_or_malformed_documents_refused_whole() {
        for input in [
            "plain text only",
            "<div  id='x' ID='y'></div>",
            "<div x=unquoted></div>",
            "<img src=x/>",
            "<div x='a'y='b'></div>",
            "<div x='unterminated></div>",
            "<div x= ></div>",
            "<div unknown></div>",
            "<div  id='x'>",
            "<div><span></div></span>",
            "<div></div id='no'>",
            "<div/>",
            "<input / >",
            "<input></input>",
            "<svg><text  x='0'>A</text></svg>",
            "<math><mi>x</mi></math>",
            "<html xmlns='http://www.w3.org/1999/xhtml'></html>",
            "<?xml version='1.0'?><html/>",
            "<div is='custom-box'></div>",
            "<custombox id='a'></custombox>",
            "<font-face id='a'></font-face>",
            "<Custom-Box id='a'></Custom-Box>",
            "<custom-box/>",
            "<select><custom-box id='a'></custom-box></select>",
            "<table><custom-box id='a'></custom-box></table>",
            "<custom-box><script>let x=1;</script></custom-box>",
            "<noscript><div  id='a'>raw</div></noscript>",
            "<iframe></iframe>",
            "<template><div  id='a'>x</div></template>",
            "<p>{{ x }}</p>",
            "<div :id='x'></div>",
            "<p><% x %></p>",
            "<!--#include file='x'--><div></div>",
            "<!-- malformed -- comment --><div></div>",
            "<!DOCTYPE html PUBLIC 'x'><div></div>",
            "<div></div><!DOCTYPE html>",
            "<!DOCTYPE html><!DOCTYPE html><div></div>",
            "<p>literal < angle</p>",
            "<p id='x'>\0</p>",
        ] {
            assert!(pretty(input).is_none(), "{input:?}");
        }
    }

    #[test]
    fn limits_size_depth_attribute_count() {
        let input = format!(
            "{}a{}",
            "<div>".repeat(MAX_DEPTH),
            "</div>".repeat(MAX_DEPTH)
        );
        assert!(pretty(&input).is_some());
        let too_deep = format!("<div>{input}</div>");
        assert!(pretty(&too_deep).is_none());
        let attrs = (0..MAX_ATTRS + 1)
            .map(|i| format!(" data-k{i}='x'"))
            .collect::<String>();
        assert!(pretty(&format!("<div{attrs}></div>")).is_none());
        assert!(pretty(&format!("<div>{}</div>", "x".repeat(MAX_BYTES))).is_none());
    }
}
