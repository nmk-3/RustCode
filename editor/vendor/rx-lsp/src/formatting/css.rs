//! Lossless layout of a conservative subset of ordinary CSS rules.
//!
//! This is not a CSS validator or a SCSS formatter. Only a flat list of
//! simple qualified rules with ordinary declarations is supported. Layout
//! changes are limited to grammar separators; selector and value interiors
//! are copied verbatim. Refusing an entire unknown document is preferable to
//! changing a selector, custom property, string, or function. Strings and
//! balanced function values are accepted only as opaque, single-line spans;
//! their interior bytes are never reconstructed by the formatter.
const MAX_BYTES: usize = 1024 * 1024;
const MAX_FUNCTION_DEPTH: usize = 128;

pub(super) fn format_css(src: &str, indent: &str, eol: &str) -> Option<String> {
    format_selected(src, indent, eol, None)
}

/// Return the ordinary whole-document result only when the requested
/// source bytes are exactly one validated flat qualified rule.
pub(super) fn format_css_range(
    src: &str,
    indent: &str,
    eol: &str,
    selection: std::ops::Range<usize>,
) -> Option<String> {
    format_selected(src, indent, eol, Some(selection))
}

fn format_selected(
    src: &str,
    indent: &str,
    eol: &str,
    selection: Option<std::ops::Range<usize>>,
) -> Option<String> {
    if src.len() > MAX_BYTES
        || !src.bytes().all(|b| b.is_ascii_graphic() || space(b))
        || indent.is_empty()
        || indent.len() > 16
        || !(indent == "\t" || indent.bytes().all(|b| b == b' '))
        || !matches!(eol, "\n" | "\r\n")
    {
        return None;
    }
    let mut input = Cursor::new(src);
    let mut output = Output {
        text: String::with_capacity(src.len()),
        indent,
        eol,
    };
    input.skip_space();
    if input.done() {
        return None;
    }
    let mut matched = false;
    loop {
        let rule_start = input.pos;
        let selector = input.until(b'{')?.trim_end_matches(css_space);
        if !valid_selector(selector) || !input.take(b'{') {
            return None;
        }
        output.push(selector)?;
        output.push(" {")?;
        input.skip_space();
        if !input.take(b'}') {
            loop {
                let start = input.pos;
                if !input.ident() {
                    return None;
                }
                let property = &src[start..input.pos];
                // A custom property's token stream may be significant,
                // including its surrounding whitespace.
                if property.starts_with("--") {
                    return None;
                }
                input.skip_space();
                if !input.take(b':') {
                    return None;
                }
                input.skip_space();
                let value = input.value_span()?;
                output.line()?;
                output.push(output.indent)?;
                output.push(property)?;
                output.push(": ")?;
                output.push(value)?;
                // Preserve whether the last semicolon was present in the
                // original block instead of inventing or removing one.
                if input.take(b';') {
                    output.push(";")?;
                    input.skip_space();
                    if input.take(b'}') {
                        break;
                    }
                } else if input.take(b'}') {
                    break;
                } else {
                    return None;
                }
            }
            output.line()?;
        }
        output.push("}")?;
        let end = input.pos;
        if selection
            .as_ref()
            .is_some_and(|range| range.start == rule_start && range.end == end)
        {
            matched = true;
        }
        input.skip_space();
        if input.done() {
            if selection.is_some() && !matched {
                return None;
            }
            if src[end..].contains(['\r', '\n']) {
                output.line()?;
            }
            return Some(output.text);
        }
        output.line()?;
        output.line()?;
    }
}

fn space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

fn css_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r')
}

fn name_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn name_continue(b: u8) -> bool {
    name_start(b) || b.is_ascii_digit() || b == b'-'
}

