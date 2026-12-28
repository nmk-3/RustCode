//! プラグインの画面の `markdown` 部品。サイドバーの幅に合わせた小さな描画。
//!
//! 画像は読み込まない。リンクは http(s) と mailto だけで、押したあと行き先を見せて確認する
//! (通信の権限がないプラグインが、リンクの URL に内容を入れて送らせないように)。
use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use eframe::egui::epaint::text::LayoutJob;
use eframe::egui::{self, FontId, Frame, Margin, OpenUrl, RichText, Stroke, vec2};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

use super::widgets;
use crate::editor::code_job;
use crate::i18n::t;
use crate::theme::{self, Theme};

#[derive(Clone, Default, Debug, PartialEq)]
pub(crate) struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
    pub link: Option<Arc<str>>,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Block {
    /// `heading` は 0 が本文。`marker` は箇条書きの印。
    Text { spans: Vec<Span>, heading: u8, depth: usize, marker: Option<String>, quote: bool },
    Code { language: String, text: String },
    Table(Vec<Vec<String>>),
    Rule,
}

/// 解析した結果(コードは色付け済み)。本文が変わるまで使い回す。
struct Parsed {
    hash: u64,
    blocks: Vec<Block>,
    code: Vec<Option<LayoutJob>>,
}

#[derive(Default)]
struct Builder {
    blocks: Vec<Block>,
    spans: Vec<Span>,
    style: Span,
    heading: u8,
    /// 箇条書きの入れ子。番号付きなら次の番号。
    lists: Vec<Option<u64>>,
    marker: Option<String>,
    quote: usize,
}

impl Builder {
    fn flush(&mut self) {
        let marker = self.marker.take();
        if self.spans.is_empty() && marker.is_none() {
            return;
        }
        self.blocks.push(Block::Text {
            spans: std::mem::take(&mut self.spans),
            heading: self.heading,
            depth: self.lists.len(),
            marker,
            quote: self.quote > 0,
        });
    }

    fn push(&mut self, text: &str, code: bool) {
        let style = &self.style;
        let code = code || style.code;
        if let Some(last) = self.spans.last_mut()
            && last.bold == style.bold && last.italic == style.italic
            && last.strike == style.strike && last.code == code && last.link == style.link
        {
            last.text.push_str(text);
        } else {
            self.spans.push(Span { text: text.to_owned(), code, ..style.clone() });
        }
    }
}

