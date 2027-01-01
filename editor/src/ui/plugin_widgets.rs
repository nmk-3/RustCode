//! プラグインの部品(`Widget`)の描画(担当: UI)。操作は `UiEvent` で返す。
//!
//! 入力欄などの値は `ViewState::values` を描く。操作は `Change` で返し、ホストが値を書き換える。
//! 選択中の行や開いたまとまりは、画面側だけで覚える。
use std::collections::{BTreeMap, HashMap, HashSet};

use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Id, Key, Modifiers, Pos2, Rect, RichText, Sense, Shape, Stroke,
    StrokeKind, pos2, vec2,
};
use serde_json::{Value, json};

use super::icons::{self, Icon};
use super::{plugin_markdown, widgets};
use crate::plugin::contrib::{CanvasShape, ListItem, Tone, TreeNode, UiEvent, UiEventKind, ViewState, Widget};
use crate::theme::{self, Theme};

const ROW: f32 = 22.0;
const INDENT: f32 = 14.0;
/// 描く表の列の上限。
const MAX_COLUMNS: usize = 32;
const MAX_COLUMN_WIDTH: f32 = 280.0;
/// 列の幅を決めるために調べる行数。
const MEASURED_ROWS: usize = 100;

fn table_columns(headers: &[String], rows: &[Vec<String>]) -> usize {
    headers.len().max(rows.iter().map(Vec::len).max().unwrap_or(0)).min(MAX_COLUMNS)
}

/// "#RRGGBB" "#RRGGBBAA" か、テーマの色の名前。
pub(crate) fn color(theme: &Theme, name: &str) -> Option<Color32> {
    if let Some(hex) = name.strip_prefix('#') {
        let value = u32::from_str_radix(hex, 16).ok().filter(|_| hex.len() == 6 || hex.len() == 8)?;
        let value = if hex.len() == 6 { (value << 8) | 0xff } else { value };
        let [r, g, b, a] = value.to_be_bytes();
        return Some(Color32::from_rgba_unmultiplied(r, g, b, a));
    }
    Some(match name {
        "text" => theme.text,
        "dim" => theme.text_dim,
        "accent" => theme.accent,
        "error" => theme.error,
        "warning" => theme.warning,
        "info" => theme.info,
        "success" => theme.git_added,
        "background" => theme.editor_bg,
        "border" => theme.border,
        _ => return None,
    })
}

struct Cx<'a> {
    theme: &'a Theme,
    plugin: &'a str,
    view: &'a str,
    values: &'a BTreeMap<String, Value>,
    base: Id,
    /// この描画で使った部品の id(同じ id が 2 つあっても egui の Id がぶつからないように)。
    seen: HashSet<Id>,
    events: Vec<UiEvent>,
}

