//! プラグインのクイックピック・入力欄・確認の画面(担当: UI)。回答は `AppAction::PluginDialog` で返す。
//!
//! どの画面にも、出したプラグインの名前を表示する(アプリの画面と見間違えないように)。
//! 画面が出ている間は、キー入力を本文などに渡さない。
use eframe::egui::text::{CCursor, CCursorRange};
use eframe::egui::text_edit::TextEditState;
use eframe::egui::{
    self, Align, CursorIcon, Event, FontId, Id, ImeEvent, Key, Layout, Modifiers, RichText, Sense, Stroke,
    StrokeKind, pos2, vec2,
};
use serde_json::Value;

use super::icons::{self, Icon};
use super::widgets;
use crate::app::App;
use crate::commands::AppAction;
use crate::i18n::{t, tf};
use crate::plugin::contrib::{DialogRequest, PendingDialog, PickItem};
use crate::theme::{self, Theme};

const WIDTH: f32 = 520.0;
/// 確認の画面は、出た直後の Enter やクリックを受け付けない(打っていた途中の誤操作を防ぐ)。
const CONFIRM_DELAY: f64 = 0.4;
/// この秒数のうちに何度もダイアログを出すプラグインには、止める手段を出す。
const REPEAT_WINDOW: f64 = 30.0;
const REPEAT_LIMIT: usize = 3;

/// 画面に出ているダイアログの状態。
struct Shown {
    dialog: PendingDialog,
    since: f64,
    /// クイックピックの検索語と、絞り込んだ項目の番号。
    query: String,
    filtered: Vec<usize>,
    /// `filtered` の中で選んでいる位置。
    cursor: usize,
    /// 複数選択でチェックした項目の番号。
    checked: Vec<bool>,
    /// Immutable for the life of the request; controls quick-pick row height.
    detailed: bool,
    /// 入力欄の文字。
    text: String,
    /// IME の変換中。
    composing: bool,
    // Keep native Enter activation for the focused footer control, including Cancel.
    action_focus: [Option<Id>; 3],
    started: bool,
}

#[derive(Default)]
pub(crate) struct PluginDialogs {
    shown: Option<Shown>,
    /// (読み込み番号, 出した時刻)。
    history: Vec<(u64, f64)>,
}

fn filter(items: &[PickItem], query: &str) -> Vec<usize> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    items
        .iter()
        .enumerate()
        .filter(|(_, item)| {
            if words.is_empty() {
                return true;
            }
            let all = format!("{}\n{}\n{}", item.label, item.description, item.detail).to_lowercase();
            words.iter().all(|w| all.contains(w))
        })
        .map(|(i, _)| i)
        .collect()
}

impl Shown {
    fn new(dialog: PendingDialog, since: f64) -> Self {
        let (filtered, checked, detailed, text) = match &dialog.request {
            DialogRequest::QuickPick { items, .. } => {
                ((0..items.len()).collect(), vec![false; items.len()], items.iter().any(|i| !i.detail.is_empty()), String::new())
            }
            DialogRequest::InputBox { value, .. } => (Vec::new(), Vec::new(), false, value.clone()),
            DialogRequest::Confirm { .. } => Default::default(),
        };
        Self {
            dialog,
            since,
            query: String::new(),
            filtered,
            cursor: 0,
            checked,
            detailed,
            text,
            composing: false,
            action_focus: [None; 3],
            started: false,
        }
    }

    /// このフレームの Enter が、変換の確定でなく決定の操作なら取り除いて true。
    fn take_enter(&mut self, ctx: &egui::Context) -> bool {
        let mut committed = false;
        ctx.input(|i| {
            for event in &i.events {
                match event {
                    Event::Ime(ImeEvent::Preedit { text, .. }) => self.composing = !text.is_empty(),
                    Event::Ime(ImeEvent::Commit(_)) => {
                        self.composing = false;
                        committed = true;
                    }
                    _ => {}
                }
            }
        });
        if self.composing || committed {
            // This Enter belongs to the IME. Leave the text/commit events for the text field.
            ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
            return false;
        }
        let action_focused = ctx.memory(|m| m.focused().is_some_and(|id| self.action_focus.contains(&Some(id))));
        !action_focused && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter))
    }
}