pub(crate) fn parse(text: &str) -> Vec<Block> {
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut b = Builder::default();
    // A reference link may appear in several blocks. Keep one destination per widget,
    // rather than one long string per occurrence (or per style change within a link).
    let mut destinations = HashSet::<Arc<str>>::new();
    let mut code: Option<(String, String)> = None;
    let mut table: Option<Vec<Vec<String>>> = None;
    for event in Parser::new_ext(text, options) {
        // 表の中は文字だけを集める。
        if let Some(rows) = &mut table {
            match event {
                Event::Start(Tag::TableHead | Tag::TableRow) => rows.push(Vec::new()),
                Event::Start(Tag::TableCell) => {
                    if let Some(row) = rows.last_mut() {
                        row.push(String::new());
                    }
                }
                Event::Text(t) | Event::Code(t) => {
                    if let Some(cell) = rows.last_mut().and_then(|r| r.last_mut()) {
                        cell.push_str(&t);
                    }
                }
                Event::End(TagEnd::Table) => b.blocks.push(Block::Table(table.take().unwrap_or_default())),
                _ => {}
            }
            continue;
        }
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                b.flush();
                b.heading = level as u8;
            }
            Event::End(TagEnd::Heading(_)) => {
                b.flush();
                b.heading = 0;
            }
            Event::Start(Tag::List(start)) => {
                b.flush();
                b.lists.push(start);
            }
            Event::End(TagEnd::List(_)) => {
                b.flush();
                b.lists.pop();
            }
            Event::Start(Tag::Item) => {
                b.flush();
                b.marker = Some(match b.lists.last_mut() {
                    Some(Some(number)) => {
                        *number += 1;
                        format!("{}.", *number - 1)
                    }
                    _ => "•".to_owned(),
                });
            }
            Event::TaskListMarker(done) => b.marker = Some(if done { "☑" } else { "☐" }.to_owned()),
            Event::Start(Tag::BlockQuote(_)) => {
                b.flush();
                b.quote += 1;
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                b.flush();
                b.quote = b.quote.saturating_sub(1);
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                b.flush();
                let language = match kind {
                    CodeBlockKind::Fenced(info) => info.split([' ', ',']).next().unwrap_or("").to_owned(),
                    CodeBlockKind::Indented => String::new(),
                };
                code = Some((language, String::new()));
            }
            Event::End(TagEnd::CodeBlock) => {
                if let Some((language, text)) = code.take() {
                    b.blocks.push(Block::Code { language, text: text.trim_end_matches('\n').to_owned() });
                }
            }
            Event::Start(Tag::Table(_)) => {
                b.flush();
                table = Some(Vec::new());
            }
            Event::Start(Tag::Strong) => b.style.bold = true,
            Event::End(TagEnd::Strong) => b.style.bold = false,
            Event::Start(Tag::Emphasis) => b.style.italic = true,
            Event::End(TagEnd::Emphasis) => b.style.italic = false,
            Event::Start(Tag::Strikethrough) => b.style.strike = true,
            Event::End(TagEnd::Strikethrough) => b.style.strike = false,
            Event::Start(Tag::Link { dest_url, .. }) => {
                let url: &str = &dest_url;
                let shared = destinations.get(url).cloned().unwrap_or_else(|| {
                    let owned = Arc::<str>::from(url);
                    destinations.insert(Arc::clone(&owned));
                    owned
                });
                b.style.link = Some(shared);
            }
            Event::End(TagEnd::Link) => b.style.link = None,
            Event::End(TagEnd::Paragraph | TagEnd::Item) => b.flush(),
            Event::Text(t) => match &mut code {
                Some((_, text)) => text.push_str(&t),
                None => b.push(&t, false),
            },
            Event::Code(t) => b.push(&t, true),
            Event::Html(t) | Event::InlineHtml(t) => b.push(&t, false),
            Event::SoftBreak => b.push(" ", false),
            Event::HardBreak => b.push("\n", false),
            Event::Rule => {
                b.flush();
                b.blocks.push(Block::Rule);
            }
            _ => {}
        }
    }
    b.flush();
    b.blocks
}

/// 開いてよいリンク。
pub(crate) fn openable(url: &str) -> bool {
    ["http://", "https://", "mailto:"].iter().any(|s| url.starts_with(s))
}

fn parsed(ui: &egui::Ui, theme: &Theme, id: egui::Id, text: &str) -> Arc<Parsed> {
    let mut hasher = DefaultHasher::new();
    (text, theme.syntax_key(), theme.text).hash(&mut hasher);
    let hash = hasher.finish();
    if let Some(cached) = ui.data(|d| d.get_temp::<Arc<Parsed>>(id))
        && cached.hash == hash
    {
        return cached;
    }
    let blocks = parse(text);
    let code = blocks
        .iter()
        .map(|block| match block {
            Block::Code { language, text } => {
                Some(code_job(language, text, theme.syntax_key(), theme.text, FontId::monospace(12.0)))
            }
            _ => None,
        })
        .collect();
    let value = Arc::new(Parsed { hash, blocks, code });
    ui.data_mut(|d| d.insert_temp(id, value.clone()));
    value
}

fn spans_ui(ui: &mut egui::Ui, theme: &Theme, spans: &[Span], size: f32, heading: bool, dim: bool, id: egui::Id) {
    ui.spacing_mut().item_spacing.x = 0.0;
    for span in spans {
        let mut text = RichText::new(&span.text).size(size);
        if span.bold || heading {
            text = text.font(theme::semibold(ui.ctx(), size));
        }
        if span.code {
            text = text.monospace().background_color(theme.raised(theme.side_bar, 0.1));
        }
        if span.italic {
            text = text.italics();
        }
        if span.strike {
            text = text.strikethrough();
        }
        if dim {
            text = text.color(theme.text_dim);
        }
        match &span.link {
            Some(url) => {
                if ui.add(egui::Link::new(text)).on_hover_text(url.as_ref()).clicked() {
                    ui.data_mut(|d| d.insert_temp(id, url.clone()));
                }
            }
            None => {
                ui.add(egui::Label::new(text).wrap());
            }
        }
    }
}

