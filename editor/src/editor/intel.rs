//! エディター内の言語機能: 入力候補、ホバー、定義ジャンプ、診断の波線(担当: lsp エージェント)。
//!
//! `editor/mod.rs` との約束(呼ばれる順):
//! 1. `command`      … アプリからの依頼(`EditorRequest::Intel`)。
//! 2. `before_keys`  … 本文にフォーカスがあるとき、ほかのキー処理より先。候補の一覧が出ている間の
//!    ↑↓・Enter・Tab・Esc はここで `ui.input_mut` から取り除く。
//! 3. `after_layout` … 本文を描いたあと。波線、Ctrl+クリック、ホバー、ポップアップを扱う。
//! 4. `take_requests`… アプリへの依頼(言語サーバーへの問い合わせ)を渡す。
//!
//! 返した `Edit` は 1 つの undo 単位として本文に適用される。文字位置はすべて文字インデックス。
mod completion;
mod hover;
mod markdown;
mod marks;
mod snippet;
#[cfg(test)]
mod tests;

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use eframe::egui::{self, Event, Galley, ImeEvent, Key, Pos2, Rect, Stroke, pos2};

use self::completion::{Completion, TokenMode};
use self::hover::{HoverPopup, Signature};
use super::line_ops::{is_word, word_around};
use super::ops::{self, Edit, Sel, slice};
use super::paint::Rows;
use crate::lsp::{CompletionItem, Diagnostic, Hover, KotlinOffer, Pos, SignatureHelp, TextChange};
use crate::i18n::t;
use crate::theme::Theme;

/// マウスを止めてからホバーを出すまでの秒数。
const HOVER_DELAY: f64 = 0.45;
/// 候補の詳しい情報を待って確定するときの上限(秒)。
const RESOLVE_WAIT: f64 = 0.4;
// A serialized Kotlin request may never reply. Bound each popup's retry work.
const MAX_BUSY_RETRIES: u8 = 10;

/// 詳しい情報を聞いた候補: (一覧の番号, 候補の番号)。
pub type ResolveToken = (u64, usize);

/// エディターからアプリへの依頼。
#[derive(Clone, Debug)]
pub enum IntelRequest {
    Completion { at: Pos, trigger: Option<char> },
    Hover { at: Pos },
    Definition { at: Pos },
    SignatureHelp { at: Pos },
    Resolve { at: Pos, token: ResolveToken, item: Box<CompletionItem> },
    KotlinCompletion { at: Pos, offer: Arc<KotlinOffer>, source: Arc<String> },
    Format { at: Pos },
}

/// アプリからエディターへの依頼と、言語サーバーの返事。
#[derive(Clone, Debug)]
pub enum IntelCommand {
    TriggerSuggest,
    ShowHover,
    GoToDefinition,
    FormatDocument,
    Completion { at: Pos, items: Vec<CompletionItem>, incomplete: bool, source: Option<Arc<String>> },
    CompletionBusy { at: Pos },
    ResolveBusy { token: ResolveToken },
    Hover { at: Pos, hover: Option<Hover> },
    SignatureHelp { at: Pos, help: Option<SignatureHelp> },
    Resolved { token: ResolveToken, item: Option<Box<CompletionItem>>, at: Pos, source: Option<Arc<String>> },
    Formatted { edits: Vec<TextChange> },
}

/// `after_layout` に渡す、描いたばかりの本文の情報。
pub struct IntelFrame<'a> {
    pub galley: &'a Arc<Galley>,
    /// ギャレーの左上の画面座標。
    pub origin: Pos2,
    pub rows: &'a Rows,
    /// 本文の見えている範囲。
    pub clip: Rect,
    /// TextEdit の応答。
    pub response: &'a egui::Response,
    pub text: &'a str,
    pub sel: Sel,
    pub theme: &'a Theme,
    pub diagnostics: &'a [Diagnostic],
    pub focused: bool,
    /// このフレームで本文が変わった。
    pub changed: bool,
    /// このファイルで言語サーバーが使える。
    pub enabled: bool,
    pub hover_generation: Option<u64>,
    /// プラグインが描いた行末の文字の範囲。
    pub after: &'a [Rect],
    /// IME の変換中。届いた編集は、確定するまで当てない。
    pub composing: bool,
}