/// 何も選ばれていなければ、入力欄にフォーカスを戻す。
fn keep_focus(ui: &egui::Ui, id: Id) {
    if ui.memory(|m| m.focused()).is_none() {
        ui.memory_mut(|m| m.request_focus(id));
    }
}

fn header(ui: &mut egui::Ui, theme: &Theme, plugin: &str, id: &str, title: &str) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
        icons::paint(ui.painter(), Icon::Puzzle, rect.center(), theme.accent, 0.9);
        // 名前は作者が決められる(「RustCode」を名乗れる)ので、変えられない ID も出す。
        let shown = if plugin == id {
            tf("Plugin: {plugin}", &[("plugin", &plugin)])
        } else {
            tf("Plugin: {plugin} (ID: {id})", &[("plugin", &plugin), ("id", &id)])
        };
        let text = RichText::new(shown).small().color(theme.text_dim);
        ui.add(egui::Label::new(text).truncate());
    });
    if !title.is_empty() {
        let font = theme::semibold(ui.ctx(), 14.5);
        ui.add(egui::Label::new(RichText::new(title).font(font)).wrap());
    }
    ui.add_space(6.0);
}

/// 右寄せの OK とキャンセル。押されたら Some(OK か)。
fn ok_cancel(ui: &mut egui::Ui, theme: &Theme, action_focus: &mut [Option<Id>; 3]) -> Option<bool> {
    let mut pressed = None;
    ui.add_space(10.0);
    ui.allocate_ui_with_layout(vec2(ui.available_width(), 28.0), Layout::right_to_left(Align::Center).with_main_wrap(true), |ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let cancel = widgets::button(ui, theme, &t("Cancel"), false);
        action_focus[0] = Some(cancel.id);
        if cancel.clicked() {
            pressed = Some(false);
        }
        let ok = widgets::button(ui, theme, &t("OK"), true);
        action_focus[1] = Some(ok.id);
        if ok.clicked() {
            pressed = Some(true);
        }
    });
    pressed
}

fn consume_pick_toggle(input: &mut egui::InputState, composing: bool) -> bool {
    if cfg!(target_os = "macos") {
        // Cmd+Space belongs to Spotlight; physical Control+Space can switch IMEs.
        // A loose modifier match would also consume other system Space chords.
        if composing || input.events.iter().any(|event| matches!(event, egui::Event::Ime(_))) {
            return false;
        }
        let mut pressed = false;
        input.events.retain(|event| {
            let toggle = matches!(event, egui::Event::Key { key: Key::Space, modifiers, pressed: true, .. }
                if modifiers.command && modifiers.shift && !modifiers.ctrl && !modifiers.alt);
            pressed |= toggle;
            !toggle
        });
        pressed
    } else {
        input.consume_key(Modifiers::COMMAND, Key::Space)
    }
}