/// `id` は部品ごとに違う値。
pub(crate) fn show(ui: &mut egui::Ui, theme: &Theme, id: egui::Id, text: &str) {
    let parsed = parsed(ui, theme, id.with("parsed"), text);
    let link_id = id.with("link");
    for (i, block) in parsed.blocks.iter().enumerate() {
        match block {
            Block::Text { spans, heading, depth, marker, quote } => {
                let size = match heading {
                    0 => 13.0,
                    1 => 18.0,
                    2 => 16.0,
                    _ => 14.0,
                };
                ui.horizontal_top(|ui| {
                    if *quote {
                        let (rect, _) = ui.allocate_exact_size(vec2(3.0, 16.0), egui::Sense::hover());
                        ui.painter().rect_filled(rect, 1.0, theme.accent.gamma_multiply(0.55));
                        ui.add_space(8.0);
                    }
                    let indent = depth.saturating_sub(usize::from(marker.is_some()));
                    ui.add_space(indent as f32 * 16.0);
                    if let Some(marker) = marker {
                        ui.add_sized(vec2(18.0, 16.0), egui::Label::new(RichText::new(marker).color(theme.text_dim)));
                    }
                    ui.horizontal_wrapped(|ui| {
                        spans_ui(ui, theme, spans, size, *heading > 0, *quote, link_id);
                    });
                });
            }
            Block::Code { .. } => {
                let Some(Some(job)) = parsed.code.get(i) else { continue };
                Frame::new()
                    .fill(theme.raised(theme.side_bar, 0.06))
                    .stroke(Stroke::new(1.0, theme.border))
                    .corner_radius(4.0)
                    .inner_margin(Margin::symmetric(8, 6))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        egui::ScrollArea::horizontal().id_salt((id, "code", i)).show(ui, |ui| {
                            ui.add(egui::Label::new(job.clone()).extend().selectable(true));
                        });
                    });
            }
            Block::Table(rows) => {
                egui::ScrollArea::horizontal().id_salt((id, "table", i)).show(ui, |ui| {
                    egui::Grid::new((id, "grid", i)).striped(true).show(ui, |ui| {
                        for (r, row) in rows.iter().enumerate() {
                            for cell in row {
                                let mut text = RichText::new(cell);
                                if r == 0 {
                                    text = text.font(theme::semibold(ui.ctx(), 13.0));
                                }
                                ui.add(egui::Label::new(text).extend());
                            }
                            ui.end_row();
                        }
                    });
                });
            }
            Block::Rule => widgets::divider(ui, theme),
        }
    }
    // 押されたリンクの確認。
    if let Some(url) = ui.data(|d| d.get_temp::<Arc<str>>(link_id)) {
        let mut close = false;
        let modal = egui::Modal::new(link_id.with("confirm"))
            .frame(theme.popup_frame().inner_margin(16.0))
            .backdrop_color(theme.modal_backdrop())
            .show(ui.ctx(), |ui| {
                ui.set_width((ui.ctx().content_rect().width() - 48.0).clamp(180.0, 480.0));
                let usable = openable(&url);
                let question =
                    if usable { t("Open this plugin link in your browser?") } else { t("This link cannot be opened.") };
                ui.add(egui::Label::new(&*question).wrap());
                let available = ui.ctx().content_rect().height();
                egui::ScrollArea::vertical()
                    .id_salt(link_id.with("url"))
                    .max_height((available - 160.0).clamp(24.0, 240.0))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(url.as_ref()).monospace().small()).wrap().selectable(true));
                    });
                ui.horizontal(|ui| {
                    if usable && ui.button(t("Open")).clicked() {
                        ui.ctx().open_url(OpenUrl::new_tab(url.as_ref()));
                        close = true;
                    }
                    close |= ui.button(t("Close")).clicked();
                });
            });
        if close || modal.should_close() {
            ui.data_mut(|d| d.remove::<Arc<str>>(link_id));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(block: &Block) -> String {
        match block {
            Block::Text { spans, .. } => spans.iter().map(|s| s.text.as_str()).collect(),
            _ => String::new(),
        }
    }

    #[test]
    fn audit_long_link_dialog_buttons_are_visible_and_clickable() {
        let ctx = egui::Context::default();
        let theme = Theme::dark();
        let id = egui::Id::unique("audit-link");
        let link_id = id.with("link");
        let url: Arc<str> = format!("https://example.org/?q={}", "Japanese日本語".repeat(1400)).into();
        ctx.data_mut(|d| d.insert_temp(link_id, url.clone()));
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(640.0, 400.0));
        fn find_text(shape: &egui::Shape, want: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(t) if t.galley.text() == want => Some(t.pos + t.galley.rect.center().to_vec2()),
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|s| find_text(s, want)),
                _ => None,
            }
        }
        let frame = |events| {
            let mut output = ctx.run_ui(egui::RawInput {
                screen_rect: Some(screen), focused: true, events, ..Default::default()
            }, |ui| show(ui, &theme, id, "plain"));
            output.textures_delta.clear();
            output
        };
        frame(Vec::new());
        frame(Vec::new());
        let out = frame(Vec::new());
        let find = |label: &str| out.shapes.iter().rev().find_map(|s|
            find_text(&s.shape, label).filter(|p| screen.contains(*p) && s.clip_rect.contains(*p)));
        assert!(find("Open").is_some(), "Open is outside visible clip");
        let close = find("Close").expect("Close is outside visible clip");
        for pressed in [true, false] {
            frame(vec![egui::Event::PointerMoved(close), egui::Event::PointerButton {
                pos: close, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
            }]);
        }
        assert!(ctx.data(|d| d.get_temp::<Arc<str>>(link_id)).is_none(), "visible Close did not dismiss");
        ctx.data_mut(|d| d.insert_temp(link_id, url.clone()));
        frame(Vec::new());
        frame(Vec::new());
        let out = frame(Vec::new());
        let open = out.shapes.iter().rev().find_map(|s|
            find_text(&s.shape, "Open").filter(|p| screen.contains(*p) && s.clip_rect.contains(*p))).unwrap();
        let mut commands = Vec::new();
        for pressed in [true, false] {
            commands.extend(frame(vec![egui::Event::PointerMoved(open), egui::Event::PointerButton {
                pos: open, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
            }]).platform_output.commands);
        }
        assert_eq!(commands.iter().filter(|command| matches!(command,
            egui::OutputCommand::OpenUrl(opened) if opened.url == url.as_ref())).count(), 1);
        assert!(ctx.data(|d| d.get_temp::<Arc<str>>(link_id)).is_none(), "Open must dismiss only after confirmation");
    }

    #[test]
    fn formatted_link_spans_share_one_destination() {
        let blocks = parse("[plain **bold** *italic*][manual]\n\n[again][manual]\n\n[manual]: https://example.org/");
        let Block::Text { spans, .. } = &blocks[0] else { panic!("expected text") };
        assert!(spans.len() >= 3);
        let link = spans[0].link.as_ref().unwrap();
        assert!(spans.iter().all(|span| Arc::ptr_eq(link, span.link.as_ref().unwrap())));
        let Block::Text { spans: again, .. } = &blocks[1] else { panic!("expected reference link") };
        assert!(Arc::ptr_eq(link, again[0].link.as_ref().unwrap()));
    }

    #[test]
    fn blocks_keep_structure_and_links() {
        let blocks = parse(
            "# 見出し\n\n本文 **太字** [先](https://example.com)\n\n1. 一\n2. 二\n\n> 引用\n\n```rs\nfn a() {}\n```\n\n|a|b|\n|-|-|\n|1|2|\n\n---\n",
        );
        assert!(matches!(&blocks[0], Block::Text { heading: 1, .. }));
        let Block::Text { spans, .. } = &blocks[1] else { panic!("{blocks:?}") };
        assert!(spans.iter().any(|s| s.bold && s.text == "太字"));
        assert_eq!(spans.last().unwrap().link.as_deref(), Some("https://example.com"));
        assert!(matches!(&blocks[2], Block::Text { marker: Some(m), depth: 1, .. } if m == "1."));
        assert!(matches!(&blocks[3], Block::Text { marker: Some(m), .. } if m == "2."));
        assert!(matches!(&blocks[4], Block::Text { quote: true, .. }));
        assert_eq!(texts(&blocks[4]), "引用");
        assert_eq!(blocks[5], Block::Code { language: "rs".into(), text: "fn a() {}".into() });
        assert_eq!(blocks[6], Block::Table(vec![vec!["a".into(), "b".into()], vec!["1".into(), "2".into()]]));
        assert_eq!(blocks[7], Block::Rule);
        assert!(openable("https://x") && !openable("file:///c:/a.exe") && !openable("command:x"));
    }
}
