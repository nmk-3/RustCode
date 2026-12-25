//! 更新完了後の変更履歴。配布された本文を表示専用のデータとして扱う。
use crate::i18n::{t, tf};
use crate::theme::{self, Theme};
use crate::ui::widgets;
use eframe::egui::{self, Align, Layout, RichText, Sense, vec2};
use pulldown_cmark::{Event, HeadingLevel, Parser, Tag, TagEnd};

const MAX_NOTES_BYTES: usize = 64 * 1024;
const MAX_LEGACY_CHARS: usize = 4_096;

#[derive(Debug, PartialEq, Eq)]
struct Row {
    label: String,
    description: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Content {
    summary: Option<[Row; 4]>,
    legacy: String,
}

/// バージョンはパッケージのコンパイル時の値だけを使う。本文の URL は一切起動しない。
pub(super) fn release_url() -> Option<String> {
    official_url(env!("CARGO_PKG_VERSION"))
}

fn official_url(version: &str) -> Option<String> {
    let mut parts = version.split('.');
    for _ in 0..3 {
        let part = parts.next()?;
        let number: u16 = part.parse().ok()?;
        if number.to_string() != part { return None; }
    }
    if parts.next().is_some() { return None; }
    Some(format!("https://github.com/nmk-3/RustCode/releases/tag/v{version}"))
}

fn invisible(c: char) -> bool {
    c.is_control() || matches!(c, '\u{2028}' | '\u{2029}' | '\u{00ad}' | '\u{061c}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
        | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
}

fn plain_field(text: &str, max: usize) -> bool {
    !text.is_empty() && text.len() <= max && text.trim() == text
        && !text.chars().any(|c| invisible(c) || matches!(c, '*' | '\u{0060}' | '[' | ']' | '<' | '>' | '\\'))
}

/// 正規のトップレベル見出しだけを認識し、コードフェンスや引用内の例は無視する。
fn summary_sections(notes: &str) -> [Option<&str>; 2] {
    let mut sections = [None; 2];
    let mut seen = [false; 2];
    let mut previous: Option<(usize, usize)> = None;
    let mut depth = 0usize;
    let mut close = |previous: Option<(usize, usize)>, end| {
        if let Some((language, start)) = previous {
            // 同じ言語の見出しが重複している場合、どちらを使うか推測しない。
            if seen[language] { sections[language] = None; }
            else { sections[language] = notes.get(start..end); }
            seen[language] = true;
        }
    };
    for (event, range) in Parser::new(notes).into_offset_iter() {
        match event {
            Event::Start(Tag::Heading { level, .. }) if depth == 0 => {
                if matches!(level, HeadingLevel::H1 | HeadingLevel::H2 | HeadingLevel::H3) {
                    close(previous.take(), range.start);
                    if level == HeadingLevel::H3 {
                        let line = notes.get(range.start..).and_then(|s| s.lines().next()).unwrap_or("");
                        let language = match line {
                            "### Update summary (en)" => Some(0),
                            "### Update summary (ja)" => Some(1),
                            _ => None,
                        };
                        previous = language.map(|language| (language, range.end));
                    }
                }
                depth += 1;
            }
            Event::Start(_) => depth += 1,
            Event::End(_) => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    close(previous, notes.len());
    sections
}

fn parse_rows(section: &str) -> Option<[Row; 4]> {
    let mut rows = Vec::with_capacity(4);
    for line in section.trim_matches(['\r', '\n']).lines() {
        if rows.len() == 4 { return None; }
        let (label, description) = line.strip_prefix("- **")?.split_once("**: ")?;
        if !plain_field(label, 80) || !plain_field(description, 320) { return None; }
        if rows.iter().any(|row: &Row| row.label == label) { return None; }
        rows.push(Row { label: label.to_owned(), description: description.to_owned() });
    }
    rows.try_into().ok()
}

/// 旧形式や壊れた要約でも、Markdown の制御記号やリンク先を画面に出さない。
/// 最大 4096 文字のプレビューに限定し、完全版は公式リリースへのリンクから読める。
fn legacy_preview(notes: &str) -> String {
    let mut text = String::with_capacity(notes.len().min(4096));
    let mut fenced_code = false;
    for event in Parser::new(notes) {
        match event {
            Event::Start(Tag::CodeBlock(_)) => fenced_code = true,
            Event::End(TagEnd::CodeBlock) => fenced_code = false,
            _ if fenced_code => {},
            Event::Text(value) | Event::Code(value) => text.push_str(&value),
            Event::Start(Tag::Item) => text.push_str("• "),
            Event::End(TagEnd::Paragraph | TagEnd::Item | TagEnd::Heading(_))
                | Event::HardBreak | Event::SoftBreak => text.push('\n'),
            _ => {}
        }
        if text.len() > MAX_LEGACY_CHARS * 4 { break; }
    }
    // 制御文字は方向を変えたり、見た目を偽装したりできない。
    let mut safe = text.chars().filter(|&c| c == '\n' || !invisible(c)).take(MAX_LEGACY_CHARS + 1).collect::<String>();
    if let Some((end, _)) = safe.char_indices().nth(MAX_LEGACY_CHARS) {
        safe.truncate(end);
        safe.push('…');
    }
    safe.trim().to_owned()
}

impl Content {
    pub(super) fn parse(notes: &str, language: &str) -> Self {
        let mut end = notes.len().min(MAX_NOTES_BYTES);
        while !notes.is_char_boundary(end) { end -= 1; }
        let notes = &notes[..end];
        let [en, ja] = summary_sections(notes);
        let japanese = language.split(['-', '_']).next().is_some_and(|id| id.eq_ignore_ascii_case("ja"));
        let summary = if japanese { ja.and_then(parse_rows).or_else(|| en.and_then(parse_rows)) }
            else { en.and_then(parse_rows) };
        let legacy = if summary.is_none() { legacy_preview(notes) } else { String::new() };
        Self { summary, legacy }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    ViewFull,
    Close,
}

pub(super) fn margin(ctx: &egui::Context) -> f32 {
    let rect = ctx.content_rect();
    if rect.width() < 440.0 || rect.height() < 460.0 { 12.0 } else { 23.0 }
}

pub(super) fn width(ctx: &egui::Context) -> f32 {
    (ctx.content_rect().width() - 2.0 * margin(ctx) - 24.0).clamp(1.0, 552.0)
}

fn divider(ui: &mut egui::Ui, color: egui::Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(rect.x_range(), rect.center().y, egui::Stroke::new(1.0, color));
}

fn summary_rows(ui: &mut egui::Ui, theme: &Theme, rows: &[Row; 4], compact: bool) {
    let primary = theme::ensure_contrast(theme.text, theme.popup_bg, 10.0);
    let secondary = theme::ensure_contrast(theme::mix(theme.text_dim, theme.text, 0.20), theme.popup_bg, 5.0);
    let dot = theme::ensure_contrast(theme::mix(ui.visuals().hyperlink_color, theme.text_dim, 0.38), theme.popup_bg, 3.0);
    let row_padding = if compact { 6.0 } else { 10.0 };
    ui.add_space(if compact { 3.0 } else { 6.0 });
    for (index, row) in rows.iter().enumerate() {
        ui.add_space(row_padding);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 9.0;
            let (rect, _) = ui.allocate_exact_size(vec2(10.0, 19.0), Sense::hover());
            ui.painter().circle_filled(rect.center(), 2.8, dot);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                let font = theme::semibold(ui.ctx(), if compact { 14.5 } else { 16.0 });
                ui.add(egui::Label::new(RichText::new(&row.label).font(font).color(primary)).wrap());
                ui.add(egui::Label::new(RichText::new(&row.description).size(13.5).color(secondary)).wrap());
            });
        });
        ui.add_space(row_padding);
        if index + 1 < rows.len() {
            egui::Frame::new().inner_margin(egui::Margin { left: 19, ..Default::default() })
                .show(ui, |ui| divider(ui, theme::mix(theme.popup_bg, theme.border_strong(), 0.55)));
        }
    }
    ui.add_space(if compact { 5.0 } else { 12.0 });
}

/// フッターは実際に折り返した文字の高さから計算する。左右の領域は重ならない。
struct FooterPlan {
    available: f32,
    button_width: f32,
    button_height: f32,
    link_width: f32,
    link: Option<std::sync::Arc<egui::Galley>>,
    inline: bool,
    row_height: f32,
}

impl FooterPlan {
    fn new(ui: &egui::Ui, link: Option<&str>, close: &str, theme: &Theme) -> Self {
        let available = ui.available_width().max(1.0);
        let button_font = theme::Scale::Body.font(ui.ctx());
        let button_width = (ui.painter().layout_no_wrap(close.to_owned(), button_font.clone(), theme.text)
            .size().x + 16.0).max(60.0).min(available);
        let mut button_job = egui::text::LayoutJob::simple(close.to_owned(), button_font, theme.text,
            (button_width - 16.0).max(1.0));
        button_job.wrap.max_rows = 2;
        let button_height = (ui.painter().layout_job(button_job).size().y + 4.0).max(24.0);
        let inline_width = (available - button_width - 10.0).max(1.0);
        let inline = link.is_none() || inline_width >= 64.0;
        let link_width = if inline { inline_width } else { available };
        let link = link.map(|text| {
            let mut job = egui::text::LayoutJob::simple(text.to_owned(), egui::FontId::proportional(13.0),
                egui::Color32::PLACEHOLDER, link_width);
            job.wrap.max_rows = 2;
            ui.painter().layout_job(job)
        });
        let link_height = link.as_ref().map_or(0.0, |g| g.size().y);
        let row_height = button_height.max(28.0).max(if inline { link_height } else { 0.0 });
        Self { available, button_width, button_height, link_width, link, inline, row_height }
    }