fn pick_toggle_hint(text: std::borrow::Cow<'_, str>) -> std::borrow::Cow<'_, str> {
    let text = crate::shortcuts::native_hint(text);
    if cfg!(target_os = "macos") {
        // Keep the localized key names in existing language packs; change only
        // this hint, not the general portable Ctrl-to-Cmd conversion.
        for (from, to) in [
            ("Cmd+Space", "Cmd+Shift+Space"), ("Cmd+Espace", "Cmd+Shift+Espace"),
            ("Cmd+Leertaste", "Cmd+Shift+Leertaste"), ("Cmd+Espaco", "Cmd+Shift+Espaco"),
            ("Cmd+Espaço", "Cmd+Shift+Espaço"), ("Cmd+Espacio", "Cmd+Shift+Espacio"),
        ] {
            if text.contains(from) { return text.replace(from, to).into(); }
        }
    }
    text
}

/// 選んだ値を返したら Some。
fn quick_pick(ui: &mut egui::Ui, theme: &Theme, shown: &mut Shown) -> Option<Value> {
    let ctx = ui.ctx().clone();
    let enter = shown.take_enter(&ctx);
    let DialogRequest::QuickPick { placeholder, items, multiple, .. } = &shown.dialog.request else { return None };
    let multiple = *multiple;
    let input = Id::unique(("plugin-pick", shown.dialog.task));
    let count = shown.filtered.len();
    let mut moved = false;
    ctx.input_mut(|i| {
        let mut step = |key, delta: isize| {
            if i.consume_key(Modifiers::NONE, key) && count > 0 {
                let next = shown.cursor as isize + delta;
                // 端の 1 つ先は反対側へ。
                shown.cursor = if delta.abs() == 1 {
                    next.rem_euclid(count as isize) as usize
                } else {
                    next.clamp(0, count as isize - 1) as usize
                };
                moved = true;
            }
        };
        step(Key::ArrowDown, 1);
        step(Key::ArrowUp, -1);
        step(Key::PageDown, 10);
        step(Key::PageUp, -10);
    });
    let toggle = multiple && ctx.input_mut(|input| consume_pick_toggle(input, shown.composing));

    let hint = if placeholder.is_empty() { t("Type to filter") } else { placeholder.as_str().into() };
    let response = ui.add(
        egui::TextEdit::singleline(&mut shown.query)
            .id(input)
            .hint_text(&*hint)
            .margin(vec2(8.0, 5.0))
            .desired_width(f32::INFINITY),
    );
    if response.changed() {
        shown.filtered = filter(items, &shown.query);
        shown.cursor = 0;
        moved = true;
    }
    if !shown.started {
        response.request_focus();
    }
    keep_focus(ui, input);
    ui.add_space(4.0);

    let mut clicked = None;
    let detailed = shown.detailed;
    let height = if detailed { 40.0 } else { 24.0 };
    if shown.filtered.is_empty() {
        ui.label(RichText::new(t("No matching items")).color(theme.text_dim));
    }
    ui.spacing_mut().item_spacing.y = 0.0;
    let list_height = (ctx.content_rect().height() - 260.0).clamp(96.0, 320.0);
    let mut area = egui::ScrollArea::vertical().max_height(list_height).id_salt(("plugin-pick-list", input));
    if moved {
        let target = shown.cursor as f32 * height - list_height / 2.0;
        area = area.vertical_scroll_offset(target.max(0.0));
    }
    area.show_rows(ui, height, shown.filtered.len(), |ui, range| {
        for row in range {
            let index = shown.filtered[row];
            let item = &items[index];
            let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
            let active = row == shown.cursor;
            if active {
                ui.painter().rect_filled(rect, 4.0, theme.accent.gamma_multiply(0.28));
            } else if response.hovered() {
                ui.painter().rect_filled(rect, 4.0, theme.hover);
            }
            let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
            let y = if detailed { rect.top() + 12.0 } else { rect.center().y };
            let mut x = rect.left() + 8.0;
            if multiple {
                let check = egui::Rect::from_center_size(pos2(x + 7.0, y), vec2(14.0, 14.0));
                painter.rect(check, 3.0, theme.widget_bg, Stroke::new(1.0, theme.widget_border), StrokeKind::Inside);
                if shown.checked[index] {
                    icons::paint(&painter, Icon::Check, check.center(), theme.text, 0.75);
                }
                x += 22.0;
            }
            let width = (rect.right() - 8.0 - x).max(1.0);
            let label_width = if item.description.is_empty() { width } else { width * 0.7 };
            let mut elided = false;
            let mut line = |text: &str, x: f32, y: f32, size: f32, color: egui::Color32, width: f32| {
                let galley = widgets::fit(&painter, text, FontId::proportional(size), color, width);
                elided |= galley.elided;
                let size = galley.size();
                painter.galley(pos2(x, y - size.y / 2.0), galley, color);
                x + size.x
            };
            let right = line(&item.label, x, y, 13.0, theme.text, label_width);
            if !item.description.is_empty() {
                let at = right + 8.0;
                line(&item.description, at, y, 12.0, theme.text_dim, rect.right() - 8.0 - at);
            }
            if !item.detail.is_empty() {
                line(&item.detail, x, rect.top() + 29.0, 11.5, theme.text_dim, width);
            }
            let response = if elided {
                response.on_hover_ui(|ui| {
                    ui.set_max_width(420.0);
                    for field in [&item.label, &item.description, &item.detail] {
                        if !field.is_empty() {
                            ui.add(egui::Label::new(field.as_str()).wrap());
                        }
                    }
                })
            } else {
                response
            };
            if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                shown.cursor = row;
                clicked = Some(index);
            }
        }
    });

    let current = shown.filtered.get(shown.cursor).copied();
    if multiple {
        for index in clicked.into_iter().chain(current.filter(|_| toggle)) {
            shown.checked[index] = !shown.checked[index];
            ctx.request_repaint();
        }
        ui.add_space(4.0);
        let selected = shown.checked.iter().filter(|c| **c).count();
        let hint = pick_toggle_hint(tf("{count} selected. Click or press Ctrl+Space to select, Enter to confirm", &[("count", &selected)]).into());
        ui.label(RichText::new(hint).small().color(theme.text_dim));
        let button = ok_cancel(ui, theme, &mut shown.action_focus);
        if button == Some(false) {
            return Some(Value::Null);
        }
        return (enter || button == Some(true)).then(|| {
            let values = items.iter().zip(&shown.checked).filter(|(_, c)| **c).map(|(i, _)| i.value.clone());
            Value::Array(values.collect())
        });
    }
    let chosen = clicked.or_else(|| current.filter(|_| enter));
    chosen.map(|i| items[i].value.clone())
}

