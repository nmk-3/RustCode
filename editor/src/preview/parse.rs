//! Markdown を、描画しやすいブロックの並びにする。
use std::borrow::Cow;

use pulldown_cmark::{Alignment, CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
}

// Presentation only: do not assemble a large layout job from an embedded
// image payload, and truncate ordinary lengthy image names at a UTF-8 boundary.
const MAX_IMAGE_TEXT_PREFIX: usize = 96;

fn short_image_text(text: &str) -> Cow<'_, str> {
    match text.char_indices().nth(MAX_IMAGE_TEXT_PREFIX) {
        Some((end, _)) => Cow::Owned(format!("{}…", &text[..end])),
        None => Cow::Borrowed(text),
    }
}

pub(super) fn image_url_label(url: &str) -> Cow<'_, str> {
    if url.get(..5).is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:")) {
        Cow::Borrowed("data:…")
    } else {
        short_image_text(url)
    }
}

pub(super) fn image_label<'a>(alt: &'a str, url: &'a str) -> Cow<'a, str> {
    if alt.is_empty() { image_url_label(url) } else { short_image_text(alt) }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum DisplayText { Full, ImageAlt, ImageUrl }

/// 同じ書式で続く文字列。
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Span {
    pub text: String,
    pub style: Style,
    pub link: Option<String>,
    // Keep the full original inline text for heading anchors and link
    // identity. Only the displayed fallback of a long image is shortened.
    display: DisplayText,
}

impl Span {
    pub(super) fn display_text(&self) -> Cow<'_, str> {
        match self.display {
            DisplayText::Full => Cow::Borrowed(&self.text),
            DisplayText::ImageAlt => short_image_text(&self.text),
            DisplayText::ImageUrl => image_url_label(&self.text),
        }
    }
}

