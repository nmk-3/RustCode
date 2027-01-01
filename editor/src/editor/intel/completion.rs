//! 入力候補: 絞り込み、確定、一覧の描画。
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{
    self, Align2, Area, Color32, FontId, Frame, Order, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, pos2,
    vec2,
};

use super::super::line_ops::is_word;
use super::super::ops::{self, Edit, Sel};
use super::{index_of, markdown, position, snippet};
use crate::lsp::{CompletionItem, Pos, TextChange};
use crate::search::fold;
use crate::theme::Theme;

const VISIBLE_ROWS: usize = 12;

/// 言語サーバー補完だけの単語の扱い。通常入力・単語選択・内蔵補完は変えない。
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum TokenMode {
    #[default]
    Plain,
    Hyphen,
    Php,
    EcmaScript,
}

impl TokenMode {
    pub(super) fn for_path(path: Option<&std::path::Path>) -> Self {
        match path.and_then(crate::lsp::language_id) {
            Some("html" | "css" | "scss" | "less") => Self::Hyphen,
            Some("php") => Self::Php,
            Some("javascript" | "javascriptreact" | "typescript" | "typescriptreact") => Self::EcmaScript,
            _ => Self::Plain,
        }
    }

    pub(super) fn token_char(self, c: char) -> bool {
        is_word(c) || match self {
            Self::Hyphen => c == '-',
            Self::Php | Self::EcmaScript => c == '$',
            Self::Plain => false,
        }
    }

    pub(super) fn prefix_ok(self, prefix: &str) -> bool {
        if self == Self::Php {
            // $$foo は先の $ と変数名 $foo。前の $ は置換対象に含めない。
            prefix.strip_prefix('$').unwrap_or(prefix).chars().all(is_word)
        } else {
            prefix.chars().all(|c| self.token_char(c))
        }
    }

    pub(super) fn anchor(self, text: &str, caret: usize) -> usize {
        let byte = ops::byte_of(text, caret);
        let mut chars = text[..byte].chars().rev().peekable();
        let mut count = 0;
        while chars.peek().is_some_and(|&c| {
            if self == Self::Php { is_word(c) } else { self.token_char(c) }
        }) {
            chars.next();
            count += 1;
        }
        if self == Self::Php && chars.peek() == Some(&'$') {
            count += 1;
        }
        let caret = if byte == text.len() { text.chars().count() } else { caret };
        caret.saturating_sub(count)
    }

    /// 候補が既に書いてある $ を持っていなければ、その分を残す。
    /// 置換範囲が明示された場合、呼び出し側はこの補正をしない。
    fn preserved_sigils(self, typed: &str, insertion: &str) -> usize {
        if matches!(self, Self::Php | Self::EcmaScript) {
            let leading = |text: &str| text.bytes().take_while(|&b| b == b'$').count();
            leading(typed).saturating_sub(leading(insertion))
        } else {
            0
        }
    }

    fn rank(self, pattern: &str, candidate: &str, positions: &mut Vec<usize>) -> Option<u32> {
        rank(pattern, candidate, positions).or_else(|| {
            let skip = self.preserved_sigils(pattern, candidate);
            if skip > 0 { rank(&pattern[skip..], candidate, positions) } else { None }
        })
    }
}

/// 候補を出している間の状態。
pub(super) struct Completion {
    /// 一覧の中身が入れ替わるたびに変わる番号。
    pub token: u64,
    /// 置き換える単語の先頭(文字位置)と、その行。
    pub anchor: usize,
    pub line: usize,
    pub mode: TokenMode,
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
    // 候補ごとの明示範囲を照合するための、必要な分だけの行の接頭辞。
    prefix: String,
    prefix_col: usize,
    anchor_col: usize,
    caret_col: usize,
    /// 返事を待っている。
    pub waiting: bool,
    pub retry_at: Option<f64>,
    pub resolve_retry_at: Option<f64>,
    pub busy_retries: u8,
    pub busy_resolves: u8,
    /// 返事を待つ間に本文が変わった。
    pub stale: bool,
    pub incomplete: bool,
    /// 利用者が選択を動かした。
    moved: bool,
    reveal: bool,
    pub resolving: HashSet<usize>,
    pub source: Option<(Arc<String>, Pos)>,
    pub extra_sources: HashMap<usize, (Arc<String>, Pos)>,
    pub resolved: HashSet<usize>,
    rejected: HashSet<usize>,
    /// 詳しい情報を待ってから確定する: (候補の番号, 待ち始めた時刻)。
    pub accepting: Option<(usize, f64)>,
    /// 直近に描いた範囲(一覧と説明)。
    pub rects: Vec<Rect>,
    /// 開いたときの、単語より前の本文の目印。候補の範囲や追加の編集は、ここが同じ間だけ正しい。
    pub before: u64,
}

