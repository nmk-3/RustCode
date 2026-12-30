//! Line-oriented extraction for markup and data formats. All retained state
//! is fixed-size so it can be copied into the document's lexer checkpoints.
use crate::scan::{Lang, Pattern, Scanner};
use Lang::{Css, Html, Json, JS};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Extractor {
    code: Scanner,
    html: HtmlState,
    css: CssState,
    json: JsonState,
    comment: bool,
}

fn literal(start: usize, body: &str, escaped: bool) -> Pattern<'_> {
    Pattern {
        flavor: crate::scan::Flavor::Default,
        start,
        body,
        escaped,
        verbose: false,
        flags: "",
        flags_start: 0,
    }
}

impl Extractor {
    #[cfg(test)]
    pub fn line<'a>(&mut self, lang: Lang, s: &'a str, emit: impl FnMut(Lang, Pattern<'a>)) {
        self.line_with_following(lang, s, "", emit);
    }

    pub fn line_with_following<'a>(
        &mut self,
        lang: Lang,
        s: &'a str,
        following: &str,
        mut emit: impl FnMut(Lang, Pattern<'a>),
    ) {
        match lang {
            Lang::Jsx => self.code.line(lang, s, |p| emit(JS, p)),
            Html => self.html.line(&mut self.code, s, emit),
            Json | Css => {
                let mut i = 0;
                while i < s.len() {
                    if self.comment {
                        let Some(n) = s[i..].find("*/") else { return };
                        i += n + 2;
                        self.comment = false;
                        continue;
                    }
                    let rest = s[i..].trim_start();
                    if rest.is_empty() || (lang == Json && rest.starts_with("//")) {
                        return;
                    }
                    i = s.len() - rest.len();
                    if let Some(body) = rest.strip_prefix("/*") {
                        if lang == Css
                            && body
                                .split_once("*/")
                                .is_some_and(|(hint, _)| hint.trim().eq_ignore_ascii_case("regex"))
                        {
                            self.css.stage = Stage::String;
                        }
                        self.comment = true;
                        i += 2;
                        continue;
                    }
                    let quote = rest.as_bytes()[0];
                    let quoted = matches!(quote, b'"' | b'\'');
                    let token = if quoted {
                        let mut bytes = rest[1..].bytes().enumerate();
                        let end = loop {
                            let Some((n, b)) = bytes.next() else { return };
                            if b == quote {
                                break n + 1;
                            }
                            if b == b'\\' {
                                bytes.next();
                            }
                        };
                        &rest[1..end]
                    } else {
                        let n = rest
                            .find(|c: char| {
                                !c.is_alphanumeric() && !matches!(c, '_' | '-' | '@' | '$')
                            })
                            .unwrap_or(rest.len());
                        &rest[..if n == 0 {
                            rest.chars().next().unwrap().len_utf8()
                        } else {
                            n
                        }]
                    };
                    let found = if lang == Json {
                        if quoted
                            && self.json.expect_key
                            && token.contains("\\u")
                            && token.len() <= 128
                        {
                            self.json.token(&crate::decode::decode(Json, token).0, true)
                        } else {
                            self.json.token(token, quoted)
                        }
                    } else {
                        self.css.token(token, quoted)
                    };
                    if found {
                        emit(lang, literal(i + 1, token, true))
                    }
                    i += token.len() + if quoted { 2 } else { 0 };
                }
            }
            _ => self
                .code
                .line_with_following(lang, s, following, |p| emit(lang, p)),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Stage {
    #[default]
    Idle,
    Paren,
    String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct CssState {
    document: bool,
    stage: Stage,
}

impl CssState {
    fn token(&mut self, t: &str, quoted: bool) -> bool {
        let previous = std::mem::take(&mut self.stage);
        if quoted {
            return previous == Stage::String;
        }
        if t.eq_ignore_ascii_case("@-moz-document") || t.eq_ignore_ascii_case("@document") {
            self.document = true;
        } else if matches!(t, "{" | "}" | ";") {
            self.document = false;
        } else if self.document && t.eq_ignore_ascii_case("regexp") {
            self.stage = Stage::Paren;
        } else if previous == Stage::Paren && t == "(" {
            self.stage = Stage::String;
        }
        false
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Key {
    #[default]
    Other,
    Pattern,
    Patterns,
    Properties,
    Data,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct JsonState {
    depth: usize,
    // Two bits per container. Ignore levels beyond the 32nd.
    roles: u64,
    key: Key,
    expect_key: bool,
    after_colon: bool,
}

impl JsonState {
    fn token(&mut self, t: &str, quoted: bool) -> bool {
        const SCHEMA: u64 = 0;
        const PATTERNS: u64 = 1;
        const PROPERTIES: u64 = 2;
        const DATA: u64 = 3;
        let role = if self.depth > 32 {
            DATA
        } else {
            self.roles & 3
        };
        let value = std::mem::take(&mut self.after_colon);
        if !quoted {
            match t {
                "{" | "[" => {
                    let next = match self.key {
                        _ if role == DATA => DATA,
                        Key::Patterns if value => PATTERNS,
                        Key::Properties if value => PROPERTIES,
                        Key::Data if value => DATA,
                        _ => SCHEMA,
                    };
                    self.depth += 1;
                    if self.depth <= 32 {
                        self.roles = (self.roles << 2) | next;
                    }
                    self.expect_key = t == "{";
                    self.key = Key::Other;
                    return false;
                }
                "}" | "]" => {
                    if self.depth <= 32 {
                        self.roles >>= 2;
                    }
                    self.depth = self.depth.saturating_sub(1);
                    self.expect_key = false;
                    self.key = Key::Other;
                    return false;
                }
                "," => {
                    self.expect_key = true;
                    self.key = Key::Other;
                    return false;
                }
                ":" => {
                    self.after_colon = true;
                    self.expect_key = false;
                    return false;
                }
                _ => {}
            }
        }
        if std::mem::take(&mut self.expect_key) {
            if role == SCHEMA {
                self.key = match t {
                    "pattern" => Key::Pattern,
                    "patternProperties" => Key::Patterns,
                    "properties" | "$defs" | "definitions" | "dependentSchemas" => Key::Properties,
                    "example" | "examples" | "const" | "default" | "enum" => Key::Data,
                    _ => Key::Other,
                };
            }
            return quoted && role == PATTERNS;
        }
        quoted && value && self.key == Key::Pattern
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tag {
    #[default]
    Text,
    Comment,
    Other,
    Input,
    Script,
    Style,
    Textarea,
    Title,
    Xmp,
    Iframe,
    Noembed,
    Noframes,
    Noscript,
    Plaintext,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Attr {
    #[default]
    Other,
    Pattern,
    Type,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct HtmlState {
    tag: Tag,
    raw_end: Option<&'static str>,
    skip_script: bool,
    script_comment_seen: bool,
    skip_pattern: bool,
    attr: Attr,
    value: bool,
    quote: Option<char>,
}

fn inactive_type(name: &str) -> bool {
    [
        "hidden",
        "number",
        "range",
        "color",
        "checkbox",
        "radio",
        "file",
        "date",
        "datetime-local",
        "month",
        "week",
        "time",
        "submit",
        "image",
        "reset",
        "button",
    ]
    .iter()
    .any(|v| name.eq_ignore_ascii_case(v))
}

fn javascript(mime: &str) -> bool {
    let kind = mime.split(';').next().unwrap_or_default().trim();
    [
        "",
        "module",
        "text/javascript",
        "application/javascript",
        "application/ecmascript",
        "text/ecmascript",
        "text/jscript",
        "application/x-javascript",
    ]
    .iter()
    .any(|v| kind.eq_ignore_ascii_case(v))
}

impl HtmlState {
    fn line<'a>(
        &mut self,
        code: &mut Scanner,
        s: &'a str,
        mut emit: impl FnMut(Lang, Pattern<'a>),
    ) {
        let mut i = 0;
        // type may come after pattern. Delay emission until the tag ends.
        let mut pending = None;
        while i < s.len() {
            let rest = &s[i..];
            if let Some(end) = self.raw_end {
                // HTML plaintext consumes everything until EOF; no closing tag.
                if end == "plaintext" {
                    break;
                }
                let at = rest.match_indices('<').map(|(n, _)| n).find(|&n| {
                    rest[n..]
                        .get(..end.len())
                        .is_some_and(|t| t.eq_ignore_ascii_case(end))
                        && rest[n + end.len()..].chars().next().is_none_or(|c| {
                            matches!(c, ' ' | '\t' | '\r' | '\n' | '\x0c' | '>' | '/')
                        })
                });
                if end == "</script" && !self.skip_script {
                    let body = &rest[..at.unwrap_or(rest.len())];
                    let legacy = if self.script_comment_seen {
                        Some(body)
                    } else {
                        body.find("<!--").map(|n| &body[n..])
                    };
                    // Legacy script double-escaping is ambiguous to this
                    // line scanner. Suppress the remainder instead of
                    // diagnosing fictitious patterns outside the script.
                    if let Some(legacy) = legacy {
                        self.script_comment_seen = true;
                        if legacy.match_indices('<').any(|(n, _)| {
                            let tail = &legacy[n..];
                            tail.get(..7)
                                .is_some_and(|v| v.eq_ignore_ascii_case("<script"))
                                && tail.as_bytes().get(7).is_none_or(|&b| {
                                    matches!(
                                        b,
                                        b' ' | b'\t' | b'\r' | b'\n' | b'\x0c' | b'>' | b'/'
                                    )
                                })
                        }) {
                            self.raw_end = Some("plaintext");
                            self.skip_script = true;
                            break;
                        }
                    }
                    code.line(JS, body, |mut p| {
                        p.start += i;
                        if !p.flags.is_empty() {
                            p.flags_start += i
                        }
                        emit(JS, p);
                    });
                }
                let Some(n) = at else { break };
                *code = Scanner::default();
                *self = Self::default();
                self.tag = Tag::Other;
                i += n + end.len();
                continue;
            }
            if self.tag == Tag::Comment {
                let Some(n) = rest.find("-->") else { break };
                self.tag = Tag::Text;
                i += n + 3;
                continue;
            }
            if self.tag == Tag::Text {
                let Some(n) = rest.find('<') else { break };
                i += n + 1;
                let tail = &s[i..];
                if tail.starts_with("!--") {
                    self.tag = Tag::Comment;
                    i += 3;
                    continue;
                }
                if !tail
                    .starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?'))
                {
                    continue;
                }
                let n = tail
                    .find(|c: char| c.is_ascii_whitespace() || matches!(c, '/' | '>'))
                    .unwrap_or(tail.len());
                let name = &tail[..n];
                self.tag = [
                    ("input", Tag::Input),
                    ("script", Tag::Script),
                    ("style", Tag::Style),
                    ("textarea", Tag::Textarea),
                    ("title", Tag::Title),
                    ("xmp", Tag::Xmp),
                    ("iframe", Tag::Iframe),
                    ("noembed", Tag::Noembed),
                    ("noframes", Tag::Noframes),
                    ("noscript", Tag::Noscript),
                    ("plaintext", Tag::Plaintext),
                ]
                .into_iter()
                .find(|(tag, _)| name.eq_ignore_ascii_case(tag))
                .map_or(Tag::Other, |(_, tag)| tag);
                i += n;
                continue;
            }
            // Skip values spanning lines: Pattern must borrow a single line.
            if let Some(q) = self.quote {
                let Some(n) = rest.find(q) else { break };
                self.quote = None;
                i += n + 1;
                continue;
            }
            let rest = rest.trim_start();
            if rest.is_empty() {
                break;
            }
            i = s.len() - rest.len();
            if rest.starts_with('>') {
                if let Some(p) = pending.take().filter(|_| !self.skip_pattern) {
                    emit(Html, p)
                }
                self.raw_end = match self.tag {
                    Tag::Script => Some("</script"),
                    Tag::Style => Some("</style"),
                    Tag::Textarea => Some("</textarea"),
                    Tag::Title => Some("</title"),
                    Tag::Xmp => Some("</xmp"),
                    Tag::Iframe => Some("</iframe"),
                    Tag::Noembed => Some("</noembed"),
                    Tag::Noframes => Some("</noframes"),
                    Tag::Noscript => Some("</noscript"),
                    Tag::Plaintext => Some("plaintext"),
                    _ => None,
                };
                self.tag = Tag::Text;
                self.value = false;
                self.skip_pattern = false;
                self.attr = Attr::Other;
                i += 1;
                continue;
            }
            if self.value || rest.starts_with(['\'', '"']) {
                let attr = std::mem::take(&mut self.attr);
                self.value = false;
                let (start, body) = if rest.starts_with(['\'', '"']) {
                    let q = rest.as_bytes()[0] as char;
                    let Some(n) = rest[1..].find(q) else {
                        self.quote = Some(q);
                        if attr == Attr::Type {
                            self.skip_script = true;
                        }
                        break;
                    };
                    let start = i + 1;
                    i += n + 2;
                    (start, &rest[1..1 + n])
                } else {
                    let n = rest
                        .find(|c: char| c.is_ascii_whitespace() || c == '>')
                        .unwrap_or(rest.len());
                    i += n;
                    (i - n, &rest[..n])
                };
                match attr {
                    Attr::Pattern if !body.contains("{{") && !body.contains("<%") => {
                        pending = Some(literal(start, body, false))
                    }
                    Attr::Pattern => {}
                    Attr::Type if self.tag == Tag::Input => self.skip_pattern = inactive_type(body),
                    Attr::Type => self.skip_script = !javascript(body),
                    Attr::Other => {}
                }
            } else if rest.starts_with('=') {
                self.value = true;
                i += 1;
            } else if rest.starts_with('/') {
                i += 1;
            } else {
                let n = rest
                    .find(|c: char| {
                        c.is_ascii_whitespace() || matches!(c, '=' | '>' | '/' | '"' | '\'')
                    })
                    .unwrap_or(rest.len());
                let name = &rest[..n];
                self.attr = if self.tag == Tag::Input && name.eq_ignore_ascii_case("pattern") {
                    Attr::Pattern
                } else if matches!(self.tag, Tag::Script | Tag::Input)
                    && name.eq_ignore_ascii_case("type")
                {
                    Attr::Type
                } else {
                    Attr::Other
                };
                i += n;
            }
        }
        if let Some(p) = pending.filter(|_| !self.skip_pattern) {
            emit(Html, p)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(lang: Lang, src: &str) -> Vec<(Lang, &str)> {
        let mut scanner = Extractor::default();
        let mut out = Vec::new();
        for line in src.lines() {
            scanner.line(lang, line, |l, p| {
                assert_eq!(p.body, &line[p.start..p.start + p.body.len()]);
                if !p.flags.is_empty() {
                    assert_eq!(p.flags, &line[p.flags_start..p.flags_start + p.flags.len()]);
                }
                if matches!(l, Json | Html | Css) {
                    assert_eq!(p.escaped, l != Html);
                }
                out.push((l, p.body));
            })
        }
        out
    }

    #[test]
    fn html_attributes_and_scripts() {
        let src = r#"<!-- <input pattern="foo">
        <script>/ignored/</script> -->
        <div pattern="a" title="<input pattern='oops'>">猫</div>
        <INPUT class="x > y"
         PATTERN
          = 'a&gt;b'>
        <script type='application/json'>const a=/no/;</script>
        <textarea><input pattern="unused"></textarea>
        🌱<script type=module>const x = /月/gi;</SCRIPT><input pattern=ok>
        <script>
        /* /ignored/
         */ const y = new RegExp("ab");
        </script>"#;
        assert_eq!(
            find(Html, src),
            [(Html, "a&gt;b"), (JS, "月"), (Html, "ok"), (JS, "ab")]
        );
    }

    #[test]
    fn css_document_and_hints() {
        let src = r#"@-moz-document url("ignore"), regexp(
            "https?://example\\.com/.*") {
            a { content: "ignore"; background: regexp("ignore"); }
        }
        /* @-moz-document regexp("no") */
        p { --x: /* regex */ 'a\'b'; }"#;
        assert_eq!(
            find(Css, src),
            [(Css, r"https?://example\\.com/.*"), (Css, r"a\'b")]
        );
    }

    #[test]
    fn json_schema_keywords() {
        let src = r#"{
            "patternProperties": {
                "^a": { "pattern": "\\d+" },
                "b$": { "patternProperties": {"z": true} }
            },
            "properties":{"pattern":{"type":"string"},"title":{"pattern":
                "x"}},
            "examples":[{"pattern":"ignore"}],
            "const":{"pattern":"ignore"},
            "description":"pattern",
            // "pattern":"invalid",
            pattern: /* comment */ 'raw'
        }"#;
        assert_eq!(
            find(Json, src),
            [
                (Json, "^a"),
                (Json, r"\\d+"),
                (Json, "b$"),
                (Json, "z"),
                (Json, "x"),
                (Json, "raw")
            ]
        );
    }
}
