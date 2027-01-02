//! 右上に浮く検索・置換ウィジェットと「行へ移動」の入力欄。
use eframe::egui::{
    self, Align2, Color32, Frame, Id, Key, Margin, Modifiers, Painter, Rect, Sense, Stroke, StrokeKind,
    TextEdit, UiBuilder, pos2, vec2,
};

use super::matcher::{Matcher, Options};
use crate::i18n::{t, tf};
use crate::theme::Theme;
use crate::ui::widgets;

#[derive(Default)]
pub struct FindState {
    /// 表示しているエディター。入力欄の Id を左右で分ける。
    pub salt: u64,
    pub open: bool,
    pub replace_visible: bool,
    pub query: String,
    pub replacement: String,
    pub options: Options,
    /// 次の描画で検索欄にフォーカスして全選択する。
    pub focus_query: bool,
    pub matches: Vec<(usize, usize)>,
    /// `matches` を計算したときの検索条件の組み立て結果。
    pub matcher: Option<Matcher>,
    /// 正規表現の書き間違い。
    pub error: Option<String>,
    /// `matches` を計算したときの (ドキュメント, 本文の版, 検索語, 条件)。
    pub key: Option<(u64, u64, String, Options)>,
    /// 前のフレームで検索・置換欄がフォーカスを持っていたか。
    pub had_focus: bool,
}

impl FindState {
    /// Free cached search results, not the remembered search or UI state.
    /// Every navigation action revalidates/recomputes before using the list.
    pub(super) fn release_matches(&mut self) {
        self.matches = Vec::new();
        self.matcher = None;
        self.key = None;
    }

    pub fn set_literal_query(&mut self, text: &str) {
        self.query = if self.options.regex { regex::escape(text) } else { text.to_owned() };
    }

    pub fn query_id(&self) -> Id {
        Id::unique(("rustcode-find-query", self.salt))
    }

    fn replacement_id(&self) -> Id {
        Id::unique(("rustcode-find-replacement", self.salt))
    }

    pub(super) fn focused_field(&self, ctx: &egui::Context) -> Option<Id> {
        let focus = ctx.memory(|m| m.focused())?;
        self.field_text(focus).map(|_| focus)
    }