impl Completion {
    pub fn new(token: u64, anchor: usize, line: usize, explicit: bool, triggered: bool, mode: TokenMode) -> Self {
        Self {
            token,
            anchor,
            line,
            mode,
            explicit,
            triggered,
            items: Vec::new(),
            filtered: Vec::new(),
            selected: 0,
            scroll: 0,
            wheel: 0.0,
            prefix: String::new(),
            prefix_col: 1,
            anchor_col: 1,
            caret_col: 1,
            waiting: true,
            retry_at: None,
            resolve_retry_at: None,
            busy_retries: 0,
            busy_resolves: 0,
            stale: false,
            incomplete: false,
            moved: false,
            reveal: false,
            resolving: HashSet::new(),
            source: None,
            extra_sources: HashMap::new(),
            resolved: HashSet::new(),
            rejected: HashSet::new(),
            accepting: None,
            rects: Vec::new(),
            before: 0,
        }
    }

    pub fn receive(&mut self, token: u64, items: Vec<CompletionItem>, incomplete: bool, text: &str, caret: usize) {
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
        self.retry_at = None;
        self.resolve_retry_at = None;
        self.busy_retries = 0;
        self.busy_resolves = 0;
        self.resolving.clear();
        self.extra_sources.clear();
        self.resolved.clear();
        self.rejected.clear();
        self.accepting = None;
        self.filter(text, caret);
        if let Some(at) = keep.and_then(|label| self.filtered.iter().position(|&i| self.items[i].label == label))
        {
            self.selected = at;
            self.moved = true;
        }
    }

    /// 入力とカーソル移動で同じ範囲を使う。候補の単語から外れたら一覧を閉じる。
    pub fn filter_at(&mut self, text: &str, caret: usize, line: usize) -> bool {
        self.accepting = None;
        if line != self.line || caret < self.anchor || (caret == self.anchor && !self.triggered && !self.explicit) {
            return false;
        }
        let prefix = ops::slice(text, self.anchor, caret);
        if !self.mode.prefix_ok(prefix) {
            return false;
        }
        self.filter(text, caret);
        true
    }

    fn requested_at(&self) -> Pos {
        self.source.as_ref().map_or(Pos { line: self.line, col: self.caret_col }, |(_, at)| *at)
    }

    fn filter_start(&self, item: &CompletionItem) -> Option<usize> {
        // The Kotlin no-op range is at the caret, not its typed filter prefix.
        if item.kotlin_offer.is_some() { return Some(self.anchor_col); }
        match item.replace {
            Some(span) => {
                let asked = self.requested_at();
                (span.start.line == self.line && span.end.line == self.line
                    && span.start.col > 0 && span.start <= asked && asked <= span.end
                    && span.start.col <= self.caret_col)
                    .then_some(span.start.col)
            }
            None => (!item.insert_text.is_empty()).then_some(self.anchor_col),
        }
    }

    fn item_prefix(&self, item: &CompletionItem) -> Option<&str> {
        let offset = self.filter_start(item)?.checked_sub(self.prefix_col)?;
        Some(&self.prefix[ops::byte_of(&self.prefix, offset)..])
    }

