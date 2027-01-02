//! 下部パネルの統合ターミナル(担当: workbench エージェント)。
mod colors;
mod keys;
mod session;
mod view;

use std::path::Path;

use eframe::egui::{self, Event, EventFilter, Id, ImeEvent, Key, PointerButton, Rect, Sense, ViewportCommand, vec2};

use crate::i18n::{t, tf};
use crate::theme::Theme;
use crate::ui::icons::{self, Icon};
use crate::ui::widgets;
use session::Session;
use view::{Metrics, PaintOptions, Point, Selection};

const FONT_SIZE: f32 = 14.0;
/// 画面の左の余白。
const PADDING: f32 = 6.0;

#[derive(Default)]
struct Preedit {
    text: String,
    active: Option<std::ops::Range<usize>>,
}
impl Preedit {
    fn clear(&mut self) { self.text.clear(); self.active = None; }
}

#[derive(Default)]
pub struct TerminalPanel {
    tabs: Vec<Tab>,
    active: usize,
    created: usize,
    /// 最初のシェルを起動したか。
    started: bool,
    focus_requested: bool,
    ctx: Option<egui::Context>,
    /// IME で変換中の文字列。
    preedit: Preedit,
    selection: Option<Selection>,
    /// 1 行に満たないホイール量の持ち越し。
    scroll_rest: f32,
    /// 次の描画で処理するタブの操作(大きさが分かってから起動するため)。
    command: Option<TabCommand>,
    /// 次の描画で「実行」用のシェルに送るコマンド。
    run: Option<String>,
}

struct Tab {
    number: usize,
    /// 「実行」で使い回すシェル。
    runner: bool,
    session: Result<Session, String>,
}

impl Tab {
    fn alive(&self) -> bool {
        self.session.as_ref().is_ok_and(|s| s.exit_code().is_none())
    }
}

/// タブの列で押されたボタン。
#[derive(Clone, Copy)]
enum TabCommand {
    New,
    Close(usize),
    Select(usize),
    Restart,
}

pub fn view_id() -> Id {
    Id::unique("rustcode_terminal_view")
}

fn spawn(cwd: Option<&Path>, size: (u16, u16), ctx: &egui::Context, runner: bool) -> Result<Session, String> {
    let ctx = ctx.clone();
    Session::spawn(session::shell_command(cwd, runner), size.0, size.1, move || ctx.request_repaint())
}

impl TerminalPanel {
    /// 次の描画でターミナルにキーボードフォーカスを移す。
    pub fn focus(&mut self) {
        self.focus_requested = true;
    }

    /// ターミナルがキー入力を受け取っている間は true。
    /// アプリは Ctrl+W などのショートカットを横取りしない。
    pub fn has_focus(&self) -> bool {
        self.ctx.as_ref().is_some_and(|ctx| ctx.memory(|m| m.has_focus(view_id())))
    }

    /// Stable session number, unlike the index which shifts when tabs close.
    #[cfg(target_os = "macos")]
    pub(crate) fn active_number(&self) -> Option<usize> {
        self.tabs.get(self.active).map(|tab| tab.number)
    }

    /// 次の描画で新しいシェルを開く。
    pub fn new_terminal(&mut self) {
        // まだ 1 つも開いていなければ、最初の表示で開くので足さない。
        if self.started {
            self.command = Some(TabCommand::New);
        }
        self.focus_requested = true;
    }

    /// 次の描画で、表示中のシェルを終了する。
    pub fn kill_active(&mut self) {
        if self.active < self.tabs.len() {
            self.command = Some(TabCommand::Close(self.active));
        }
    }

    /// 次の描画で、「実行」用のシェルに 1 行のコマンドを入力する。
    pub fn run_line(&mut self, line: String) {
        self.run = Some(line);
        self.focus_requested = true;
    }

    /// `cwd` は新しく起動するシェルの作業フォルダー。
    pub fn ui(&mut self, ui: &mut egui::Ui, theme: &Theme, cwd: Option<&Path>) {
        let ctx = ui.ctx().clone();
        self.ctx = Some(ctx.clone());

        self.status_line(ui, theme);
        let command = self.command.take();

        let size = ui.available_size().max(vec2(1.0, 1.0));
        let (area, _) = ui.allocate_exact_size(size, Sense::hover());
        let metrics = Metrics::new(ui, FONT_SIZE);
        let grid = Rect::from_min_max(area.min + vec2(PADDING, 0.0), area.max);
        let cells = (
            ((grid.height() / metrics.cell.y) as u16).clamp(2, 300),
            ((grid.width() / metrics.cell.x) as u16).clamp(10, 500),
        );

        if !self.started {
            self.started = true;
            if self.run.is_none() {
                self.open_tab(cwd, cells, &ctx, false);
            }
        }
        match command {
            Some(TabCommand::New) => {
                self.open_tab(cwd, cells, &ctx, false);
                self.focus_requested = true;
            }
            Some(TabCommand::Close(index)) if index < self.tabs.len() => {
                self.tabs.remove(index);
                if self.active > index || self.active >= self.tabs.len() {
                    self.active = self.active.saturating_sub(1);
                }
                self.reset_view();
                self.focus_requested = !self.tabs.is_empty();
            }
            Some(TabCommand::Select(index)) => {
                self.active = index;
                self.reset_view();
                self.focus_requested = true;
            }
            Some(TabCommand::Restart) => self.restart(cwd, cells, &ctx),
            _ => {}
        }
        if let Some(line) = self.run.take() {
            self.send_to_runner(line, cwd, cells, &ctx);
        }

        self.terminal_view(ui, theme, cwd, area, grid, cells, &metrics);
    }

