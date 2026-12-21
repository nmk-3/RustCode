//! 入力候補: 絞り込み、確定、一覧の描画。
use std::cmp::Reverse;
use std::collections::HashSet;

use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{
    self, Align2, Area, Color32, FontId, Frame, Order, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, pos2,
    vec2,
};

use super::super::ops::{self, Edit, Sel};
use super::{index_of, markdown, position, snippet};
use crate::lsp::{CompletionItem, TextChange};
use crate::theme::Theme;

const VISIBLE_ROWS: usize = 12;

/// 候補を出している間の状態。
pub(super) struct Completion {
    /// 一覧の中身が入れ替わるたびに変わる番号。
    pub token: u64,
    /// 置き換える単語の先頭(文字位置)と、その行。
    pub anchor: usize,
    pub line: usize,
    /// Ctrl+Space で出した。
    pub explicit: bool,
    /// `.` などの直後から始めた(単語が空でも閉じない)。
    pub triggered: bool,
    pub items: Vec<CompletionItem>,
    /// 絞り込んで並べた `items` の番号。
    pub filtered: Vec<usize>,
    pub selected: usize,
    scroll: usize,
    wheel: f32,
    prefix: String,
    /// 返事を待っている。
    pub waiting: bool,
    /// 返事を待つ間に本文が変わった。
    pub stale: bool,
    pub incomplete: bool,
    /// 利用者が選択を動かした。
    moved: bool,
    reveal: bool,
    pub resolving: HashSet<usize>,
    pub resolved: HashSet<usize>,
    /// 詳しい情報を待ってから確定する: (候補の番号, 待ち始めた時刻)。
    pub accepting: Option<(usize, f64)>,
    /// 直近に描いた範囲(一覧と説明)。
    pub rects: Vec<Rect>,
    /// 開いたときの、単語より前の本文の目印。候補の範囲や追加の編集は、ここが同じ間だけ正しい。
    pub before: u64,
}

impl Completion {
    pub fn new(token: u64, anchor: usize, line: usize, explicit: bool, triggered: bool) -> Self {
        Self {
            token,
            anchor,
            line,
            explicit,
            triggered,
            items: Vec::new(),
            filtered: Vec::new(),
            selected: 0,
            scroll: 0,
            wheel: 0.0,
            prefix: String::new(),
            waiting: true,
            stale: false,
            incomplete: false,
            moved: false,
            reveal: false,
            resolving: HashSet::new(),
            resolved: HashSet::new(),
            accepting: None,
            rects: Vec::new(),
            before: 0,
        }
    }

    pub fn receive(&mut self, token: u64, items: Vec<CompletionItem>, incomplete: bool, prefix: &str) {
        let keep = self.moved.then(|| self.current().map(|i| self.items[i].label.clone())).flatten();
        // 一覧を取り直すたびに説明の欄がちらつかないように、選択中の説明は引き継ぐ。
        let described = self
            .current()
            .map(|i| &self.items[i])
            .filter(|i| !i.documentation.is_empty())
            .map(|i| (i.label.clone(), i.detail.clone(), i.documentation.clone()));
        self.token = token;
        self.items = items;
        if let Some((label, detail, documentation)) = described
            && let Some(item) = self
                .items
                .iter_mut()
                .find(|i| i.label == label && i.documentation.is_empty() && i.detail == detail)
        {
            item.documentation = documentation;
        }
        self.incomplete = incomplete;
        self.waiting = false;
        self.resolving.clear();
        self.resolved.clear();
        self.accepting = None;
        self.filter(prefix);
        if let Some(at) = keep.and_then(|label| self.filtered.iter().position(|&i| self.items[i].label == label))
        {
            self.selected = at;
            self.moved = true;
        }
    }