impl Cx<'_> {
    fn emit(&mut self, widget: &str, kind: UiEventKind, value: Value, command: &Option<String>, arg: &Value) {
        self.events.push(UiEvent {
            plugin: self.plugin.to_owned(),
            view: self.view.to_owned(),
            widget: widget.to_owned(),
            kind,
            value,
            command: command.clone(),
            arg: arg.clone(),
        });
    }

    fn id(&mut self, widget: &str) -> Id {
        let mut id = self.base.with(widget);
        let mut n = 0;
        while !self.seen.insert(id) {
            n += 1;
            id = self.base.with((widget, n));
        }
        id
    }

    fn text(&self, widget: &str) -> String {
        match self.values.get(widget) {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) | None => String::new(),
            Some(other) => other.to_string(),
        }
    }

    fn label(&self, ui: &mut egui::Ui, label: &str) {
        if !label.is_empty() {
            ui.add(egui::Label::new(RichText::new(label).small().color(self.theme.text_dim)).wrap());
        }
    }

    fn widgets(&mut self, ui: &mut egui::Ui, list: &[Widget], in_row: bool) {
        for (i, widget) in list.iter().enumerate() {
            ui.push_id(i, |ui| self.widget(ui, widget, in_row));
        }
    }

    fn widget(&mut self, ui: &mut egui::Ui, widget: &Widget, in_row: bool) {
        let theme = self.theme;
        match widget {
            Widget::Label { text, tone } => {
                let color = match tone {
                    Tone::Normal => theme.text,
                    Tone::Dim => theme.text_dim,
                    Tone::Info => theme.info,
                    Tone::Success => theme.git_added,
                    Tone::Warning => theme.warning,
                    Tone::Error => theme.error,
                };
                ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
            }
            Widget::Heading { text } => {
                let font = theme::semibold(ui.ctx(), 13.5);
                ui.add(egui::Label::new(RichText::new(text).font(font)).wrap());
            }
            Widget::Separator => {
                if in_row {
                    ui.separator();
                } else {
                    ui.add_space(2.0);
                    widgets::divider(ui, theme);
                    ui.add_space(2.0);
                }
            }
            Widget::Button { id, text, command, arg, primary } => {
                let mut button = egui::Button::new(RichText::new(text)).wrap();
                if *primary {
                    button = egui::Button::new(RichText::new(text).color(theme.button_fg))
                        .fill(theme.button_bg)
                        .wrap();
                }
                if ui.add(button).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    self.emit(id, UiEventKind::Click, Value::Null, command, arg);
                }
            }
            Widget::Input { id, label, placeholder, multiline, command, arg, .. } => {
                self.input(ui, id, label, placeholder, *multiline, in_row, command, arg);
            }
            Widget::Checkbox { id, label, command, arg, .. } => {
                let mut checked = self.values.get(id).and_then(Value::as_bool).unwrap_or(false);
                if ui.checkbox(&mut checked, label).changed() {
                    self.emit(id, UiEventKind::Change, checked.into(), command, arg);
                }
            }
            Widget::Dropdown { id, label, options, command, arg, .. } => {
                self.label(ui, label);
                let current = self.text(id);
                let mut chosen = None;
                let width = if in_row { 140.0 } else { ui.available_width() };
                egui::ComboBox::from_id_salt(self.id(id))
                    .selected_text(&current)
                    .width(width)
                    .truncate()
                    .show_ui(ui, |ui| {
                        for option in options {
                            if ui.selectable_label(*option == current, option).clicked() {
                                chosen = Some(option.clone());
                            }
                        }
                    });
                if let Some(chosen) = chosen.filter(|c| *c != current) {
                    self.emit(id, UiEventKind::Change, chosen.into(), command, arg);
                }
            }
            Widget::List { id, items, command, arg } => self.list(ui, id, items, command, arg),
            Widget::Tree { id, nodes, command, arg } => self.tree(ui, id, nodes, command, arg),
            Widget::Table { id, columns, rows, command, arg } => self.table(ui, id, columns, rows, command, arg),
            Widget::Progress { value, label } => {
                self.label(ui, label);
                progress(ui, theme, *value, if in_row { 140.0 } else { ui.available_width() });
            }
            Widget::Markdown { text } => {
                let id = self.id("markdown");
                plugin_markdown::show(ui, theme, id, text);
            }
            Widget::Row { children } => {
                ui.horizontal_wrapped(|ui| self.widgets(ui, children, true));
            }
            Widget::Section { id, title, expanded, children } => {
                self.section(ui, id, title, *expanded, children);
            }
            Widget::Slider { id, label, min, max, step, command, arg, .. } => {
                self.label(ui, label);
                let draft_id = self.id(id).with("draft");
                let stored = self.values.get(id).and_then(Value::as_f64).unwrap_or(*min);
                let mut value = ui.data(|d| d.get_temp::<f64>(draft_id)).unwrap_or(stored);
                // Always-clamping also rounds a stored value while drawing,
                // which must not trigger a plugin command. Commit typed values
                // only when the numeric field finishes editing.
                let mut slider = egui::Slider::new(&mut value, *min..=*max)
                    .clamping(egui::SliderClamping::Edits)
                    .update_while_editing(false);
                if *step > 0.0 {
                    slider = slider.step_by(*step);
                }
                let response = ui.add(slider);
                // つまんでいる間は知らせず、離したときに 1 回だけ知らせる。
                if response.dragged() {
                    ui.data_mut(|d| d.insert_temp(draft_id, value));
                } else {
                    let held = ui.data_mut(|d| {
                        let held = d.get_temp::<f64>(draft_id);
                        d.remove::<f64>(draft_id);
                        held
                    });
                    if held.is_some() || response.changed() {
                        let value = held.filter(|_| !response.changed()).unwrap_or(value);
                        if value != stored {
                            self.emit(id, UiEventKind::Change, value.into(), command, arg);
                        }
                    }
                }
            }
            Widget::Canvas { id, width, height, shapes, command, arg } => {
                if let Some(at) = canvas(ui, theme, *width, *height, shapes, command.is_some()) {
                    let value = json!({ "x": at.x.round(), "y": at.y.round() });
                    self.emit(id, UiEventKind::Select, value, command, arg);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn input(
        &mut self,
        ui: &mut egui::Ui,
        widget: &str,
        label: &str,
        placeholder: &str,
        multiline: bool,
        in_row: bool,
        command: &Option<String>,
        arg: &Value,
    ) {
        self.label(ui, label);
        let id = self.id(widget);
        let mut text = self.text(widget);
        let width = if in_row { 150.0 } else { f32::INFINITY };
        // 複数行は Ctrl+Enter で確定する(Enter は改行)。
        let ctrl_enter = multiline
            && ui.memory(|m| m.has_focus(id))
            && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter));
        let edit = if multiline {
            egui::TextEdit::multiline(&mut text).desired_rows(3)
        } else {
            egui::TextEdit::singleline(&mut text)
        };
        let response = ui.add(edit.id(id).hint_text(placeholder).desired_width(width));
        if response.changed() {
            // コマンドは確定したときだけ実行し、途中の値は on_ui に知らせる。
            self.emit(widget, UiEventKind::Change, text.clone().into(), &None, arg);
        }
        let entered = !multiline && response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        if entered || ctrl_enter {
            self.emit(widget, UiEventKind::Submit, text.into(), command, arg);
        }
    }

    /// 一覧などの 1 行ぶんの場所。画面の外なら None(描かない)。
    fn row(&self, ui: &mut egui::Ui, id: Id, selected: bool) -> Option<(Rect, egui::Response)> {
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), ROW));
        if !ui.is_rect_visible(rect) {
            return None;
        }
        let response = ui.interact(rect, id, Sense::click());
        if selected {
            ui.painter().rect_filled(rect, 3.0, self.theme.raised(self.theme.side_bar, 0.11));
        } else if response.hovered() || response.has_focus() {
            ui.painter().rect_filled(rect, 3.0, self.theme.hover);
        }
        Some((rect, response.on_hover_cursor(CursorIcon::PointingHand)))
    }

    /// アイコンと名前と補足。
    fn row_text(&self, ui: &egui::Ui, rect: Rect, x: f32, icon: &str, label: &str, detail: &str) {
        let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        let y = rect.center().y;
        let mut x = x;
        if !icon.is_empty() {
            let at = pos2(x + 8.0, y);
            icons::paint_named(&painter, icon, at, self.theme.text_dim, 0.85, Icon::File);
            x += 20.0;
        }
        let font = FontId::proportional(13.0);
        let drawn = painter.text(pos2(x, y), Align2::LEFT_CENTER, label, font, self.theme.text);
        if !detail.is_empty() {
            let at = pos2(drawn.right() + 8.0, y);
            painter.text(at, Align2::LEFT_CENTER, detail, FontId::proportional(11.5), self.theme.text_dim);
        }
    }

    fn list(&mut self, ui: &mut egui::Ui, widget: &str, items: &[ListItem], command: &Option<String>, arg: &Value) {
        let id = self.id(widget);
        let selected: Option<String> = ui.data(|d| d.get_temp(id));
        ui.spacing_mut().item_spacing.y = 0.0;
        for (i, item) in items.iter().enumerate() {
            let chosen = selected.as_deref() == Some(item.id.as_str());
            let Some((rect, response)) = self.row(ui, id.with(i), chosen) else { continue };
            self.row_text(ui, rect, rect.left() + 4.0, &item.icon, &item.label, &item.detail);
            let response = if item.detail.is_empty() { response } else { response.on_hover_text(&item.detail) };
            if response.clicked() {
                ui.data_mut(|d| d.insert_temp(id, item.id.clone()));
                self.emit(widget, UiEventKind::Select, item.id.clone().into(), command, arg);
            }
        }
    }

    fn tree(&mut self, ui: &mut egui::Ui, widget: &str, nodes: &[TreeNode], command: &Option<String>, arg: &Value) {
        /// 開閉の記録: (定義の expanded, 今の状態)。定義が変わったら定義に従う。
        type Open = HashMap<String, (bool, bool)>;
        fn flatten<'a>(nodes: &'a [TreeNode], depth: usize, open: &Open, out: &mut Vec<(&'a TreeNode, usize, bool)>) {
            for node in nodes {
                let expanded = match open.get(&node.id) {
                    Some(&(spec, now)) if spec == node.expanded => now,
                    _ => node.expanded,
                };
                out.push((node, depth, expanded));
                if expanded {
                    flatten(&node.children, depth + 1, open, out);
                }
            }
        }
        let id = self.id(widget);
        let open_id = id.with("open");
        let selected: Option<String> = ui.data(|d| d.get_temp(id));
        let mut open: Open = ui.data(|d| d.get_temp(open_id)).unwrap_or_default();
        let mut rows = Vec::new();
        flatten(nodes, 0, &open, &mut rows);
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut toggled = None;
        for (i, (node, depth, expanded)) in rows.into_iter().enumerate() {
            let chosen = selected.as_deref() == Some(node.id.as_str());
            let Some((rect, response)) = self.row(ui, id.with(i), chosen) else { continue };
            let x = rect.left() + 4.0 + depth as f32 * INDENT;
            if !node.children.is_empty() {
                let arrow = if expanded { Icon::ChevronDown } else { Icon::ChevronRight };
                icons::paint(ui.painter(), arrow, pos2(x + 6.0, rect.center().y), self.theme.text_dim, 0.8);
            }
            self.row_text(ui, rect, x + 16.0, &node.icon, &node.label, &node.detail);
            if response.clicked() {
                if !node.children.is_empty() {
                    toggled = Some((node.id.clone(), node.expanded, !expanded));
                }
                ui.data_mut(|d| d.insert_temp(id, node.id.clone()));
                self.emit(widget, UiEventKind::Select, node.id.clone().into(), command, arg);
            }
        }
        if let Some((node, spec, now)) = toggled {
            open.insert(node, (spec, now));
            ui.data_mut(|d| d.insert_temp(open_id, open));
            ui.ctx().request_repaint();
        }
    }

    fn table(
        &mut self,
        ui: &mut egui::Ui,
        widget: &str,
        columns: &[String],
        rows: &[Vec<String>],
        command: &Option<String>,
        arg: &Value,
    ) {
        let theme = self.theme;
        let id = self.id(widget);
        let count = table_columns(columns, rows);
        if count == 0 {
            return;
        }
        let header_font = theme::semibold(ui.ctx(), 12.0);
        let font = FontId::proportional(12.5);
        let measure = |text: &str, font: &FontId| {
            let short: String = text.chars().take(80).collect();
            ui.painter().layout_no_wrap(short, font.clone(), theme.text).size().x
        };
        let mut widths: Vec<f32> = (0..count)
            .map(|c| {
                let header = columns.get(c).map_or(0.0, |t| measure(t, &header_font));
                let cells = rows
                    .iter()
                    .take(MEASURED_ROWS)
                    .filter_map(|r| r.get(c))
                    .map(|t| measure(t, &font))
                    .fold(0.0, f32::max);
                (header.max(cells) + 16.0).clamp(36.0, MAX_COLUMN_WIDTH)
            })
            .collect();
        let spare = ui.available_width() - widths.iter().sum::<f32>();
        if spare > 0.0 {
            widths.iter_mut().for_each(|w| *w += spare / count as f32);
        }
        let total: f32 = widths.iter().sum();
        let selected: Option<usize> = ui.data(|d| d.get_temp(id));
        let cells = |ui: &egui::Ui, rect: Rect, values: &[String], font: &FontId, color: Color32| {
            let mut x = rect.left();
            for (c, width) in widths.iter().enumerate() {
                let cell = Rect::from_min_size(pos2(x, rect.top()), vec2(*width, rect.height()));
                if let Some(text) = values.get(c) {
                    let painter = ui.painter().with_clip_rect(cell.shrink2(vec2(4.0, 0.0)).intersect(ui.clip_rect()));
                    let line = text.lines().next().unwrap_or("");
                    let at = pos2(x + 8.0, rect.center().y);
                    painter.text(at, Align2::LEFT_CENTER, line, font.clone(), color);
                }
                x += width;
            }
        };
        egui::ScrollArea::horizontal().id_salt(id.with("scroll")).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if !columns.is_empty() {
                let (_, rect) = ui.allocate_space(vec2(total, ROW));
                cells(ui, rect, columns, &header_font, theme.text_dim);
                ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, theme.border));
            }
            for (i, row) in rows.iter().enumerate() {
                let (_, rect) = ui.allocate_space(vec2(total, ROW));
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                let response = ui.interact(rect, id.with(i), Sense::click());
                if selected == Some(i) {
                    ui.painter().rect_filled(rect, 0.0, theme.raised(theme.side_bar, 0.11));
                } else if response.hovered() {
                    ui.painter().rect_filled(rect, 0.0, theme.hover);
                }
                cells(ui, rect, row, &font, theme.text);
                if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    ui.data_mut(|d| d.insert_temp(id, i));
                    self.emit(widget, UiEventKind::Select, i.into(), command, arg);
                }
            }
        });
    }

    fn section(&mut self, ui: &mut egui::Ui, widget: &str, title: &str, expanded: bool, children: &[Widget]) {
        let id = self.id(widget).with("section");
        let mut open = match ui.data(|d| d.get_temp::<(bool, bool)>(id)) {
            Some((spec, now)) if spec == expanded => now,
            _ => expanded,
        };
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), ROW));
        let response = ui.interact(rect, id, Sense::click());
        if response.hovered() {
            ui.painter().rect_filled(rect, 3.0, self.theme.hover);
        }
        let arrow = if open { Icon::ChevronDown } else { Icon::ChevronRight };
        let y = rect.center().y;
        icons::paint(ui.painter(), arrow, pos2(rect.left() + 8.0, y), self.theme.text_dim, 0.8);
        let font = theme::semibold(ui.ctx(), 12.5);
        let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        painter.text(pos2(rect.left() + 20.0, y), Align2::LEFT_CENTER, title, font, self.theme.side_bar_heading);
        if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            open = !open;
            ui.data_mut(|d| d.insert_temp(id, (expanded, open)));
        }
        if open {
            ui.indent(id, |ui| self.widgets(ui, children, false));
        }
    }
}