    fn send_to_runner(&mut self, line: String, cwd: Option<&Path>, cells: (u16, u16), ctx: &egui::Context) {
        // Execute each Run/Build/Test in a fresh PTY process. Never inject a
        // command into a running program or the user's unfinished shell input.
        let command = session::runner_command(cwd, line);
        let ctx = ctx.clone();
        let session = Session::spawn(command, cells.0, cells.1, move || ctx.request_repaint());
        if let Some(index) = self.tabs.iter().position(|t| {
            t.runner && t.session.as_ref().ok().is_none_or(Session::can_reuse)
        }) {
            self.tabs[index].session = session;
            self.active = index;
        } else {
            self.created += 1;
            self.tabs.push(Tab { number: self.created, runner: true, session });
            self.active = self.tabs.len() - 1;
        }
        self.reset_view();
    }

    fn open_tab(&mut self, cwd: Option<&Path>, cells: (u16, u16), ctx: &egui::Context, runner: bool) {
        self.created += 1;
        self.tabs.push(Tab { number: self.created, runner, session: spawn(cwd, cells, ctx, runner) });
        self.active = self.tabs.len() - 1;
        self.reset_view();
    }

    fn restart(&mut self, cwd: Option<&Path>, cells: (u16, u16), ctx: &egui::Context) {
        self.restart_with(|runner| spawn(cwd, cells, ctx, runner));
    }

    fn restart_with(&mut self, start: impl FnOnce(bool) -> Result<Session, String>) {
        if let Some(tab) = self.tabs.get_mut(self.active) {
            // Restart is an interactive session even when the previous tab ran a one-shot command.
            tab.session = start(false);
            self.reset_view();
            self.focus_requested = true;
        }
    }

    fn reset_view(&mut self) {
        self.selection = None;
        self.preedit.clear();
        self.scroll_rest = 0.0;
    }

    /// パネルの見出しの右側に出す、シェルの切り替えと追加・終了のボタン。右から順に並べる。
    pub fn header_ui(&mut self, ui: &mut egui::Ui, theme: &Theme) {
        if widgets::icon_button(ui, theme, Icon::Trash, &t("Kill Current Terminal")).clicked() {
            self.kill_active();
        }
        if widgets::icon_button(ui, theme, Icon::Plus, &t("New Terminal")).clicked() {
            self.new_terminal();
        }
        // 終了表示や翻訳を含めて測る。端末が多い場合もパネルの切り替えボタンを覆わない。
        let short = self.tabs.len() > 3;
        let mut width = 0.0;
        let mut labels = Vec::new();
        for (index, tab) in self.tabs.iter().enumerate() {
            let kind = if tab.runner { t("Run") } else { std::borrow::Cow::Borrowed(session::shell_label()) };
            let alive = tab.alive();
            let state = |base: String| if alive { base } else { tf("{label} (ended)", &[("label", &base)]) };
            let label = state(format!("{}: {kind}", tab.number));
            let text = if short { state(tab.number.to_string()) } else { label.clone() };
            let color = if index == self.active { theme.text } else { theme.text_dim };
            let galley = ui.painter().layout_no_wrap(text, egui::FontId::proportional(12.0), color);
            width += galley.size().x + 34.0 + ui.spacing().item_spacing.x;
            labels.push((label, kind, galley));
        }
        if width > ui.available_width() && !labels.is_empty() {
            let active = self.active.min(labels.len() - 1);
            let list = |ui: &mut egui::Ui| {
                for (index, (label, _, _)) in labels.iter().enumerate() {
                    let item = ui.selectable_label(index == active, label);
                    if item.clicked() {
                        self.command = Some(TabCommand::Select(index));
                        ui.close();
                    } else if item.middle_clicked() {
                        self.command = Some(TabCommand::Close(index));
                        ui.close();
                    }
                }
            };
            if ui.available_width() < 62.0 {
                let button = widgets::icon_button(ui, theme, Icon::Terminal, &labels[active].0);
                egui::Popup::menu(&button).show(list);
            } else {
                let selected = self.tabs[active].number.to_string();
                egui::ComboBox::from_id_salt("terminal-tabs")
                    .selected_text(selected)
                    .width(62.0)
                    .truncate()
                    .show_ui(ui, list)
                    .response.on_hover_text(&labels[active].0);
            }
            return;
        }
        for (index, (_, kind, galley)) in labels.into_iter().enumerate().rev() {
            let tab = &self.tabs[index];
            let selected = index == self.active;
            let color = if selected { theme.text } else { theme.text_dim };
            // 端末の絵つきの、丸いタブ。
            let (rect, response) = ui.allocate_exact_size(egui::vec2(galley.size().x + 34.0, 24.0), egui::Sense::click());
            let on = widgets::ease(ui.ctx(), response.id.with("on"), selected);
            let hover = widgets::ease(ui.ctx(), response.id.with("hover"), response.hovered() && !selected);
            let pill = rect.shrink2(egui::vec2(0.0, 1.0));
            ui.painter().rect_filled(pill, 8.0, theme.hover.gamma_multiply(hover));
            ui.painter().rect_filled(pill, 8.0, theme.selected_row_on(theme.panel_bg).gamma_multiply(on));
            let tint = widgets::blend(theme.text_dim, theme.accent_text(theme.panel_bg), on);
            crate::ui::icons::paint(ui.painter(), Icon::Terminal, egui::pos2(rect.left() + 14.0, rect.center().y), tint, 0.85);
            ui.painter().galley(egui::pos2(rect.left() + 26.0, rect.center().y - galley.size().y / 2.0), galley, color);
            if response.clicked() {
                self.command = Some(TabCommand::Select(index));
            } else if response.middle_clicked() {
                self.command = Some(TabCommand::Close(index));
            }
            response.on_hover_text(tf("{number}: {kind} (middle-click to close)", &[("number", &tab.number), ("kind", &kind)]));
        }
    }