    pub fn filter(&mut self, prefix: &str) {
        let mut found: Vec<(u32, usize)> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| Some((score(prefix, &item.filter_text)?.0, i)))
            .collect();
        let items = &self.items;
        found.sort_by_cached_key(|&(tier, i)| {
            let item = &items[i];
            (Reverse(tier), item.sort_text.clone(), item.label.len(), item.label.clone())
        });
        self.filtered = found.into_iter().map(|(_, i)| i).collect();
        self.prefix = prefix.to_owned();
        self.selected = 0;
        self.scroll = 0;
        self.moved = false;
        self.reveal = true;
    }

    /// 選択中の候補の番号。
    pub fn current(&self) -> Option<usize> {
        self.filtered.get(self.selected).copied()
    }

    /// 一覧に出すものがある。入力した単語と同じ候補だけのときは出さない(Enter を改行のままにする)。
    pub fn visible(&self) -> bool {
        match self.filtered.as_slice() {
            [] => false,
            [only] => {
                let item = &self.items[*only];
                self.explicit || item.insert_text != self.prefix || !item.extra_edits.is_empty()
            }
            _ => true,
        }
    }

    pub fn move_by(&mut self, delta: isize, wrap: bool) {
        let count = self.filtered.len() as isize;
        if count == 0 {
            return;
        }
        let next = self.selected as isize + delta;
        self.selected = if wrap { next.rem_euclid(count) } else { next.clamp(0, count - 1) } as usize;
        self.moved = true;
        self.reveal = true;
    }

    pub fn needs_resolve(&self, index: usize) -> bool {
        self.items.get(index).is_some_and(|i| i.data.is_some()) && !self.resolved.contains(&index)
    }

    /// 詳しい情報を取り込む。
    pub fn merge(&mut self, index: usize, detail: Option<CompletionItem>) {
        self.resolved.insert(index);
        let (Some(item), Some(found)) = (self.items.get_mut(index), detail) else { return };
        if !found.documentation.is_empty() {
            item.documentation = found.documentation;
        }
        if !found.detail.is_empty() {
            item.detail = found.detail;
        }
        if !found.extra_edits.is_empty() {
            item.extra_edits = found.extra_edits;
        }
    }
}

/// (ランク, 一致した文字の位置)。大きいランクほど上に出す。
pub(super) fn score(pattern: &str, candidate: &str) -> Option<(u32, Vec<usize>)> {
    let lower = |c: char| c.to_lowercase().next().unwrap_or(c);
    let pattern: Vec<char> = pattern.chars().collect();
    if pattern.is_empty() {
        return Some((0, Vec::new()));
    }
    let chars: Vec<char> = candidate.chars().collect();
    if pattern.len() > chars.len() {
        return None;
    }
    if pattern.iter().zip(&chars).all(|(p, c)| lower(*p) == lower(*c)) {
        let exact = pattern.iter().zip(&chars).all(|(p, c)| p == c);
        return Some((if exact { 4 } else { 3 }, (0..pattern.len()).collect()));
    }
    // 単語の区切り(先頭、`_` の後、大文字)。
    let boundary = |i: usize| {
        i == 0
            || !chars[i - 1].is_alphanumeric()
            || (chars[i].is_uppercase() && chars[i - 1].is_lowercase())
    };
    let find = |from: usize, p: char, any: bool| {
        (from..chars.len()).find(|&i| lower(chars[i]) == lower(p) && (any || boundary(i)))
    };
    // 続けて一致するか、区切りへ飛ぶ一致を優先する。
    let humps = || {
        let mut at = vec![find(0, pattern[0], false)?];
        for &p in &pattern[1..] {
            let next = at.last()? + 1;
            let follows = chars.get(next).is_some_and(|&c| lower(c) == lower(p));
            at.push(if follows { next } else { find(next, p, false)? });
        }
        Some(at)
    };
    if let Some(at) = humps() {
        return Some((2, at));
    }
    let mut at = vec![find(0, pattern[0], false)?];
    for &p in &pattern[1..] {
        at.push(find(at.last()? + 1, p, true)?);
    }
    Some((1, at))
}

/// 重ならない置き換えをまとめて適用する: (新しい本文, 適用したもの)。位置は文字数。
pub(super) fn apply_changes(
    text: &str,
    mut changes: Vec<(usize, usize, String)>,
) -> (String, Vec<(usize, usize, String)>) {
    changes.sort_by_key(|c| (c.0, c.1));
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    let mut at = 0;
    let mut applied = Vec::new();
    for (start, end, insert) in changes {
        if start < at || end < start {
            continue;
        }
        out.extend(chars.by_ref().take(start - at));
        for _ in start..end {
            chars.next();
        }
        out.push_str(&insert);
        at = end;
        applied.push((start, end, insert));
    }
    out.extend(chars);
    (out, applied)
}