/// ドキュメントの表示ごとの状態。
#[derive(Default)]
pub struct IntelState {
    requests: Vec<IntelRequest>,
    /// このフレームで打たれた文字。
    typed: Option<char>,
    completion: Option<Completion>,
    completion_mode: TokenMode,
    /// Esc で閉じた単語の先頭。同じ単語では自動で出さない。
    dismissed: Option<usize>,
    /// 候補の一覧が画面の外にある。
    offscreen: bool,
    signature: Option<Signature>,
    hover: Option<HoverPopup>,
    /// マウスが止まっている単語: (範囲, 止まり始めた時刻)。
    probe: Option<((usize, usize), f64)>,
    hover_enabled: bool,
    hover_generation: Option<u64>,
    /// 整形を頼んだときの本文。
    formatting: Option<u64>,
    /// 次の描画で適用する編集(整形の返事)。
    queued: Vec<TextChange>,
    queued_for: u64,
    last_sel: Sel,
    last_origin: Pos2,
    last_pass: u64,
    tokens: u64,
}

fn position(text: &str, index: usize) -> Pos {
    let (line, col) = ops::line_col(text, index);
    Pos { line, col }
}

fn index_of(text: &str, pos: Pos) -> usize {
    ops::index_of_line_col(text, pos.line, pos.col)
}

/// 打った文字で、単語がなくても候補を出すか。`caret` は打った文字の後ろ。
fn is_trigger(text: &str, caret: usize, typed: char) -> bool {
    let at = ops::byte_of(text, caret);
    let mut before = text[..at].chars().rev().skip(1);
    match typed {
        '.' => {
            // 小数点と、`..` では出さない。
            let word: String = before.by_ref().take_while(|&c| is_word(c)).collect();
            let number = word.chars().last().is_some_and(|c| c.is_ascii_digit());
            !number && !text[..at].ends_with("..")
        }
        ':' => before.next() == Some(':'),
        '>' => before.next() == Some('-'),
        _ => false,
    }
}

/// `anchor` 文字目より前の本文の目印。
fn hash_before(text: &str, anchor: usize) -> u64 {
    hash(&text[..ops::byte_of(text, anchor)])
}