pub type Inlines = Vec<Span>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Marker {
    Bullet,
    Number(u64),
    Task(bool),
    /// 同じ項目の 2 つ目以降の段落。
    None,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Kind {
    Heading { level: usize, inlines: Inlines, marker: Option<Marker> },
    Paragraph(Inlines),
    Item { marker: Marker, inlines: Inlines },
    Code { language: String, text: String },
    Table { align: Vec<Alignment>, rows: Vec<Vec<Inlines>> },
    Rule,
    Image { alt: String, url: String },
}

/// 引用と箇条書きの入れ子の深さを持つ 1 ブロック。
#[derive(Clone, PartialEq, Debug)]
pub struct Block {
    pub quote: usize,
    pub depth: usize,
    pub kind: Kind,
}

#[derive(Default)]
struct Builder {
    blocks: Vec<Block>,
    inlines: Inlines,
    bold: usize,
    italic: usize,
    strike: usize,
    link: Option<String>,
    quote: usize,
    /// 箇条書きの入れ子。番号付きなら次の番号。
    lists: Vec<Option<u64>>,
    /// まだ本文に付けていない項目の印。
    marker: Option<Marker>,
    code: Option<(String, String)>,
    /// 画像の (URL, 代替テキスト)。
    image: Option<(String, String)>,
    table: Option<(Vec<Alignment>, Vec<Vec<Inlines>>)>,
    heading: bool,
    /// HTML のブロックは行ごとに届くので、まとめてから読む。
    html: Option<String>,
    // Retain formatting at the break, not the upcoming span (e.g. a link).
    soft_break: Option<(Style, Option<String>)>,
}

impl Builder {
    fn push_block(&mut self, kind: Kind) {
        self.blocks.push(Block { quote: self.quote, depth: self.lists.len(), kind });
    }

    /// ためた文字を段落か項目にする。
    fn flush(&mut self) {
        self.soft_break = None;
        if self.inlines.is_empty() && self.marker.is_none() {
            return;
        }
        let inlines = std::mem::take(&mut self.inlines);
        match self.marker.take() {
            Some(marker) => self.push_block(Kind::Item { marker, inlines }),
            None if !self.lists.is_empty() => self.push_block(Kind::Item { marker: Marker::None, inlines }),
            None => self.push_block(Kind::Paragraph(inlines)),
        }
    }

    fn text(&mut self, text: &str, code: bool) {
        if let Some((_, buffer)) = &mut self.code {
            buffer.push_str(text);
            return;
        }
        if let Some((_, alt)) = &mut self.image {
            alt.push_str(text);
            return;
        }
        if text.is_empty() {
            return;
        }
        self.apply_soft_break(text);
        self.push_span(text, self.style(code), self.link.clone());
    }

    fn apply_soft_break(&mut self, text: &str) {
        if let Some((style, link)) = self.soft_break.take() {
            let previous = self.inlines.last().and_then(|s| s.text.chars().next_back());
            let next = text.chars().next();
            if next != Some('\n') && !(Self::wide(previous) && Self::wide(next)) {
                self.push_span(" ", style, link);
            }
        }
    }

    fn inline_image(&mut self, url: String, alt: String) {
        let full: &str = if alt.is_empty() { &url } else { &alt };
        if image_label(&alt, &url).as_ref() == full {
            self.text(full, false);
            return;
        }
        self.apply_soft_break(full);
        let (text, display) = if alt.is_empty() {
            (url, DisplayText::ImageUrl)
        } else {
            (alt, DisplayText::ImageAlt)
        };
        self.inlines.push(Span { text, style: self.style(false), link: self.link.clone(), display });
    }

    fn style(&self, code: bool) -> Style {
        Style { bold: self.bold > 0, italic: self.italic > 0, strike: self.strike > 0, code }
    }

    fn push_span(&mut self, text: &str, style: Style, link: Option<String>) {
        match self.inlines.last_mut() {
            Some(last) if last.display == DisplayText::Full && last.style == style && last.link == link => last.text.push_str(text),
            _ => self.inlines.push(Span { text: text.to_owned(), style, link, display: DisplayText::Full }),
        }
    }

    /// 段落の中の改行。次の表示文字まで遅延し、日本語どうしの間には空白を入れない。
    fn soft_break(&mut self) {
        if self.code.is_some() || self.image.is_some() {
            self.text(" ", false);
        } else {
            self.soft_break = Some((self.style(false), self.link.clone()));
        }
    }

    fn wide(c: Option<char>) -> bool {
        // Japanese and Chinese may break within words. Hangul uses word
        // spacing; being a wide character is not enough to remove the space.
        c.is_some_and(|c| matches!(c,
            '\u{2e80}'..='\u{312f}' | '\u{3190}'..='\u{31ff}' |
            '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' |
            '\u{f900}'..='\u{faff}' | '\u{ff01}'..='\u{ff9f}' |
            '\u{20000}'..='\u{323af}'))
    }

    fn start(&mut self, tag: Tag) {
        match tag {
            Tag::Paragraph | Tag::Heading { .. } | Tag::HtmlBlock => {
                // 項目の中の最初の段落は、項目の印と一緒にする。
                if !self.inlines.is_empty() {
                    self.flush();
                }
                match tag {
                    Tag::Heading { .. } => self.heading = true,
                    Tag::HtmlBlock => self.html = Some(String::new()),
                    _ => {}
                }
            }
            Tag::BlockQuote(_) => {
                self.flush();
                self.quote += 1;
            }
            Tag::CodeBlock(kind) => {
                self.flush();
                let language = match kind {
                    CodeBlockKind::Fenced(info) => {
                        info.split([' ', ',', '{']).next().unwrap_or_default().to_owned()
                    }
                    CodeBlockKind::Indented => String::new(),
                };
                self.code = Some((language, String::new()));
            }
            Tag::List(start) => {
                self.flush();
                self.lists.push(start);
            }
            Tag::Item => {
                self.flush();
                self.marker = Some(match self.lists.last_mut() {
                    Some(Some(number)) => {
                        let current = *number;
                        *number = number.saturating_add(1);
                        Marker::Number(current)
                    }
                    _ => Marker::Bullet,
                });
            }
            Tag::Emphasis => self.italic += 1,
            Tag::Strong => self.bold += 1,
            Tag::Strikethrough => self.strike += 1,
            Tag::Link { dest_url, .. } => self.link = Some(dest_url.into_string()),
            Tag::Image { dest_url, .. } => self.image = Some((dest_url.into_string(), String::new())),
            Tag::Table(align) => {
                self.flush();
                self.table = Some((align, Vec::new()));
            }
            Tag::TableHead | Tag::TableRow => {
                if let Some((_, rows)) = &mut self.table {
                    rows.push(Vec::new());
                }
            }
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph | TagEnd::Item => self.flush(),
            TagEnd::HtmlBlock => {
                if let Some(html) = self.html.take() {
                    // Parse across source lines so quoted attributes and
                    // multi-line comments/tags cannot leak into the text.
                    self.html_text(&html);
                }
                self.flush();
            }
            TagEnd::Heading(level) => {
                self.heading = false;
                self.soft_break = None;
                let inlines = std::mem::take(&mut self.inlines);
                // When a list item's first block is a heading, its marker
                // belongs to that heading, not a later empty Item block.
                // A subsequent heading in the same item has no marker.
                let marker = self.marker.take();
                self.push_block(Kind::Heading { level: level as usize, inlines, marker });
            }
            TagEnd::BlockQuote(_) => {
                self.flush();
                self.quote = self.quote.saturating_sub(1);
            }
            TagEnd::CodeBlock => {
                if let Some((language, mut text)) = self.code.take() {
                    text.truncate(text.trim_end_matches('\n').len());
                    self.push_block(Kind::Code { language, text });
                }
            }
            TagEnd::List(_) => {
                self.flush();
                self.lists.pop();
            }
            TagEnd::Emphasis => self.italic = self.italic.saturating_sub(1),
            TagEnd::Strong => self.bold = self.bold.saturating_sub(1),
            TagEnd::Strikethrough => self.strike = self.strike.saturating_sub(1),
            TagEnd::Link => self.link = None,
            TagEnd::Image => {
                if let Some((url, alt)) = self.image.take() {
                    // 表と見出しの中では分けずに、代わりの文字をその場に置く。
                    if self.table.is_some() || self.heading {
                        self.inline_image(url, alt);
                    } else {
                        self.flush();
                        self.push_block(Kind::Image { alt, url });
                    }
                }
            }
            TagEnd::TableCell => {
                self.soft_break = None;
                let cell = std::mem::take(&mut self.inlines);
                if let Some(row) = self.table.as_mut().and_then(|t| t.1.last_mut()) {
                    row.push(cell);
                }
            }
            TagEnd::Table => {
                if let Some((align, rows)) = self.table.take() {
                    self.push_block(Kind::Table { align, rows });
                }
            }
            _ => {}
        }
    }
}

impl Builder {
    fn html_text(&mut self, html: &str) {
        self.text(&strip_html(html), false);
    }
}

/// Display-only HTML extraction. Tags/comments never become active markup or
/// network requests. Raw source whitespace folds, explicit BR remains a break.
fn strip_html(html: &str) -> String {
    fn append_text(out: &mut String, pending: &mut bool, text: &str) {
        for c in text.chars() {
            if c.is_ascii_whitespace() {
                *pending = true;
            } else {
                if *pending && !out.is_empty() && !out.ends_with('\n') {
                    out.push(' ');
                }
                *pending = false;
                out.push(c);
            }
        }
    }

    let mut out = String::new();
    let mut pending = false;
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        append_text(&mut out, &mut pending, &rest[..start]);
        let tag = &rest[start..];
        // A literal less-than (including an incomplete bare "<") is text,
        // not an HTML tag. Do not let a later apostrophe hide the block.
        let after = &tag.as_bytes()[1..];
        let looks_like_tag = after.first().is_some_and(|b|
            b.is_ascii_alphabetic() || matches!(b, b'!' | b'?')
                || (*b == b'/' && after.get(1).is_some_and(u8::is_ascii_alphabetic)));
        if !looks_like_tag {
            append_text(&mut out, &mut pending, "<");
            rest = &tag[1..];
            continue;
        }
        let end = if tag.starts_with("<!--") {
            tag.find("-->").map(|i| i + 3)
        } else {
            // Ignore a > inside single/double quoted attributes.
            let mut quote = None;
            tag.char_indices().skip(1).find_map(|(i, c)| {
                if let Some(active) = quote {
                    if c == active { quote = None; }
                } else if matches!(c, '\'' | '"') {
                    quote = Some(c);
                } else if c == '>' {
                    return Some(i + 1);
                }
                None
            })
        };
        let Some(end) = end else { rest = ""; break; };
        let name = tag[1..end].split(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>').next();
        if name.is_some_and(|name| name.eq_ignore_ascii_case("br")) {
            pending = false;
            out.push('\n');
        }
        rest = &tag[end..];
    }
    append_text(&mut out, &mut pending, rest);
    out.replace("&lt;", "<").replace("&gt;", ">").replace("&nbsp;", " ").replace("&amp;", "&")
}

pub fn parse(text: &str) -> Vec<Block> {
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut builder = Builder::default();
    for event in Parser::new_ext(text, options) {
        match event {
            Event::Start(tag) => builder.start(tag),
            Event::End(tag) => builder.end(tag),
            Event::Text(text) => builder.text(&text, false),
            Event::Code(code) => builder.text(&code, true),
            Event::Html(html) | Event::InlineHtml(html) => match &mut builder.html {
                Some(block) => block.push_str(&html),
                None => builder.html_text(&html),
            },
            Event::SoftBreak => builder.soft_break(),
            Event::HardBreak => builder.text("\n", false),
            Event::Rule => {
                builder.flush();
                builder.push_block(Kind::Rule);
            }
            Event::TaskListMarker(done) => builder.marker = Some(Marker::Task(done)),
            _ => {}
        }
    }
    builder.flush();
    builder.blocks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(inlines: &Inlines) -> String {
        inlines.iter().map(|s| s.text.as_str()).collect()
    }

    #[test]
    fn lists_keep_numbers_depth_and_tasks() {
        let blocks = parse("3. a\n4. b\n   - [ ] c\n\n   続き\n");
        let items: Vec<(usize, Marker, String)> = blocks
            .iter()
            .filter_map(|b| match &b.kind {
                Kind::Item { marker, inlines } => Some((b.depth, *marker, plain(inlines))),
                _ => None,
            })
            .collect();
        assert_eq!(
            items,
            [
                (1, Marker::Number(3), "a".to_owned()),
                (1, Marker::Number(4), "b".to_owned()),
                (2, Marker::Task(false), "c".to_owned()),
                (1, Marker::None, "続き".to_owned()),
            ]
        );
    }

    #[test]
    fn list_headings_consume_their_item_marker_once() {
        let blocks = parse("# Top\n\n- ## First\n  - ### Nested\n  - Child\n- Plain\n\n  ## Later\n\n3. ### Ordered\n4. Next\n\n- [x] Done\n");
        let summary: Vec<_> = blocks.iter().filter_map(|block| match &block.kind {
            Kind::Heading { inlines, marker, .. } => Some((block.depth, *marker, plain(inlines))),
            Kind::Item { inlines, marker } => Some((block.depth, Some(*marker), plain(inlines))),
            _ => None,
        }).collect();
        assert_eq!(summary, [
            (0, None, "Top".to_owned()),
            (1, Some(Marker::Bullet), "First".to_owned()),
            (2, Some(Marker::Bullet), "Nested".to_owned()),
            (2, Some(Marker::Bullet), "Child".to_owned()),
            (1, Some(Marker::Bullet), "Plain".to_owned()),
            (1, None, "Later".to_owned()),
            (1, Some(Marker::Number(3)), "Ordered".to_owned()),
            (1, Some(Marker::Number(4)), "Next".to_owned()),
            (1, Some(Marker::Task(true)), "Done".to_owned()),
        ]);
        assert!(!blocks.iter().any(|block| matches!(&block.kind, Kind::Item { inlines, .. } if inlines.is_empty())));
    }

    #[test]
    fn heading_after_task_and_first_child_setext_keep_distinct_markers() {
        let blocks = parse("- [x] Done\n\n  ## Follow-up\n\n- Setext\n  ======\n- Next\n");
        let summary: Vec<_> = blocks.iter().map(|block| match &block.kind {
            Kind::Heading { level, inlines, marker } => (block.depth, Some(*level), *marker, plain(inlines)),
            Kind::Item { inlines, marker } => (block.depth, None, Some(*marker), plain(inlines)),
            other => panic!("unexpected block: {other:?}"),
        }).collect();
        assert_eq!(summary, [
            (1, None, Some(Marker::Task(true)), "Done".to_owned()),
            (1, Some(2), None, "Follow-up".to_owned()),
            (1, Some(1), Some(Marker::Bullet), "Setext".to_owned()),
            (1, None, Some(Marker::Bullet), "Next".to_owned()),
        ]);
    }

    #[test]
    fn japanese_lines_join_without_spaces() {
        let blocks = parse("日本語の\n文章\nand\nwords\n");
        assert!(matches!(&blocks[0].kind, Kind::Paragraph(i) if plain(i) == "日本語の文章 and words"));
    }

    #[test]
    fn audit_bare_less_than_preserves_html_block_text() {
        let blocks = parse("<p>\nUse it when a < b, but don't overdo it.\nMore text\n</p>");
        assert!(matches!(&blocks[0].kind, Kind::Paragraph(i) if plain(i) ==
            "Use it when a < b, but don't overdo it. More text"), "{blocks:?}");
        assert_eq!(strip_html("a < b</p>"), "a < b");
        assert_eq!(strip_html("a <"), "a <");
        assert_eq!(strip_html("a < 3 and <中文</p>"), "a < 3 and <中文");
        assert_eq!(strip_html("a<!-- hidden"), "a");
    }

    #[test]
    fn audit_cjk_soft_break_skips_inline_format_tags() {
        for (source, expected) in [
            ("これは\n**重要**です", "これは重要です"),
            ("これは\n*重要*です", "これは重要です"),
            ("これは\n[重要](https://example.org/)です", "これは重要です"),
            ("これは\n\u{60}重要\u{60}です", "これは重要です"),
            ("本当ですか？\nはい", "本当ですか？はい"),
            ("日本語\n（例）", "日本語（例）"),
            ("hello\n**world**", "hello world"),
            ("안녕하세요\n**반갑습니다**", "안녕하세요 반갑습니다"),
        ] {
            let blocks = parse(source);
            assert!(matches!(&blocks[0].kind, Kind::Paragraph(i) if plain(i) == expected), "{source:?}: {blocks:?}");
        }
        let blocks = parse("hello\n[world](https://example.org/)");
        assert!(matches!(&blocks[0].kind, Kind::Paragraph(i) if i[0].text == "hello " && i[0].link.is_none()
            && i[1].text == "world" && i[1].link.as_deref() == Some("https://example.org/")));
    }

    #[test]
    fn korean_soft_break_keeps_word_spacing() {
        let blocks = parse("안녕하세요\n반갑습니다\n");
        assert!(matches!(&blocks[0].kind, Kind::Paragraph(i) if plain(i) == "안녕하세요 반갑습니다"));
    }

    #[test]
    fn multiline_html_folds_source_lines_but_keeps_explicit_breaks() {
        let html = "<div>\nA fast editor\nfor everyone<br>\n<img\n src=\"test>hidden.png\">\nnext<br/>\n</div>\n";
        let blocks = parse(html);
        assert!(matches!(&blocks[0].kind, Kind::Paragraph(i) if plain(i) == "A fast editor for everyone\nnext\n"));
        assert_eq!(strip_html("a<!--\nsecret\n--> b"), "a b");
        assert_eq!(strip_html("a<bravo>b"), "ab");
    }

    #[test]
    fn image_display_shortening_preserves_short_text_and_utf8_boundaries() {
        assert_eq!(image_label("図", "picture.png"), "図");
        assert_eq!(image_label("", "画像.png"), "画像.png");
        assert_eq!(image_url_label("https://example.invalid/image.png"), "https://example.invalid/image.png");
        assert_eq!(image_url_label("data:image/png;base64,AA=="), "data:…");
        assert_eq!(image_url_label("DATA:image/png;base64,AA=="), "data:…");
        let long = "図🙂".repeat(60);
        let expected = format!("{}…", "図🙂".repeat(48));
        assert_eq!(image_label(&long, "image.png"), expected);
        assert_eq!(image_url_label(&long), expected);
        assert_eq!(short_image_text(&"図".repeat(MAX_IMAGE_TEXT_PREFIX)).chars().count(), MAX_IMAGE_TEXT_PREFIX);
    }

    #[test]
    fn inline_image_display_does_not_replace_anchor_text_or_link_target() {
        let data = "data:image/png;base64,AA==";
        let long_alt = "図🙂".repeat(60);
        let markdown = format!("| icon |\n| --- |\n| ![]({data}) |\n\n# Picture ![{long_alt}](picture.png)\n\n| link |\n| --- |\n| [![{long_alt}](picture.png)](https://example.invalid/) |");
        let blocks = parse(&markdown);
        assert!(matches!(&blocks[0].kind, Kind::Table { rows, .. } if
            rows[1][0][0].text == data && rows[1][0][0].display_text() == "data:…"));
        assert!(matches!(&blocks[1].kind, Kind::Heading { inlines, .. } if
            plain(inlines) == format!("Picture {long_alt}")
            && inlines.iter().any(|s| s.text == long_alt && s.display_text().ends_with('…'))));
        assert!(matches!(&blocks[2].kind, Kind::Table { rows, .. } if
            rows[1][0][0].text == long_alt
            && rows[1][0][0].display_text().ends_with('…')
            && rows[1][0][0].link.as_deref() == Some("https://example.invalid/")));
        let blocks = parse(&format!("![]({data})"));
        assert!(matches!(&blocks[0].kind, Kind::Image { alt, url } if alt.is_empty() && url == data));
    }

    #[test]
    fn comments_breaks_and_images_inside_blocks() {
        let blocks = parse("<!--\n隠す\n-->\n\na<br>b\n\n| x |\n|---|\n| ![絵](a.png) |\n\n# 題 ![印](b.png)\n");
        assert_eq!(blocks.len(), 3, "{blocks:?}");
        assert!(matches!(&blocks[0].kind, Kind::Paragraph(i) if plain(i) == "a\nb"));
        assert!(matches!(&blocks[1].kind, Kind::Table { rows, .. } if plain(&rows[1][0]) == "絵"));
        assert!(matches!(&blocks[2].kind, Kind::Heading { inlines, .. } if plain(inlines) == "題 印"));
    }

    #[test]
    fn styles_links_html_and_quotes() {
        let blocks = parse("> **太** *斜* ~~消~~ [先](u) `c`\n\n<!-- 隠す -->\n\n<div>中</div>\n");
        assert_eq!(blocks[0].quote, 1);
        let Kind::Paragraph(inlines) = &blocks[0].kind else { panic!() };
        assert!(inlines.iter().any(|s| s.text == "太" && s.style.bold));
        assert!(inlines.iter().any(|s| s.text == "斜" && s.style.italic));
        assert!(inlines.iter().any(|s| s.text == "消" && s.style.strike));
        assert!(inlines.iter().any(|s| s.link.as_deref() == Some("u")));
        assert!(inlines.iter().any(|s| s.text == "c" && s.style.code));
        assert_eq!(blocks.len(), 2);
        assert!(matches!(&blocks[1].kind, Kind::Paragraph(i) if plain(i) == "中"));
        assert_eq!(strip_html("a<br/>b &amp;lt;"), "a\nb &lt;");
    }
}