    pub(super) fn field_text(&self, id: Id) -> Option<&str> {
        if !self.open { return None; }
        if id == self.query_id() { Some(&self.query) }
        else if self.replace_visible && id == self.replacement_id() { Some(&self.replacement) }
        else { None }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FindAction {
    Next,
    Previous,
    /// 検索語か条件が変わった。
    Changed,
    Replace,
    ReplaceAll,
    Close,
}

/// 現在の選択以降で最初の一致(末尾を超えたら先頭へ)。
pub fn next_match(matches: &[(usize, usize)], from: usize) -> Option<usize> {
    let i = matches.partition_point(|m| m.0 < from);
    (!matches.is_empty()).then_some(if i < matches.len() { i } else { 0 })
}

/// `before` より前で終わる最後の一致(なければ末尾へ)。
pub fn previous_match(matches: &[(usize, usize)], before: usize) -> Option<usize> {
    let i = matches.partition_point(|m| m.1 <= before);
    (!matches.is_empty()).then(|| if i > 0 { i - 1 } else { matches.len() - 1 })
}

const ROW: f32 = 26.0;
const BUTTON: f32 = 22.0;
const PADDING: f32 = 5.0;
const GAP: f32 = 4.0;

/// 検索件数と矢印の幅を先に取り、狭いグループではこの 2 つを独立した行へ移す。
/// 検索結果が変わっても、入力中の欄やボタンは動かさない。
struct FindLayout {
    outer: Rect,
    expand: Rect,
    query: Rect,
    count: Rect,
    navigation: [Rect; 3],
    replacement: Rect,
    replace_buttons: [Rect; 2],
}

impl FindLayout {
    fn new(area: Rect, replace: bool) -> Self {
        let width = (area.width() - 16.0).clamp(0.0, 460.0);
        let compact = width < 360.0;
        let rows = 1 + usize::from(compact) + usize::from(replace);
        let height = rows as f32 * (ROW + GAP) - GAP + PADDING * 2.0;
        let outer = Rect::from_min_size(pos2(area.right() - width - 14.0, area.top() + 2.0), vec2(width, height));
        let inner = outer.shrink(PADDING);
        let expand = Rect::from_min_size(inner.min, vec2(18.0, ROW));
        let control = |right: f32, top: f32| {
            Rect::from_min_size(pos2(right - BUTTON, top + (ROW - BUTTON) / 2.0), vec2(BUTTON, BUTTON))
        };
        let close = control(inner.right(), inner.top());
        let status_top = if compact { inner.bottom() - ROW } else { inner.top() };
        let next = control(if compact { inner.right() } else { close.left() - 1.0 }, status_top);
        let previous = control(next.left() - 1.0, status_top);
        let count_right = previous.left() - GAP;
        let count_left = if compact { inner.left() + 3.0 } else { count_right - 110.0 };
        let count = Rect::from_min_max(pos2(count_left, status_top), pos2(count_right, status_top + ROW));
        let field_left = expand.right() + GAP;
        let field_right = if compact { close.left() - GAP } else { count.left() - 6.0 };
        let query = Rect::from_min_max(pos2(field_left, inner.top()), pos2(field_right, inner.top() + ROW));
        let y = query.bottom() + GAP;
        let end = if compact { inner.right() } else { field_right + 6.0 + BUTTON * 2.0 + 1.0 };
        let replace_all = control(end, y);
        let replace_one = control(replace_all.left() - 1.0, y);
        let replacement = Rect::from_min_max(pos2(field_left, y), pos2(replace_one.left() - 6.0, y + ROW));
        Self { outer, expand, query, count, navigation: [previous, next, close], replacement, replace_buttons: [replace_one, replace_all] }
    }
}

pub(super) fn obscures_match(area: Rect, replace: bool, matched: Rect) -> bool {
    FindLayout::new(area, replace).outer.intersects(matched)
}

/// Reserve a row for the open find controls when there is space for the editor below.
pub(super) fn docked_text_top(area: Rect, replace: bool, line_height: f32) -> f32 {
    let bottom = FindLayout::new(area, replace).outer.bottom() + 2.0;
    if area.bottom() - bottom >= line_height { bottom } else { area.top() }
}

#[derive(Clone, Copy)]
enum Icon {
    Expand(bool),
    Up,
    Down,
    Close,
    Replace,
    ReplaceAll,
}

fn paint_icon(painter: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let c = rect.center();
    let stroke = Stroke::new(1.3, color);
    let at = |x: f32, y: f32| c + vec2(x, y);
    let line = |a: (f32, f32), b: (f32, f32)| {
        painter.line_segment([at(a.0, a.1), at(b.0, b.1)], stroke);
    };
    let outline = |x: f32, y: f32, w: f32, h: f32| {
        let rect = Rect::from_min_size(at(x, y), vec2(w, h));
        painter.rect_stroke(rect, 1.0, stroke, StrokeKind::Middle);
    };
    match icon {
        Icon::Expand(open) => {
            if open {
                line((-4.0, -2.0), (0.0, 2.0));
                line((0.0, 2.0), (4.0, -2.0));
            } else {
                line((-2.0, -4.0), (2.0, 0.0));
                line((2.0, 0.0), (-2.0, 4.0));
            }
        }
        Icon::Up => {
            line((0.0, 6.0), (0.0, -5.0));
            line((-4.0, -1.0), (0.0, -5.0));
            line((4.0, -1.0), (0.0, -5.0));
        }
        Icon::Down => {
            line((0.0, -6.0), (0.0, 5.0));
            line((-4.0, 1.0), (0.0, 5.0));
            line((4.0, 1.0), (0.0, 5.0));
        }
        Icon::Close => {
            line((-4.0, -4.0), (4.0, 4.0));
            line((-4.0, 4.0), (4.0, -4.0));
        }
        // 1 つの枠を別の枠に差し替える矢印。
        Icon::Replace => {
            outline(-7.0, -7.0, 6.0, 6.0);
            outline(1.0, 1.0, 6.0, 6.0);
            line((2.0, -4.0), (4.0, -4.0));
            line((4.0, -4.0), (4.0, -1.0));
            line((-4.0, 2.0), (-4.0, 4.0));
            line((-4.0, 4.0), (-1.0, 4.0));
        }
        Icon::ReplaceAll => {
            outline(-7.0, -7.0, 5.0, 5.0);
            outline(-1.0, -7.0, 5.0, 5.0);
            outline(2.0, 2.0, 5.0, 5.0);
            outline(-4.0, 2.0, 5.0, 5.0);
            line((5.0, -5.0), (6.5, -5.0));
            line((6.5, -5.0), (6.5, -1.0));
        }
    }
}

/// Reuse the editor Find widget's established replacement icons in the
/// workspace search sidebar, without changing either icon's appearance.
pub(crate) fn paint_replace_icon(painter: &Painter, rect: Rect, all: bool, color: Color32) {
    paint_icon(painter, rect, if all { Icon::ReplaceAll } else { Icon::Replace }, color);
}

struct ButtonSpec<'a> {
    id: Id,
    icon: Icon,
    tip: &'a str,
    on: bool,
    enabled: bool,
}

fn button(ui: &mut egui::Ui, rect: Rect, theme: &Theme, spec: ButtonSpec) -> bool {
    let sense = if spec.enabled { Sense::click() } else { Sense::hover() };
    let response = ui.interact(rect, spec.id, sense).on_hover_text(spec.tip);
    let painter = ui.painter();
    if spec.on {
        painter.rect(
            rect,
            4.0,
            theme.accent.gamma_multiply(0.35),
            Stroke::new(1.0, theme.focus_border),
            StrokeKind::Inside,
        );
    } else if response.hovered() && spec.enabled {
        painter.rect_filled(rect, 4.0, theme.raised(theme.popup_bg, 0.1));
    }
    let color = if spec.enabled { theme.text } else { theme.text_dim.gamma_multiply(0.5) };
    paint_icon(painter, rect, spec.icon, color);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, spec.enabled, spec.tip));
    spec.enabled && response.clicked()
}