fn input_box(ui: &mut egui::Ui, theme: &Theme, shown: &mut Shown) -> Option<Value> {
    let DialogRequest::InputBox { prompt, placeholder, password, .. } = &shown.dialog.request else { return None };
    let (prompt, placeholder, password) = (prompt.clone(), placeholder.clone(), *password);
    let ctx = ui.ctx().clone();
    let input = Id::unique(("plugin-input", shown.dialog.task));
    let enter = shown.take_enter(&ctx);
    if !prompt.is_empty() {
        ui.add(egui::Label::new(prompt).wrap());
        ui.add_space(4.0);
    }
    if !shown.started {
        // 最初の値は、打ち直せるように選んでおく。
        let mut state = TextEditState::default();
        let end = CCursor::new(shown.text.chars().count());
        state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(0), end)));
        state.store(&ctx, input);
        ctx.memory_mut(|m| m.request_focus(input));
    }
    ui.add(
        egui::TextEdit::singleline(&mut shown.text)
            .id(input)
            .password(password)
            .hint_text(placeholder)
            .margin(vec2(8.0, 5.0))
            .desired_width(f32::INFINITY),
    );
    keep_focus(ui, input);
    if password {
        ui.add_space(4.0);
        let note = tf("What you type is passed to the plugin {plugin}.", &[("plugin", &shown.dialog.plugin_name)]);
        ui.add(egui::Label::new(RichText::new(note).small().color(theme.warning)).wrap());
    }
    match ok_cancel(ui, theme, &mut shown.action_focus) {
        Some(false) => Some(Value::Null),
        Some(true) => Some(Value::from(shown.text.clone())),
        None => enter.then(|| Value::from(shown.text.clone())),
    }
}

fn confirm_button_label(default_ok: bool, label: &str) -> std::borrow::Cow<'_, str> {
    if default_ok { t("OK") } else { std::borrow::Cow::Borrowed(label) }
}

fn confirm(ui: &mut egui::Ui, theme: &Theme, shown: &mut Shown) -> Option<Value> {
    let DialogRequest::Confirm { message, buttons, default_ok, .. } = &shown.dialog.request else { return None };
    egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
        ui.add(egui::Label::new(message).wrap().selectable(true));
    });
    let waited = ui.input(|i| i.time) - shown.since;
    let ready = waited >= CONFIRM_DELAY;
    if !ready {
        ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(CONFIRM_DELAY - waited));
    }
    let mut answer = None;
    ui.add_space(14.0);
    let mut primary = None;
    ui.allocate_ui_with_layout(vec2(ui.available_width(), 28.0), Layout::right_to_left(Align::Center).with_main_wrap(true), |ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.add_enabled_ui(ready, |ui| {
            for (i, label) in buttons.iter().enumerate().rev() {
                // Localize only the built-in caption, never the value returned to the plugin.
                let response = widgets::button(ui, theme, &confirm_button_label(*default_ok, label), i == 0);
                if i == 0 {
                    primary = Some(response.id);
                }
                if response.clicked() && ready {
                    answer = Some(Value::from(label.clone()));
                }
            }
        });
    });
    // 待ってから、主な操作を Enter で押せるようにする。
    if ready && !shown.started {
        if let Some(id) = primary {
            ui.memory_mut(|m| m.request_focus(id));
        }
        shown.started = true;
    }
    answer
}