    fn filter(&mut self, text: &str, caret: usize) {
        self.caret_col = position(text, caret).col;
        let local = ops::slice(text, self.anchor, caret);
        self.anchor_col = self.caret_col.saturating_sub(local.chars().count()).max(1);
        self.prefix_col = self.items.iter().filter_map(|item| self.filter_start(item))
            .min().unwrap_or(self.anchor_col).min(self.anchor_col)
            // A filtered candidate must match its complete prefix; overlong
            // prefixes are excluded, never silently shortened to a suffix.
            .max(self.caret_col.saturating_sub(4096));
        let line = text[..ops::byte_of(text, caret)].rsplit('\n').next().unwrap_or("");
        line[ops::byte_of(line, self.prefix_col - 1)..].clone_into(&mut self.prefix);

        let mut positions = Vec::new();
        let mut found: Vec<(u32, usize)> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| {
                if self.rejected.contains(&i) { return None; }
                // textEdit の正しい範囲があれば、その候補だけの入力範囲で照合。
                // ハイフンの途中だけを見て別の候補が最上位になることを防ぐ。
                let prefix = self.item_prefix(item)?;
                Some((self.mode.rank(prefix, &item.filter_text, &mut positions)?, i))
            })
            .collect();
        let items = &self.items;
        // 同点はサーバーから受け取った順。並べ替えには候補の文字列を借りる。
        found.sort_unstable_by_key(|&(tier, i)| {
            let item = &items[i];
            (Reverse(tier), &item.sort_text, item.label.len(), &item.label, i)
        });
        self.filtered = found.into_iter().map(|(_, i)| i).collect();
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
                self.explicit || !item.extra_edits.is_empty()
                    || item.replace.is_some_and(|span| span.end != self.requested_at())
                    || self.item_prefix(item).is_none_or(|prefix| {
                        let skip = if item.replace.is_none() {
                            self.mode.preserved_sigils(prefix, &item.insert_text)
                        } else { 0 };
                        item.insert_text != prefix[skip..]
                    })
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
        self.items.get(index).is_some_and(|i| i.data.is_some() && i.kotlin_offer.is_none()) && !self.resolved.contains(&index)
    }

    pub fn rejected(&self, index: usize) -> bool { self.rejected.contains(&index) }

    /// 詳しい情報を取り込む。
    pub fn merge(&mut self, index: usize, detail: Option<CompletionItem>, source: Option<(Arc<String>, Pos)>) {
        self.resolved.insert(index);
        self.resolving.remove(&index);
        if self.rejected(index) { return; }
        let Some(item) = self.items.get(index) else { return };
        // Resolve cannot modify the insertion fields. In particular, a server
        // may not turn an ordinary completion into an unsupported snippet.
        let Some(found) = detail.filter(|found| found.insert_text == item.insert_text
            && found.snippet == item.snippet && found.replace == item.replace) else {
            self.rejected.insert(index);
            let selected = self.current();
            self.filtered.retain(|&i| i != index);
            self.selected = selected.and_then(|i| self.filtered.iter().position(|&v| v == i))
                .unwrap_or_else(|| self.selected.min(self.filtered.len().saturating_sub(1)));
            if self.accepting.is_some_and(|(i, _)| i == index) { self.accepting = None; }
            return;
        };
        let item = &mut self.items[index];
        if !found.documentation.is_empty() {
            item.documentation = found.documentation;
        }
        if !found.detail.is_empty() {
            item.detail = found.detail;
        }
        if !found.extra_edits.is_empty() {
            item.extra_edits = found.extra_edits;
            if let Some(source) = source {
                self.extra_sources.insert(index, source);
            }
        }
    }
}

/// ランクが大きいほど上位。候補を絞る間、一致位置の領域を使い回す。
fn rank(pattern: &str, candidate: &str, positions: &mut Vec<usize>) -> Option<u32> {
    positions.clear();
    if pattern.is_empty() {
        return Some(0);
    }
    if candidate.starts_with(pattern) {
        positions.extend(0..pattern.chars().count());
        return Some(4);
    }
    // 先頭の 1 文字は単語の区切りで一致すること。続きは連続か区切りを優先し、
    // 最後まで一致しなければ飛び飛びの一致も試す。
    for tier in [2, 1] {
        let mut wanted = pattern.chars().map(fold).peekable();
        let mut previous = None;
        for (i, c) in candidate.chars().enumerate() {
            let boundary = previous.is_none_or(|p: char| !p.is_alphanumeric() || p.is_lowercase() && c.is_uppercase());
            previous = Some(c);
            let follows = positions.last().is_some_and(|&last| tier == 1 || i == last + 1);
            if (boundary || follows) && wanted.next_if_eq(&fold(c)).is_some() {
                positions.push(i);
                if wanted.peek().is_none() {
                    // 先頭から連続なら大文字小文字だけが異なる前方一致。
                    return Some(if positions.len() == i + 1 { 3 } else { tier });
                }
            }
        }
        if positions.is_empty() {
            return None;
        }
        positions.clear();
    }
    None
}

#[cfg(test)]
pub(super) fn score(pattern: &str, candidate: &str) -> Option<(u32, Vec<usize>)> {
    let mut positions = Vec::new();
    let tier = rank(pattern, candidate, &mut positions)?;
    Some((tier, positions))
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
pub(super) fn char_changes(text: &str, edits: Vec<TextChange>) -> Option<Vec<(usize, usize, String)>> {
    let lines = super::marks::Lines::new(text);
    let mut changes: Vec<_> = edits.into_iter().map(|e| Some((
        lines.exact_index(e.span.start)?, lines.exact_index(e.span.end)?, e.new_text,
    ))).collect::<Option<_>>()?;
    changes.sort_by_key(|c| (c.0, c.1));
    let mut end = 0;
    for (a, b, _) in &changes {
        if *a < end || b < a { return None; }
        end = *b;
    }
    Some(changes)
}

type Origin = (Arc<String>, Pos);

// Coordinates in a reply belong to the immutable document sent to the server. Allow
// typing/backspace in the completion prefix; never replay offsets after unrelated edits.
struct Coordinates<'a> {
    text: &'a str,
    delta: Option<(usize, usize, usize)>, // unchanged prefix length, old caret, new caret
}