fn field_frame(ui: &egui::Ui, rect: Rect, theme: &Theme, focused: bool, error: bool) {
    let border = if error {
        theme.error
    } else if focused {
        theme.focus_border
    } else {
        theme.widget_border
    };
    ui.painter().rect(rect, 4.0, theme.widget_bg, Stroke::new(1.0, border), StrokeKind::Inside);
}

/// 枠の中に 1 行の入力欄を置く。`right` は右端に空ける幅。
fn field(
    ui: &mut egui::Ui,
    rect: Rect,
    id: Id,
    text: &mut String,
    hint: &str,
    right: i8,
) -> egui::text_edit::TextEditOutput {
    let builder = UiBuilder::new().max_rect(rect.shrink2(vec2(1.0, 1.0))).id_salt(id);
    let mut child = ui.new_child(builder);
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    let edit = TextEdit::singleline(text)
        .id(id)
        .frame(Frame::NONE.inner_margin(Margin { left: 6, right, top: 0, bottom: 0 }))
        .desired_width(f32::INFINITY)
        .min_size(vec2(0.0, rect.height() - 2.0))
        .align(Align2::LEFT_CENTER)
        .hint_text(hint.to_owned());
    crate::ui::search_menu_edit::show(&mut child, id, edit)
}

/// Consume only exact Alt search-option presses, never a whole frame's
/// text. Input events carry no exact key-to-text provenance. On Windows/Linux
/// accept only the conventional same-letter, immediately following ASCII
/// event as a shortcut companion; keep preceding, late, non-matching,
/// multi-character, and composing text intact.
fn take_alt_options(events: &mut Vec<egui::Event>, macos: bool, composing: bool) -> [bool; 3] {
    use egui::Event;
    let mut toggles = [false; 3];
    if composing || events.iter().any(|event| matches!(event, Event::Ime(_))) {
        return toggles;
    }
    let mut consumed = Vec::new();
    for (at, event) in events.iter().enumerate() {
        let Event::Key { key, modifiers, pressed: true, .. } = event else { continue };
        if !modifiers.matches_exact(Modifiers::ALT) { continue; }
        let (option, letter) = match key {
            Key::C => (0, "c"),
            Key::W => (1, "w"),
            Key::R => (2, "r"),
            _ => continue,
        };
        let following = &events[at + 1..];
        // macOS Option often produces text. Give that input precedence, as
        // before, even if a release occurs between the press and the text.
        if macos && following.iter().take_while(|e| !matches!(e, Event::Key { pressed: true, .. }))
            .any(|e| matches!(e, Event::Text(text) if !text.is_empty()))
        {
            continue;
        }
        toggles[option] = true;
        consumed.push(at);
        if !macos && matches!(following.first(), Some(Event::Text(text)) if text.eq_ignore_ascii_case(letter)) {
            consumed.push(at + 1);
        }
    }
    // Remove against the original event order; processing C/W/R separately
    // could accidentally pair a press with text from a different shortcut.
    let mut consumed = consumed.into_iter().peekable();
    let mut at = 0;
    events.retain(|_| {
        let remove = consumed.next_if_eq(&at).is_some();
        at += 1;
        !remove
    });
    toggles
}

