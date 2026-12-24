//! タイトルバー、メニュー、タブなどをポインターで操作するテスト。
use eframe::egui::{self, Event, Modifiers, PointerButton, Pos2, RawInput, Rect, ViewportCommand, ViewportId, pos2, vec2};

use super::tests::Harness;

/// 1 フレーム描いて、表示された文字(と中心の位置)とウィンドウへの命令を返す。
fn frame(h: &mut Harness, events: Vec<Event>) -> (Vec<(String, Pos2)>, Vec<ViewportCommand>) {
    fn texts(shape: &egui::Shape, out: &mut Vec<(String, Pos2)>) {
        match shape {
            egui::Shape::Text(t) => out.push((t.galley.text().to_owned(), t.visual_bounding_rect().center())),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| texts(s, out)),
            _ => {}
        }
    }
    h.time += 0.05;
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0))),
        time: Some(h.time),
        focused: true,
        events,
        ..Default::default()
    };
    let app = &mut h.app;
    let mut output = h.ctx.run_ui(input, |ui| app.draw(ui));
    output.textures_delta.clear();
    let mut shown = Vec::new();
    output.shapes.iter().for_each(|s| texts(&s.shape, &mut shown));
    let commands = output.viewport_output.get(&ViewportId::ROOT).map(|v| v.commands.clone()).unwrap_or_default();
    (shown, commands)
}

fn button(pos: Pos2, button: PointerButton, pressed: bool) -> Event {
    Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE }
}

/// 押して離し、その間に出たウィンドウへの命令を集める。
fn click_with(h: &mut Harness, pos: Pos2, which: PointerButton) -> Vec<ViewportCommand> {
    let mut commands = Vec::new();
    for events in [
        vec![Event::PointerMoved(pos)],
        vec![button(pos, which, true)],
        vec![button(pos, which, false)],
        Vec::new(),
    ] {
        commands.extend(frame(h, events).1);
    }
    commands
}

fn click(h: &mut Harness, pos: Pos2) -> Vec<ViewportCommand> {
    click_with(h, pos, PointerButton::Primary)
}

fn position(h: &mut Harness, text: &str) -> Pos2 {
    let shown = frame(h, Vec::new()).0;
    shown.iter().find(|(t, _)| t == text).map(|t| t.1).unwrap_or_else(|| panic!("{text} not found: {shown:?}"))
}

fn harness() -> Harness {
    let mut h = Harness::new();
    // 通知などで位置がずれないようにしてから始める。
    h.idle();
    h
}

#[test]
fn outer_frame_and_content_bar_have_one_owner() {
    let native = cfg!(target_os = "macos");
    let viewport = crate::window_viewport();
    assert_eq!(viewport.decorations, Some(native));
    if native {
        // Request standard AppKit chrome. egui cannot observe the actual traffic lights or corner mask.
        assert_ne!(viewport.titlebar_buttons_shown, Some(false));
        assert_ne!(viewport.titlebar_shown, Some(false));
        assert_ne!(viewport.fullsize_content_view, Some(true));
    }
    let mut h = harness();
    assert_eq!(h.ctx.read_response(egui::Id::unique("title_drag")).is_some(), !native);
    for i in 0..3_usize {
        assert_eq!(h.ctx.read_response(egui::Id::unique(("caption", i))).is_some(), !native);
    }
    // コマンドセンターと右のボタンの間の、何もない所。
    let empty = pos2(880.0, 8.0);
    let mut commands = click(&mut h, empty);
    commands.extend(click(&mut h, empty));
    assert_eq!(commands.contains(&ViewportCommand::Maximized(true)), !native, "{commands:?}");

    h.time += 1.0;
    let mut dragged = Vec::new();
    for events in [
        vec![Event::PointerMoved(empty)],
        vec![button(empty, PointerButton::Primary, true)],
        vec![Event::PointerMoved(empty + vec2(40.0, 20.0))],
        vec![button(empty + vec2(40.0, 20.0), PointerButton::Primary, false)],
    ] {
        dragged.extend(frame(&mut h, events).1);
    }
    assert_eq!(dragged.contains(&ViewportCommand::StartDrag), !native, "{dragged:?}");

    // 右端から 閉じる・最大化・最小化。
    assert_eq!(click(&mut h, pos2(1200.0 - 23.0, 17.0)).contains(&ViewportCommand::Close), !native);
    let commands = click(&mut h, pos2(1200.0 - 69.0, 17.0));
    assert_eq!(commands.contains(&ViewportCommand::Maximized(true)), !native, "maximize button: {commands:?}");
    assert_eq!(click(&mut h, pos2(1200.0 - 115.0, 17.0)).contains(&ViewportCommand::Minimized(true)), !native);
}