fn progress(ui: &mut egui::Ui, theme: &Theme, value: Option<f32>, width: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, 6.0), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    ui.painter().rect_filled(rect, 3.0, theme.raised(theme.widget_bg, 0.08));
    let bar = match value {
        Some(value) => rect.with_max_x(rect.left() + rect.width() * value),
        None => {
            // 終わりの分からない処理は、帯を往復させる。
            let time = ui.input(|i| i.time);
            let phase = ((time * 0.8).fract() as f32) * 1.3 - 0.3;
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
            let from = rect.left() + rect.width() * phase;
            Rect::from_x_y_ranges(from..=from + rect.width() * 0.3, rect.y_range()).intersect(rect)
        }
    };
    if bar.width() > 0.0 {
        ui.painter().rect_filled(bar, 3.0, theme.accent);
    }
}

/// 図形を描く。押されたら、定義の座標での位置を返す。
fn canvas(
    ui: &mut egui::Ui,
    theme: &Theme,
    width: Option<f32>,
    height: f32,
    shapes: &[CanvasShape],
    clickable: bool,
) -> Option<Pos2> {
    let available = ui.available_width().max(20.0);
    let scale = width.map_or(1.0, |w| (available / w).min(1.0));
    let size = vec2(width.map_or(available, |w| w * scale), height * scale);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let response = if clickable { response.on_hover_cursor(CursorIcon::PointingHand) } else { response };
    if ui.is_rect_visible(rect) {
        let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        let at = |x: f32, y: f32| rect.min + vec2(x, y) * scale;
        let paint = |name: &str| color(theme, name).unwrap_or(Color32::TRANSPARENT);
        let stroke = |name: &str, width: f32| match color(theme, name) {
            Some(color) => Stroke::new(if width > 0.0 { width * scale } else { 1.0 }, color),
            None => Stroke::NONE,
        };
        let points = |list: &[[f32; 2]]| list.iter().map(|p| at(p[0], p[1])).collect::<Vec<_>>();
        for shape in shapes {
            match shape {
                CanvasShape::Rect { x, y, w, h, fill, stroke: line, width, radius } => {
                    let area = Rect::from_min_size(at(*x, *y), vec2(w.max(0.0), h.max(0.0)) * scale);
                    let radius = (radius.max(0.0) * scale).min(127.0);
                    painter.rect(area, radius, paint(fill), stroke(line, *width), StrokeKind::Inside);
                }
                CanvasShape::Circle { x, y, r, fill, stroke: line, width } => {
                    painter.circle(at(*x, *y), r.max(0.0) * scale, paint(fill), stroke(line, *width));
                }
                CanvasShape::Line { points: list, color: line, width } => {
                    let line = if line.is_empty() { "text" } else { line };
                    painter.add(Shape::line(points(list), stroke(line, *width)));
                }
                CanvasShape::Polygon { points: list, fill, stroke: line, width } => {
                    if list.len() >= 3 {
                        painter.add(Shape::convex_polygon(points(list), paint(fill), stroke(line, *width)));
                    }
                }
                CanvasShape::Text { x, y, text, color: name, size, align } => {
                    let anchor = match align.as_str() {
                        "center" => Align2::CENTER_TOP,
                        "right" => Align2::RIGHT_TOP,
                        _ => Align2::LEFT_TOP,
                    };
                    let size = if *size > 0.0 { size.min(200.0) } else { 13.0 };
                    let font = FontId::proportional((size * scale).max(1.0));
                    painter.text(at(*x, *y), anchor, text, font, color(theme, name).unwrap_or(theme.text));
                }
            }
        }
    }
    let pointer = response.interact_pointer_pos().filter(|_| response.clicked())?;
    Some(((pointer - rect.min) / scale.max(0.001)).to_pos2())
}