fn take_find_options(input: &mut egui::InputState, macos: bool, composing: bool) -> [bool; 3] {
    // Other widgets can already have consumed processed events; the original
    // frame still records whether composition was present.
    let raw_ime = input.raw.events.iter().any(|event| matches!(event, egui::Event::Ime(_)));
    take_alt_options(&mut input.events, macos, composing || raw_ime)
}

/// `area` の右上に描く。`current` は選択中の一致の番号。
pub fn find_widget(
    ui: &mut egui::Ui,
    area: Rect,
    theme: &Theme,
    state: &mut FindState,
    current: Option<usize>,
) -> Vec<FindAction> {
    let mut actions = Vec::new();
    let salt = state.salt;
    let id = |name: &str| Id::unique(("rustcode-find", salt, name.to_owned()));
    let (query_id, replacement_id) = (state.query_id(), state.replacement_id());
    let replace_visible = state.replace_visible;
    let layout = FindLayout::new(area, replace_visible);
    let rect = layout.outer;

    // 編集中の欄で押したキーを先に調べる。
    let in_widget = ui.memory(|m| m.has_focus(query_id) || m.has_focus(replacement_id));
    let mut refocus = false;
    if in_widget {
        let composing = [query_id, replacement_id].into_iter().any(|id|
            ui.memory(|m| m.has_focus(id)) && crate::ui::search_menu_edit::composing(ui.ctx(), id));
        let toggles = ui.input_mut(|i| take_find_options(i, cfg!(target_os = "macos"), composing));
        for (option, pressed) in toggles.into_iter().enumerate() {
            if pressed {
                toggle(&mut state.options, option);
                actions.push(FindAction::Changed);
            }
        }
        let all = ui.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::ALT, Key::Enter));
        if all && state.replace_visible {
            actions.push(FindAction::ReplaceAll);
        }
    }

    ui.painter().add(theme.shadow().as_shape(rect, 8.0));
    ui.painter().rect(rect, 8.0, theme.popup_bg, Stroke::new(1.0, theme.border_strong()), StrokeKind::Inside);
    // 下にある本文へクリックが抜けないようにする。
    ui.interact(rect, id("background"), Sense::click_and_drag());

    let spec = ButtonSpec {
        id: id("expand"),
        icon: Icon::Expand(state.replace_visible),
        tip: &t("Toggle Replace"),
        on: false,
        enabled: true,
    };
    if button(ui, layout.expand, theme, spec) {
        state.replace_visible = !state.replace_visible;
        ui.ctx().request_repaint();
        refocus = true;
    }

    let input = layout.query;
    let has_error = state.error.is_some();
    field_frame(ui, input, theme, ui.memory(|m| m.has_focus(query_id)), has_error);
    let mut output = field(ui, input, query_id, &mut state.query, &t("Find"), 74);
    if state.focus_query {
        state.focus_query = false;
        output.response.request_focus();
        let end = egui::text::CCursor::new(state.query.chars().count());
        let all = egui::text::CCursorRange::two(egui::text::CCursor::new(0), end);
        output.state.cursor.set_char_range(Some(all));
        output.state.clone().store(ui.ctx(), query_id);
    }
    if output.response.changed() {
        actions.push(FindAction::Changed);
    }
    if output.response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
        actions.push(if ui.input(|i| i.modifiers.shift) { FindAction::Previous } else { FindAction::Next });
        output.response.request_focus();
    }

    use crate::search::SearchOption;
    let toggles = [
        (SearchOption::Case, crate::shortcuts::native_hint(t("Match Case (Alt+C)")), state.options.match_case),
        (SearchOption::Word, crate::shortcuts::native_hint(t("Match Whole Word (Alt+W)")), state.options.whole_word),
        (SearchOption::Regex, crate::shortcuts::native_hint(t("Use Regular Expression (Alt+R)")), state.options.regex),
    ];
    for (i, (option, tip, on)) in toggles.into_iter().enumerate() {
        let x = input.right() - 3.0 - (3 - i) as f32 * 23.0;
        let area = Rect::from_min_size(pos2(x, input.top() + 3.0), vec2(22.0, ROW - 6.0));
        if crate::search::option_button(ui, area, theme, id(&tip), option, &tip, on) {
            toggle(&mut state.options, i);
            actions.push(FindAction::Changed);
            refocus = true;
        }
    }

    let count_rect = layout.count;
    let (count, color) = match (state.query.is_empty(), state.matches.len(), current) {
        _ if has_error => (t("Invalid expression").into_owned(), theme.error),
        (true, ..) => (String::new(), theme.text_dim),
        (_, 0, _) => (t("No results").into_owned(), theme.error),
        (_, n, Some(i)) => (format!("{}/{n}", i + 1), theme.text),
        (_, n, None) => (tf("{n} found", &[("n", &n)]), theme.text),
    };
    let galley = widgets::fit(ui.painter(), &count, egui::FontId::proportional(12.0), color, count_rect.width());
    let elided = galley.elided;
    let at = count_rect.left_center() - vec2(0.0, galley.size().y / 2.0);
    ui.painter().with_clip_rect(count_rect).galley(at, galley, color);
    if let Some(error) = &state.error {
        ui.interact(count_rect, id("error"), Sense::hover()).on_hover_text(format!("{count}\n{error}"));
    } else if elided {
        ui.interact(count_rect, id("count"), Sense::hover()).on_hover_text(count);
    }

    let found = !state.matches.is_empty();
    let right_buttons = [
        (Icon::Up, t("Previous Match (Shift+Enter)"), FindAction::Previous, found),
        (Icon::Down, t("Next Match (Enter)"), FindAction::Next, found),
        (Icon::Close, t("Close (Esc)"), FindAction::Close, true),
    ];
    for (area, (icon, tip, action, enabled)) in layout.navigation.into_iter().zip(right_buttons) {
        if button(ui, area, theme, ButtonSpec { id: id(&tip), icon, tip: &tip, on: false, enabled }) {
            actions.push(action);
            refocus = action != FindAction::Close;
        }
    }

    // 開閉を押したフレームでは、次の配置が決まるまで古い行に置いたままにする。
    if replace_visible {
        let input = layout.replacement;
        field_frame(ui, input, theme, ui.memory(|m| m.has_focus(replacement_id)), false);
        let hint = if state.options.regex { t("Replace ($1 for groups)") } else { t("Replace") };
        let response = field(ui, input, replacement_id, &mut state.replacement, &hint, 6).response;
        if response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            actions.push(FindAction::Replace);
            response.request_focus();
        }
        let replacements = [
            (Icon::Replace, t("Replace (Enter)"), FindAction::Replace),
            (Icon::ReplaceAll, crate::shortcuts::native_hint(t("Replace All (Ctrl+Alt+Enter)")), FindAction::ReplaceAll),
        ];
        for (area, (icon, tip, action)) in layout.replace_buttons.into_iter().zip(replacements) {
            if button(ui, area, theme, ButtonSpec { id: id(&tip), icon, tip: &tip, on: false, enabled: found }) {
                actions.push(action);
                refocus = true;
            }
        }
    }

    if refocus {
        ui.memory_mut(|m| m.request_focus(query_id));
    }
    state.had_focus = ui.memory(|m| m.has_focus(query_id) || m.has_focus(replacement_id));
    actions
}