#[test]
fn only_a_custom_frame_starts_resizing_from_content_edges() {
    let mut h = harness();
    for (pos, direction) in [
        (pos2(1.0, 400.0), egui::viewport::ResizeDirection::West),
        (pos2(600.0, 798.0), egui::viewport::ResizeDirection::South),
        (pos2(1198.0, 798.0), egui::viewport::ResizeDirection::SouthEast),
    ] {
        let commands = click(&mut h, pos);
        assert_eq!(
            commands.contains(&ViewportCommand::BeginResize(direction)),
            !cfg!(target_os = "macos"),
            "{pos:?}: {commands:?}"
        );
    }
}

#[test]
fn menu_commands_run_and_return_focus_to_the_editor() {
    let mut h = harness();
    h.text("abc");
    let file = position(&mut h, "File");
    click(&mut h, file);
    let new_file = position(&mut h, "New File");
    click(&mut h, new_file);
    h.idle();
    assert_eq!(h.app.docs.len(), 2);
    h.text("x");
    h.idle();
    assert_eq!(h.doc(1), "x");

    // 編集メニューの操作は、本文にフォーカスを戻してから送る。
    for (item, expected) in [("Undo", ""), ("Redo", "x")] {
        let edit = position(&mut h, "Edit");
        click(&mut h, edit);
        let entry = position(&mut h, item);
        click(&mut h, entry);
        h.idle();
        assert_eq!(h.doc(1), expected, "{item}");
    }
    let select = position(&mut h, "Selection");
    click(&mut h, select);
    let all = position(&mut h, "Select All");
    click(&mut h, all);
    h.idle();
    h.text("置換");
    h.idle();
    assert_eq!(h.doc(1), "置換");
}

#[test]
fn tabs_reorder_by_dragging_and_close_with_the_middle_button() {
    let mut h = harness();
    h.app.new_file();
    h.app.new_file();
    h.idle();
    let order = |h: &Harness| h.tabs()[0].clone();
    let ids: Vec<Option<u64>> = order(&h);
    assert_eq!(ids.len(), 3);

    let first = position(&mut h, "Untitled-1");
    let last = position(&mut h, "Untitled-3");
    // 先頭のタブを、最後のタブの右半分まで運ぶ。
    let target = last + vec2(30.0, 0.0);
    for events in [
        vec![Event::PointerMoved(first)],
        vec![button(first, PointerButton::Primary, true)],
        vec![Event::PointerMoved(first + vec2(30.0, 0.0))],
        vec![Event::PointerMoved(target)],
        vec![button(target, PointerButton::Primary, false)],
        Vec::new(),
    ] {
        frame(&mut h, events);
    }
    assert_eq!(order(&h), [ids[1], ids[2], ids[0]]);
    assert!(h.app.chrome.dragged_tab.is_none());

    h.time += 1.0;
    let second = position(&mut h, "Untitled-2");
    click_with(&mut h, second, PointerButton::Middle);
    h.idle();
    assert_eq!(order(&h), [ids[2], ids[0]]);
}