    fn height(&self) -> f32 {
        self.row_height + if self.inline { 0.0 } else { self.link.as_ref().map_or(0.0, |g| g.size().y + 5.0) }
    }
}

fn draw_link(ui: &mut egui::Ui, theme: &Theme, galley: &std::sync::Arc<egui::Galley>, rect: egui::Rect) -> bool {
    let mut link_ui = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(Layout::top_down(Align::Min)));
    let blue = link_ui.visuals().hyperlink_color;
    let resting = theme::ensure_contrast(theme::mix(blue, theme.text_dim, 0.38), theme.popup_bg, 4.5);
    let hovering = link_ui.input(|input| input.pointer.hover_pos().is_some_and(|p| rect.contains(p)));
    link_ui.style_mut().visuals.hyperlink_color = if hovering {
        theme::ensure_contrast(blue, theme.popup_bg, 4.5)
    } else { resting };
    let response = link_ui.add(egui::Link::new(galley.clone()));
    let clicked = response.clicked();
    if galley.elided { response.on_hover_text(galley.text()); }
    clicked
}

fn footer(ui: &mut egui::Ui, theme: &Theme, plan: &FooterPlan, close: &str) -> Option<Action> {
    let mut link_clicked = false;
    if !plan.inline && let Some(link) = &plan.link {
        let (rect, _) = ui.allocate_exact_size(vec2(plan.link_width, link.size().y), Sense::hover());
        link_clicked = draw_link(ui, theme, link, rect);
        ui.add_space(5.0);
    }
    let (row, _) = ui.allocate_exact_size(vec2(plan.available, plan.row_height), Sense::hover());
    if plan.inline && let Some(link) = &plan.link {
        let rect = egui::Rect::from_min_size(egui::pos2(row.left(), row.center().y - link.size().y / 2.0),
            vec2(plan.link_width, link.size().y));
        link_clicked |= draw_link(ui, theme, link, rect);
    }
    let button_rect = egui::Rect::from_min_size(egui::pos2(row.right() - plan.button_width,
        row.center().y - plan.button_height / 2.0), vec2(plan.button_width, plan.button_height));
    let mut buttons = ui.new_child(egui::UiBuilder::new().max_rect(button_rect).layout(Layout::right_to_left(Align::Center)));
    let close_clicked = widgets::compact_button_variant(&mut buttons, theme, close, widgets::Variant::Primary).clicked();
    // リンクを押したことが確認済みマーカーの書き込みにつながらない。
    if link_clicked { Some(Action::ViewFull) } else { close_clicked.then_some(Action::Close) }
}