fn hash(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// 修飾キーなしで押されたキーを取り除いて返す。同じ回に文字が入力されていれば、その後のキーは
/// 順序が入れ替わらないように残す。
fn take_keys(ui: &mut egui::Ui, wanted: &[Key]) -> Vec<Key> {
    let mut taken = Vec::new();
    let mut typed = false;
    ui.input_mut(|i| {
        i.events.retain(|event| match event {
            Event::Text(_) => {
                typed = true;
                true
            }
            Event::Key { key, pressed: true, modifiers, .. }
                if !typed && modifiers.is_none() && wanted.contains(key) =>
            {
                taken.push(*key);
                false
            }
            _ => true,
        });
    });
    taken
}

impl IntelState {
    pub(super) fn set_completion_path(&mut self, path: Option<&std::path::Path>) {
        let mode = TokenMode::for_path(path);
        if self.completion_mode != mode {
            self.dismiss();
            self.dismissed = None;
            self.completion_mode = mode;
        }
    }

    /// 表示中の候補で選んでいる項目の名前。
    #[cfg(test)]
    pub(super) fn selected_label(&self) -> Option<&str> {
        let state = self.completion.as_ref().filter(|c| c.visible())?;
        Some(&state.items.get(state.current()?)?.label)
    }

    pub(super) fn command(&mut self, command: IntelCommand, text: &str, sel: Sel) {
        let at = position(text, sel.head);
        match command {
            IntelCommand::TriggerSuggest => {
                self.dismissed = None;
                match &mut self.completion {
                    Some(state) if state.waiting || !state.filtered.is_empty() => state.explicit = true,
                    _ => {
                        let start = self.completion_mode.anchor(text, sel.head);
                        self.start_completion(text, start, at, None, true);
                    }
                }
            }
            IntelCommand::ShowHover => {
                self.probe = None;
                let range = word_around(text, sel.head);
                self.hover = Some(HoverPopup {
                    range,
                    at,
                    contents: String::new(),
                    diagnostics: Vec::new(),
                    keyboard: true,
                    waiting: true,
                    rect: None,
                });
                self.requests.push(IntelRequest::Hover { at });
            }
            IntelCommand::GoToDefinition => self.requests.push(IntelRequest::Definition { at }),
            IntelCommand::FormatDocument => {
                self.formatting = Some(hash(text));
                self.requests.push(IntelRequest::Format { at });
            }
            IntelCommand::Completion { at: asked, items, incomplete, source } => {
                self.receive_completion(text, sel, asked, items, incomplete, source);
            }
            IntelCommand::CompletionBusy { at } => {
                if let Some(state) = self.completion.as_mut() {
                    let anchor = position(text, state.anchor);
                    if at.line == state.line && at.col >= anchor.col
                        && sel.is_empty() && sel.head >= state.anchor
                        && position(text, sel.head).line == state.line
                        && state.mode.prefix_ok(slice(text, state.anchor, sel.head))
                    {
                        if state.busy_retries < MAX_BUSY_RETRIES {
                            state.busy_retries += 1;
                            state.waiting = true;
                            state.retry_at = Some(-1.0);
                        } else {
                            // A live candidate list is useful only until the bounded retry expires.
                            // Keep the explicit popup's existing No suggestions notice, and let
                            // another manual trigger create a fresh session.
                            self.tokens += 1;
                            state.source = None;
                            state.stale = false;
                            state.receive(self.tokens, Vec::new(), false, text, sel.head);
                            if !state.explicit { self.completion = None; }
                        }
                    }
                }
            }
            IntelCommand::ResolveBusy { token } => {
                if let Some(state) = self.completion.as_mut().filter(|c| c.token == token.0) {
                    state.resolving.remove(&token.1);
                    if state.busy_resolves < MAX_BUSY_RETRIES {
                        state.busy_resolves += 1;
                        state.resolve_retry_at = Some(-1.0);
                    } else {
                        // The missing response can contain additional edits. Decline the item.
                        state.resolve_retry_at = None;
                        state.merge(token.1, None, None);
                    }
                }
            }
            IntelCommand::Hover { at: asked, hover } => {
                if let Some(popup) = self.hover.as_mut().filter(|p| p.at == asked) {
                    popup.contents = hover.map(|h| h.contents).unwrap_or_default();
                    popup.waiting = false;
                    popup.rect = None;
                }
            }
            IntelCommand::SignatureHelp { at: asked, help } => {
                let Some(signature) = self.signature.as_mut().filter(|s| s.line == asked.line) else {
                    return;
                };
                signature.waiting = false;
                if signature.stale {
                    signature.stale = false;
                    signature.waiting = true;
                    self.requests.push(IntelRequest::SignatureHelp { at });
                }
                match help {
                    Some(help) => signature.help = Some(help),
                    None if !signature.waiting => self.signature = None,
                    None => {}
                }
            }
            IntelCommand::Resolved { token, item, at, source } => {
                if let Some(state) = self.completion.as_mut().filter(|c| c.token == token.0) {
                    state.merge(token.1, item.map(|i| *i), source.map(|s| (s, at)));
                }
            }
            IntelCommand::Formatted { edits } => {
                // 待つ間に本文が変わっていたら、位置が合わないので捨てる。
                if self.formatting.take() == Some(hash(text)) {
                    self.queued = edits;
                    self.queued_for = hash(text);
                }
            }
        }
    }

    fn start_completion(&mut self, text: &str, anchor: usize, at: Pos, trigger: Option<char>, explicit: bool) {
        self.tokens += 1;
        let mut completion = Completion::new(self.tokens, anchor, at.line, explicit, trigger.is_some(), self.completion_mode);
        completion.before = hash_before(text, anchor);
        self.offscreen = false;
        self.completion = Some(completion);
        self.hover = None;
        self.requests.push(IntelRequest::Completion { at, trigger });
    }

    fn receive_completion(
        &mut self,
        text: &str,
        sel: Sel,
        asked: Pos,
        items: Vec<CompletionItem>,
        incomplete: bool,
        source: Option<Arc<String>>,
    ) {
        let Some(state) = &mut self.completion else { return };
        let anchor = position(text, state.anchor);
        // 確定を待っている間は、選んだ候補がある一覧を入れ替えない(Enter が失われないように)。
        if state.accepting.is_some() {
            state.retry_at = None;
            state.waiting = false;
            return;
        }
        // 閉じた一覧への遅れた返事は使わない。
        if asked.line != state.line || asked.col < anchor.col || !sel.is_empty() || sel.head < state.anchor
            || position(text, sel.head).line != state.line
            || !state.mode.prefix_ok(slice(text, state.anchor, sel.head))
        {
            return;
        }
        self.tokens += 1;
        // A Kotlin command key belongs to one exact source and caret.
        let incomplete = incomplete || items.iter().any(|item| item.kotlin_offer.is_some());
        state.source = source.map(|s| (s, asked));
        state.receive(self.tokens, items, incomplete, text, sel.head);
        if state.stale {
            state.stale = false;
            state.waiting = true;
            self.requests.push(IntelRequest::Completion { at: position(text, sel.head), trigger: None });
        } else if state.filtered.is_empty() && !state.explicit {
            self.completion = None;
        }
    }

    /// 本文が変わったときに、一覧と引数のヒントを更新する。
    fn text_changed(&mut self, text: &str, sel: Sel, typed: Option<char>) {
        self.hover = None;
        self.probe = None;
        if !sel.is_empty() {
            self.completion = None;
            self.signature = None;
            return;
        }
        let caret = sel.head;
        let byte = ops::byte_of(text, caret);
        // 本当にキャレットの直前に入った文字だけを、打った文字とみなす。
        let typed = typed.filter(|&c| text[..byte].ends_with(c));
        let at = position(text, caret);

        if let Some(state) = &mut self.completion {
            if state.filter_at(text, caret, at.line) {
                if state.waiting {
                    state.stale = true;
                } else if state.incomplete {
                    state.waiting = true;
                    self.requests.push(IntelRequest::Completion { at, trigger: None });
                } else if state.filtered.is_empty() && !state.explicit {
                    self.completion = None;
                }
            } else {
                self.completion = None;
            }
        }
        if self.completion.is_none()
            && let Some(c) = typed
        {
            if self.completion_mode.token_char(c) {
                let start = self.completion_mode.anchor(text, caret);
                let number = slice(text, start, caret).starts_with(|c: char| c.is_ascii_digit());
                if !number && self.dismissed != Some(start) {
                    self.start_completion(text, start, at, None, false);
                }
            } else if is_trigger(text, caret, c) {
                self.start_completion(text, caret, at, Some(c), false);
            }
        }

        match (&mut self.signature, typed) {
            (None, Some('(' | ',')) => self.start_signature(at),
            (Some(signature), _) if signature.line != at.line => self.signature = None,
            (Some(signature), _) => {
                if signature.waiting {
                    signature.stale = true;
                } else {
                    signature.waiting = true;
                    self.requests.push(IntelRequest::SignatureHelp { at });
                }
            }
            (None, _) => {}
        }
    }

    fn start_signature(&mut self, at: Pos) {
        self.signature =
            Some(Signature { line: at.line, help: None, waiting: true, stale: false, rect: None });
        self.requests.push(IntelRequest::SignatureHelp { at });
    }

    fn caret_moved(&mut self, text: &str, sel: Sel) {
        let line = position(text, sel.head).line;
        if let Some(state) = &mut self.completion
            && (!sel.is_empty() || !state.filter_at(text, sel.head, line))
        {
            self.completion = None;
        }
        if self.hover.as_ref().is_some_and(|h| h.keyboard) {
            self.hover = None;
        }
        if self.signature.as_ref().is_some_and(|s| s.line != line) {
            self.signature = None;
        }
    }

    fn dismiss(&mut self) {
        self.completion = None;
        self.signature = None;
        self.hover = None;
        self.probe = None;
    }

    /// 選択中の候補を確定する。詳しい情報がまだなら、届くのを待つ。
    fn accept(&mut self, text: &str, caret: usize, index: usize, time: f64) -> Option<Edit> {
        let state = self.completion.as_mut()?;
        if state.needs_resolve(index) {
            state.accepting = Some((index, time));
            self.request_resolve(text, caret, index, time);
            return None;
        }
        self.finish_accept(text, caret, index)
    }

    fn finish_accept(&mut self, text: &str, caret: usize, index: usize) -> Option<Edit> {
        let state = self.completion.take()?;
        if state.rejected(index) || state.needs_resolve(index) { return None; }
        let item = state.items.get(index)?;
        // ほかの表示やプラグインが前の行を変えていたら、位置がずれて別の場所を壊すので、確定しない。
        if state.before != hash_before(text, state.anchor) {
            return None;
        }
        if let Some(offer) = &item.kotlin_offer {
            let at = position(text, caret);
            if let Some((source, asked)) = &state.source
                && *asked == at && source.as_str() == text
            {
                self.requests.push(IntelRequest::KotlinCompletion { at, offer:offer.clone(), source:source.clone() });
            } else {
                // A stale key is not executable. Refresh without modifying input.
                self.start_completion(text, state.anchor, at, None, true);
            }
            return None;
        }
        let edit = completion::accept_in(text, caret, state.anchor, item, state.source.as_ref(), state.extra_sources.get(&index), state.mode)?;
        // 関数を選んで `()` の中に入ったら、引数のヒントを出す。
        if edit.sel.is_empty() && item.snippet && slice(&edit.text, 0, edit.sel.head).ends_with('(') {
            self.start_signature(position(&edit.text, edit.sel.head));
        }
        self.last_sel = edit.sel;
        Some(edit)
    }

    fn request_resolve(&mut self, text: &str, caret: usize, index: usize, time: f64) {
        let Some(state) = &mut self.completion else { return };
        if let Some(at) = &mut state.resolve_retry_at {
            if *at < 0.0 { *at = time + 0.10; }
            if time < *at { return; }
            state.resolve_retry_at = None;
        }
        if !state.needs_resolve(index) || !state.resolving.insert(index) {
            return;
        }
        let item = Box::new(state.items[index].clone());
        let at = position(text, caret);
        self.requests.push(IntelRequest::Resolve { at, token: (state.token, index), item });
    }

    pub(super) fn before_keys(&mut self, ui: &mut egui::Ui, text: &str, sel: Sel) -> Option<Edit> {
        self.typed = ui.input(|i| {
            i.events.iter().rev().find_map(|e| match e {
                Event::Text(t) => t.chars().last(),
                _ => None,
            })
        });
        // 行ジャンプなどでキャレットが単語の外へ移っていたら閉じる。そのまま確定すると間の本文が消える。
        let left = self.completion.as_ref().is_some_and(|c| {
            !sel.is_empty() || sel.head < c.anchor || !c.mode.prefix_ok(slice(text, c.anchor, sel.head))
        });
        if left {
            self.completion = None;
        }
        // 画面外にスクロールして見えない一覧は、キーを取らない。
        if !self.offscreen && self.completion.as_ref().is_some_and(Completion::visible) {
            let keys = [
                Key::ArrowUp,
                Key::ArrowDown,
                Key::PageUp,
                Key::PageDown,
                Key::Enter,
                Key::Tab,
                Key::Escape,
            ];
            let time = ui.input(|i| i.time);
            for key in take_keys(ui, &keys) {
                let Some(state) = &mut self.completion else { break };
                match key {
                    Key::ArrowUp => state.move_by(-1, true),
                    Key::ArrowDown => state.move_by(1, true),
                    Key::PageUp => state.move_by(-10, false),
                    Key::PageDown => state.move_by(10, false),
                    Key::Escape => {
                        self.dismissed = Some(state.anchor);
                        self.completion = None;
                    }
                    _ => {
                        let index = state.current()?;
                        // 確定したら、同じ回の残りのキーは使わない。
                        return self.accept(text, sel.head, index, time);
                    }
                }
            }
        } else if (self.hover.as_ref().is_some_and(|h| h.waiting || !h.empty()) || self.signature.is_some() || self.completion.is_some())
            && !take_keys(ui, &[Key::Escape]).is_empty()
        {
            self.dismiss();
        }
        None
    }

    pub(super) fn after_layout(&mut self, ui: &mut egui::Ui, frame: &IntelFrame) -> Option<Edit> {
        let ctx = ui.ctx().clone();
        // 別のタブを表示していた間の吹き出しは閉じる。
        let pass = ctx.cumulative_pass_nr();
        if pass > self.last_pass + 1 {
            self.dismiss();
            self.last_sel = frame.sel;
        }
        self.last_pass = pass;
        let typed = self.typed.take();

        // 変換の確定を待つ間に本文が変わった編集は、位置が合わないので捨てる。
        if !self.queued.is_empty() && !frame.composing && self.queued_for != hash(frame.text) {
            self.queued.clear();
        }
        if !self.queued.is_empty() && !frame.composing {
            let edits = std::mem::take(&mut self.queued);
            let changes = completion::char_changes(frame.text, edits)?;
            let (text, applied) = completion::apply_changes(frame.text, changes);
            let caret = completion::map_position(frame.sel.head, &applied);
            self.dismiss();
            let edit = Edit { text, sel: Sel::caret(caret) };
            self.last_sel = edit.sel;
            return Some(edit);
        }

        let caret = frame.sel.head;
        if !frame.diagnostics.is_empty() {
            let lines = marks::Lines::new(frame.text);
            marks::squiggles(ui.painter(), frame, &lines);
            if frame.sel.is_empty() {
                marks::inline_message(ui.painter(), frame, &lines, position(frame.text, caret).line);
            }
        }

        // IME の変換中は、変換候補の邪魔をしない。
        let composing = ui.input(|i| {
            i.events.iter().any(|e| matches!(e, Event::Ime(ImeEvent::Preedit { text, .. }) if !text.is_empty()))
        });
        if composing {
            self.dismiss();
        }
        if frame.changed && !frame.enabled {
            self.hover = None;
            self.probe = None;
        }
        if !frame.enabled {
            self.completion = None;
            self.signature = None;
        } else if frame.changed && !composing {
            self.text_changed(frame.text, frame.sel, typed);
        } else if frame.sel != self.last_sel {
            self.caret_moved(frame.text, frame.sel);
        }
        self.last_sel = frame.sel;

        let pointer = ui.input(|i| i.pointer.latest_pos());
        let over_popup = pointer.is_some_and(|p| {
            self.completion.as_ref().is_some_and(|c| c.rects.iter().any(|r| r.contains(p)))
        });
        if !frame.focused && !over_popup {
            if frame.response.has_focus() {
                // このフレームでフォーカスを得た。
            } else {
                self.completion = None;
                self.signature = None;
                if self.hover.as_ref().is_some_and(|h| h.keyboard) {
                    self.hover = None;
                }
            }
        }

        self.pointer(ui, frame);
        let edit = self.popups(ui, frame);
        if edit.is_some() {
            ctx.memory_mut(|m| m.request_focus(frame.response.id));
        }
        edit
    }

    /// Ctrl+クリックでの定義ジャンプと、マウスを止めたときのホバー。
    fn pointer(&mut self, ui: &mut egui::Ui, frame: &IntelFrame) {
        let (pointer, command, down, time) = ui.input(|i| {
            (i.pointer.latest_pos(), i.modifiers.command, i.pointer.any_down(), i.time)
        });
        let scrolled = self.last_origin != frame.origin;
        if self.hover_enabled != frame.enabled || self.hover_generation != frame.hover_generation {
            self.hover_enabled = frame.enabled;
            self.hover_generation = frame.hover_generation;
            self.probe = None;
            if self.hover.as_ref().is_some_and(|h| !h.keyboard) { self.hover = None; }
        }
        self.last_origin = frame.origin;
        if scrolled && self.hover.as_ref().is_some_and(|h| !h.keyboard) {
            self.hover = None;
        }

        let on_popup = pointer.is_some_and(|p| {
            self.hover.as_ref().and_then(|h| h.rect).is_some_and(|r| r.expand(6.0).contains(p))
        });
        let index = pointer
            .filter(|_| frame.response.hovered())
            .and_then(|p| marks::char_at(frame, p));
        let word = index.and_then(|i| super::line_ops::word_at(frame.text, i));

        if command && frame.enabled && let Some((start, end)) = word {
            let mut rects = Vec::new();
            let visible = Rows::visible(frame.galley, frame.origin, frame.clip);
            frame.rows.range_rects(frame.galley, frame.origin, &visible, start..end, &mut rects);
            let painter = ui.painter().with_clip_rect(frame.clip);
            for rect in rects {
                let line = [pos2(rect.left(), rect.bottom() - 2.0), pos2(rect.right(), rect.bottom() - 2.0)];
                painter.line_segment(line, Stroke::new(1.0, frame.theme.info));
            }
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            if frame.response.clicked() {
                self.hover = None;
                self.completion = None;
                if let Some(index) = index {
                    self.requests.push(IntelRequest::Definition { at: position(frame.text, index) });
                }
            }
            return;
        }

        if self.completion.is_some() || down {
            self.probe = None;
            if !on_popup && self.hover.as_ref().is_some_and(|h| !h.keyboard) {
                self.hover = None;
            }
            return;
        }
        if on_popup {
            return;
        }
        // Explicit keyboard hover is tied to the caret, not a stationary
        // mouse over a different word. Existing caret movement, Escape,
        // focus loss and Ctrl-click still dismiss it.
        if self.hover.as_ref().is_some_and(|h| h.keyboard) {
            self.probe = None;
            return;
        }
        // 診断の上なら、単語でなくても出す。
        let lines = (!frame.diagnostics.is_empty() && index.is_some()).then(|| marks::Lines::new(frame.text));
        let diagnostic = lines.as_ref().zip(index).and_then(|(lines, i)| {
            frame.diagnostics.iter().map(|d| lines.range(d)).find(|r| (r.0..r.1).contains(&i))
        });
        let target = word.or(diagnostic);
        let Some(target) = target else {
            self.probe = None;
            if self.hover.as_ref().is_some_and(|h| !h.keyboard) {
                self.hover = None;
            }
            return;
        };
        if self.hover.as_ref().is_some_and(|h| !h.keyboard && h.range != target) {
            self.hover = None;
        }
        let since = match self.probe {
            Some((range, since)) if range == target => since,
            _ => {
                self.probe = Some((target, time));
                time
            }
        };
        if self.hover.as_ref().is_some_and(|h| h.range == target) {
            return;
        }
        let wait = HOVER_DELAY - (time - since);
        if wait > 0.0 {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(wait));
            return;
        }
        let at = position(frame.text, index.unwrap_or(target.0));
        let ask = frame.enabled && frame.hover_generation.is_some() && word.is_some();
        self.hover = Some(HoverPopup {
            range: target,
            at,
            contents: String::new(),
            diagnostics: Vec::new(),
            keyboard: false,
            waiting: ask,
            rect: None,
        });
        if ask {
            self.requests.push(IntelRequest::Hover { at });
        }
    }

    fn popups(&mut self, ui: &mut egui::Ui, frame: &IntelFrame) -> Option<Edit> {
        let id = frame.response.id.with("intel");
        let caret = frame.sel.head;
        let time = ui.input(|i| i.time);
        // 行の高さは文字の大きさの 1.4 倍。
        let font_size = (marks::cursor_rect(frame, caret).height() / 1.4).clamp(9.0, 30.0);
        let on_screen = |rect: Rect| rect.bottom() > frame.clip.top() && rect.top() < frame.clip.bottom();
        let mut edit = None;

        // 詳しい情報を待っていた確定。
        if let Some((index, since)) = self.completion.as_ref().and_then(|c| c.accepting) {
            if time - since >= RESOLVE_WAIT {
                // Expire the user's previous choice even if a valid response
                // arrived just before this delayed frame. An explicit new
                // choice can use the result without editing unexpectedly.
                if let Some(state) = &mut self.completion { state.accepting = None; }
                return None;
            }
            if self.completion.as_ref().is_some_and(|c| !c.needs_resolve(index)) {
                return self.finish_accept(frame.text, caret, index);
            }
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(RESOLVE_WAIT));
        }

        // Delay temporary Kotlin-busy replies; re-query the current caret only
        // while this exact popup remains active. Never replay a stale command key.
        if let Some(state) = &mut self.completion
            && let Some(at) = &mut state.retry_at
        {
            if *at < 0.0 { *at = time + 0.10; }
            if time >= *at && frame.focused && !frame.composing && state.accepting.is_none() {
                state.retry_at = None;
                let now = position(frame.text, caret);
                if frame.sel.is_empty() && now.line == state.line && caret >= state.anchor
                    && state.mode.prefix_ok(slice(frame.text, state.anchor, caret))
                    && state.before == hash_before(frame.text, state.anchor)
                {
                    state.waiting = true;
                    state.stale = false;
                    self.requests.push(IntelRequest::Completion { at: now, trigger: None });
                } else {
                    state.waiting = false;
                }
            } else if state.accepting.is_none() && frame.focused && !frame.composing {
                ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64((*at - time).clamp(0.01, 0.25)));
            }
        }
        if let Some(state) = &self.completion
            && state.resolve_retry_at.is_some() && state.visible() && frame.focused && !frame.composing
            && on_screen(marks::cursor_rect(frame, state.anchor))
        {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
        }

        let mut clicked = None;
        let mut select = None;
        if let Some(state) = &mut self.completion {
            let anchor = marks::cursor_rect(frame, state.anchor);
            self.offscreen = !on_screen(anchor);
            if state.visible() && on_screen(anchor) {
                clicked = completion::show(ui, id.with("list"), frame.theme, state, anchor, font_size);
                select = state.current();
            } else {
                state.rects.clear();
                if on_screen(anchor) && state.explicit && state.filtered.is_empty() {
                    let message = if state.waiting { t("Loading…") } else { t("No suggestions") };
                    notice(ui, id.with("notice"), frame.theme, anchor, &message);
                }
            }
        }
        if let Some(index) = select {
            self.request_resolve(frame.text, caret, index, time);
        }
        if let Some(index) = clicked {
            edit = self.accept(frame.text, caret, index, time);
            // 詳しい情報を待つ間も、本文に入力できるようにする。
            ui.ctx().memory_mut(|m| m.request_focus(frame.response.id));
        }

        if let Some(signature) = &mut self.signature {
            let anchor = marks::cursor_rect(frame, caret);
            if on_screen(anchor) {
                hover::show_signature(ui, id.with("signature"), frame.theme, signature, anchor, font_size);
            }
        }

        let keep = self.hover.as_mut().is_some_and(|popup| {
            popup.diagnostics.clear();
            if !frame.diagnostics.is_empty() {
                let lines = marks::Lines::new(frame.text);
                let at = lines.index(popup.at);
                popup.diagnostics = frame
                    .diagnostics
                    .iter()
                    .filter(|d| {
                        let (a, b) = lines.range(d);
                        (a < popup.range.1.max(popup.range.0 + 1) && b > popup.range.0) || (a..=b).contains(&at)
                    })
                    .cloned()
                    .collect();
            }
            if popup.empty() {
                // 返事を待っている間は残す。
                // Keep a non-rendered negative pointer result until the word,
                // text, viewport, or availability changes. A stationary mouse
                // must not repeat an empty LSP request on every paint.
                return popup.waiting || !popup.keyboard;
            }
            let anchor = marks::cursor_rect(frame, popup.range.0);
            if on_screen(anchor) {
                hover::show_hover(ui, id.with("hover"), frame.theme, popup, anchor, font_size);
            }
            true
        });
        if !keep {
            self.hover = None;
        }
        edit
    }

    pub(super) fn take_requests(&mut self) -> Vec<IntelRequest> {
        std::mem::take(&mut self.requests)
    }
}

/// 短いお知らせだけの吹き出し。
fn notice(ui: &mut egui::Ui, id: egui::Id, theme: &Theme, anchor: Rect, message: &str) {
    let screen = ui.ctx().content_rect();
    let position = completion::place(anchor, egui::vec2(180.0, 28.0), screen);
    let shadow = ui.visuals().popup_shadow;
    egui::Area::new(id).order(egui::Order::Foreground).fixed_pos(position).show(ui.ctx(), |ui| {
        completion::popup_frame(theme, shadow).inner_margin(6).show(ui, |ui| {
            ui.add(egui::Label::new(egui::RichText::new(message).color(theme.text_dim)).extend());
        });
    });
}