/// 置き換え後の位置。
pub(super) fn map_position(position: usize, applied: &[(usize, usize, String)]) -> usize {
    let (mut added, mut removed) = (0, 0);
    for (start, end, insert) in applied {
        let length = insert.chars().count();
        if *end <= position {
            added += length;
            removed += end - start;
        } else if *start < position {
            return start + added - removed + (position - start).min(length);
        } else {
            break;
        }
    }
    position + added - removed
}

/// 言語サーバーの範囲を本文の文字位置にする。
pub(super) fn char_changes(text: &str, edits: &[TextChange]) -> Vec<(usize, usize, String)> {
    edits
        .iter()
        .map(|e| (index_of(text, e.span.start), index_of(text, e.span.end), e.new_text.clone()))
        .collect()
}

/// 候補を確定する。
pub(super) fn accept(text: &str, caret: usize, anchor: usize, item: &CompletionItem) -> Edit {
    let line = position(text, caret).line;
    let start = item
        .replace
        .filter(|span| span.start.line == line)
        .map(|span| index_of(text, span.start))
        .filter(|&start| start <= caret)
        .unwrap_or_else(|| anchor.min(caret));
    let (insert, select) = if item.snippet {
        let before = &text[..ops::byte_of(text, start)];
        let current = before.rsplit('\n').next().unwrap_or("");
        let indent: String = current.chars().take_while(|c| *c == ' ' || *c == '\t').collect();
        let expanded = snippet::expand(&item.insert_text, &indent);
        (expanded.text, expanded.select)
    } else {
        let end = item.insert_text.chars().count();
        (item.insert_text.clone(), (end, end))
    };
    let mut changes: Vec<(usize, usize, String)> = char_changes(text, &item.extra_edits)
        .into_iter()
        .filter(|c| c.1 <= start || c.0 >= caret)
        .collect();
    // 重なる編集は適用されないので、実際に適用されるものだけで位置を数える。
    let (_, before) = apply_changes(text, changes.iter().filter(|c| c.1 <= start).cloned().collect());
    changes.push((start, caret, insert));
    let (new_text, _) = apply_changes(text, changes);
    // 手前の編集(use の追加など)でずれた後の、挿入位置。
    let base = map_position(start, &before);
    Edit { text: new_text, sel: Sel::new(base + select.0, base + select.1) }
}

/// 種類の印の (文字, 色)。
fn kind_icon(kind: u8, theme: &Theme) -> (char, Color32) {
    let pick = |dark: u32, light: u32| {
        let hex = if theme.dark { dark } else { light };
        Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
    };
    match kind {
        2..=4 => ('f', pick(0xb180d7, 0x652d90)),
        5 | 10 => ('p', pick(0x4fc1ff, 0x007acc)),
        6 | 12 => ('v', pick(0x75beff, 0x005fb8)),
        7 | 22 => ('S', pick(0xee9d28, 0xb76b00)),
        8 => ('T', pick(0x4ec9b0, 0x0f7b6c)),
        9 => ('m', pick(0xc0c0c0, 0x616161)),
        13 | 20 => ('E', pick(0xd7ba7d, 0x8a6d00)),
        14 => ('k', pick(0x569cd6, 0x0000c0)),
        15 => ('s', pick(0x6a9955, 0x3f7a2a)),
        21 => ('c', pick(0x9cdcfe, 0x0451a5)),
        25 => ('t', pick(0x4ec9b0, 0x267f99)),
        _ => ('a', pick(0x9a9a9a, 0x707070)),
    }
}

/// 画面に収まる左上の位置。下に入らなければ `anchor` の上に出す。
pub(super) fn place(anchor: Rect, size: egui::Vec2, screen: Rect) -> Pos2 {
    let below = anchor.bottom() + 2.0;
    let above = anchor.top() - 2.0 - size.y;
    let y = if below + size.y <= screen.bottom() || above < screen.top() { below } else { above };
    let x = anchor.left().min(screen.right() - size.x - 4.0).max(screen.left() + 4.0);
    pos2(x, y)
}

pub(super) fn popup_frame(theme: &Theme, shadow: egui::Shadow) -> Frame {
    Frame::new()
        .fill(theme.popup_bg)
        .stroke(Stroke::new(1.0, theme.border_strong()))
        .corner_radius(8)
        .shadow(shadow)
}

