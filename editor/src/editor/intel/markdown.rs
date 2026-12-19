//! ホバーや候補の説明に使う、小さな Markdown の表示。
use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{self, FontId, Frame, Stroke};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

use crate::theme::Theme;

/// これより長い説明は切る(描画を軽く保つ)。
const MAX_CHARS: usize = 6000;

#[derive(Debug, PartialEq)]
pub(super) enum Kind {
    Plain,
    Strong,
    Code,
    Link,
}

#[derive(Debug, PartialEq)]
pub(super) enum Block {
    Text { spans: Vec<(String, Kind)>, heading: bool, indent: usize },
    Code(String),
    Rule,
}

/// rustdoc のコード例で隠される行(`# ` で始まる)を除く。
fn visible_code(code: &str, rust: bool) -> String {
    let lines: Vec<&str> = code
        .lines()
        .filter(|line| !(rust && (line.trim_start() == "#" || line.trim_start().starts_with("# "))))
        .collect();
    lines.join("\n")
}

pub(super) fn blocks(source: &str) -> Vec<Block> {
    let end = source.char_indices().nth(MAX_CHARS).map(|(i, _)| i);
    let text = &source[..end.unwrap_or(source.len())];

    let mut blocks = Vec::new();
    let mut spans: Vec<(String, Kind)> = Vec::new();
    let mut heading = false;
    let mut lists: usize = 0;
    let (mut strong, mut link) = (0, 0);
    let mut code: Option<(String, bool)> = None;
    let flush = |spans: &mut Vec<(String, Kind)>, blocks: &mut Vec<Block>, heading, indent| {
        if spans.iter().any(|s| !s.0.trim().is_empty()) {
            blocks.push(Block::Text { spans: std::mem::take(spans), heading, indent });
        }
        spans.clear();
    };
    for event in Parser::new_ext(text, Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH) {
        let indent = lists.saturating_sub(1);
        match event {
            Event::Start(Tag::CodeBlock(kind)) => {
                flush(&mut spans, &mut blocks, heading, indent);
                let language = match &kind {
                    CodeBlockKind::Fenced(language) => language.as_ref(),
                    CodeBlockKind::Indented => "",
                };
                // rustdoc の言語指定なしは Rust。
                let first = language.split(',').next().unwrap_or("").trim();
                let rust = matches!(first, "" | "rust" | "no_run" | "should_panic" | "ignore");
                code = Some((String::new(), rust));
            }
            Event::End(TagEnd::CodeBlock) => {
                if let Some((body, rust)) = code.take() {
                    let body = visible_code(&body, rust);
                    if !body.trim().is_empty() {
                        blocks.push(Block::Code(body));
                    }
                }
            }
            Event::Start(Tag::Heading { .. }) => {
                flush(&mut spans, &mut blocks, heading, indent);
                heading = true;
            }
            Event::End(TagEnd::Heading(_)) => {
                flush(&mut spans, &mut blocks, true, indent);
                heading = false;
            }
            Event::Start(Tag::List(_)) => {
                flush(&mut spans, &mut blocks, heading, indent);
                lists += 1;
            }
            Event::End(TagEnd::List(_)) => {
                flush(&mut spans, &mut blocks, heading, indent);
                lists = lists.saturating_sub(1);
            }
            Event::Start(Tag::Item) => {
                flush(&mut spans, &mut blocks, heading, indent);
                spans.push(("• ".into(), Kind::Plain));
            }
            Event::Start(Tag::Strong) => strong += 1,
            Event::End(TagEnd::Strong) => strong -= 1,
            Event::Start(Tag::Link { .. }) => link += 1,
            Event::End(TagEnd::Link) => link -= 1,
            Event::End(TagEnd::Paragraph | TagEnd::Item | TagEnd::TableRow | TagEnd::TableHead) => {
                flush(&mut spans, &mut blocks, heading, indent);
            }
            Event::End(TagEnd::TableCell) => spans.push(("   ".into(), Kind::Plain)),
            Event::Text(text) => match &mut code {
                Some((body, _)) => body.push_str(&text),
                None => {
                    let kind = if link > 0 {
                        Kind::Link
                    } else if strong > 0 {
                        Kind::Strong
                    } else {
                        Kind::Plain
                    };
                    spans.push((text.into_string(), kind));
                }
            },
            Event::Code(text) => spans.push((text.into_string(), Kind::Code)),
            Event::Html(text) | Event::InlineHtml(text) => spans.push((text.into_string(), Kind::Plain)),
            Event::SoftBreak => spans.push((" ".into(), Kind::Plain)),
            Event::HardBreak => spans.push(("\n".into(), Kind::Plain)),
            Event::Rule => {
                flush(&mut spans, &mut blocks, heading, indent);
                blocks.push(Block::Rule);
            }
            _ => {}
        }
    }
    flush(&mut spans, &mut blocks, heading, 0);
    blocks
}

pub(super) fn show(ui: &mut egui::Ui, theme: &Theme, source: &str, size: f32) {
    let body = FontId::proportional(size);
    for block in blocks(source) {
        match block {
            Block::Rule => {
                ui.separator();
            }
            Block::Code(code) => {
                Frame::new()
                    .fill(theme.editor_bg)
                    .stroke(Stroke::new(1.0, theme.border))
                    .corner_radius(4)
                    .inner_margin(egui::Margin::symmetric(8, 5))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let text = egui::RichText::new(code).font(FontId::monospace(size)).color(theme.text);
                        ui.add(egui::Label::new(text).wrap());
                    });
            }
            Block::Text { spans, heading, indent } => {
                let mut job = LayoutJob::default();
                for (text, kind) in spans {
                    let font_id = match kind {
                        Kind::Code => FontId::monospace(size),
                        _ if heading => FontId::proportional(size + 2.0),
                        _ => body.clone(),
                    };
                    let mut format = TextFormat { font_id, color: theme.text, ..Default::default() };
                    match kind {
                        Kind::Code => format.background = theme.widget_bg,
                        Kind::Link => format.color = theme.info,
                        Kind::Strong => {
                            format.color = if theme.dark { egui::Color32::WHITE } else { egui::Color32::BLACK };
                        }
                        Kind::Plain => {}
                    }
                    job.append(&text, 0.0, format);
                }
                ui.horizontal(|ui| {
                    ui.add_space(indent as f32 * 14.0);
                    ui.add(egui::Label::new(job).wrap());
                });
            }
        }
    }
}