#[test]
fn tabs_move_between_split_groups() {
    let mut h = harness();
    h.app.new_file();
    h.idle();
    h.app.split_editor();
    h.idle();
    let right = h.app.groups[1].tabs[0].key;
    // 右の唯一のタブを左へ: 同じ内容があるので、右のグループが閉じるだけ。
    h.app.move_tab(right, 0, 0);
    h.idle();
    assert_eq!(h.app.groups.len(), 1);
    assert_eq!(h.app.groups[0].tabs.len(), 2);
    assert_eq!(h.app.docs.len(), 2);

    h.app.split_editor();
    h.idle();
    let left = h.app.groups[0].tabs[0].key;
    let moved = h.app.groups[0].tabs[0].content.doc_id();
    h.app.move_tab(left, 1, 1);
    h.idle();
    assert_eq!(h.app.groups.len(), 2);
    assert_eq!(h.app.groups[0].tabs.len(), 1);
    assert_eq!(h.app.groups[1].tabs[1].content.doc_id(), moved);
    assert_eq!(h.app.focused, 1);
}

#[cfg(target_os = "macos")]
#[test]
fn native_frame_follows_a_preview_and_reverts_on_cancel_without_idle_updates() {
    use egui::SystemTheme::{Dark, Light};

    let mut h = harness();
    let ctx = h.ctx.clone();
    h.app.run_command("preferences.theme", Some(&ctx));
    h.idle();
    h.app.preview_theme("Light Modern", &ctx);
    assert!(frame(&mut h, Vec::new()).1.contains(&ViewportCommand::SetTheme(Light)));
    assert_eq!(h.app.settings.theme, "Dark Modern");
    assert!(!frame(&mut h, Vec::new()).1.iter().any(|c| matches!(c, ViewportCommand::SetTheme(_))));

    h.app.palette.close();
    assert!(frame(&mut h, Vec::new()).1.contains(&ViewportCommand::SetTheme(Dark)));
    assert_eq!(h.app.theme.name, "Dark Modern");
}

#[test]
fn theme_preview_is_reverted_when_the_picker_is_cancelled() {
    let mut h = harness();
    let ctx = h.ctx.clone();
    h.app.apply_theme(&ctx);
    h.app.run_command("preferences.theme", Some(&ctx));
    h.idle();
    h.press(egui::Key::ArrowDown, Modifiers::NONE);
    h.idle();
    assert_eq!(h.app.theme.name, "Dark+");
    assert_eq!(h.app.settings.theme, "Dark Modern", "確定するまで設定は変えない");
    h.press(egui::Key::Escape, Modifiers::NONE);
    h.idle();
    assert_eq!(h.app.theme.name, "Dark Modern");

    h.app.run_command("preferences.theme", Some(&ctx));
    h.idle();
    h.press(egui::Key::ArrowDown, Modifiers::NONE);
    h.press(egui::Key::Enter, Modifiers::NONE);
    h.idle();
    assert_eq!((h.app.theme.name.as_str(), h.app.settings.theme.as_str()), ("Dark+", "Dark+"));
}

#[test]
fn status_bar_changes_the_indent_and_format_of_the_open_file() {
    let mut h = harness();
    h.idle();
    let indent = position(&mut h, "Spaces: 4");
    click(&mut h, indent);
    let tabs = position(&mut h, "Tab character");
    click(&mut h, tabs);
    h.idle();
    assert_eq!(h.app.docs[0].indent_override, Some((false, 4)));
    assert!(!h.app.group().cursor.insert_spaces);
    assert!(h.app.settings.insert_spaces, "既定の設定は変えない");
    // 本文に戻って Tab を押すと、選んだとおりに入る。
    h.app.groups[0].editor.grab_focus();
    h.idle();
    h.press(egui::Key::Tab, Modifiers::NONE);
    h.idle();
    assert_eq!(h.doc(0), "\t");

    let crlf = h.app.docs[0].crlf;
    let name = |crlf: bool| if crlf { "CRLF" } else { "LF" };
    h.time += 1.0;
    let eol = position(&mut h, name(crlf));
    click(&mut h, eol);
    let other = position(&mut h, name(!crlf));
    click(&mut h, other);
    h.idle();
    assert_eq!(h.app.docs[0].crlf, !crlf);

    h.time += 1.0;
    let encoding = position(&mut h, "UTF-8");
    click(&mut h, encoding);
    let sjis = position(&mut h, "Shift_JIS");
    click(&mut h, sjis);
    h.idle();
    assert_eq!(h.app.docs[0].encoding, crate::document::Encoding::ShiftJis);
}