impl<'a> Coordinates<'a> {
    fn new(current: &'a str, caret: usize, anchor: usize, mode: TokenMode, origin: Option<&'a Origin>) -> Option<Self> {
        let Some((old, asked)) = origin else { return Some(Self { text: current, delta: None }) };
        if current == old.as_str() {
            return Some(Self { text: current, delta: None });
        }
        let old_caret = index_of(old, *asked);
        let old_byte = ops::byte_of(old, old_caret);
        let new_byte = ops::byte_of(current, caret);
        if old[old_byte..] != current[new_byte..] { return None; }
        let a = &old[..old_byte];
        let b = &current[..new_byte];
        let same = a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count();
        if same < anchor || !a.chars().skip(same).chain(b.chars().skip(same)).all(|c| mode.token_char(c)) { return None; }
        Some(Self { text: old.as_str(), delta: Some((same, old_caret, caret)) })
    }

    fn index(&self, pos: Pos, right: bool) -> Option<usize> {
        let n = index_of(self.text, pos);
        if position(self.text, n) != pos { return None; }
        let Some((same, old, new)) = self.delta else { return Some(n) };
        if n >= old && (right || n > same) { return Some(new + (n - old)); }
        (n <= same).then_some(n)
    }
}

#[cfg(test)]
pub(super) fn accept(text: &str, caret: usize, anchor: usize, item: &CompletionItem) -> Edit {
    accept_in(text, caret, anchor, item, None, None, TokenMode::Plain).unwrap()
}

pub(super) fn accept_in(
    text: &str, caret: usize, anchor: usize, item: &CompletionItem,
    origin: Option<&Origin>, extra_origin: Option<&Origin>, mode: TokenMode,
) -> Option<Edit> {
    if item.kotlin_offer.is_some() { return None; }
    let line = position(text, caret).line;
    let map = Coordinates::new(text, caret, anchor, mode, origin)?;
    let (mut start, end) = match item.replace {
        // The decoder already chose the insert range for InsertReplaceEdit.
        Some(span) => {
            if span.start.line != line || span.end.line != line || span.start > span.end
                || origin.is_some_and(|(_, asked)| span.start > *asked || span.end < *asked)
            {
                return None;
            }
            (map.index(span.start, false)?, map.index(span.end, true)?)
        }
        None => (anchor.min(caret), caret),
    };
    if start > caret || end < caret { return None; }
    let (insert, select) = if item.snippet {
        let before = &text[..ops::byte_of(text, start)];
        let current = before.rsplit('\n').next().unwrap_or("");
        let indent_end = current.bytes().take_while(|&b| b == b' ' || b == b'\t').count();
        let expanded = snippet::expand(&item.insert_text, &current[..indent_end])?;
        (expanded.text, expanded.select)
    } else {
        let end = item.insert_text.chars().count();
        (item.insert_text.clone(), (end, end))
    };
    // 空の挿入を暗黙の単語削除にしない。空に展開されるスニペットも同様。
    if insert.is_empty() && (item.replace.is_none() || item.snippet) {
        return None;
    }
    let original_start = start;
    if item.replace.is_none() {
        // 先行する $ は、実際に挿入される文字（スニペット展開後）に合わせて残す。
        start += mode.preserved_sigils(ops::slice(text, start, caret), &insert);
    }
    let mut changes = Vec::with_capacity(item.extra_edits.len() + 1);
    let resolved = extra_origin.map(|source| Coordinates::new(text, caret, anchor, mode, Some(source)));
    let extra_map = match resolved { Some(Some(ref m)) => m, Some(None) => return None, None => &map };
    for edit in &item.extra_edits {
        let from = extra_map.index(edit.span.start, false)?;
        let to = extra_map.index(edit.span.end, true)?;
        if to < from { return None; }
        if to <= original_start || from >= end {
            changes.push((from, to, edit.new_text.clone()));
        }
    }
    let inserted_here = if start == end { insert.chars().count() } else { 0 };
    changes.push((start, end, insert));
    let (new_text, applied) = apply_changes(text, changes);
    // Account only for edits actually applied; do not build a throwaway document.
    let base = map_position(start, &applied) - inserted_here;
    Some(Edit { text: new_text, sel: Sel::new(base + select.0, base + select.1) })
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
    // LayoutJob stores a section per append. Bound the painted label independently
    // of the server text used for ranking/acceptance.
    for (i, c) in item.label.chars().take(512).enumerate() {
        let color = if matched.binary_search(&i).is_ok() { highlight } else { theme.text };
        job.append(c.encode_utf8(&mut buffer), 0.0, format(color));
    }
    if item.label.chars().nth(512).is_some() {
        job.append("…", 0.0, format(theme.text_dim));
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

                let mut matched = Vec::new();
                if let Some(prefix) = state.item_prefix(item) {
                    state.mode.rank(prefix, &item.label, &mut matched);
                }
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