    /// 終了したシェルの説明と、再起動のボタン。
    fn status_line(&mut self, ui: &mut egui::Ui, theme: &Theme) {
        let status = self.tabs.get(self.active).and_then(|tab| match &tab.session {
            Ok(s) => s.exit_code().map(|code| tf("The shell exited (exit code {code})", &[("code", &code)])),
            Err(_) => Some(t("Could not start the shell").into_owned()),
        });
        let Some(status) = status else { return };
        ui.horizontal_wrapped(|ui| {
            ui.add_space(8.0);
            icons::paint(
                ui.painter(),
                Icon::Info,
                ui.cursor().left_center() + vec2(7.0, 11.0),
                theme.text_dim,
                0.9,
            );
            ui.add_space(20.0);
            ui.label(egui::RichText::new(status).color(theme.text_dim));
            if widgets::button(ui, theme, &t("Restart"), false).clicked() {
                self.command = Some(TabCommand::Restart);
                ui.ctx().request_repaint();
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn terminal_view(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        cwd: Option<&Path>,
        area: Rect,
        grid: Rect,
        cells: (u16, u16),
        metrics: &Metrics,
    ) {
        let ctx = ui.ctx().clone();
        let Some(tab) = self.tabs.get_mut(self.active) else {
            self.focus_requested = false;
            let font = egui::FontId::proportional(13.0);
            let text = t("Click + to open a new terminal").into_owned();
            let galley = ui.painter().layout(text, font, theme.text_dim, area.width());
            ui.painter_at(area).galley(area.center() - galley.size() / 2.0, galley, theme.text_dim);
            return;
        };
        let session = match &mut tab.session {
            Ok(session) => session,
            Err(error) => {
                self.focus_requested = false;
                let font = egui::FontId::proportional(13.0);
                let text = tf("Cannot start the shell: {error}", &[("error", &error)]);
                let galley = ui.painter().layout(text, font, theme.text, grid.width());
                ui.painter_at(area).galley(grid.min, galley, theme.text);
                return;
            }
        };
        if session.size() != cells {
            session.resize(cells.0, cells.1);
            self.selection = None;
        }

        let response = ui.interact(area, view_id(), Sense::click_and_drag());
        if std::mem::take(&mut self.focus_requested)
            || response.clicked()
            || response.secondary_clicked()
            || response.drag_started()
        {
            response.request_focus();
        } else if response.has_focus() && response.clicked_elsewhere() {
            response.surrender_focus();
        }
        let focused = response.has_focus();

        let mut restart = false;
        if focused {
            // Tab・矢印・Esc で egui がフォーカスを移さないようにする。
            let filter = EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true };
            ui.memory_mut(|m| m.set_focus_lock_filter(view_id(), filter));
            if session.exit_code().is_none() {
                keyboard(&ctx, session, &mut self.selection, &mut self.preedit);
            } else {
                // Keep the output selectable after exit, without sending
                // keystrokes, paste or IME input to a dead process.
                self.preedit.clear();
                read_only_keyboard(&ctx, session, &mut self.selection);
                restart = ui.input(|i| i.key_pressed(Key::Enter));
            }
        } else {
            self.preedit.clear();
        }
        if response.hovered() {
            wheel(ui, session, metrics, &mut self.scroll_rest);
        }
        mouse(ui, &response, session, &mut self.selection, grid, metrics);

        let snapshot = view::snapshot(session.parser().screen_mut());
        self.selection = self.selection.filter(|s| s.valid_snapshot(&snapshot));
        let options = PaintOptions {
            theme,
            metrics,
            selection: self.selection,
            focused,
            preedit: &self.preedit.text,
            active_range: self.preedit.active.as_ref(),
        };
        let cursor = view::paint(&ui.painter_at(area), grid, &snapshot, &options);
        if response.hovered() {
            ctx.set_cursor_icon(egui::CursorIcon::Text);
        }

        // IME を有効にして、候補ウィンドウをカーソル位置に出す。
        if focused && session.exit_code().is_none() {
            let to_global = ctx.layer_transform_to_global(ui.layer_id()).unwrap_or_default();
            ctx.output_mut(|o| {
                o.ime = Some(egui::output::IMEOutput {
                    purpose: egui::IMEPurpose::Terminal,
                    rect: to_global * area,
                    cursor_rect: to_global * cursor,
                    should_interrupt_composition: false,
                });
            });
        }

        if restart {
            self.restart(cwd, cells, &ctx);
            ctx.request_repaint();
        }
    }
}

fn copy_selection(ctx: &egui::Context, session: &Session, selection: &mut Option<Selection>) -> bool {
    let Some(current) = selection.filter(|s| !s.is_empty()) else { return false };
    let mut parser = session.parser();
    let screen = parser.screen_mut();
    // An expired selection must not silently copy another line, or turn
    // a user's copy shortcut into an interrupt of a live process.
    if current.valid_for(screen) {
        ctx.copy_text(view::selection_text(screen, current));
    }
    *selection = None;
    true
}

/// The clipboard action alone is not a Control keystroke. Only a known
/// originating C/X shortcut on non-Mac platforms can send ^C/^X.
fn clipboard_input(key: Key, origin: Option<(Key, egui::Modifiers)>, app_cursor: bool, mac: bool,
    copy: impl FnOnce() -> bool, output: &mut Vec<u8>) {
    match (key, origin) {
        (Key::Copy, Some((Key::C, modifiers))) if !mac && modifiers.command_only() => {
            if !copy() {
                output.push(0x03);
            }
        }
        (Key::Cut, Some((Key::X, modifiers))) if !mac && modifiers.command_only() => {
            output.push(0x18);
        }
        (Key::Cut, Some((Key::Delete, modifiers))) if !mac && modifiers.shift && !modifiers.ctrl => {
            // Windows Shift+Delete retains the terminal's Delete keystroke.
            output.extend(keys::encode_key(Key::Delete, modifiers, app_cursor).unwrap_or_default());
        }
        _ => { copy(); }
    }
}

fn next_clipboard_origin(
    pending: &mut Option<(Key, egui::Modifiers)>, event: &Event,
) -> Option<(Key, egui::Modifiers)> {
    let origin = pending.take();
    match event {
        Event::ClipboardKey { key, modifiers } => {
            *pending = Some((*key, *modifiers));
            None
        }
        Event::Copy | Event::Cut => origin,
        _ => None,
    }
}

fn terminal_text(text: &str, modifiers: egui::Modifiers, mac: bool, output: &mut Vec<u8>) {
    if !mac && modifiers.alt && !modifiers.ctrl {
        output.push(0x1b);
    }
    output.extend_from_slice(text.as_bytes());
}

#[derive(Clone, Copy)]
enum TerminalInputAction {
    CopySelection,
    RequestPaste,
    ScrollPage(bool),
}

/// Translate an input frame, preserving event order. Tests can capture the
/// bytes and actions without creating a shell or sending anything to a PTY.
fn keyboard_input(events: Vec<Event>, frame_modifiers: egui::Modifiers, app_cursor: bool, bracketed: bool,
    mac: bool, preedit: &mut Preedit, mut action: impl FnMut(TerminalInputAction) -> bool) -> Vec<u8> {
    // An IME commit and its corresponding Enter can arrive in either order.
    // Avoid submitting the terminal line in that ambiguous frame; a normal
    // Enter in the following frame is unaffected. A bare CR/LF commit without
    // composition is still ignored as text, leaving the ordinary key intact.
    let composition = |text: &str| !text.is_empty() && text != "\r" && text != "\n";
    let ime_frame = !preedit.text.is_empty() || events.iter().any(|event| match event {
        Event::Ime(ImeEvent::Preedit { text, .. }) | Event::Ime(ImeEvent::Commit(text)) => composition(text),
        _ => false,
    });

    // The frame-level snapshot is the final modifier state, not the state of
    // earlier Text events. Native Text normally follows Key carrying its own
    // modifiers. ModifiersChanged also covers text without a mapped key.
    // When state before the first change is unknown, do not invent Alt.
    let mut text_modifiers = if events.iter().any(|event|
        matches!(event, Event::ModifiersChanged(_) | Event::WindowFocused(false))) {
        egui::Modifiers::NONE
    } else {
        frame_modifiers
    };
    let mut output = Vec::new();
    let mut clipboard_key = None;
    for event in events {
        // The metadata is valid only for the very next event. It must
        // never attach an old key to an injected or unrelated Copy/Cut.
        let origin = next_clipboard_origin(&mut clipboard_key, &event);
        match &event {
            Event::ModifiersChanged(modifiers) | Event::Key { modifiers, .. }
                | Event::ClipboardKey { modifiers, .. } => text_modifiers = *modifiers,
            Event::WindowFocused(false) => text_modifiers = egui::Modifiers::NONE,
            _ => {}
        }
        match event {
            Event::Text(text) => terminal_text(&text, text_modifiers, mac, &mut output),
            Event::Ime(ImeEvent::Preedit { text, active_range_chars }) => {
                if text == "\r" || text == "\n" {
                    preedit.clear();
                } else {
                    preedit.text = text;
                    preedit.active = active_range_chars;
                }
            }
            Event::Ime(ImeEvent::Commit(text)) => {
                preedit.clear();
                if text != "\r" && text != "\n" {
                    output.extend_from_slice(text.as_bytes());
                }
            }
            // 変換中に IME が切られたら、残った文字を消す(残すとキーが届かない)。
            Event::Ime(_) => preedit.clear(),
            Event::Copy | Event::Cut => {
                let key = if matches!(event, Event::Copy) { Key::Copy } else { Key::Cut };
                clipboard_input(key, origin, app_cursor, mac,
                    || action(TerminalInputAction::CopySelection), &mut output);
            }
            Event::Paste(text) => output.extend(keys::encode_paste(&text, bracketed)),
            Event::Key { key: Key::Enter, pressed: true, .. } if ime_frame => {},
            Event::Key { key, pressed: true, modifiers, .. }
                if preedit.text.is_empty() && !(mac && modifiers.command) => {
                let shifted = modifiers.ctrl && modifiers.shift;
                if shifted && key == Key::C {
                    action(TerminalInputAction::CopySelection);
                } else if shifted && key == Key::V {
                    action(TerminalInputAction::RequestPaste);
                } else if modifiers.shift_only() && matches!(key, Key::PageUp | Key::PageDown) {
                    action(TerminalInputAction::ScrollPage(key == Key::PageUp));
                } else if let Some(bytes) = keys::encode_key(key, modifiers, app_cursor) {
                    output.extend(bytes);
                }
            }
            _ => {}
        }
    }
    output
}

/// フォーカス中のキー入力をシェルへ送る。
fn keyboard(ctx: &egui::Context, session: &Session, selection: &mut Option<Selection>, preedit: &mut Preedit) {
    let (events, modifiers) = ctx.input(|i| (i.events.clone(), i.modifiers));
    let (app_cursor, bracketed, rows) = {
        let parser = session.parser();
        let screen = parser.screen();
        (screen.application_cursor(), screen.bracketed_paste(), screen.size().0)
    };
    let output = keyboard_input(events, modifiers, app_cursor, bracketed, cfg!(target_os = "macos"), preedit, |action| {
        match action {
            TerminalInputAction::CopySelection => copy_selection(ctx, session, selection),
            TerminalInputAction::RequestPaste => {
                ctx.send_viewport_cmd(ViewportCommand::RequestPaste);
                false
            }
            TerminalInputAction::ScrollPage(up) => {
                let page = isize::from(rows.saturating_sub(1) as i16);
                scroll(session, if up { page } else { -page });
                false
            }
        }
    });
    if !output.is_empty() {
        // 入力したら最新の行に戻る。
        session.parser().screen_mut().set_scrollback(0);
        *selection = None;
        session.send(output);
    }
}

/// A terminated session still exposes output and history, but not PTY input.
fn read_only_keyboard(ctx: &egui::Context, session: &Session, selection: &mut Option<Selection>) {
    for event in ctx.input(|i| i.events.clone()) {
        match event {
            Event::Copy | Event::Cut => { copy_selection(ctx, session, selection); }
            Event::Key { key: Key::C, pressed: true, modifiers, .. }
                if modifiers.ctrl || modifiers.command => { copy_selection(ctx, session, selection); }
            Event::Key { key, pressed: true, modifiers, .. }
                if modifiers.shift_only() && matches!(key, Key::PageUp | Key::PageDown) => {
                let page = isize::from(session.size().0.saturating_sub(1) as i16);
                scroll(session, if key == Key::PageUp { page } else { -page });
            }
            _ => {}
        }
    }
}

/// 正の値で過去の出力へさかのぼる。
fn scroll(session: &Session, lines: isize) {
    let mut parser = session.parser();
    let screen = parser.screen_mut();
    screen.set_scrollback(screen.scrollback().saturating_add_signed(lines));
}

fn wheel(ui: &egui::Ui, session: &Session, metrics: &Metrics, rest: &mut f32) {
    let delta = ui.input(|i| i.smooth_scroll_delta().y);
    if delta == 0.0 {
        return;
    }
    *rest += delta / metrics.cell.y;
    let lines = rest.trunc();
    *rest -= lines;
    if lines == 0.0 {
        return;
    }
    let (alternate, app_cursor) = {
        let parser = session.parser();
        (parser.screen().alternate_screen(), parser.screen().application_cursor())
    };
    if alternate {
        // 全画面のアプリ(less など)にはスクロールバックがないので、矢印キーを送る。
        let key = if lines > 0.0 { Key::ArrowUp } else { Key::ArrowDown };
        if session.exit_code().is_none() && let Some(bytes) = keys::encode_key(key, egui::Modifiers::NONE, app_cursor) {
            session.send(bytes.repeat((lines.abs() as usize).min(20)));
        }
    } else {
        scroll(session, lines as isize);
    }
}

/// ドラッグで選択、ダブルクリックで単語、右クリックでコピーか貼り付け。
fn mouse(
    ui: &egui::Ui,
    response: &egui::Response,
    session: &Session,
    selection: &mut Option<Selection>,
    grid: Rect,
    metrics: &Metrics,
) {
    let ctx = ui.ctx();
    if response.secondary_clicked() {
        if !copy_selection(ctx, session, selection) && session.exit_code().is_none() {
            ctx.send_viewport_cmd(ViewportCommand::RequestPaste);
        }
        return;
    }
    let Some(pointer) = response.interact_pointer_pos() else { return };

    let (rows, cols) = session.size();
    // 画面内の行と、文字の境目の列。
    let row_at = |y: f32| (((y - grid.top()) / metrics.cell.y).max(0.0) as u16).min(rows - 1);
    let col_at = |x: f32| (((x - grid.left()) / metrics.cell.x).round().max(0.0) as u16).min(cols);
    let point_at = |screen: &mut vt100::Screen, pos: egui::Pos2| {
        let line = screen.history_origin() + view::history_len(screen) - screen.scrollback()
            + usize::from(row_at(pos.y));
        Point { line, col: col_at(pos.x) }
    };

    if response.drag_started_by(PointerButton::Primary) {
        let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(pointer);
        let mut parser = session.parser();
        let screen = parser.screen_mut();
        let anchor = point_at(screen, origin);
        let head = point_at(screen, pointer);
        *selection = Some(Selection { anchor, head, revision: screen.selection_revision() });
    } else if response.dragged_by(PointerButton::Primary) {
        // 画面の外へドラッグしたら、そちらへスクロールする。
        if pointer.y < grid.top() {
            scroll(session, 1);
            ctx.request_repaint();
        } else if pointer.y > grid.bottom() {
            scroll(session, -1);
            ctx.request_repaint();
        }
        let mut parser = session.parser();
        let screen = parser.screen_mut();
        let head = point_at(screen, pointer);
        if let Some(current) = selection.as_mut().filter(|s| s.valid_for(screen)) {
            current.head = head;
        } else {
            *selection = None;
        }
    } else if response.triple_clicked() {
        let mut parser = session.parser();
        let screen = parser.screen_mut();
        let line = point_at(screen, pointer).line;
        *selection = Some(Selection { anchor: Point { line, col: 0 }, head: Point { line, col: cols },
            revision: screen.selection_revision() });
    } else if response.double_clicked() {
        let row = row_at(pointer.y);
        let col = (((pointer.x - grid.left()) / metrics.cell.x).max(0.0) as u16).min(cols - 1);
        let snapshot = view::snapshot(session.parser().screen_mut());
        let (start, end) = view::word_at(&snapshot, row, col);
        let line = snapshot.top_line + usize::from(row);
        *selection =
            Some(Selection { anchor: Point { line, col: start }, head: Point { line, col: end }, revision: snapshot.selection_revision });
    } else if response.clicked_by(PointerButton::Primary) {
        *selection = None;
    }
}

#[cfg(test)]
impl TerminalPanel {
    /// 外部プロセスからの出力がない、入力待ちの端末で描画を検査する。
    pub(crate) fn idle_for_test() -> Self {
        Self {
            tabs: vec![Tab { number: 1, runner: false, session: Ok(Session::idle_for_test()) }],
            created: 1,
            started: true,
            ..Self::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audit_ambiguous_clipboard_does_not_interrupt() {
        let mut output = Vec::new();
        clipboard_input(Key::Copy, None, false, false, || false, &mut output);
        clipboard_input(Key::Cut, None, false, false, || false, &mut output);
        assert!(output.is_empty(), "{output:?}");
        // Windows translated shortcuts: Ctrl+Insert and Ctrl+Shift+Delete
        // are clipboard actions even with no selection. A real Ctrl+C/X
        // still reaches the PTY, and Ctrl+C copies a selected range.
        let ctrl = egui::Modifiers { ctrl: true, command: true, ..Default::default() };
        for (action, key, mods) in [(Key::Copy, Key::Insert, ctrl),
            (Key::Cut, Key::Delete, ctrl | egui::Modifiers::SHIFT),
            (Key::Copy, Key::Copy, egui::Modifiers::NONE)] {
            clipboard_input(action, Some((key, mods)), false, false, || false, &mut output);
            assert!(output.is_empty(), "{key:?}: {output:?}");
        }
        clipboard_input(Key::Copy, Some((Key::C, ctrl)), false, false, || true, &mut output);
        assert!(output.is_empty());
        clipboard_input(Key::Copy, Some((Key::C, ctrl)), false, false, || false, &mut output);
        clipboard_input(Key::Cut, Some((Key::X, ctrl)), false, false, || false, &mut output);
        assert_eq!(output, [3, 24]);
        output.clear();
        clipboard_input(Key::Cut, Some((Key::Delete, egui::Modifiers::SHIFT)), false, false, || false, &mut output);
        assert_eq!(output, b"\x1b[3;2~");
    }

    #[test]
    fn audit_clipboard_origin_is_adjacent_and_never_reused() {
        let ctrl = egui::Modifiers { ctrl: true, command: true, ..Default::default() };
        let key = |key| Event::ClipboardKey { key, modifiers: ctrl };
        let mut origin = None;
        let mut output = Vec::new();
        for event in [
            key(Key::Insert), Event::Copy,
            key(Key::C), Event::Paste("text".into()), Event::Copy,
            key(Key::C), Event::Cut,
            key(Key::X), Event::Copy,
            key(Key::C), Event::Copy, Event::Copy,
            key(Key::X), Event::Cut, Event::Cut,
        ] {
            let from = next_clipboard_origin(&mut origin, &event);
            match event {
                Event::Copy | Event::Cut => {
                    let action = if event == Event::Copy { Key::Copy } else { Key::Cut };
                    clipboard_input(action, from, false, false, || false, &mut output);
                }
                _ => {}
            }
        }
        assert_eq!(output, [3, 24], "only the real adjacent Ctrl+C/X");
    }

    #[test]
    fn audit_clipboard_origin_does_not_change_standard_text_edit() {
        let ctx = egui::Context::default();
        let id = egui::Id::unique("clipboard-origin-text-edit-test");
        let mut text = "sample 日本".to_owned();
        let original = text.clone();
        let mut frame = |events| {
            let mut output = ctx.run_ui(egui::RawInput { events, focused: true, ..Default::default() },
                |ui| { ui.add(egui::TextEdit::singleline(&mut text).id(id)); });
            output.textures_delta.clear();
            output
        };
        frame(Vec::new());
        ctx.memory_mut(|m| m.request_focus(id));
        frame(Vec::new());
        let mut state = egui::TextEdit::load_state(&ctx, id).unwrap();
        state.cursor.set_char_range(Some(egui::text::CCursorRange::two(
            egui::text::CCursor::new(0), egui::text::CCursor::new(original.chars().count()))));
        state.store(&ctx, id);
        let modifiers = egui::Modifiers::COMMAND;
        let copied = frame(vec![Event::ClipboardKey { key: Key::C, modifiers }, Event::Copy]);
        assert_eq!(copied.platform_output.commands.iter().filter(|c|
            matches!(c, egui::OutputCommand::CopyText(value) if value == &original)).count(), 1);
        let cut = frame(vec![Event::ClipboardKey { key: Key::X, modifiers }, Event::Cut]);
        assert_eq!(cut.platform_output.commands.iter().filter(|c|
            matches!(c, egui::OutputCommand::CopyText(value) if value == &original)).count(), 1);
        assert!(text.is_empty());
    }

    #[test]
    fn audit_restart_runner_uses_interactive_shell() {
        for runner in [false, true] {
            let mut panel = TerminalPanel::default();
            panel.tabs.push(Tab { number: 1, runner, session: Err("exited".into()) });
            let mut called = false;
            panel.restart_with(|one_shot| {
                called = true;
                assert!(!one_shot, "restart needs the normal interactive shell");
                Ok(Session::idle_for_test())
            });
            assert!(called);
            assert!(panel.tabs[0].session.is_ok());
            assert_eq!(panel.tabs[0].runner, runner, "retain tab reuse category");
            assert!(panel.focus_requested);
        }
    }

    fn input_key(key: Key, modifiers: egui::Modifiers) -> Event {
        Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }
    }

    fn captured_input(events: Vec<Event>, modifiers: egui::Modifiers, mac: bool, preedit: &mut Preedit) -> Vec<u8> {
        keyboard_input(events, modifiers, false, false, mac, preedit, |_| panic!("unexpected terminal action"))
    }

    #[test]
    fn terminal_ime_confirmation_does_not_submit_line() {
        let enter = input_key(Key::Enter, egui::Modifiers::NONE);
        let pre = |text: &str| Event::Ime(ImeEvent::Preedit { text: text.into(), active_range_chars: None });
        let commit = Event::Ime(ImeEvent::Commit("日本".into()));
        for mac in [false, true] {
            for events in [
                vec![commit.clone(), enter.clone()],
                vec![enter.clone(), commit.clone()],
                vec![pre(""), enter.clone(), commit.clone()],
                vec![pre(""), commit.clone(), enter.clone()],
            ] {
                let mut preedit = Preedit::default();
                assert!(captured_input(vec![pre("にほん")], egui::Modifiers::NONE, mac, &mut preedit).is_empty());
                assert_eq!(captured_input(events, egui::Modifiers::NONE, mac, &mut preedit), "日本".as_bytes());
                assert!(preedit.text.is_empty());
                assert_eq!(captured_input(vec![enter.clone()], egui::Modifiers::NONE, mac, &mut preedit), b"\r");
            }
            // A commit packet can also arrive without a previous preedit.
            let mut preedit = Preedit::default();
            assert_eq!(captured_input(vec![commit.clone(), enter.clone()], egui::Modifiers::NONE, mac, &mut preedit), "日本".as_bytes());
            // A bare CR commit is not composition text and plain Enter remains available.
            assert_eq!(captured_input(vec![Event::Ime(ImeEvent::Commit("\r".into())), enter.clone()],
                egui::Modifiers::NONE, mac, &mut preedit), b"\r");
        }
    }

    #[test]
    fn terminal_text_uses_modifiers_in_event_order() {
        let none = egui::Modifiers::NONE;
        let alt = egui::Modifiers::ALT;
        let alt_gr = alt | egui::Modifiers::CTRL;
        let text = |text: &str| Event::Text(text.into());
        let mut preedit = Preedit::default();
        // First text is Alt-modified even though Alt is released by frame end.
        let events = vec![Event::ModifiersChanged(alt), input_key(Key::A, alt), text("a"),
            Event::ModifiersChanged(none), input_key(Key::B, none), text("b")];
        assert_eq!(captured_input(events.clone(), none, false, &mut preedit), b"\x1bab");
        assert_eq!(captured_input(events, none, true, &mut preedit), b"ab");
        // First ordinary text must not inherit a later Alt press.
        assert_eq!(captured_input(vec![input_key(Key::A, none), text("a"),
            Event::ModifiersChanged(alt), input_key(Key::B, alt), text("b")], alt, false, &mut preedit), b"a\x1bb");
        // Known modifier changes work for text without a mapped physical key.
        assert_eq!(captured_input(vec![Event::ModifiersChanged(none), text("日"),
            Event::ModifiersChanged(alt), text("x")], alt, false, &mut preedit), "日\x1bx".as_bytes());
        assert_eq!(captured_input(vec![Event::ModifiersChanged(alt_gr), text("ś")], alt_gr, false, &mut preedit), "ś".as_bytes());
        // Without state before a later change, avoid synthesizing a stray prefix.
        assert_eq!(captured_input(vec![text("日"), Event::ModifiersChanged(alt)], alt, false, &mut preedit), "日".as_bytes());
        assert_eq!(captured_input(vec![Event::WindowFocused(false), text("日")], alt, false, &mut preedit), "日".as_bytes());
    }

    #[test]
    fn terminal_input_keeps_selection_paste_and_scroll_actions() {
        let none = egui::Modifiers::NONE;
        let mut preedit = Preedit::default();
        for mac in [false, true] {
            let mut shifted_ctrl = egui::Modifiers::CTRL | egui::Modifiers::SHIFT;
            shifted_ctrl.command = !mac;
            let mut actions = Vec::new();
            let events = vec![input_key(Key::C, shifted_ctrl), input_key(Key::V, shifted_ctrl),
                input_key(Key::PageUp, egui::Modifiers::SHIFT), input_key(Key::PageDown, egui::Modifiers::SHIFT)];
            let bytes = keyboard_input(events, none, false, false, mac, &mut preedit, |action| {
                match action {
                    TerminalInputAction::CopySelection => { actions.push("copy"); true }
                    TerminalInputAction::RequestPaste => { actions.push("paste"); false }
                    TerminalInputAction::ScrollPage(true) => { actions.push("up"); false }
                    TerminalInputAction::ScrollPage(false) => { actions.push("down"); false }
                }
            });
            assert_eq!(actions, ["copy", "paste", "up", "down"]);
            assert!(bytes.is_empty(), "UI-only actions must not write terminal bytes");
        }
        for bracketed in [false, true] {
            let events = vec![Event::Text("前".into()), Event::Paste("日本\n語".into()),
                input_key(Key::Enter, none), Event::Text("後".into())];
            let bytes = keyboard_input(events, none, false, bracketed, false, &mut preedit,
                |_| panic!("paste content is not a UI action"));
            let expected = if bracketed { "前\x1b[200~日本\r語\x1b[201~\r後" } else { "前日本\r語\r後" };
            assert_eq!(bytes, expected.as_bytes());
        }
        // Mac Cmd+C is a UI copy even when no selection exists; it must not
        // turn into an interrupt. A raw command-key event also stays local.
        let cmd = egui::Modifiers::COMMAND | egui::Modifiers::MAC_CMD;
        for selected in [false, true] {
            let mut copied = 0;
            let events = vec![Event::ClipboardKey { key: Key::C, modifiers: cmd }, Event::Copy,
                input_key(Key::C, cmd)];
            let bytes = keyboard_input(events, cmd, false, false, true, &mut preedit, |action| {
                assert!(matches!(action, TerminalInputAction::CopySelection));
                copied += 1;
                selected
            });
            assert_eq!(copied, 1);
            assert!(bytes.is_empty());
        }
    }

    #[test]
    fn mac_clipboard_commands_are_not_terminal_controls_and_option_text_is_literal() {
        let mut output = Vec::new();
        for selected in [true, false] {
            for key in [Key::Copy, Key::Cut] {
                let mut attempted = false;
                clipboard_input(key, Some((Key::C, egui::Modifiers::COMMAND)), false, true,
                    || { attempted = true; selected }, &mut output);
                assert!(attempted);
                assert!(output.is_empty());
            }
        }
        terminal_text("Ω", egui::Modifiers::ALT, true, &mut output);
        assert_eq!(output, "Ω".as_bytes());
        assert_eq!(keys::encode_key(Key::C, egui::Modifiers::CTRL, false), Some(vec![3]));
        assert_eq!(keys::encode_key(Key::X, egui::Modifiers::CTRL, false), Some(vec![24]));
        output.clear();
        clipboard_input(Key::Copy, Some((Key::C, egui::Modifiers::COMMAND)), false, false, || false, &mut output);
        clipboard_input(Key::Cut, Some((Key::X, egui::Modifiers::COMMAND)), false, false, || false, &mut output);
        assert_eq!(output, [3, 24]);
    }

    #[test]
    fn ended_terminal_keeps_keyboard_copy_without_shell_input() {
        let ctx = egui::Context::default();
        let session = Session::idle_for_test();
        let revision = session.parser().screen().selection_revision();
        let mut selection = Some(Selection {
            anchor: Point { line: 0, col: 0 }, head: Point { line: 0, col: 2 }, revision,
        });
        let input = egui::RawInput { events: vec![Event::Copy], ..Default::default() };
        let mut output = ctx.run_ui(input, |_| read_only_keyboard(&ctx, &session, &mut selection));
        output.textures_delta.clear();
        assert!(selection.is_none());
        assert!(output.platform_output.commands.iter().any(|command|
            matches!(command, egui::output::OutputCommand::CopyText(text) if text == "PS")));
    }

    #[test]
    fn narrow_terminal_header_respects_the_space_left_by_panel_tabs() {
        // シェルを起動せず、終了済みの長いラベルでもメニューが枠内に入ることを確かめる。
        let ctx = egui::Context::default();
        let theme = Theme::dark();
        for count in [1, 3, 12] {
            let mut panel = TerminalPanel::default();
            for number in 1..=count {
                panel.tabs.push(Tab { number, runner: false, session: Err(String::new()) });
            }
            for width in [96.0, 120.0, 260.0, 900.0] {
                let mut output = ctx.run_ui(Default::default(), |ui| {
                    let rect = Rect::from_min_size(ui.max_rect().min, vec2(width, 34.0));
                    let layout = egui::Layout::right_to_left(egui::Align::Center);
                    let mut row = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(layout));
                    row.spacing_mut().item_spacing.x = 2.0;
                    panel.header_ui(&mut row, &theme);
                    assert!(rect.expand(0.5).contains_rect(row.min_rect()), "{count}: {width} {:?}", row.min_rect());
                });
                output.textures_delta.clear();
            }
        }
    }
}
