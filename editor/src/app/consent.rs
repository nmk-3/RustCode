//! プラグインの権限を確認する画面。承認できるのは、ここの「許可する」だけ。
use crate::i18n::{t, tf};
use eframe::egui::{self, Align, Layout, vec2};

use super::App;
use super::dialogs::compact_warning_heading;
use crate::plugin::{self, ReviewRequest};
use crate::theme::Theme;
use crate::ui::widgets;

/// 画面が出た瞬間のクリックで許可しないように、待つ時間(秒)。
pub(super) const ALLOW_DELAY: f64 = 0.6;

impl App {
    /// 開いたままにするなら true。
    pub(super) fn permission_dialog(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        ctx: &egui::Context,
        request: &ReviewRequest,
        since: f64,
    ) -> bool {
        let unknown = t("Unknown");
        let author: &str = if request.author.is_empty() { &unknown } else { &request.author };
        // The name and author can each be up to 80 characters. Scroll the whole
        // review, not just the permission list, keeping both actions reachable.
        let reserve = if ui.available_width() < 180.0 { 116.0 } else { 86.0 };
        let height = (ctx.content_rect().height() - reserve).clamp(16.0, 560.0);
        ui.scope(|ui| {
            let scroll = &mut ui.spacing_mut().scroll;
            // Keep the thin bar in a permanent gutter, without resizing wrapped text
            // as the scrollbar appears. Keep the handle and track as visible as before.
            scroll.floating = true;
            scroll.floating_allocated_width = 0.0;
            scroll.bar_width = 5.0;
            scroll.floating_width = 5.0;
            scroll.bar_inner_margin = 5.0;
            scroll.bar_outer_margin = 3.0;
            scroll.dormant_handle_opacity = 1.0;
            scroll.active_handle_opacity = 1.0;
            scroll.interact_handle_opacity = 1.0;
            scroll.dormant_background_opacity = 1.0;
            scroll.active_background_opacity = 1.0;
            scroll.interact_background_opacity = 1.0;
            scroll.foreground_color = false;
            let gutter = scroll.bar_width + scroll.bar_inner_margin + scroll.bar_outer_margin;

            let visuals = ui.visuals_mut();
            visuals.extreme_bg_color = theme.popup_bg;
            visuals.widgets.inactive.bg_fill = crate::theme::ensure_contrast(
                crate::theme::mix(theme.popup_bg, theme.text_dim, 0.78), theme.popup_bg, 3.0);
            visuals.widgets.hovered.bg_fill = crate::theme::ensure_contrast(theme.text_dim, theme.popup_bg, 4.0);
            visuals.widgets.active.bg_fill = theme.text;

            egui::ScrollArea::vertical()
                .id_salt(("permission-review", &request.id, since.to_bits()))
                .max_height(height).auto_shrink([false, true])
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                .show(ui, |ui| {
                    ui.set_width((ui.available_width() - gutter).max(1.0));
                    compact_warning_heading(
                        ui,
                        theme,
                        &tf("Allow permissions for plugin \"{name}\"?", &[("name", &request.name)]),
                        &tf("ID: {id} · Author: {author}\nThis plugin will not run until you allow it.", &[("id", &request.id), ("author", &author)]),
                    );
                    ui.add_space(6.0);
                    widgets::divider(ui, theme);
                    ui.add_space(5.0);
                    plugin::review_body(ui, theme, request);
                });
        });
        ui.add_space(4.0);
        widgets::divider(ui, theme);
        ui.add_space(4.0);
        let waited = ctx.input(|i| i.time) - since;
        let ready = waited >= ALLOW_DELAY;
        if !ready {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(ALLOW_DELAY - waited));
        }
        let mut allow = false;
        let mut deny = false;
        ui.allocate_ui_with_layout(vec2(ui.available_width(), 24.0), Layout::right_to_left(Align::Center).with_main_wrap(true), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.add_enabled_ui(ready, |ui| allow = widgets::compact_button_variant(ui, theme, &t("Allow"), widgets::Variant::Secondary).clicked());
            deny = widgets::compact_button_variant(ui, theme, &t("Don't Allow"), widgets::Variant::Primary).clicked();
        });
        if deny {
            self.plugins.decline(&request.id);
            return false;
        }
        if allow && ready {
            let context = self.editor_context();
            let effects = self.plugins.approve(request, &context);
            self.apply_effects(effects, false);
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Dialog;
    use crate::plugin::permission::Permission;

    // Run the actual modal and locate the two rendered button labels, including
    // clipping. The fixture is never installed or executed.
    fn visible_text_center(shapes: &[egui::epaint::ClippedShape], label: &str, screen: egui::Rect) -> Option<egui::Pos2> {
        fn find(shape: &egui::Shape, label: &str, clip: egui::Rect) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    let rect = text.visual_bounding_rect();
                    (clip.contains(rect.min) && clip.contains(rect.max)).then(|| rect.center())
                }
                egui::Shape::Vec(items) => items.iter().find_map(|item| find(item, label, clip)),
                _ => None,
            }
        }
        shapes.iter().find_map(|item| find(&item.shape, label, screen.intersect(item.clip_rect)))
    }

    #[test]
    fn permission_review_keeps_body_width_when_scrollbar_appears() {
        for width in [320.0, 640.0] {
            let measure = |long: bool| {
                let mut app = App::with_settings(crate::settings::Settings::default());
                let theme = app.theme.clone();
                let ctx = egui::Context::default();
                theme.apply(&ctx);
                let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 400.0));
                let permissions = if long {
                    vec![Permission::WorkspaceRead, Permission::WorkspaceWrite, Permission::Fs,
                        Permission::Process, Permission::Network, Permission::Clipboard]
                } else {
                    vec![Permission::WorkspaceRead]
                };
                let request = ReviewRequest {
                    instance: 1, id: "demo".into(), name: "Demo".into(), author: "Author".into(),
                    permissions, command: Vec::new(), changed: false, folder: "/workspace".into(),
                };
                app.dialog = Some(Dialog::Permission { request, since: 0.0 });
                let mut result = None;
                for frame in 0..8 {
                    let mut output = ctx.run_ui(egui::RawInput {
                        screen_rect: Some(screen), time: Some(f64::from(frame) * 0.1),
                        focused: true, ..Default::default()
                    }, |ui| app.dialogs(ui.ctx()));
                    output.textures_delta.clear();
                    let dividers: Vec<_> = output.shapes.iter().filter_map(|shape| match &shape.shape {
                        egui::Shape::Rect(rect) if rect.rect.height() <= 1.1 && rect.fill == theme.border_soft() =>
                            Some(rect.rect),
                        _ => None,
                    }).collect();
                    // The first divider belongs to the scrolling body; the last belongs to its fixed footer.
                    if let (Some(first), Some(last)) = (dividers.first(), dividers.last()) {
                        result = Some((first.width(), last.width()));
                    }
                }
                result.expect("body and footer dividers")
            };
            let short = measure(false);
            let long = measure(true);
            assert!((short.0 - long.0).abs() < 0.5, "width={width}: {short:?} vs {long:?}");
            assert!((short.1 - long.1).abs() < 0.5, "footer changed at {width}");
            assert!(short.1 - short.0 >= 12.0, "permanent gutter: {short:?}");
        }
    }
    #[test]
    fn long_permission_review_keeps_both_actions_inside_small_window() {
        for size in [vec2(640.0, 400.0), vec2(320.0, 260.0)] {
            let mut app = App::with_settings(crate::settings::Settings::default());
            let ctx = egui::Context::default();
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            let request = ReviewRequest {
                instance: 1,
                id: "p".repeat(64),
                name: "長い".repeat(40),
                author: "作者".repeat(40),
                permissions: vec![
                    Permission::WorkspaceRead, Permission::WorkspaceWrite, Permission::Fs,
                    Permission::Process, Permission::Network, Permission::Clipboard,
                ],
                command: vec!["not-executed".to_owned(), "argument".repeat(100)],
                changed: true,
                folder: std::path::PathBuf::from("/workspace").join("directory".repeat(20)),
            };
            app.dialog = Some(Dialog::Permission { request, since: 0.0 });
            let render = |app: &mut App, time, events| {
                ctx.run_ui(egui::RawInput {
                    screen_rect: Some(screen), time: Some(time), focused: true, events, ..Default::default()
                }, |ui| app.dialogs(ui.ctx()))
            };
            let mut deny = egui::Pos2::ZERO;
            for i in 0..6 {
                let mut output = render(&mut app, f64::from(i) * 0.1, Vec::new());
                output.textures_delta.clear();
                if i == 5 {
                    assert!(visible_text_center(&output.shapes, "Allow", screen).is_some(), "{size:?}");
                    deny = visible_text_center(&output.shapes, "Don't Allow", screen).expect("visible deny action");
                }
            }
            // The safe action works even before the approval delay has elapsed.
            for (i, pressed) in [true, false].into_iter().enumerate() {
                let mut output = render(&mut app, 0.51 + i as f64 * 0.01, vec![
                    egui::Event::PointerMoved(deny),
                    egui::Event::PointerButton { pos: deny, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE },
                ]);
                output.textures_delta.clear();
            }
            assert!(app.dialog.is_none(), "deny must be reachable without scrolling at {size:?}");
        }
    }
}