fn label_job(item: &CompletionItem, matched: &[usize], font: &FontId, theme: &Theme) -> LayoutJob {
    let mut job = LayoutJob::default();
    let format = |color| {
        let mut format = TextFormat { font_id: font.clone(), color, ..Default::default() };
        if item.deprecated {
            format.strikethrough = Stroke::new(1.0, theme.text_dim);
        }
        format
    };
    let highlight = if theme.dark { Color32::from_rgb(0x2a, 0xaa, 0xff) } else { theme.accent };
    let mut buffer = [0; 4];
    for (i, c) in item.label.chars().enumerate() {
        let color = if matched.contains(&i) { highlight } else { theme.text };
        job.append(c.encode_utf8(&mut buffer), 0.0, format(color));
    }
    if !item.label_detail.is_empty() {
        let short: String = item.label_detail.chars().take(48).collect();
        job.append(&short, 0.0, format(theme.text_dim));
    }
    job
}

/// 一覧と説明を描く。候補が押されたらその番号を返す。
pub(super) fn show(
    ui: &mut egui::Ui,
    id: egui::Id,
    theme: &Theme,
    state: &mut Completion,
    anchor: Rect,
    font_size: f32,
) -> Option<usize> {
    let ctx = ui.ctx().clone();
    let screen = ctx.content_rect();
    let font = FontId::monospace(font_size);
    let detail_font = FontId::proportional((font_size - 2.0).max(10.0));
    let row = (font_size * 1.6).round().max(20.0);
    // 低い画面では、上下の広いほうに収まる行数にする。
    let room = (anchor.top() - screen.top()).max(screen.bottom() - anchor.bottom()) - 10.0;
    let rows = state.filtered.len().min(VISIBLE_ROWS).min(((room / row) as usize).max(3));

    if state.reveal {
        state.scroll = state.scroll.clamp(state.selected.saturating_sub(rows.saturating_sub(1)), state.selected);
        state.reveal = false;
    }
    state.scroll = state.scroll.min(state.filtered.len() - rows);

    // 見えている行の幅に合わせる。
    let shown: Vec<usize> = state.filtered.iter().skip(state.scroll).take(rows).copied().collect();
    let widest = ui.fonts_mut(|fonts| {
        shown
            .iter()
            .map(|&i| {
                let item = &state.items[i];
                let label = item.label.chars().count() + item.label_detail.chars().count().min(48);
                let detail = item.detail.chars().count().min(40);
                label as f32 * fonts.glyph_width(&font, '0') + detail as f32 * (font_size * 0.45)
            })
            .fold(0.0, f32::max)
    });
    let width = (widest + 56.0).clamp(300.0, 600.0).min(screen.width() - 8.0);
    let size = vec2(width, rows as f32 * row + 6.0);
    // 単語の先頭が、候補の名前の位置に来るようにする。
    let anchor = anchor.translate(vec2(-28.0, 0.0));
    let top_left = place(anchor, size, screen);

    let mut clicked = None;
    let shadow = ui.visuals().popup_shadow;
    Area::new(id).order(Order::Foreground).fixed_pos(top_left).show(&ctx, |ui| {
        popup_frame(theme, shadow).show(ui, |ui| {
            let (rect, response) = ui.allocate_exact_size(size, Sense::click());
            if response.contains_pointer() {
                state.wheel += ui.input(|i| i.smooth_scroll_delta().y);
                let steps = (state.wheel / row).trunc();
                if steps != 0.0 {
                    state.wheel -= steps * row;
                    let max = state.filtered.len() - rows;
                    state.scroll = (state.scroll as isize - steps as isize).clamp(0, max as isize) as usize;
                    ctx.request_repaint();
                }
            }
            for (slot, &index) in
                state.filtered.iter().skip(state.scroll).take(rows).enumerate()
            {
                let at = state.scroll + slot;
                let line = Rect::from_min_size(
                    rect.min + vec2(3.0, 3.0 + slot as f32 * row),
                    vec2(width - 6.0, row),
                );
                let hit = ui.interact(line, id.with(("row", at)), Sense::click());
                if at == state.selected {
                    ui.painter().rect_filled(line, 6.0, theme.selected_row_on(theme.popup_bg));
                } else if hit.hovered() {
                    ui.painter().rect_filled(line, 6.0, theme.hover);
                }
                if hit.clicked() {
                    clicked = Some(index);
                }
                let item = &state.items[index];
                let y = line.center().y;

                let (letter, color) = kind_icon(item.kind, theme);
                let icon = Rect::from_center_size(pos2(line.left() + 12.0, y), vec2(15.0, 15.0));
                ui.painter().rect_filled(icon, 3.0, color.gamma_multiply(0.22));
                ui.painter().rect_stroke(icon, 3.0, Stroke::new(1.0, color), StrokeKind::Inside);
                ui.painter().text(
                    icon.center(),
                    Align2::CENTER_CENTER,
                    letter,
                    FontId::monospace(11.0),
                    color,
                );

                let matched = score(&state.prefix, &item.label).map_or_else(Vec::new, |s| s.1);
                let mut job = label_job(item, &matched, &font, theme);
                job.wrap.max_width = line.width() - 32.0;
                job.wrap.max_rows = 1;
                job.wrap.break_anywhere = true;
                let label = ui.painter().layout_job(job);
                let left = line.left() + 26.0;
                let end = left + label.size().x;
                ui.painter().galley(pos2(left, y - label.size().y / 2.0), label, theme.text);

                let room = line.right() - end - 18.0;
                if !item.detail.is_empty() && room > 30.0 {
                    let mut job = LayoutJob::single_section(
                        item.detail.replace('\n', " "),
                        TextFormat {
                            font_id: detail_font.clone(),
                            color: theme.text_dim,
                            ..Default::default()
                        },
                    );
                    job.wrap.max_width = room;
                    job.wrap.max_rows = 1;
                    job.wrap.break_anywhere = true;
                    let detail = ui.painter().layout_job(job);
                    let at = pos2(line.right() - detail.size().x - 6.0, y - detail.size().y / 2.0);
                    ui.painter().galley(at, detail, theme.text_dim);
                }
            }
            if state.filtered.len() > rows {
                let track = rect.height() - 6.0;
                let height = (track * rows as f32 / state.filtered.len() as f32).max(16.0);
                let ratio = state.scroll as f32 / (state.filtered.len() - rows) as f32;
                let top = rect.top() + 3.0 + (track - height) * ratio;
                let bar = Rect::from_min_size(pos2(rect.right() - 4.0, top), vec2(3.0, height));
                ui.painter().add(Shape::rect_filled(bar, 1.5, theme.text_dim.gamma_multiply(0.6)));
            }
        });
    });
    state.rects.clear();
    let list = Rect::from_min_size(top_left, size + vec2(2.0, 2.0));
    state.rects.push(list);
    if let Some(rect) = details(ui, id.with("details"), theme, state, list, font_size) {
        state.rects.push(rect);
    }
    clicked
}