#[test]
fn every_screen_part_draws_at_narrow_and_wide_sizes() {
    let mut h = harness();
    let ctx = h.ctx.clone();
    h.app.notify("Cannot save: test");
    for size in [vec2(640.0, 400.0), vec2(1920.0, 1080.0)] {
        for command in ["view.settings", "view.welcome", "view.extensions", "view.problems", "view.toggleMaximizedPanel",
            "view.output", "help.shortcuts", "help.about"]
        {
            h.app.palette.close();
            h.app.dialog = None;
            h.app.run_command(command, Some(&ctx));
            for _ in 0..3 {
                h.time += 0.05;
                let input = RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                    time: Some(h.time),
                    ..Default::default()
                };
                let app = &mut h.app;
                let mut output = h.ctx.run_ui(input, |ui| app.draw(ui));
                output.textures_delta.clear();
            }
        }
    }
    h.app.chrome.zen = true;
    h.idle();
}

#[test]
fn command_center_opens_the_palette_and_panel_yields_to_new_tabs() {
    let mut h = harness();
    let center = position(&mut h, "Untitled-1 — RustCode");
    click(&mut h, center);
    h.idle();
    assert!(h.app.palette.is_open(), "開いたクリックで閉じない");
    h.press(egui::Key::Escape, Modifiers::NONE);
    h.idle();

    let ctx = h.ctx.clone();
    h.app.run_command("view.toggleMaximizedPanel", Some(&ctx));
    h.idle();
    assert!(h.app.panel_covers_editor());
    h.app.run_command("file.new", Some(&ctx));
    h.idle();
    assert!(!h.app.panel_covers_editor());
    h.text("y");
    h.idle();
    assert_eq!(h.doc(1), "y");
}

/// 1 フレーム描いて、egui が次の再描画をいつ求めたかを返す。
fn repaint_delay(h: &mut Harness) -> std::time::Duration {
    h.time += 0.5;
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0))),
        time: Some(h.time),
        focused: true,
        ..Default::default()
    };
    let app = &mut h.app;
    let output = h.ctx.run_ui(input, |ui| app.draw(ui));
    output.viewport_output.get(&ViewportId::ROOT).map_or(std::time::Duration::MAX, |v| v.repaint_delay)
}

#[test]
fn every_theme_draws_every_surface_and_hover_motion_settles() {
    let mut h = harness();
    let ctx = h.ctx.clone();
    let names: Vec<String> = crate::theme::Theme::builtin().into_iter().map(|t| t.name).collect();
    assert!(names.iter().any(|n| n == "Midnight") && names.iter().any(|n| n == "Paper"));
    for name in names {
        h.app.settings.theme = name.clone();
        h.app.apply_theme(&ctx);
        for command in ["view.welcome", "view.settings", "view.extensions", "workbench.commandPalette"] {
            h.app.run_command(command, Some(&ctx));
            h.idle();
            // ポインターを動かして、ホバーの動きも描かせる。
            for x in [30.0, 400.0, 700.0] {
                frame(&mut h, vec![Event::PointerMoved(pos2(x, 120.0))]);
            }
            h.press(egui::Key::Escape, Modifiers::NONE);
            h.idle();
        }
        // 動きが終われば、再描画を求め続けない(止まっているときは電力を使わない)。
        h.app.run_command("view.welcome", Some(&ctx));
        h.idle();
        for _ in 0..4 {
            repaint_delay(&mut h);
        }
        let delay = repaint_delay(&mut h);
        assert!(delay >= std::time::Duration::from_millis(500), "{name}: {delay:?}");
    }
}