impl App {
    /// ダイアログを出す直前に、本文や入力欄からフォーカスを外す(モーダルが効くのは次のフレームから)。
    pub(crate) fn yield_to_plugin_dialog(&mut self, ctx: &egui::Context) {
        let Some(task) = self.plugins.front_dialog_task() else {
            self.plugin_dialogs.shown = None;
            return;
        };
        let new = self.plugin_dialogs.shown.as_ref().is_none_or(|s| s.dialog.task != task);
        if new && self.plugin_dialog_may_show() && let Some(id) = ctx.memory(|m| m.focused()) {
            ctx.memory_mut(|m| m.surrender_focus(id));
        }
    }

    /// アプリのダイアログ(権限の確認など)やパレットが先。変換中は確定を待つ。
    fn plugin_dialog_may_show(&self) -> bool {
        self.dialog.is_none() && !self.palette.is_open() && !self.git.dialog_open() && !self.is_composing()
    }

    pub(crate) fn plugin_dialogs(&mut self, ctx: &egui::Context, actions: &mut Vec<AppAction>) {
        let Some(task) = self.plugins.front_dialog_task() else {
            self.plugin_dialogs.shown = None;
            return;
        };
        let new = self.plugin_dialogs.shown.as_ref().is_none_or(|s| s.dialog.task != task);
        let blocked = self.dialog.is_some() || self.palette.is_open() || self.git.dialog_open();
        if blocked || (new && self.is_composing()) {
            return;
        }
        let time = ctx.input(|i| i.time);
        if new {
            let Some(dialog) = self.plugins.front_dialog() else { return };
            self.plugin_dialogs.history.retain(|h| time - h.1 < REPEAT_WINDOW);
            self.plugin_dialogs.history.push((dialog.instance, time));
            if let Some(id) = ctx.memory(|m| m.focused()) {
                ctx.memory_mut(|m| m.surrender_focus(id));
            }
            self.plugin_dialogs.shown = Some(Shown::new(dialog, time));
            ctx.request_repaint();
        }
        let repeats = self
            .plugin_dialogs
            .shown
            .as_ref()
            .map_or(0, |s| self.plugin_dialogs.history.iter().filter(|h| h.0 == s.dialog.instance).count());
        let Some(shown) = &mut self.plugin_dialogs.shown else { return };
        let theme = self.theme.clone();
        let mut answer = None;
        let mut disable = false;
        let modal = egui::Modal::new(Id::unique("plugin-dialog"))
            .frame(theme.popup_frame().inner_margin(16.0))
            .backdrop_color(theme.modal_backdrop())
            .show(ctx, |ui| {
                ui.set_width(WIDTH.min(ui.ctx().content_rect().width() - 80.0).max(280.0));
                let (title, fallback) = match &shown.dialog.request {
                    DialogRequest::QuickPick { title, .. } => (title, t("Choose an item")),
                    DialogRequest::InputBox { title, .. } => (title, t("Enter a value")),
                    DialogRequest::Confirm { title, .. } => (title, t("Confirm")),
                };
                let title = if title.is_empty() { fallback.into_owned() } else { title.clone() };
                header(ui, &theme, &shown.dialog.plugin_name, &shown.dialog.plugin_id, &title);
                answer = match shown.dialog.request {
                    DialogRequest::QuickPick { .. } => quick_pick(ui, &theme, shown),
                    DialogRequest::InputBox { .. } => input_box(ui, &theme, shown),
                    DialogRequest::Confirm { .. } => confirm(ui, &theme, shown),
                };
                if !matches!(shown.dialog.request, DialogRequest::Confirm { .. }) {
                    shown.started = true;
                }
                if repeats >= REPEAT_LIMIT {
                    ui.add_space(8.0);
                    let link = ui.link(RichText::new(t("Disable this plugin (stops the dialogs)")).small());
                    shown.action_focus[2] = Some(link.id);
                    disable = link.clicked();
                }
            });
        if disable || (answer.is_none() && modal.should_close()) {
            answer = Some(Value::Null);
        }
        let instance = shown.dialog.instance;
        if let Some(answer) = answer {
            // 閉じるダイアログの入力欄にフォーカスが残ると、元の欄へ戻す処理が働かない。
            if let Some(id) = ctx.memory(|m| m.focused()) {
                ctx.memory_mut(|m| m.surrender_focus(id));
            }
            actions.push(AppAction::PluginDialog(answer));
            if disable && let Some(id) = self.plugins.plugin_of_instance(instance) {
                self.notify(t("Plugin disabled. You can enable it again in the Extensions view."));
                actions.push(AppAction::SetPluginEnabled { id, enabled: false });
            }
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_default_confirm_caption_uses_the_display_language() {
        let table = [("OK".to_owned(), "Aceptar".to_owned())].into_iter().collect();
        crate::i18n::set_packs(vec![crate::i18n::Pack { language: "es".into(), name: "Español".into(), table }]);
        crate::i18n::set_language("es");
        assert_eq!(confirm_button_label(true, "OK"), "Aceptar");
        assert_eq!(confirm_button_label(false, "OK"), "OK");
        assert_eq!(confirm_button_label(false, "Custom"), "Custom");
        crate::i18n::set_language("en");
        crate::i18n::set_packs(vec![]);
    }

    fn item(label: &str, description: &str, detail: &str) -> PickItem {
        PickItem {
            label: label.into(),
            description: description.into(),
            detail: detail.into(),
            value: Value::from(label),
        }
    }

    #[test]
    fn pick_toggle_hint_and_binding_agree_on_this_platform() {
        let cmd = Modifiers::COMMAND | if cfg!(target_os = "macos") { Modifiers::MAC_CMD } else { Modifiers::CTRL };
        let expected = if cfg!(target_os = "macos") { "Cmd+Shift+Space" } else { "Ctrl+Space" };
        assert_eq!(pick_toggle_hint("Ctrl+Space".into()), expected);
        let event = |modifiers| egui::Event::Key { key: Key::Space, physical_key: None, pressed: true, repeat: false, modifiers };
        let mut input = egui::InputState::default();
        let toggle = if cfg!(target_os = "macos") { cmd | Modifiers::SHIFT } else { cmd };
        input.events.push(event(toggle));
        assert!(consume_pick_toggle(&mut input, false));
        assert!(input.events.is_empty());

        if cfg!(target_os = "macos") {
            assert_eq!(pick_toggle_hint("Ctrl+Espace".into()), "Cmd+Shift+Espace");
            assert_eq!(pick_toggle_hint("Ctrl+Leertaste".into()), "Cmd+Shift+Leertaste");
            assert_eq!(pick_toggle_hint("Ctrl+Espacio".into()), "Cmd+Shift+Espacio");
            for mods in [cmd, Modifiers::CTRL, Modifiers::CTRL | Modifiers::SHIFT, toggle | Modifiers::ALT, toggle | Modifiers::CTRL] {
                input.events = vec![event(mods)];
                assert!(!consume_pick_toggle(&mut input, false));
                assert_eq!(input.events.len(), 1);
            }
            input.events = vec![event(toggle)];
            assert!(!consume_pick_toggle(&mut input, true));
            assert_eq!(input.events.len(), 1);
            input.events = vec![event(toggle), egui::Event::Ime(egui::ImeEvent::Commit("a".into()))];
            assert!(!consume_pick_toggle(&mut input, false));
            assert_eq!(input.events.len(), 2);
        }
    }

    #[test]
    fn filtering_matches_every_word_in_any_field_ignoring_case() {
        let items = [item("Apple Pie", "赤い", "焼き菓子"), item("banana", "黄色", ""), item("Cherry", "", "赤い実")];
        assert_eq!(filter(&items, ""), [0, 1, 2]);
        assert_eq!(filter(&items, "  "), [0, 1, 2]);
        assert_eq!(filter(&items, "APPLE"), [0]);
        assert_eq!(filter(&items, "赤い"), [0, 2], "補足も対象");
        assert_eq!(filter(&items, "pie 赤い"), [0], "スペース区切りはすべて満たす");
        assert!(filter(&items, "zzz").is_empty());
    }
}
