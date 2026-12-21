//! Markdown を、描画しやすいブロックの並びにする。
use pulldown_cmark::{Alignment, CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
}

/// 同じ書式で続く文字列。
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Span {
    pub text: String,
    pub style: Style,
    pub link: Option<String>,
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
    Heading { level: usize, inlines: Inlines },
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
}

impl Builder {
    fn push_block(&mut self, kind: Kind) {
        self.blocks.push(Block { quote: self.quote, depth: self.lists.len(), kind });
    }

    /// ためた文字を段落か項目にする。
    fn flush(&mut self) {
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
        let style = Style { bold: self.bold > 0, italic: self.italic > 0, strike: self.strike > 0, code };
        match self.inlines.last_mut() {
            Some(last) if last.style == style && last.link == self.link => last.text.push_str(text),
            _ => self.inlines.push(Span { text: text.to_owned(), style, link: self.link.clone() }),
        }
    }

    /// 段落の中の改行。日本語どうしの間には空白を入れない。
    fn soft_break(&mut self, next: Option<char>) {
        let previous = self.inlines.last().and_then(|s| s.text.chars().next_back());
        let wide = |c: Option<char>| c.is_some_and(|c| c >= '\u{2E80}');
        if !(wide(previous) && wide(next)) {
            self.text(" ", false);
        }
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
                    for line in strip_comments(&html).split_inclusive('\n') {
                        self.html_text(line);
                    }
                }
                self.flush();
            }
            TagEnd::Heading(level) => {
                self.heading = false;
                let inlines = std::mem::take(&mut self.inlines);
                self.push_block(Kind::Heading { level: level as usize, inlines });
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
                        self.text(if alt.is_empty() { &url } else { &alt }, false);
                    } else {
                        self.flush();
                        self.push_block(Kind::Image { alt, url });
                    }
                }
            }
            TagEnd::TableCell => {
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
        let text = strip_html(html);
        // `<br>` だけなら改行。
        if text == "\n" && !html.ends_with('\n') {
            self.text("\n", false);
        } else if !text.trim().is_empty() || text == "\n" {
            self.text(text.trim_end_matches('\n'), false);
        }
    }
}

/// コメントは複数の行にまたがるので、先に取り除く。閉じていなければ最後まで。
fn strip_comments(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        rest = rest[start..].find("-->").map_or("", |end| &rest[start + end + 3..]);
    }
    out.push_str(rest);
    out
}

/// HTML はタグを除いて文字だけにする。`<br>` は改行。
fn strip_html(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let tag = &rest[start..];
        let end = if tag.starts_with("<!--") {
            tag.find("-->").map(|i| i + 3)
        } else {
            tag.find('>').map(|i| i + 1)
        };
        let Some(end) = end else {
            rest = "";
            break;
        };
        if tag.get(1..3).is_some_and(|name| name.eq_ignore_ascii_case("br"))
            && !tag[3..].starts_with(|c: char| c.is_ascii_alphanumeric())
        {
            out.push('\n');
        }
        rest = &tag[end..];
    }
    out.push_str(rest);
    out.replace("&lt;", "<").replace("&gt;", ">").replace("&nbsp;", " ").replace("&amp;", "&")
}

pub fn parse(text: &str) -> Vec<Block> {
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut builder = Builder::default();
    let mut events = Parser::new_ext(text, options).peekable();
    while let Some(event) = events.next() {
        match event {
            Event::Start(tag) => builder.start(tag),
            Event::End(tag) => builder.end(tag),
            Event::Text(text) => builder.text(&text, false),
            Event::Code(code) => builder.text(&code, true),
            Event::Html(html) | Event::InlineHtml(html) => match &mut builder.html {
                Some(block) => block.push_str(&html),
                None => builder.html_text(&html),
            },
            Event::SoftBreak => {
                let next = match events.peek() {
                    Some(Event::Text(t)) => t.chars().next(),
                    _ => None,
                };
                builder.soft_break(next);
            }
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
    fn japanese_lines_join_without_spaces() {
        let blocks = parse("日本語の\n文章\nand\nwords\n");
        assert!(matches!(&blocks[0].kind, Kind::Paragraph(i) if plain(i) == "日本語の文章 and words"));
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