// Operates exclusively on the previously checked ASCII slice.
struct Cursor<'a> {
    text: &'a str,
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(text: &'a str) -> Self {
        Self { text, pos: 0 }
    }

    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.pos).copied()
    }

    fn done(&self) -> bool {
        self.pos == self.text.len()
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

    fn until(&mut self, delimiter: u8) -> Option<&'a str> {
        self.until_either(delimiter, delimiter)
    }

    fn until_either(&mut self, a: u8, b: u8) -> Option<&'a str> {
        let start = self.pos;
        let n = self.text.as_bytes()[start..]
            .iter()
            .position(|&c| c == a || c == b)?;
        self.pos += n;
        Some(&self.text[start..self.pos])
    }

    fn ident(&mut self) -> bool {
        let start = self.pos;
        self.take(b'-');
        if !self.peek().is_some_and(name_start) {
            self.pos = start;
            return false;
        }
        self.pos += 1;
        while self.peek().is_some_and(name_continue) {
            self.pos += 1;
        }
        true
    }

    /// A compound of ordinary simple selectors; true means it ends in a
    /// supported pseudo-element and only a selector-list comma or the end
    /// of the selector may follow. Unknown/nested functional pseudo
    /// selectors, escaped names and selectors after pseudo-elements decline.
    fn compound(&mut self, allow_function: bool) -> Option<bool> {
        // A type or universal selector (optional), followed by simple
        // class/id or non-functional pseudo-class selectors.
        let mut found = self.take(b'*') || self.ident();
        loop {
            if self.take(b'.') || self.take(b'#') {
                if !self.ident() {
                    return None;
                }
            } else if self.take(b'[') {
                if !self.attribute_selector() {
                    return None;
                }
            } else if self.take(b':') {
                let element = self.take(b':');
                let start = self.pos;
                if !self.ident() {
                    return None;
                }
                let name = &self.text[start..self.pos];
                if element {
                    return [
                        "before",
                        "after",
                        "marker",
                        "placeholder",
                        "selection",
                        "first-line",
                        "first-letter",
                        "file-selector-button",
                        "backdrop",
                    ]
                    .iter()
                    .any(|word| word.eq_ignore_ascii_case(name))
                    .then_some(true);
                }
                if allow_function && self.peek() == Some(b'(') {
                    self.pos += 1;
                    if !self.pseudo_function(name) {
                        return None;
                    }
                } else if ![
                    "hover",
                    "focus",
                    "focus-visible",
                    "focus-within",
                    "active",
                    "disabled",
                    "enabled",
                    "checked",
                    "root",
                    "first-child",
                    "last-child",
                    "only-child",
                    "first-of-type",
                    "last-of-type",
                    "only-of-type",
                    "empty",
                    "link",
                    "visited",
                    "any-link",
                    "target",
                    "required",
                    "optional",
                    "valid",
                    "invalid",
                    "read-only",
                    "read-write",
                    "placeholder-shown",
                    "indeterminate",
                    "default",
                    "defined",
                    "fullscreen",
                    "in-range",
                    "out-of-range",
                    "user-valid",
                    "user-invalid",
                    "modal",
                    "popover-open",
                ]
                .iter()
                .any(|word| word.eq_ignore_ascii_case(name))
                {
                    return None;
                }
            } else {
                break;
            }
            found = true;
        }
        found.then_some(false)
    }

    /// Only flat compound-selector argument lists (no nested functions,
    /// descendant/combinator grammar, pseudo-elements), and compact
    /// ordinary nth formulas (including whitespace around the offset).
    /// All selector bytes remain untouched.
    fn pseudo_function(&mut self, name: &str) -> bool {
        self.skip_space();
        if ["is", "not", "where"]
            .iter()
            .any(|s| s.eq_ignore_ascii_case(name))
        {
            loop {
                if self.compound(false) != Some(false) {
                    return false;
                }
                self.skip_space();
                if self.take(b')') {
                    return true;
                }
                if !self.take(b',') {
                    return false;
                }
                self.skip_space();
            }
        }
        if ![
            "nth-child",
            "nth-last-child",
            "nth-of-type",
            "nth-last-of-type",
        ]
        .iter()
        .any(|s| s.eq_ignore_ascii_case(name))
        {
            return false;
        }
        let start = self.pos;
        if !self.take(b'+') {
            self.take(b'-');
        }
        let digits = self.digits();
        let n = self.take(b'n') || self.take(b'N');
        if n {
            // CSS An+B permits whitespace around the signed B offset,
            // but never between the coefficient and n or between digits.
            self.skip_space();
            if self.take(b'+') || self.take(b'-') {
                self.skip_space();
                if !self.digits() {
                    return false;
                }
            }
        } else if !digits {
            self.pos = start;
            if !self.ident()
                || !["odd", "even"]
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case(&self.text[start..self.pos]))
            {
                return false;
            }
        }
        self.skip_space();
        self.take(b')')
    }

    /// A static attribute selector. Preserve every interior byte and only
    /// admit ordinary non-namespaced names, comparison operators, CSS
    /// identifiers/quoted strings and the optional case matching flag.
    fn attribute_selector(&mut self) -> bool {
        self.skip_space();
        if !self.ident() {
            return false;
        }
        self.skip_space();
        if self.take(b']') {
            return true;
        }
        if matches!(self.peek(), Some(b'~' | b'|' | b'^' | b'$' | b'*')) {
            self.pos += 1;
        }
        if !self.take(b'=') {
            return false;
        }
        self.skip_space();
        if matches!(self.peek(), Some(b'"' | b'\'')) {
            if !self.quoted() {
                return false;
            }
        } else if !self.ident() {
            return false;
        }
        let separated = self.skip_space();
        if self.take(b']') {
            return true;
        }
        if !separated || !matches!(self.peek(), Some(b'i' | b'I' | b's' | b'S')) {
            return false;
        }
        self.pos += 1;
        self.skip_space();
        self.take(b']')
    }

    fn digits(&mut self) -> bool {
        let start = self.pos;
        while self.peek().is_some_and(|b| b.is_ascii_digit()) {
            self.pos += 1;
        }
        self.pos != start
    }

    fn number(&mut self) -> bool {
        let start = self.pos;
        if !self.take(b'+') {
            self.take(b'-');
        }
        let whole = self.digits();
        if self.take(b'.') {
            if !self.digits() {
                self.pos = start;
                return false;
            }
        } else if !whole {
            self.pos = start;
            return false;
        }
        // '1em' is a dimension, not an incomplete exponent. Examine the
        // exponent provisionally and undo that probe if it lacks digits.
        let exponent_start = self.pos;
        if self.take(b'e') || self.take(b'E') {
            if !self.take(b'+') {
                self.take(b'-');
            }
            if !self.digits() {
                self.pos = exponent_start;
            }
        }
        if !self.take(b'%') {
            self.ident();
        }
        true
    }

    fn atom(&mut self) -> bool {
        if matches!(self.peek(), Some(b'"' | b'\'')) {
            return self.quoted();
        }
        if self.take(b'#') {
            let start = self.pos;
            while self.peek().is_some_and(|b| b.is_ascii_hexdigit()) {
                self.pos += 1;
            }
            return matches!(self.pos - start, 3 | 4 | 6 | 8);
        }
        if self.number() {
            return true;
        }
        let start = self.pos;
        if !self.ident() {
            return false;
        }
        let name = &self.text[start..self.pos];
        !self.take(b'(') || self.function(name, 1)
    }

    /// CSS quotes and escapes are opaque. A backslash protects the following
    /// quote/backslash or begins a hex escape; hex digits cannot themselves
    /// end a string, so scanning past one escaped byte suffices for locating
    /// the actual matching quote. Reject line continuations rather than
    /// changing their whitespace or letting a parent formatter trim it.
    fn quoted(&mut self) -> bool {
        let start = self.pos;
        let quote = match self.peek() {
            Some(b @ (b'"' | b'\'')) => b,
            _ => return false,
        };
        self.pos += 1;
        loop {
            match self.peek() {
                None | Some(b'\r' | b'\n') => return false,
                Some(b) if b == quote => {
                    self.pos += 1;
                    let raw = &self.text[start..self.pos];
                    // The same Lang covers plain CSS images and SCSS;
                    // recognizable interpolation remains unsupported.
                    return !["#{", "${", "{{", "{%", "<%"]
                        .iter()
                        .any(|marker| raw.contains(marker));
                }
                Some(b'\\') => {
                    self.pos += 1;
                    if matches!(self.peek(), None | Some(b'\r' | b'\n')) {
                        return false;
                    }
                    self.pos += 1;
                }
                Some(_) => self.pos += 1,
            }
        }
    }

    /// The opening '(' has already been consumed. Generic functions admit
    /// ordinary balanced components, never comments, escapes outside a
    /// string, interpolation, brace/attribute blocks or multiline content.
    /// No assumptions are made about property-specific function semantics.
    fn function(&mut self, name: &str, depth: usize) -> bool {
        if depth > MAX_FUNCTION_DEPTH {
            return false;
        }
        if name.eq_ignore_ascii_case("url") {
            return self.url();
        }
        loop {
            match self.peek() {
                Some(b')') => {
                    self.pos += 1;
                    return true;
                }
                Some(b'(') => {
                    self.pos += 1;
                    if !self.function("", depth + 1) {
                        return false;
                    }
                }
                Some(b'"' | b'\'') => {
                    if !self.quoted() {
                        return false;
                    }
                }
                Some(b'#') => {
                    // A hash token may contain a name, but that name is
                    // not a function token (in particular '#url(').
                    self.pos += 1;
                    while self.peek().is_some_and(name_continue) {
                        self.pos += 1;
                    }
                }
                Some(b) if name_continue(b) => {
                    let start = self.pos;
                    while self.peek().is_some_and(name_continue) {
                        self.pos += 1;
                    }
                    let name = &self.text[start..self.pos];
                    if self.take(b'(') && !self.function(name, depth + 1) {
                        return false;
                    }
                }
                Some(b'/') => {
                    let tail = &self.text[self.pos..];
                    if tail.starts_with("/*") || tail.starts_with("//") {
                        return false;
                    }
                    self.pos += 1;
                }
                Some(b' ' | b'\t' | b'+' | b'*' | b'.' | b',' | b'%') => self.pos += 1,
                _ => return false,
            }
        }
    }

    /// url() has its own CSS tokenizer behavior. Allow only a quoted string
    /// (including a quoted data URL) or a simple printable ASCII URL token;
    /// unsupported escapes, raw braces/parentheses, or embedded whitespace
    /// cause a refusal. Unlike generic functions, a URL token may contain
    /// literal colon, semicolon, comma and slash characters.
    fn url(&mut self) -> bool {
        self.skip_space();
        if matches!(self.peek(), Some(b'"' | b'\'')) {
            if !self.quoted() {
                return false;
            }
        } else {
            while self.peek().is_some_and(url_byte) {
                self.pos += 1;
            }
        }
        self.skip_space();
        self.take(b')')
    }

    /// Parse a declaration value and leave the cursor at its top-level ';'
    /// or '}'. Record the exact original token span, not a reserialized
    /// value, and trim only ordinary boundary whitespace.
    fn value_span(&mut self) -> Option<&'a str> {
        let start = self.pos;
        loop {
            if !self.atom() {
                return None;
            }
            let end = self.pos;
            let separated = self.skip_space();
            if self.at_value_end() {
                return self.single_line(start, end);
            }
            if self.take(b'!') {
                self.skip_space();
                let important = self.pos;
                if !self.ident()
                    || !self.text[important..self.pos].eq_ignore_ascii_case("important")
                {
                    return None;
                }
                let end = self.pos;
                self.skip_space();
                return self
                    .at_value_end()
                    .then(|| self.single_line(start, end))
                    .flatten();
            }
            if self.take(b',') {
                self.skip_space();
            } else if !separated {
                return None;
            }
        }
    }

    fn at_value_end(&self) -> bool {
        matches!(self.peek(), Some(b';' | b'}'))
    }

    fn single_line(&self, start: usize, end: usize) -> Option<&'a str> {
        let raw = &self.text[start..end];
        (!raw.contains(['\r', '\n'])).then_some(raw)
    }
}

