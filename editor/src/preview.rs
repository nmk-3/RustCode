//! Markdown のプレビュータブ(担当: editor エージェント)。
//!
//! 本文の版が変わったときだけ解析してブロックの並びにする。描画では画面の外のブロックを
//! 前回の高さで飛ばすので、長い文書でも重くならない。
mod parse;
mod render;

use eframe::egui;

use self::parse::Block;
use crate::commands::AppAction;
use crate::theme::Theme;

/// プレビュータブ 1 つ分の状態(解析結果のキャッシュなど)。
#[derive(Default)]
pub struct PreviewState {
    /// `blocks` を解析した本文の版。
    revision: Option<u64>,
    last_parse: f64,
    blocks: Vec<Block>,
    layout: render::Layout,
}

impl PreviewState {
    /// `revision` が同じなら `text` は前と同じ。
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        text: &str,
        revision: u64,
        font_size: f32,
    ) -> Vec<AppAction> {
        if self.revision != Some(revision) {
            let time = ui.input(|i| i.time);
            const LARGE_PREVIEW: usize = 128 * 1024;
            const PARSE_INTERVAL: f64 = 0.12;
            let wait = PARSE_INTERVAL - (time - self.last_parse);
            if self.revision.is_some() && text.len() >= LARGE_PREVIEW && wait > 0.0 {
                ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(wait.min(PARSE_INTERVAL)));
            } else {
                self.revision = Some(revision);
                self.last_parse = time;
                let blocks = parse::parse(text);
                self.layout.reconcile(&self.blocks, &blocks);
                self.blocks = blocks;
            }
        }
        let mut actions = Vec::new();
        render::show(ui, theme, &self.blocks, &mut self.layout, font_size, &mut actions);
        actions
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Context, Event, Modifiers, PointerButton, Pos2, RawInput, Rect, vec2};

    use super::*;

    fn frame(ctx: &Context, state: &mut PreviewState, text: &str, revision: u64, events: Vec<Event>) -> Vec<String> {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(700.0, 500.0))),
            events,
            ..Default::default()
        };
        let theme = Theme::dark();
        let mut opened = Vec::new();
        let mut output = ctx.run_ui(input, |ui| {
            state.ui(ui, &theme, text, revision, 14.0);
        });
        for command in &output.platform_output.commands {
            if let eframe::egui::OutputCommand::OpenUrl(open) = command {
                opened.push(open.url.clone());
            }
        }
        output.textures_delta.clear();
        opened
    }

    #[test]
    fn renders_every_kind_of_block_and_reparses_on_change() {
        let text = "# 見出し\n\n本文の **太字** と `code` と [リンク](https://example.com/)。\n\n\
            - 項目\n  1. 番号\n- [x] 完了\n\n> 引用\n\n```rust\nfn main() {}\n```\n\n\
            | a | b |\n|:--|--:|\n| 1 | 2 |\n\n---\n\n![図](a.png)\n\n<b>html</b>\n";
        let ctx = Context::default();
        let mut state = PreviewState::default();
        for _ in 0..3 {
            frame(&ctx, &mut state, text, 1, Vec::new());
        }
        let count = state.blocks.len();
        assert!(count >= 10, "{count}");
        // 同じ版なら解析し直さない。
        frame(&ctx, &mut state, "別の本文", 1, Vec::new());
        assert_eq!(state.blocks.len(), count);
        frame(&ctx, &mut state, "別の本文", 2, Vec::new());
        assert_eq!(state.blocks.len(), 1);
    }

    #[test]
    fn long_documents_scroll_without_losing_blocks() {
        let text = "段落です。\n\n".repeat(400);
        let ctx = Context::default();
        let mut state = PreviewState::default();
        frame(&ctx, &mut state, &text, 1, Vec::new());
        let scroll = Event::MouseWheel {
            unit: eframe::egui::MouseWheelUnit::Point,
            delta: vec2(0.0, -4000.0),
            phase: eframe::egui::TouchPhase::Move,
            source: eframe::egui::MouseWheelSource::Unknown,
            modifiers: Modifiers::NONE,
        };
        frame(&ctx, &mut state, &text, 1, vec![Event::PointerMoved(Pos2::new(300.0, 200.0)), scroll]);
        for _ in 0..30 {
            frame(&ctx, &mut state, &text, 1, Vec::new());
        }
        assert_eq!(state.blocks.len(), 400);
    }

    #[test]
    fn only_web_links_open() {
        let ctx = Context::default();
        let click = |state: &mut PreviewState, text: &str| {
            frame(&ctx, state, text, 1, Vec::new());
            // 1 行目のリンクの上を押す。
            let pos = Pos2::new(50.0, 40.0);
            let button = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            let mut opened = frame(&ctx, state, text, 1, vec![Event::PointerMoved(pos), button(true)]);
            opened.extend(frame(&ctx, state, text, 1, vec![button(false)]));
            opened.extend(frame(&ctx, state, text, 1, Vec::new()));
            opened
        };
        let web = click(&mut PreviewState::default(), "[あああああああああ](https://example.com/)");
        assert_eq!(web, ["https://example.com/"]);
        let file = click(&mut PreviewState::default(), "[あああああああああ](file:///C:/Windows/a.exe)");
        assert!(file.is_empty());
    }
}