pub(super) fn show(ui: &mut egui::Ui, theme: &Theme, content: &Content) -> Option<Action> {
    let viewport = ui.ctx().content_rect();
    let compact = viewport.width() < 440.0 || viewport.height() < 460.0;
    let padding = margin(ui.ctx());
    let start = ui.next_widget_position().y;
    ui.spacing_mut().item_spacing.y = 0.0;
    let title = tf("What's new in RustCode {version}", &[("version", &env!("CARGO_PKG_VERSION"))]);
    let subtitle = t("The update is complete.");
    let link = release_url().map(|_| format!("{} ↗", t("View full changelog")));
    let close = t("Close");
    let font = theme::semibold(ui.ctx(), if compact { 18.0 } else { 22.0 });
    for (value, font, color, spacing) in [
        (title.as_str(), font, theme::ensure_contrast(theme.text, theme.popup_bg, 11.0), 3.0),
        (subtitle.as_ref(), egui::FontId::proportional(13.5), theme::ensure_contrast(theme.text_dim, theme.popup_bg, 5.0), 8.0),
    ] {
        let mut job = egui::text::LayoutJob::simple(value.to_owned(), font, color, ui.available_width().max(1.0));
        job.wrap.max_rows = 2;
        let galley = ui.painter().layout_job(job);
        let elided = galley.elided;
        let response = ui.add(egui::Label::new(galley));
        if elided { response.on_hover_text(value); }
        ui.add_space(spacing);
    }
    divider(ui, theme.border_strong());

    // 見出しとフッターは固定。短い画面では本文だけをスクロールする。
    // 翻訳の折り返しも見込んで実際のヘッダー高さを差し引く。
    let header_height = ui.next_widget_position().y - start;
    let footer_plan = FooterPlan::new(ui, link.as_deref(), &close, theme);
    let footer_spacing = if compact { 7.0 } else { 11.0 };
    let footer_height = footer_plan.height() + footer_spacing + 1.0;
    let max_body = (viewport.height() - 2.0 * padding - 24.0 - header_height - footer_height)
        .clamp(12.0, 294.0);
    egui::ScrollArea::vertical().id_salt("release_notes").max_height(max_body)
        .auto_shrink([false, true]).show(ui, |ui| {
            if let Some(rows) = &content.summary {
                summary_rows(ui, theme, rows, compact);
            } else {
                ui.add_space(12.0);
                ui.add(egui::Label::new(RichText::new(&content.legacy).size(13.5).color(theme.text)).wrap());
                ui.add_space(12.0);
            }
        });
    divider(ui, theme.border_strong());
    ui.add_space(footer_spacing);
    footer(ui, theme, &footer_plan, &close)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Pos2, RawInput, Rect, Shape, Vec2};

    fn summary(language: &str, label: &str, description: &str) -> String {
        format!("### Update summary ({language})\n\n- **{label} A**: {description}\n- **{label} B**: {description}\n- **{label} C**: {description}\n- **{label} D**: {description}\n\n")
    }

    #[test]
    fn parses_localized_summary_and_falls_back_to_english() {
        let notes = format!("Intro\n\n{}{}### What's changed\n\n- Detailed notes",
            summary("en", "A & B", "English detail"), summary("ja", "日本語", "日本語の変更点"));
        for (lang, label) in [("ja", "日本語 A"), ("ja-JP", "日本語 A"), ("en", "A & B A"), ("fr", "A & B A")] {
            let rows = Content::parse(&notes, lang).summary.unwrap();
            assert_eq!(rows[0].label, label);
            assert_eq!(rows.len(), 4);
        }
        assert_eq!(Content::parse(&notes.replace('\n', "\r\n"), "ja").summary.unwrap()[0].label, "日本語 A");
        let malformed = format!("{}{}", summary("en", "English", "Good"), summary("ja", "日本語", "Not\u{202e}safe"));
        assert_eq!(Content::parse(&malformed, "ja").summary.unwrap()[0].label, "English A");
    }

    #[test]
    fn malformed_and_non_heading_examples_are_not_summaries() {
        let valid = summary("en", "Label", "Detail");
        for invalid in [
            format!("{valid}{valid}"),
            format!("~~~md\n{valid}~~~\n"),
            valid.lines().map(|line| format!("> {line}\n")).collect(),
            summary("en", "Label", "A [link](https://example.invalid)"),
            summary("en", "Label", "Extra\u{2028}line"),
            summary("en", "Label", "Extra\u{2029}paragraph"),
            summary("en", &"A".repeat(81), "Detail"),
            summary("en", "Label", &"A".repeat(321)),
            valid.replace("Label D", "Label A"),
            valid.replace("- **Label D**: Detail", ""),
        ] {
            assert!(Content::parse(&invalid, "en").summary.is_none(), "{invalid}");
        }
    }

    #[test]
    fn legacy_notes_render_readable_inert_bounded_text() {
        let input = format!("### What's changed\n\n- **Safer saves**: [read more](https://example.invalid/secret)\n\n{} {}\n<script>ignored</script>",
            "&#x202e;", "長い内容".repeat(3_000));
        let legacy = Content::parse(&input, "ja");
        assert!(legacy.summary.is_none());
        assert!(legacy.legacy.contains("What's changed"));
        assert!(legacy.legacy.contains("• Safer saves: read more"));
        assert!(!legacy.legacy.contains("https://example.invalid/secret"));
        assert!(!legacy.legacy.contains("**"));
        assert!(!legacy.legacy.contains('\u{202e}'));
        assert!(legacy.legacy.chars().count() <= MAX_LEGACY_CHARS + 1);
    }

    #[test]
    fn full_changelog_url_is_canonical_pinned_release() {
        assert_eq!(official_url("0.3.1").as_deref(), Some("https://github.com/nmk-3/RustCode/releases/tag/v0.3.1"));
        for invalid in ["v0.3.1", "0.03.1", "0.3.1-preview", "0.3", "0.3.1.2", "0.65536.1", "0.3.1/../../anything", "0.3.+1", "0.3.1?x=y"] {
            assert!(official_url(invalid).is_none(), "{invalid}");
        }
        assert_eq!(release_url(), official_url(env!("CARGO_PKG_VERSION")));
    }

    fn visible_text_rect(output: &egui::FullOutput, label: &str) -> Rect {
        fn find(shape: &Shape, clip: Rect, label: &str) -> Option<Rect> {
            match shape {
                Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, clip, label)),
                Shape::Text(text) if text.galley.text() == label => {
                    let rect = text.visual_bounding_rect();
                    assert!(!text.galley.elided, "Text elided: {label}");
                    assert!(clip.expand(0.5).contains_rect(rect), "Clipped {label}: {rect:?}, {clip:?}");
                    rect.is_positive().then_some(rect)
                }
                _ => None,
            }
        }
        output.shapes.iter().find_map(|shape| find(&shape.shape, shape.clip_rect, label))
            .unwrap_or_else(|| panic!("Missing visible label: {label}"))
    }

    fn draw(ctx: &egui::Context, theme: &Theme, content: &Content, size: Vec2, time: f64,
        events: Vec<Event>) -> (egui::FullOutput, Option<Action>, bool) {
        let mut action = None;
        let mut dismissed = false;
        let mut output = ctx.run_ui(RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)), focused: true,
            time: Some(time), events, ..Default::default() }, |ui| {
            let modal = egui::Modal::new(egui::Id::unique("changelog-test"))
                .frame(theme.popup_frame().inner_margin(margin(ctx))).show(ui.ctx(), |ui| {
                    ui.set_width(width(ctx));
                    action = show(ui, theme, content);
                });
            dismissed = modal.should_close();
        });
        // The visual test reads shapes only; no renderer consumes texture updates.
        output.textures_delta.clear();
        (output, action, dismissed)
    }

    #[test]
    fn narrow_long_notes_keep_footer_visible_and_link_does_not_close() {
        let content = Content::parse(&summary("en", "A long label", "word ".repeat(62).trim_end()), "en");
        assert!(content.summary.is_some());
        let theme = Theme::dark_modern();
        for size in [vec2(1080.0,720.0), vec2(420.0,360.0), vec2(320.0,240.0)] {
            let ctx = egui::Context::default();
            theme.apply(&ctx);
            let mut output = None;
            for i in 0..8 {
                output = Some(draw(&ctx, &theme, &content, size, i as f64 * 0.1, vec![]).0);
            }
            let output = output.unwrap();
            let screen = Rect::from_min_size(Pos2::ZERO, size);
            let link = visible_text_rect(&output, "View full changelog ↗");
            let close = visible_text_rect(&output, "Close");
            assert!(screen.contains_rect(link) && screen.contains_rect(close), "{size:?}: {link:?} {close:?}");
            assert!(!link.intersects(close));
            let at = link.center();
            draw(&ctx, &theme, &content, size, 0.9, vec![Event::PointerMoved(at)]);
            let button = |pressed| Event::PointerButton { pos: at, button: egui::PointerButton::Primary,
                pressed, modifiers: egui::Modifiers::NONE };
            draw(&ctx, &theme, &content, size, 1.0, vec![button(true)]);
            let (_, action, dismissed) = draw(&ctx, &theme, &content, size, 1.1, vec![button(false)]);
            assert_eq!(action, Some(Action::ViewFull), "{size:?}");
            assert!(!dismissed);
        }
    }
}