pub(crate) fn show(
    ui: &mut egui::Ui,
    theme: &Theme,
    plugin: &str,
    view: &str,
    state: &ViewState,
) -> Vec<UiEvent> {
    let mut cx = Cx {
        theme,
        plugin,
        view,
        values: &state.values,
        base: Id::unique(("plugin-widgets", plugin, view)),
        seen: HashSet::new(),
        events: Vec::new(),
    };
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 5.0;
        cx.widgets(ui, &state.widgets, false);
    });
    cx.events
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Event, Modifiers, PointerButton, RawInput};

    use super::*;
    use crate::plugin::contrib::parse_widgets;

    /// 画面を出さずに、部品を 1 フレームずつ描く。
    struct Page {
        ctx: egui::Context,
        state: ViewState,
        time: f64,
        texts: Vec<(String, Pos2)>,
    }

    impl Page {
        fn new(widgets: Value) -> Self {
            let mut state = ViewState::default();
            let list = parse_widgets(widgets, &|c| Some(format!("plugin.p.{c}"))).unwrap();
            state.set_widgets(list);
            Self { ctx: egui::Context::default(), state, time: 0.0, texts: Vec::new() }
        }

        fn frame(&mut self, events: Vec<Event>) -> Vec<UiEvent> {
            self.time += 0.05;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 600.0))),
                time: Some(self.time),
                focused: true,
                events,
                ..Default::default()
            };
            let mut found = Vec::new();
            let state = &self.state;
            let mut output = self.ctx.run_ui(input, |ui| {
                found = show(ui, &Theme::dark(), "p", "v", state);
            });
            output.textures_delta.clear();
            self.texts.clear();
            fn collect(shape: &Shape, out: &mut Vec<(String, Pos2)>) {
                match shape {
                    Shape::Text(t) => out.push((t.galley.text().to_owned(), t.pos + t.galley.rect.center().to_vec2())),
                    Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, out)),
                    _ => {}
                }
            }
            for shape in &output.shapes {
                collect(&shape.shape, &mut self.texts);
            }
            found
        }

        /// 2 フレーム描いて配置を確定させる。
        fn settle(&mut self) {
            self.frame(Vec::new());
            self.frame(Vec::new());
        }

        fn at(&self, text: &str) -> Pos2 {
            self.texts.iter().rev().find(|(t, _)| t == text).unwrap_or_else(|| panic!("{text}: {:?}", self.texts)).1
        }

        fn has(&self, text: &str) -> bool {
            self.texts.iter().any(|(t, _)| t == text)
        }

        /// 押して離す。そのフレームまでに出た操作を集める。
        fn click(&mut self, pos: Pos2) -> Vec<UiEvent> {
            let mut events = Vec::new();
            for pressed in [true, false] {
                events.extend(self.frame(vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE },
                ]));
            }
            self.frame(Vec::new());
            events
        }
    }

    #[test]
    fn table_includes_columns_first_used_after_the_width_sample() {
        let mut rows = vec![vec![String::new()]; MEASURED_ROWS];
        rows.push(vec![String::new(); 3]);
        assert_eq!(table_columns(&[], &rows), 3);
        rows.push(vec![String::new(); MAX_COLUMNS + 1]);
        assert_eq!(table_columns(&[], &rows), MAX_COLUMNS);
        assert_eq!(table_columns(&[String::new()], &[]), 1);
    }

    #[test]
    fn colors_accept_hex_and_theme_names() {
        let theme = Theme::dark();
        assert_eq!(color(&theme, "#ff0000"), Some(Color32::from_rgb(255, 0, 0)));
        assert_eq!(color(&theme, "#00ff0080"), Some(Color32::from_rgba_unmultiplied(0, 255, 0, 0x80)));
        assert_eq!(color(&theme, "accent"), Some(theme.accent));
        assert_eq!(color(&theme, "error"), Some(theme.error));
        for bad in ["#12", "#gggggg", "#1234567", "blue", ""] {
            assert_eq!(color(&theme, bad), None, "{bad}");
        }
    }

    #[test]
    fn a_button_reports_its_command_and_arg() {
        let mut page = Page::new(json!([
            { "type": "button", "id": "b", "text": "押す", "command": "go", "arg": { "n": 1 } },
            { "type": "button", "id": "free", "text": "自由" },
        ]));
        page.settle();
        let events = page.click(page.at("押す"));
        assert_eq!(events.len(), 1, "{events:?}");
        assert_eq!(events[0].kind, UiEventKind::Click);
        assert_eq!(events[0].command.as_deref(), Some("plugin.p.go"));
        assert_eq!(events[0].arg, json!({ "n": 1 }));
        assert_eq!((events[0].plugin.as_str(), events[0].view.as_str(), events[0].widget.as_str()), ("p", "v", "b"));
        let events = page.click(page.at("自由"));
        assert_eq!(events[0].command, None, "command がなければ on_ui に届く");
    }

    #[test]
    fn a_canvas_press_reports_the_position_in_its_own_coordinates() {
        let mut page = Page::new(json!([
            { "type": "canvas", "id": "c", "width": 200, "height": 100, "command": "go", "shapes": [
                { "kind": "rect", "x": 0, "y": 0, "w": 200, "h": 100, "fill": "accent" },
                { "kind": "text", "x": 5, "y": 5, "text": "図", "color": "#ffffff" },
            ]},
        ]));
        page.settle();
        assert!(page.has("図"), "図形の文字も描く");
        let events = page.click(pos2(50.0, 30.0));
        assert_eq!(events.len(), 1, "{events:?}");
        assert_eq!(events[0].kind, UiEventKind::Select);
        let at = &events[0].value;
        assert!((at["x"].as_f64().unwrap() - 50.0).abs() <= 8.0 && (at["y"].as_f64().unwrap() - 30.0).abs() <= 8.0, "{at}");
        // 面の外では反応しない。
        assert!(page.click(pos2(50.0, 300.0)).is_empty());
    }

    #[test]
    fn a_wide_canvas_shrinks_to_fit_and_still_reports_definition_coordinates() {
        let mut page = Page::new(json!([
            { "type": "canvas", "id": "c", "width": 2000, "height": 1000, "command": "go" },
        ]));
        page.settle();
        // 幅 400 の画面に縮めて描く(倍率 0.2 前後)。押した位置は定義の座標に戻る。
        let events = page.click(pos2(100.0, 50.0));
        let at = &events[0].value;
        let (x, y) = (at["x"].as_f64().unwrap(), at["y"].as_f64().unwrap());
        assert!((300.0..=700.0).contains(&x) && (150.0..=350.0).contains(&y), "{at}");
    }

    #[test]
    fn list_tree_and_table_report_the_chosen_row() {
        let mut page = Page::new(json!([
            { "type": "list", "id": "l", "items": [{ "id": "k1", "label": "一番" }, { "id": "k2", "label": "二番", "detail": "補足" }] },
            { "type": "tree", "id": "t", "nodes": [{ "id": "root", "label": "親", "children": [{ "id": "child", "label": "子" }] }] },
            { "type": "table", "id": "tb", "columns": ["名前", "値"], "rows": [["あ", "1"], ["い", "2"]] },
        ]));
        page.settle();
        let list = page.click(page.at("二番"));
        assert_eq!((list[0].widget.as_str(), list[0].kind, list[0].value.clone()), ("l", UiEventKind::Select, json!("k2")));

        assert!(!page.has("子"), "木は閉じた状態から始まる");
        let tree = page.click(page.at("親"));
        assert_eq!(tree[0].value, json!("root"));
        assert!(page.has("子"), "押すと開く");
        let child = page.click(page.at("子"));
        assert_eq!(child[0].value, json!("child"));
        page.click(page.at("親"));
        assert!(!page.has("子"), "もう一度押すと閉じる");

        let table = page.click(page.at("い"));
        assert_eq!((table[0].widget.as_str(), table[0].value.clone()), ("tb", json!(1)), "表は行番号");
    }

    #[test]
    fn typing_in_an_input_reports_changes_and_enter_submits() {
        let mut page = Page::new(json!([
            { "type": "input", "id": "q", "placeholder": "検索語", "command": "go", "arg": "A" },
            { "type": "checkbox", "id": "c", "label": "有効" },
        ]));
        page.settle();
        let field = page.at("検索語");
        page.click(field);
        let events = page.frame(vec![Event::Text("あb".into())]);
        let change = events.iter().find(|e| e.kind == UiEventKind::Change).expect("入力した");
        assert_eq!((change.widget.as_str(), change.value.clone()), ("q", json!("あb")));
        assert_eq!(change.command, None, "途中の値ではコマンドを実行しない");
        // 値は呼び出し側(ホスト)が保存して、次の描画に渡す。
        page.state.values.insert("q".into(), json!("あb"));
        let events = page.frame(vec![Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }]);
        let submit = events.iter().find(|e| e.kind == UiEventKind::Submit).expect("Enter で確定");
        assert_eq!((submit.value.clone(), submit.command.as_deref()), (json!("あb"), Some("plugin.p.go")));
        assert_eq!(submit.arg, json!("A"));

        let events = page.click(page.at("有効"));
        let toggled = events.iter().find(|e| e.widget == "c").expect("チェックボックス");
        assert_eq!((toggled.kind, toggled.value.clone()), (UiEventKind::Change, json!(true)));
    }

    #[test]
    fn a_section_folds_and_remembers_its_state() {
        let mut page = Page::new(json!([
            { "type": "section", "id": "s", "title": "まとまり", "children": [{ "type": "label", "text": "内側" }] },
            { "type": "section", "id": "t", "title": "閉じている", "expanded": false, "children": [{ "type": "label", "text": "隠れた" }] },
        ]));
        page.settle();
        assert!(page.has("内側") && !page.has("隠れた"));
        page.click(page.at("まとまり"));
        assert!(!page.has("内側"));
        page.click(page.at("閉じている"));
        assert!(page.has("隠れた"));
        // 描き直しても、利用者の開閉を保つ。
        page.frame(Vec::new());
        assert!(!page.has("内側") && page.has("隠れた"));
    }

    #[test]
    fn untouched_slider_does_not_emit_a_change_for_unaligned_value() {
        let mut page = Page::new(json!([
            { "type": "slider", "id": "s", "min": 0, "max": 100, "step": 10, "value": 5, "command": "run" }
        ]));
        for _ in 0..3 {
            assert!(page.frame(Vec::new()).is_empty());
        }
    }

    #[test]
    fn many_items_and_odd_input_do_not_break_drawing() {
        let rows: Vec<Vec<String>> = (0..2_000).map(|i| vec![i.to_string(); 40]).collect();
        let items: Vec<Value> = (0..2_500).map(|i| json!({ "label": format!("項目{i}") })).collect();
        let mut page = Page::new(json!([
            { "type": "progress", "value": 0.5, "label": "半分" },
            { "type": "list", "id": "l", "items": items },
            { "type": "table", "id": "t", "columns": [], "rows": rows },
            { "type": "table", "id": "empty" },
            { "type": "markdown", "text": "# 見出し\n\n<script>x</script>\n\n![img](http://example.com/a.png)\n" },
            { "type": "progress" },
            { "type": "slider", "id": "s", "min": -5, "max": 5, "step": 0.5, "value": 1 },
            { "type": "canvas", "shapes": [
                { "kind": "polygon", "points": [[0, 0], [10, 0]], "fill": "accent" },
                { "kind": "line", "points": [] },
                { "kind": "circle", "x": 5, "y": 5, "r": -3, "fill": "bogus" },
                { "kind": "text", "text": "巨大", "size": 99999 },
            ]},
        ]));
        for _ in 0..3 {
            page.frame(Vec::new());
        }
        assert!(page.has("半分"));
    }

    /// 1 つの文字列を巨大にして、描くのにかかる時間を測る(全体の大きさの上限の中でも、UI が止まらないこと)。
    #[test]
    fn one_enormous_string_in_a_widget_does_not_stall_drawing() {
        let big = "あ".repeat(190_000);
        let cases = [
            json!([{ "type": "progress", "value": 0.5, "label": big }]),
            json!([{ "type": "table", "id": "t", "columns": [big], "rows": [[big]] }]),
            json!([{ "type": "input", "id": "i", "label": big, "placeholder": big, "value": big }]),
            json!([{ "type": "dropdown", "id": "d", "label": big, "options": [big], "selected": big }]),
            json!([{ "type": "checkbox", "id": "c", "label": big }]),
            json!([{ "type": "slider", "id": "s", "label": big, "value": 1 }]),
            json!([{ "type": "section", "title": big, "children": [{ "type": "label", "text": big }] }]),
            json!([{ "type": "markdown", "text": big }]),
        ];
        for case in cases {
            let name = case[0]["type"].as_str().unwrap().to_owned();
            let mut page = Page::new(case);
            // The real application installs its UI/CJK fonts before drawing.
            // A bare egui context measures thousands of missing-glyph fallbacks,
            // not the application's text layout. Still include the first cold
            // layout in the original three-frame timing budget.
            crate::theme::install_fonts(&page.ctx);
            let started = std::time::Instant::now();
            for _ in 0..3 {
                assert!(page.frame(Vec::new()).is_empty());
            }
            let each = started.elapsed() / 3;
            eprintln!("{name}: {each:?}");
            assert!(each < std::time::Duration::from_millis(600), "{name}: 1 フレーム {each:?}");
        }
    }

    #[test]
    fn a_long_unicode_input_preserves_the_value_and_events_even_with_default_fonts() {
        // The parser keeps 20,000 characters plus its existing omission marker,
        // not 20,000 bytes. Keep this boundary and the entire editable value.
        let unit = "あ🙂";
        let big = unit.repeat(15_000);
        let expected = format!("{}…", unit.repeat(10_000));
        for use_app_fonts in [false, true] {
            let mut page = Page::new(json!([{
                "type": "input", "id": "long", "value": big, "command": "go", "arg": "A"
            }]));
            if use_app_fonts {
                crate::theme::install_fonts(&page.ctx);
            }
            assert_eq!(page.state.values["long"], json!(expected));
            for _ in 0..3 {
                assert!(page.frame(Vec::new()).is_empty());
                assert_eq!(page.state.values["long"], json!(expected));
                assert!(page.has(&expected));
            }
            // Focus the existing input, then use ordinary keyboard events.
            let id = Id::unique(("plugin-widgets", "p", "v")).with("long");
            page.ctx.memory_mut(|m| m.request_focus(id));
            let key = |key| Event::Key {
                key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE,
            };
            let events = page.frame(vec![key(Key::End), Event::Text("Z".into())]);
            let edited = format!("{expected}Z");
            let change = events.iter().find(|e| e.kind == UiEventKind::Change).expect("edit");
            assert_eq!(change.widget, "long");
            assert_eq!(change.value, json!(edited));
            assert_eq!(change.command, None);
            // The host stores the change before the next frame.
            page.state.values.insert("long".into(), json!(edited));
            let events = page.frame(vec![key(Key::Enter)]);
            let submit = events.iter().find(|e| e.kind == UiEventKind::Submit).expect("submit");
            assert_eq!(submit.value, json!(edited));
            assert_eq!(submit.command.as_deref(), Some("plugin.p.go"));
            assert_eq!(submit.arg, json!("A"));
        }
    }
}