fn toggle(options: &mut Options, index: usize) {
    let flag = match index {
        0 => &mut options.match_case,
        1 => &mut options.whole_word,
        _ => &mut options.regex,
    };
    *flag = !*flag;
}

#[derive(Default)]
pub struct GotoState {
    pub salt: u64,
    pub input: String,
    focused_once: bool,
}

impl GotoState {
    pub fn new(salt: u64) -> Self {
        Self { salt, ..Default::default() }
    }
}

pub enum GotoResult {
    Open,
    Cancel,
    Jump { line: usize, col: usize },
}

/// "行" か "行:列" を読む。全角の数字と区切りも受け付ける。
pub fn parse_position(input: &str) -> Option<(usize, usize)> {
    let half: String = input
        .chars()
        .map(|c| match c {
            '０'..='９' => char::from(b'0' + (u32::from(c) - u32::from('０')) as u8),
            '：' | '，' | '、' | ',' => ':',
            _ => c,
        })
        .collect();
    let mut parts = half.trim().splitn(2, ':');
    let line = parts.next()?.trim().parse().ok()?;
    let col = parts.next().and_then(|c| c.trim().parse().ok()).unwrap_or(1);
    Some((line, col))
}

/// `area` の上部中央に描く。
pub fn goto_widget(
    ui: &mut egui::Ui,
    area: Rect,
    theme: &Theme,
    state: &mut GotoState,
    current_line: usize,
    line_count: usize,
    last_column: impl Fn(usize) -> usize,
) -> GotoResult {
    let id = Id::unique(("rustcode-goto-line", state.salt));
    let width = (area.width() - 16.0).clamp(0.0, 420.0);
    let rect = Align2::CENTER_TOP.align_size_within_rect(vec2(width, 62.0), area.shrink2(vec2(0.0, 4.0)));
    ui.painter().add(theme.shadow().as_shape(rect, 10.0));
    ui.painter().rect(rect, 10.0, theme.popup_bg, Stroke::new(1.0, theme.border_strong()), StrokeKind::Inside);
    ui.interact(rect, Id::unique(("rustcode-goto-background", state.salt)), Sense::click_and_drag());

    let inner = rect.shrink(8.0);
    let input = Rect::from_min_size(inner.min, vec2(inner.width(), ROW));
    field_frame(ui, input, theme, true, false);
    let response = field(ui, input, id, &mut state.input, &t("Line number (line:column)"), 6).response;
    let position = parse_position(&state.input).map(|(line, col)| {
        let line = line.clamp(1, line_count);
        (line, col.clamp(1, last_column(line)))
    });
    let help = match position {
        Some((line, col)) => tf("Go to line {line}, column {col} (Enter)", &[("line", &line), ("col", &col)]),
        None => tf("Current line: {current_line}. Enter a line number from 1 to {line_count}", &[("current_line", &current_line), ("line_count", &line_count)]),
    };
    let line = inner.with_min_y(input.bottom() + 2.0).shrink2(vec2(2.0, 0.0));
    let galley = widgets::fit(ui.painter(), &help, egui::FontId::proportional(11.5), theme.text_dim, line.width());
    if galley.elided {
        ui.interact(line, id.with("help"), Sense::hover()).on_hover_text(help);
    }
    let at = line.left_center() - vec2(0.0, galley.size().y / 2.0);
    ui.painter().with_clip_rect(line).galley(at, galley, theme.text_dim);
    if !state.focused_once {
        state.focused_once = true;
        response.request_focus();
        return GotoResult::Open;
    }
    if response.lost_focus() {
        let enter = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
        return match position {
            Some((line, col)) if enter => GotoResult::Jump { line, col },
            _ => GotoResult::Cancel,
        };
    }
    if !response.has_focus() {
        return GotoResult::Cancel;
    }
    GotoResult::Open
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alt_key(key: Key, pressed: bool) -> egui::Event {
        egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::ALT }
    }

    fn text(value: &str) -> egui::Event { egui::Event::Text(value.into()) }

    #[test]
    fn alt_search_toggles_preserve_unrelated_text_and_original_event_order() {
        let mut events = vec![text("before"), alt_key(Key::C, true), text("c"), text("日本語"),
            alt_key(Key::W, true), text("W"), text("after"), alt_key(Key::R, true), text("r")];
        assert_eq!(take_alt_options(&mut events, false, false), [true, true, true]);
        assert_eq!(events, vec![text("before"), text("日本語"), text("after")]);

        let mut events = vec![alt_key(Key::W, true), alt_key(Key::C, true), text("w")];
        assert_eq!(take_alt_options(&mut events, false, false), [true, true, false]);
        assert_eq!(events, vec![text("w")]);

        let release = alt_key(Key::R, false);
        let mut events = vec![alt_key(Key::R, true), release.clone(), text("r"), alt_key(Key::C, true), text("cat"),
            alt_key(Key::W, true), text("日本"), egui::Event::Paste("w".into())];
        assert_eq!(take_alt_options(&mut events, false, false), [true, true, true]);
        assert_eq!(events, vec![release, text("r"), text("cat"), text("日本"), egui::Event::Paste("w".into())]);
    }

    #[test]
    fn mac_option_and_ime_or_other_modifier_inputs_take_priority() {
        let original = vec![text("prefix"), alt_key(Key::C, true), alt_key(Key::C, false), text("ç")];
        let mut events = original.clone();
        assert_eq!(take_alt_options(&mut events, true, false), [false; 3]);
        assert_eq!(events, original);
        let mut events = vec![alt_key(Key::R, true)];
        assert_eq!(take_alt_options(&mut events, true, false), [false, false, true]);
        assert!(events.is_empty());

        for macos in [false, true] {
            for ime in [egui::Event::Ime(egui::ImeEvent::Commit("日本".into())),
                egui::Event::Ime(egui::ImeEvent::Preedit { text: "日".into(), active_range_chars: None })]
            {
                let original = vec![alt_key(Key::W, true), ime, text("w")];
                let mut events = original.clone();
                assert_eq!(take_alt_options(&mut events, macos, false), [false; 3]);
                assert_eq!(events, original);
            }
            let original = vec![alt_key(Key::C, true), text("c")];
            let mut events = original.clone();
            assert_eq!(take_alt_options(&mut events, macos, true), [false; 3]);
            assert_eq!(events, original);
            for modifiers in [Modifiers::ALT | Modifiers::CTRL, Modifiers::ALT | Modifiers::SHIFT] {
                let original = vec![egui::Event::Key { key: Key::C, physical_key: None, pressed: true, repeat: false, modifiers }, text("C")];
                let mut events = original.clone();
                assert_eq!(take_alt_options(&mut events, macos, false), [false; 3]);
                assert_eq!(events, original);
            }
        }
    }

    #[test]
    fn raw_frame_ime_still_protects_processed_search_events() {
        let mut input = egui::InputState::default();
        let original = vec![alt_key(Key::C, true), text("c")];
        input.events = original.clone();
        // Simulate an earlier widget taking the composition event from the
        // processed vector while RawInput retains it for the frame.
        input.raw.events = vec![egui::Event::Ime(egui::ImeEvent::Commit("日本".into()))];
        assert_eq!(take_find_options(&mut input, false, false), [false; 3]);
        assert_eq!(input.events, original);
        input.raw.events.clear();
        assert_eq!(take_find_options(&mut input, false, false), [true, false, false]);
        assert!(input.events.is_empty());
    }

    #[test]
    fn find_controls_fit_each_group_and_keep_the_match_count_clear() {
        for width in [200.0, 214.5, 260.0, 322.0, 375.5, 376.0, 421.0, 960.0] {
            let group = Rect::from_min_size(pos2(317.0, 94.0), vec2(width, 128.0));
            for replace in [false, true] {
                let layout = FindLayout::new(group, replace);
                assert!(group.contains_rect(layout.outer));
                let mut controls = vec![layout.expand, layout.query, layout.count];
                controls.extend(layout.navigation);
                if replace {
                    controls.push(layout.replacement);
                    controls.extend(layout.replace_buttons);
                }
                // Aa, ab, .* に 74、左の余白に 6、本文には 40 以上。
                assert!(layout.query.width() >= 120.0);
                assert!(layout.count.width() >= 100.0);
                for (i, control) in controls.iter().enumerate() {
                    assert!(control.is_positive() && layout.outer.contains_rect(*control), "{width} {control:?}");
                    for other in &controls[i + 1..] {
                        assert!(!control.intersects(*other), "{width} {control:?} / {other:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn narrow_search_controls_leave_first_document_line_uncovered() {
        for width in [310.0, 375.0, 376.0, 400.0, 476.0, 960.0] {
            let editor = Rect::from_min_size(pos2(317.0, 94.0), vec2(width, 266.0));
            for replace in [false, true] {
                let top = docked_text_top(editor, replace, 20.0);
                assert!(top > FindLayout::new(editor, replace).outer.bottom());
                assert!(editor.bottom() - top >= 20.0);
            }
        }
    }

    #[test]
    fn match_navigation_wraps() {
        let m = [(2, 4), (8, 10)];
        assert_eq!(next_match(&m, 0), Some(0));
        assert_eq!(next_match(&m, 3), Some(1));
        assert_eq!(next_match(&m, 9), Some(0));
        assert_eq!(previous_match(&m, 8), Some(0));
        assert_eq!(previous_match(&m, 2), Some(1));
        assert_eq!(next_match(&[], 0), None);
        assert_eq!(previous_match(&[], 0), None);
    }

    #[test]
    fn goto_accepts_full_width_digits() {
        assert_eq!(parse_position("12"), Some((12, 1)));
        assert_eq!(parse_position(" 3 : 7 "), Some((3, 7)));
        assert_eq!(parse_position("１２：３"), Some((12, 3)));
        assert_eq!(parse_position("abc"), None);
        assert_eq!(parse_position(""), None);
    }
}