fn url_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'-' | b'.'
                | b'_'
                | b'~'
                | b':'
                | b'/'
                | b'?'
                | b'#'
                | b'&'
                | b'='
                | b'+'
                | b'%'
                | b','
                | b';'
        )
}

fn valid_selector(text: &str) -> bool {
    // Keep complex/multiline selectors opaque instead of guessing how an
    // editor's trimTrailingWhitespace option should interact with them.
    if text.contains(['\r', '\n']) {
        return false;
    }
    let mut p = Cursor::new(text);
    loop {
        let Some(terminal) = p.compound(true) else {
            return false;
        };
        let separated = p.skip_space();
        if p.done() {
            return true;
        }
        if p.take(b',') {
            p.skip_space();
        } else if terminal {
            // Pseudo-elements are accepted only at the end of one selector
            // in the list. No trailing suffix, descendant or combinator.
            return false;
        } else if p.take(b'>') || p.take(b'+') || p.take(b'~') {
            p.skip_space();
        } else if !separated {
            return false;
        }
        // Either an explicit combinator/list separator, or descendant
        // whitespace, requires another nonempty compound.
    }
}

struct Output<'a> {
    text: String,
    indent: &'a str,
    eol: &'a str,
}

impl Output<'_> {
    fn push(&mut self, text: &str) -> Option<()> {
        if text.len() > MAX_BYTES.saturating_sub(self.text.len()) {
            return None;
        }
        self.text.push_str(text);
        Some(())
    }

    fn line(&mut self) -> Option<()> {
        self.push(self.eol)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pretty(input: &str) -> Option<String> {
        format_css(input, "  ", "\n")
    }

    #[test]
    fn exact_selector_and_value_interior_last_semicolon_and_order() {
        let input = " .a  .b,#c{COLOR :red; margin:0   1rem; font-family:Arial,sans-serif;color:#aabbcc!important}  *>.z+#x { top:-.5px;opacity:1E-2; left:1em; }";
        let expected = ".a  .b,#c {\n  COLOR: red;\n  margin: 0   1rem;\n  font-family: Arial,sans-serif;\n  color: #aabbcc!important\n}\n\n*>.z+#x {\n  top: -.5px;\n  opacity: 1E-2;\n  left: 1em;\n}";
        let output = pretty(input).unwrap();
        assert_eq!(output, expected);
        assert_eq!(pretty(&output).unwrap(), output);
        assert_eq!(pretty("a{}").as_deref(), Some("a {}"));
    }

    #[test]
    fn line_endings_tab_indentation_and_final_newline() {
        let input = "body{\r\ncolor : red;\r\n} \r\n";
        let output = format_css(input, "\t", "\r\n").unwrap();
        assert_eq!(output, "body {\r\n\tcolor: red;\r\n}\r\n");
        assert_eq!(format_css(&output, "\t", "\r\n").unwrap(), output);
    }

    #[test]
    fn simple_pseudo_selectors_keep_exact_selector_bytes() {
        let input = ".menu  > a:HOVER.active:focus-visible, :disabled + input:checked::BEFORE{color:red;opacity:.5} *:focus-within::after{content:'x'}";
        let expected = ".menu  > a:HOVER.active:focus-visible, :disabled + input:checked::BEFORE {\n  color: red;\n  opacity: .5\n}\n\n*:focus-within::after {\n  content: 'x'\n}";
        assert_eq!(pretty(input).as_deref(), Some(expected));
        assert_eq!(pretty(expected).as_deref(), Some(expected));
        for selector in [
            ":hover",
            "a:active",
            "input:enabled",
            "#nav:focus",
            ".item:hover:active",
            "::before",
            "a::after, .item:checked",
            "li::marker",
            "input::placeholder",
            "::selection",
            "input::file-selector-button",
            "dialog:modal::backdrop",
            ":popover-open",
            "input:out-of-range:user-invalid",
        ] {
            let src = format!("{selector}{{color:red}}");
            let out = format!("{selector} {{\n  color: red\n}}");
            assert_eq!(pretty(&src).as_deref(), Some(out.as_str()));
            assert_eq!(
                format_css_range(&src, "  ", "\n", 0..src.len()).as_deref(),
                Some(out.as_str())
            );
            assert!(format_css_range(&src, "  ", "\n", 0..src.len() - 1).is_none());
        }
    }

    #[test]
    fn flat_functional_pseudo_selectors_are_preserved() {
        for selector in [
            ":root",
            "a:first-child:last-of-type",
            "input:required:invalid",
            "a:not(.x)",
            ".x:is(a, #identifier, [hidden])",
            "button:where([type='a b'], .foo):focus",
            ".x:nth-child( 2n+1 )",
            "li:NTH-LAST-CHILD(-n+3)",
            "span:nth-of-type(odd)",
            "a:nth-last-of-type(+2)",
            "li:nth-child(2n + 1)",
            "li:nth-child(2n- 1)",
            "li:nth-child(2n +1)",
            "li:nth-child(-n - 2)",
        ] {
            let src = format!("{selector}{{color:red}}");
            let expected = format!("{selector} {{\n  color: red\n}}");
            assert_eq!(pretty(&src).as_deref(), Some(expected.as_str()));
            assert_eq!(pretty(&expected).as_deref(), Some(expected.as_str()));
            assert_eq!(
                format_css_range(&src, "  ", "\n", 0..src.len()).as_deref(),
                Some(expected.as_str())
            );
        }
    }

    #[test]
    fn ordinary_attribute_selectors_preserve_exact_bytes_and_ranges() {
        for selector in [
            "[hidden]",
            "a[x=y]",
            "input[type=checkbox]:checked",
            r#"a[href^="https://"]"#,
            r#"[class~='two words'][lang|=en]"#,
            r#"button[data-mode *= "A, B" I]  > [aria-label $= 'end' s]"#,
            r#"a[title="a]b"] + b[data-x="\22 "]::after"#,
            "[aria-label = value i], .x[data-state]",
        ] {
            let src = format!("{selector}{{color:red}}");
            let expected = format!("{selector} {{\n  color: red\n}}");
            assert_eq!(pretty(&src).as_deref(), Some(expected.as_str()));
            assert_eq!(pretty(&expected).as_deref(), Some(expected.as_str()));
            assert_eq!(
                format_css_range(&src, "  ", "\n", 0..src.len()).as_deref(),
                Some(expected.as_str())
            );
            assert!(format_css_range(&src, "  ", "\n", 1..src.len()).is_none());
        }
    }

    #[test]
    fn functions_and_strings_preserve_every_inner_byte() {
        let input = r#".a  > .b{color:rgb(255 0 0 / .5);width:calc(100% - (2 * var(--gap, 1px)));background:linear-gradient(45deg, rgba(0,0,0,.2), blue);font-family:'A, B',sans-serif;content:"a; } { \" \\ \41"!important}"#;
        let expected = concat!(
            ".a  > .b {\n",
            "  color: rgb(255 0 0 / .5);\n",
            "  width: calc(100% - (2 * var(--gap, 1px)));\n",
            "  background: linear-gradient(45deg, rgba(0,0,0,.2), blue);\n",
            "  font-family: 'A, B',sans-serif;\n",
            r#"  content: "a; } { \" \\ \41"!important"#,
            "\n}",
        );
        let output = pretty(input).unwrap();
        assert_eq!(output, expected);
        assert_eq!(pretty(&output).unwrap(), output);
    }

    #[test]
    fn quoted_and_simple_unquoted_urls_preserve_literal_punctuation() {
        let input = r#"a{background:URL(  "data:image/svg+xml;utf8,<svg>{a}</svg>" );image:url(data:image/png;base64,AAAA+/==);mask-image:image-set(url(https://host/a.svg?q=1&v=2#id), url('../b.svg') 2x);}"#;
        let expected = concat!(
            "a {\n",
            r#"  background: URL(  "data:image/svg+xml;utf8,<svg>{a}</svg>" );"#,
            "\n  image: url(data:image/png;base64,AAAA+/==);\n",
            "  mask-image: image-set(url(https://host/a.svg?q=1&v=2#id), url('../b.svg') 2x);\n",
            "}",
        );
        let output = pretty(input).unwrap();
        assert_eq!(output, expected);
        assert_eq!(pretty(&output).unwrap(), output);
        assert_eq!(
            format_css("a{width:calc(1px + 2px);\r\n}", "\t", "\r\n").as_deref(),
            Some("a {\r\n\twidth: calc(1px + 2px);\r\n}")
        );
    }

    #[test]
    fn unsafe_or_unsupported_documents_are_refused_whole() {
        for input in [
            "",
            " ",
            "a{--x:  value ; color:red}",
            "a{width:1px/*important comment*/}",
            "a{color:red}//sass",
            "/* comment */a{x:0}",
            "@media screen{a{x:0}}",
            "@import 'x';",
            ".a:hover(){x:0}",
            "a:hover(1){x:0}",
            "a:not(){x:0}",
            "a:not(.x,){x:0}",
            "a:not(.x > .y){x:0}",
            "a:is(:not(.x)){x:0}",
            "a:where(::before){x:0}",
            "a:nth-child(2n+){x:0}",
            "a:nth-child(2 n + 1){x:0}",
            "a:nth-child(2n + 1 2){x:0}",
            "a:nth-child(2n 1){x:0}",
            "a:nth-child(2n + -1){x:0}",
            "a:nth-child(2n of .x){x:0}",
            "a:has(+b){x:0}",
            "a:unknown{x:0}",
            "a:before{x:0}",
            "a: hover{x:0}",
            "a:{x:0}",
            "a:::{x:0}",
            "a::before:hover{x:0}",
            "a::before.foo{x:0}",
            "a::before::after{x:0}",
            "a::after > b{x:0}",
            "a::after b{x:0}",
            "a::before, {x:0}",
            "a::part(x){x:0}",
            "a:\\68 over{x:0}",
            "&:hover{x:0}",
            "a[ns|x=y]{x:0}",
            "a[x~=]{x:0}",
            "a[x=bare invalid]{x:0}",
            "a[x='a'i]{x:0}",
            "a[x='a' iz]{x:0}",
            "a[x=2]{x:0}",
            "a[x='#{interpolation}']{x:0}",
            "a[x=y/* comment */]{x:0}",
            "a[x=y]{x:0",
            "a, {x:0}",
            "a > {x:0}",
            ".a..b{x:0}",
            "a{.b{x:0}}",
            ".a\\.b{x:0}",
            "$a:red;",
            "a{x:$var}",
            "a{x:}",
            "a{x}",
            "a{x:1px",
            "a{x:1px;;}",
            "a{x:1.}",
            "a{x:1px,}",
            "a{x:!important}",
            "a{x:red!wrong}",
            "a{x:1/2}",
            "a{x:1\n2}",
            ".a\n.b{x:0}",
            "a{x:1} b{text:'unterminated}",
            "日本語{x:0}",
            "a{x:calc(10px + (2px)}",
            "a{x:calc(10px + 2px))}",
            "a{x:calc(1px /* comment */ + 2px)}",
            "a{x:calc(1px // sass)}",
            "a{x:calc($var + 2px)}",
            "a{x:func(#{interpolation})}",
            "a{x:'#{interpolation}'}",
            "a{x:func(a;b)}",
            "a{x:func(a{b})}",
            "a{x:func(a[b])}",
            "a{x:func(a:b)}",
            "a{x:func(a\\)b)}",
            "a{x:func(1\n2)}",
            "a{x:\"unterminated}",
            "a{x:\"unterminated\\}",
            "a{x:\"a\nb\"}",
            "a{x:\"a\\\nb\"}",
            "a{x:url(foo bar)}",
            "a{x:url(\"foo\" bar)}",
            "a{x:url(x(y))}",
            "a{x:url(x\\)y)}",
            "a{x:url(data:a{b})}",
            "a{x:url(/*comment*/)}",
            "a{x:rgb (1,2,3)}",
        ] {
            assert!(pretty(input).is_none(), "{input:?}");
        }
    }

    #[test]
    fn limits_input_and_output() {
        let oversized = format!("a{{x:{}}}", "a".repeat(MAX_BYTES));
        assert!(pretty(&oversized).is_none());
        let many = "a{x:0}".repeat(70_000);
        assert!(many.len() < MAX_BYTES);
        assert!(format_css(&many, "                ", "\n").is_none());
        assert!(format_css("a{x:0}", "", "\n").is_none());
        assert!(format_css("a{x:0}", "  ", "\r").is_none());
        let depth = format!(
            "a{{x:{}0{}}}",
            "f(".repeat(MAX_FUNCTION_DEPTH),
            ")".repeat(MAX_FUNCTION_DEPTH)
        );
        assert!(pretty(&depth).is_some());
        let too_deep = format!(
            "a{{x:{}0{}}}",
            "f(".repeat(MAX_FUNCTION_DEPTH + 1),
            ")".repeat(MAX_FUNCTION_DEPTH + 1)
        );
        assert!(pretty(&too_deep).is_none());
    }
}