/// 選択中の候補の型と説明を、一覧の横に出す。
fn details(
    ui: &mut egui::Ui,
    id: egui::Id,
    theme: &Theme,
    state: &Completion,
    list: Rect,
    font_size: f32,
) -> Option<Rect> {
    let item = &state.items[state.current()?];
    if item.documentation.trim().is_empty() && item.detail.chars().count() <= 24 {
        return None;
    }
    let screen = ui.ctx().content_rect();
    let right = screen.right() - list.right() - 8.0;
    let left = list.left() - screen.left() - 8.0;
    let (x, width) = if right >= 260.0 {
        (list.right() + 3.0, right.min(420.0))
    } else if left >= 260.0 {
        let width = left.min(420.0);
        (list.left() - width - 3.0, width)
    } else {
        return None;
    };
    let shadow = ui.visuals().popup_shadow;
    let shown = Area::new(id.with(state.current()))
        .order(Order::Foreground)
        .fixed_pos(pos2(x, list.top()))
        .show(ui.ctx(), |ui| {
            popup_frame(theme, shadow).inner_margin(8).show(ui, |ui| {
                ui.set_width(width - 18.0);
                let height = (screen.bottom() - list.top() - 24.0).clamp(80.0, 300.0);
                egui::ScrollArea::vertical().max_height(height).show(ui, |ui| {
                    if !item.detail.is_empty() {
                        let text = egui::RichText::new(&item.detail)
                            .font(FontId::monospace(font_size - 1.0))
                            .color(theme.text);
                        ui.add(egui::Label::new(text).wrap());
                    }
                    if !item.documentation.trim().is_empty() {
                        ui.separator();
                        markdown::show(ui, theme, &item.documentation, font_size - 1.0);
                    }
                });
            });
        });
    Some(shown.response.rect)
}