/// 低い画面でも、画面を切り替えるアイコンは下端の歯車の場所へはみ出さない。
#[test]
fn view_icons_never_overlap_the_gear_button() {
    const HEIGHT: f32 = 220.0;
    let mut h = Harness::new();
    h.app.sidebar = Some(crate::ui::View::Extensions);
    let ctx = egui::Context::default();
    let mut shapes = Vec::new();
    for _ in 0..30 {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(640.0, HEIGHT))),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| h.app.activity_bar(ui, &mut Vec::new()));
        output.textures_delta.clear();
        shapes = output.shapes;
    }
    // 選択中の下地(38×38 の塗り)の見えている部分。歯車は下端の 48px(余白 4px)。
    let gear_top = HEIGHT - 4.0 - 48.0;
    for clipped in &shapes {
        let egui::Shape::Rect(rect) = &clipped.shape else { continue };
        if (rect.rect.width() - 38.0).abs() > 0.1 || rect.fill == egui::Color32::TRANSPARENT {
            continue;
        }
        let visible = rect.rect.intersect(clipped.clip_rect);
        // 切り抜きには数ピクセルの余裕がある。
        assert!(!visible.is_positive() || visible.bottom() <= gear_top + 4.0, "{visible:?}");
    }
}

#[test]
fn notification_history_opens_and_clears_recent_messages() {
    let mut h = harness();
    h.app.chrome.notification_history.clear();
    h.app.toasts.clear();
    h.app.notify("Cannot save: Access is denied.\nC:\\work\\file.rs");
    h.app.notify("Plugins reloaded.");
    h.app.notify("File saved.");
    let bell = pos2(1200.0 - 18.0, 800.0 - 13.0);
    click(&mut h, bell);
    let shown = frame(&mut h, Vec::new()).0;
    assert!(shown.iter().any(|(t, _)| t == "Notifications"), "{shown:?}");
    assert!(shown.iter().any(|(t, _)| t == "C:\\work\\file.rs"), "{shown:?}");
    assert!(shown.iter().any(|(t, _)| t == "Plugins reloaded."), "{shown:?}");
    let clear = position(&mut h, "Clear all");
    click(&mut h, clear);
    assert!(h.app.chrome.notification_history.is_empty());
    assert!(h.app.toasts.is_empty());
}

#[test]
fn open_notification_history_never_draws_a_duplicate_toast() {
    let mut h = harness();
    h.app.chrome.notification_history.clear();
    h.app.toasts.clear();
    h.app.notify("Unique test notification.");
    let created = h.app.toasts[0].1;
    let bell = pos2(1200.0 - 18.0, 800.0 - 13.0);
    click(&mut h, bell);
    let shown = frame(&mut h, Vec::new()).0;
    assert!(shown.iter().any(|(t, _)| t == "Notifications"));
    assert_eq!(shown.iter().filter(|(t, _)| t == "Unique test notification.").count(), 1);
    assert_eq!(h.app.toasts[0].1, created); // opening history did not dismiss or reset the timer
    h.app.notify("Second notice while open.");
    let shown = frame(&mut h, Vec::new()).0;
    assert_eq!(shown.iter().filter(|(t, _)| t == "Second notice while open.").count(), 1);
    assert_eq!(h.app.toasts.len(), 2);
    assert_eq!(h.app.chrome.notification_history.len(), 2);
    h.press(egui::Key::Escape, Modifiers::NONE);
    // 履歴を開いている間に届いた通知は、閉じたあとに初めて描かれる。
    // 登場の動きの 1 コマ目は完全に透明(何も描かない)なので、1 コマ進めてから確かめる。
    frame(&mut h, Vec::new());
    let shown = frame(&mut h, Vec::new()).0;
    assert!(!shown.iter().any(|(t, _)| t == "Notifications"));
    assert!(shown.iter().any(|(t, _)| t == "Second notice while open."));
    click(&mut h, bell);
    for (_, at) in &mut h.app.toasts {
        *at -= std::time::Duration::from_secs(9);
    }
    h.idle();
    assert!(h.app.toasts.is_empty());
    assert_eq!(h.app.chrome.notification_history.len(), 2);
}

#[test]
fn toast_close_button_is_at_the_right_end_of_the_card() {
    let mut h = harness();
    h.app.toasts.clear();
    h.app.notify("Plugins reloaded.");
    // 登場の動きが終わるまで待つ。
    for _ in 0..6 {
        frame(&mut h, Vec::new());
    }
    let card = egui::AreaState::load(&h.ctx, egui::Id::unique("toasts")).unwrap().rect();
    // 並びは左から「種類のアイコン・本文・閉じる」。左端を押しても閉じない。
    click(&mut h, pos2(card.left() + 30.0, card.top() + 23.0));
    assert_eq!(h.app.toasts.len(), 1, "the left end is the icon, not the close button: {card:?}");
    click(&mut h, pos2(card.right() - 22.0, card.top() + 23.0));
    assert!(h.app.toasts.is_empty(), "{card:?}");
}

#[test]
fn multiple_long_toasts_stay_on_screen_and_keep_full_history() {
    let mut app = super::App::with_settings(crate::settings::Settings::default());
    let ctx = egui::Context::default();
    let screen = Rect::from_min_size(Pos2::ZERO, vec2(640.0, 400.0));
    let long = "a long line of text with a path /tmp/fixture\n".repeat(200);
    for i in 0..5 {
        app.notify(format!("{i} {long}"));
    }
    for n in 0..6 {
        let mut output = ctx.run_ui(RawInput {
            screen_rect: Some(screen), time: Some(f64::from(n) * 0.1), ..Default::default()
        }, |ui| app.toasts(ui.ctx()));
        output.textures_delta.clear();
    }
    assert!(app.toasts.len() < 5 && !app.toasts.is_empty());
    assert_eq!(app.chrome.notification_history.len(), 5);
    assert_eq!(app.chrome.notification_history.front().unwrap().message, format!("0 {long}"));
    assert_eq!(app.chrome.notification_history.back().unwrap().message, format!("4 {long}"));
    let rect = egui::AreaState::load(&ctx, egui::Id::unique("toasts")).unwrap().rect();
    assert!(screen.contains(rect.min) && screen.contains(rect.max), "{rect:?}");
    assert!(rect.bottom() <= screen.bottom() - 25.0, "{rect:?}");
}

#[test]
fn notifications_keep_creation_order_limits_and_severity_after_dismissal() {
    use crate::ui::icons::Icon;
    let mut h = harness();
    h.app.chrome.notification_history.clear();
    h.app.toasts.clear();
    for i in 0..51 {
        h.app.notify(format!("notice-{i}"));
    }
    assert_eq!(h.app.toasts.len(), 5);
    let history = &h.app.chrome.notification_history;
    assert_eq!(history.len(), 50);
    assert_eq!(history.front().unwrap().message, "notice-1");
    assert_eq!(history.back().unwrap().message, "notice-50");
    assert!(std::sync::Arc::ptr_eq(history.back().unwrap(), &h.app.toasts.last().unwrap().0));
    // Dismiss newest first, then expire everything else.
    h.app.toasts.pop();
    for (_, at) in &mut h.app.toasts {
        *at -= std::time::Duration::from_secs(9);
    }
    h.idle();
    assert!(h.app.toasts.is_empty());
    assert_eq!(h.app.chrome.notification_history.back().unwrap().message, "notice-50");
    for kind in [Icon::Info, Icon::Error] {
        h.app.notify_as(kind, "Installed plugin error-lens");
        assert_eq!(h.app.chrome.notification_history.back().unwrap().kind, kind);
    }
    assert_eq!(h.app.toasts.len(), 2);
    assert_eq!(h.app.chrome.notification_history.len(), 50);
}
