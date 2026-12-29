//! テキストエディター本体(担当: editor エージェント)。
//!
//! 入力そのものは egui の TextEdit に任せる(IME・選択・クリップボード)。
//! 字下げなどの補助と undo は、TextEdit より先にキー入力を処理して実現する。
mod analysis;
mod decor;
mod find;
mod folding;
mod highlight;
mod history;
pub mod intel;
mod layout_guard;
mod line_ops;
mod matcher;
mod ops;
mod paint;
mod large_layout;
mod plugin_decor;
mod plugin_lang;
mod suggest;

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use eframe::egui::epaint::text::{ByteIndex, LayoutJob, LayoutSection, TextFormat};
use eframe::egui::text::{CCursor, CCursorRange};
use eframe::egui::text_edit::TextEditState;
use eframe::egui::{
    self, Align, Color32, Event, EventFilter, FontId, Frame, Id, ImeEvent, Key, Margin, Modifiers, Pos2, Rect, Sense,
    Shape, Stroke, StrokeKind, TextBuffer, TextEdit, UiBuilder, pos2, vec2,
};
use syntect::parsing::SyntaxReference;

use self::analysis::{Analysis, Lang};
use self::find::{FindAction, FindState, GotoResult, GotoState};
pub(crate) use self::find::paint_replace_icon;
use self::highlight::HighlightCache;
pub(crate) use self::highlight::{diff_syntax_theme, syntax_set as builtin_syntax_set};
pub use self::highlight::{code_job, language_names, language_of_token};

/// 言語の割り当て表(色分けの代わりの構文と、コメントの形)にある、すべての拡張子とファイル名。
/// アイコンのテストが、どれにも絵があることを確かめるのに使う。
#[cfg(test)]
pub fn mapped_extensions() -> Vec<&'static str> {
    highlight::SUBSTITUTES.iter().map(|&(key, _)| key).chain(ops::comment_keys()).collect()
}
pub use self::history::UndoState;
use self::intel::{IntelCommand, IntelFrame, IntelRequest, IntelState};
pub use self::line_ops::EditCommand;
pub(crate) use self::line_ops::whole_word_at;
pub(crate) use self::ops::index_of_line_col;
use self::matcher::Matcher;
pub(crate) use self::matcher::normalize as normalize_replacement;
use self::ops::{Edit, Indent, Sel};
use self::suggest::Suggest;
use crate::document::Document;
use crate::git::{LineMarker, MarkerKind};
use crate::i18n::t;
use crate::lsp::{Diagnostic, Severity};
use crate::plugin::contrib::{Decoration, EditorContributions, MenuContext, MenuItem, MenuLocation, Menus};
use crate::theme::Theme;

pub struct EditorOptions<'a> {
    pub theme: &'a Theme,
    pub font_size: f32,
    pub word_wrap: bool,
    pub minimap: bool,
    pub tab_size: usize,
    pub insert_spaces: bool,
    pub render_whitespace: bool,
    pub indent_guides: bool,
    /// git の変更の印。
    pub line_markers: &'a [LineMarker],
    pub diagnostics: &'a [Diagnostic],
    /// このファイルで言語サーバーが使える。
    pub lsp: bool,
    pub hover_generation: Option<u64>,
    /// このエディターがフォーカスを取ってよい(分割時は操作中の側だけ)。
    pub focus_allowed: bool,
    /// プラグインが足した言語・スニペット・候補。
    pub contributions: &'a EditorContributions,
    /// このファイルへのプラグインの飾り。
    pub decorations: &'a [Rc<Vec<Decoration>>],
    /// プラグインのメニュー項目。
    pub menus: &'a Menus,
}

/// 1 フレーム描いた結果。
#[derive(Default)]
pub struct EditorResponse {
    pub cursor: CursorInfo,
    /// 言語サーバーへの依頼。
    pub intel: Vec<IntelRequest>,
    /// 右クリックのメニューで選ばれた、プラグインの項目。
    pub menu: Option<MenuItem>,
    /// 右クリックのメニューで選ばれた、組み込みのコマンド(切り取り・コピーなど)。
    pub command: Option<&'static str>,
    pub notice: Option<String>,
}

/// 直近に描画したドキュメントのカーソル状態。
#[derive(Clone, Default, Debug)]
pub struct CursorInfo {
    /// 1 始まり。
    pub line: usize,
    /// 1 始まり(文字数)。
    pub col: usize,
    /// 選択範囲(文字インデックス)。選択がなければ start == end。
    pub selection: std::ops::Range<usize>,
    pub language: String,
    /// このファイルで使っている字下げ: 1 段の幅と、空白かタブか。
    pub indent_size: usize,
    pub insert_spaces: bool,
    // Same-frame caret and text viewport, used by the explicit rename popup.
    // No galley/text allocation is retained by this small snapshot.
    pub(crate) rename_anchor: Option<(Rect, Rect)>,
}

/// Resolve a document's language before its first drawing pass, including plugin languages.
pub(crate) fn document_language(doc: &Document, contributions: &crate::plugin::contrib::EditorContributions) -> String {
    doc.language.as_deref().and_then(highlight::syntax_named)
        .unwrap_or_else(|| plugin_lang::syntax_for(contributions, doc.path.as_deref(), doc.text.lines().next().unwrap_or("")))
        .name.clone()
}

#[derive(Clone, Debug)]
pub enum EditorRequest {
    Find,
    Replace,
    GotoLineDialog,
    ToggleComment,
    FoldCode(bool),
    UnfoldAll,
    /// 行の移動や複製などの編集。
    Edit(EditCommand),
    /// line / col は 1 始まり。対象行を画面内へスクロールする。
    GotoPosition { line: usize, col: usize },
    /// 選択範囲(なければカーソル位置)を置き換える。
    ReplaceSelection(String),
    /// 本文全体を置き換える(プラグイン)。
    SetText(String),
    /// 入力候補・ホバー・定義ジャンプ(editor/intel.rs が処理する)。
    Intel(IntelCommand),
}

/// これより前に積まれた要求は、対象を取り違えないよう捨てる。
const REQUEST_LIFETIME: Duration = Duration::from_secs(2);
/// 1 フレームでハイライトに使う時間の目安。
const HIGHLIGHT_BUDGET: Duration = Duration::from_millis(8);
/// 入力があるフレームは、反応を優先して短くする。
const TYPING_BUDGET: Duration = Duration::from_millis(2);
/// 時間を使い切っていても、編集した付近の色がすぐ付くように進める行数。
const HIGHLIGHT_MIN_LINES: usize = 24;
const MINIMAP_WIDTH: f32 = 84.0;
const RULER_WIDTH: f32 = 13.0;
/// 色を付ける行数と、画面の先頭より前に含める行数。ミニマップに映る範囲より広くする。
const WINDOW_LINES: usize = 1600;
const WINDOW_MARGIN: usize = 700;
/// 固定表示する見出しの最大数。
const MAX_STICKY: usize = 5;

#[derive(Default)]
pub struct EditorView {
    /// 分割した左右の表示で egui の Id がぶつからないようにする番号。
    salt: u64,
    /// (対象のドキュメント, 操作, 本文へフォーカスを移すか, 積んだ時刻)。
    pending: Vec<(u64, EditorRequest, bool, Instant)>,
    docs: HashMap<u64, DocView>,
    row_index: large_layout::RowCache,
    find: FindState,
    /// Once an active match would sit behind the find panel, keep the viewport clear until it closes.
    reserve_find_space: bool,
    goto: Option<GotoState>,
    last_doc: Option<u64>,
    /// 他に入力先がなければ本文へフォーカスを移す(残りの試行回数)。
    want_focus: u8,
    /// 次の描画で必ず本文へフォーカスを移す。
    force_focus: bool,
    ctx: Option<egui::Context>,
}

/// 表示の位置(分割やタブの移動で引き継ぐ)。
#[derive(Clone, Copy)]
pub struct ViewPosition {
    sel: Sel,
    offset: f32,
}

/// ドキュメントごとの表示状態とキャッシュ。undo の履歴は `Document::undo` にある。
#[derive(Default)]
struct DocView {
    salt: u64,
    sel: Sel,
    /// 直前に記録した時点の選択範囲。
    committed_sel: Sel,
    path: Option<PathBuf>,
    syntax: Option<&'static SyntaxReference>,
    /// `syntax` を決めたときの、利用者が選んだ言語。
    language: Option<String>,
    /// `syntax` を決めたときの、プラグインが足した言語の版。
    contrib_rev: u64,
    layout: LayoutCache,
    folds: folding::Folds,
    layout_safety: layout_guard::Cache,
    composing: bool,
    /// カーソルが見える位置へスクロールする(Some(align))。
    scroll_to_cursor: Option<Option<Align>>,
    pending_scroll: Option<f32>,
    minimap_grab: Option<f32>,
    intel: IntelState,
    suggest: Suggest,
    /// (本文の版と長さ, 解析結果)。
    analysis: Option<((u64, usize), Rc<Analysis>)>,
    /// 内容から推定した字下げ(`analysis::detect_indent`)。
    detected: Option<(bool, Option<usize>)>,
    /// 画面に入る行数。
    page: usize,
    // Last TextEdit wrap width together with the editor's total width.
    page_wrap_width: Option<(f32, f32)>,
    /// 固定表示している見出しの数。
    sticky: usize,
    /// カーソルが固定表示に隠れないかを調べる残りのフレーム数と、前回の位置。
    reveal: u8,
    last_head: usize,
    /// 行番号をドラッグして行を選んでいるときの起点の行。
    gutter_anchor: Option<usize>,
    // Only a primary press starting in this text widget can autoscroll it.
    drag_select: bool,
    /// 直近に描いた縦のスクロール位置。
    offset: f32,
    /// 別の表示から引き継いだ選択を、次の描画で反映する。
    restore: bool,
}

/// (ハイライトの版, 色を付ける先頭行, フォントサイズ, タブの追加幅, 文字色)。
type JobKey = (u64, usize, u32, u32, Color32);

#[derive(Default)]
struct LayoutCache {
    highlight: Option<HighlightCache>,
    /// 色を付ける論理行の先頭。画面から遠い行は 1 区間にまとめて、毎フレームの負荷を抑える。
    window_start: usize,
    /// 直近の LayoutJob と、それを作った条件。
    job: Option<(JobKey, LayoutJob)>,
    plain: Option<large_layout::PlainLayout>,
}

struct Style<'a> {
    syntax: &'static SyntaxReference,
    theme_name: &'a str,
    color: Color32,
    font: FontId,
    line_height: f32,
    /// タブの幅を 4 桁から変えるための追加の幅。
    tab_spacing: f32,
}

impl Style<'_> {
    fn format(&self, color: Color32) -> TextFormat {
        TextFormat {
            font_id: self.font.clone(),
            color,
            line_height: Some(self.line_height),
            ..Default::default()
        }
    }
}

impl LayoutCache {
    fn editor_galley(&mut self, ui: &egui::Ui, text: &str, style: &Style, deadline: Instant, width: f32) -> std::sync::Arc<egui::Galley> {
        if text.len() > highlight::MAX_HIGHLIGHT_BYTES {
            self.job = None;
            self.highlight = None;
            return large_layout::PlainLayout::layout(&mut self.plain, ui, text, style, width, true);
        }
        self.plain = None;
        let mut job = self.job(text, style, deadline);
        job.wrap.max_width = width;
        layout_editor_job(ui, job)
    }

    fn logical_lines(&self, text: &str) -> usize {
        if let Some(plain) = &self.plain && let Some(lines) = plain.checked_lines(text) { return lines; }
        large_layout::count_lines(text)
    }

    fn job(&mut self, text: &str, style: &Style, deadline: Instant) -> LayoutJob {
        let enabled = text.len() <= highlight::MAX_HIGHLIGHT_BYTES && style.syntax.name != "Plain Text";
        if !enabled {
            self.highlight = None;
        } else if !self
            .highlight
            .as_ref()
            .is_some_and(|h| h.matches(style.syntax, style.theme_name, style.color))
        {
            self.highlight = Some(HighlightCache::new(style.syntax, style.theme_name, style.color));
            self.job = None;
        }
        let generation = match &mut self.highlight {
            Some(h) => {
                h.set_text(text);
                h.advance(deadline, HIGHLIGHT_MIN_LINES);
                h.generation
            }
            None => 0,
        };
        let key = (generation, self.window_start, style.font.size.to_bits(), style.tab_spacing.to_bits(), style.color);
        if let Some((cached_key, job)) = &self.job
            && *cached_key == key
            && job.text == text
        {
            return job.clone();
        }
        let window = self.window_start..self.window_start + WINDOW_LINES;
        let job = build_job(text, self.highlight.as_ref(), style, window);
        self.job = Some((key, job.clone()));
        job
    }

    /// 固定表示の見出しに使う、1 行分の描画内容。
    fn line_job(&self, line: usize, fallback: &str, style: &Style) -> LayoutJob {
        let mut job = LayoutJob::default();
        let cached = self.highlight.as_ref().and_then(|h| h.line(line));
        match cached.filter(|(text, spans)| !spans.is_empty() && text.trim_end_matches('\n') == fallback) {
            Some((text, spans)) => {
                let mut at = 0;
                for &(length, color) in spans {
                    let end = at + length as usize;
                    let piece = text.get(at..end).unwrap_or("").trim_end_matches('\n');
                    job.append(piece, 0.0, style.format(color));
                    at = end;
                }
            }
            None => job.append(fallback, 0.0, style.format(style.color)),
        }
        job.sections = expand_tabs(&job.text, job.sections, style.tab_spacing);
        job
    }
}

/// タブの幅を変える。文字間隔は区間の 2 文字目以降の前にだけ入るので、
/// タブの並びと次の 1 文字を 1 つの区間にまとめる(行末のタブの幅は変わらない)。
fn expand_tabs(text: &str, sections: Vec<LayoutSection>, spacing: f32) -> Vec<LayoutSection> {
    if spacing == 0.0 || !text.contains('\t') {
        return sections;
    }
    let mut groups: Vec<(usize, usize)> = Vec::new();
    for (start, _) in text.match_indices('\t') {
        if groups.last().is_some_and(|g| start < g.1) {
            continue;
        }
        let mut end = start + text[start..].len() - text[start..].trim_start_matches('\t').len();
        if let Some(next) = text[end..].chars().next().filter(|&c| c != '\n') {
            end += next.len_utf8();
        }
        groups.push((start, end));
    }
    let mut out = Vec::with_capacity(sections.len() + groups.len() * 2);
    let mut groups = groups.into_iter().peekable();
    let piece = |range: std::ops::Range<usize>, format: &TextFormat| {
        LayoutSection::new(ByteIndex(range.start)..ByteIndex(range.end), format.clone())
    };
    for section in sections {
        let (mut at, end) = (section.byte_range.start.0, section.byte_range.end.0);
        while at < end {
            match groups.peek() {
                Some(&(start, stop)) if start <= at => {
                    // まとまりが次の区間まで続くなら、終わる区間の色で出す。
                    if stop <= end {
                        let mut format = section.format.clone();
                        format.extra_letter_spacing = spacing;
                        out.push(piece(start..stop, &format));
                        groups.next();
                    }
                    at = stop.min(end);
                }
                Some(&(start, _)) if start < end => {
                    out.push(piece(at..start, &section.format));
                    at = start;
                }
                _ => {
                    out.push(piece(at..end, &section.format));
                    at = end;
                }
            }
        }
    }
    out
}

fn build_job(
    text: &str,
    highlight: Option<&HighlightCache>,
    style: &Style,
    window: std::ops::Range<usize>,
) -> LayoutJob {
    let mut sections: Vec<LayoutSection> = Vec::new();
    let mut at = 0;
    let mut push = |len: usize, color: Color32| {
        let end = (at + len).min(text.len());
        match sections.last_mut() {
            Some(last) if last.format.color == color => last.byte_range.end = ByteIndex(end),
            _ => sections.push(LayoutSection::new(ByteIndex(at)..ByteIndex(end), style.format(color))),
        }
        at = end;
    };
    if let Some(highlight) = highlight {
        for (line, (len, spans)) in highlight.lines().enumerate() {
            if spans.is_empty() || !window.contains(&line) {
                push(len, style.color);
            } else {
                for &(len, color) in spans {
                    push(len as usize, color);
                }
            }
        }
    }
    // ハイライトがない場合の本文全体(空でも 1 区間は必要)。
    if highlight.is_none() || text.is_empty() {
        push(text.len(), style.color);
    }
    LayoutJob {
        text: text.to_owned(),
        sections: expand_tabs(text, sections, style.tab_spacing),
        keep_trailing_whitespace: true,
        ..Default::default()
    }
}

fn editor_id(salt: u64, doc_id: u64) -> Id {
    Id::unique(("rustcode-editor", salt, doc_id))
}

fn cursor_range(sel: Sel) -> CCursorRange {
    CCursorRange::two(CCursor::new(sel.anchor), CCursor::new(sel.head))
}

fn load_state(ctx: &egui::Context, id: Id) -> TextEditState {
    TextEdit::load_state(ctx, id).unwrap_or_default()
}

impl DocView {
    /// 検索の初期値は選択中の文字列か、カーソルに接する単語。
    fn search_seed<'a>(&self, text: &'a str) -> &'a str {
        let (from, to) = if self.sel.is_empty() {
            line_ops::word_around(text, self.sel.head)
        } else {
            (self.sel.min(), self.sel.max())
        };
        ops::slice(text, from, to)
    }

    /// TextEdit の状態に選択範囲を書き込む。
    fn store_sel(&self, ctx: &egui::Context, id: Id) {
        let mut state = load_state(ctx, id);
        state.cursor.set_char_range(Some(cursor_range(self.sel)));
        state.store(ctx, id);
    }

    fn sync_folds(&mut self, doc: &Document) {
        if self.folds.is_current(doc.undo.version) { return; }
        let analysis = (!self.folds.is_empty()).then(|| self.analyze(doc));
        self.folds.sync(doc.undo.version, doc.undo.baseline.as_ref(), analysis.as_deref());
    }

    /// 本文を変えずに選択だけを移す。
    fn select(&mut self, ctx: &egui::Context, id: Id, sel: Sel) {
        self.sel = sel;
        self.committed_sel = sel;
        self.scroll_to_cursor = Some(None);
        self.store_sel(ctx, id);
    }

    fn layout_revision(&self, doc: &Document) -> Option<(u64, u64)> {
        // The undo version tracks every recorded textual change, including reload
        // and programmatic edits. Uncommitted IME text must never reuse that key.
        (!self.busy(&doc.undo) && doc.undo.composing.is_none())
            .then_some((doc.undo.version, doc.text.len() as u64))
    }

    fn layout_cursor(&self, doc: &Document, syntax: &SyntaxReference, indent: Indent) -> CursorInfo {
        let (line, col) = ops::line_col(&doc.text, self.sel.head);
        CursorInfo {
            line, col, selection: self.sel.min()..self.sel.max(),
            language: syntax.name.clone(), indent_size: indent.size, insert_spaces: indent.spaces, rename_anchor: None,
        }
    }

    /// この表示か、同じ本文を開いたもう一方の表示が IME の変換中。本文を書き換えてはいけない。
    fn busy(&self, undo: &UndoState) -> bool {
        self.composing || undo.composing.is_some_and(|salt| salt != self.salt)
    }

    /// 本文の変化を undo に記録する。
    fn record(&mut self, undo: &mut UndoState, text: &str, time: f64) {
        // 左右のどちらかが IME の変換中なら、確定前の文字は記録しない。
        if self.busy(undo) {
            return;
        }
        let baseline = undo.baseline.get_or_insert_with(|| text.to_owned().into());
        if baseline.as_str() != text {
            if undo.last_editor != self.salt {
                undo.last_editor = self.salt;
                undo.history.seal();
            }
            undo.history.record(baseline, text, self.committed_sel, self.sel, time);
            undo.replace_baseline(text);
            undo.version += 1;
        }
        self.committed_sel = self.sel;
    }

    /// プログラムからの編集(1 回で 1 つの undo 単位)。
    fn apply(&mut self, ctx: &egui::Context, id: Id, doc: &mut Document, edit: Edit) {
        let time = ctx.input(|i| i.time);
        // 直前までの入力と混ざらないように区切る。
        self.record(&mut doc.undo, &doc.text, time);
        if doc.text != edit.text {
            doc.text = edit.text;
            let undo = &mut doc.undo;
            undo.history.seal();
            let baseline = undo.baseline.get_or_insert_default();
            undo.history.record(baseline, &doc.text, self.sel, edit.sel, time);
            undo.history.seal();
            undo.replace_baseline(&doc.text);
            undo.version += 1;
        }
        self.sel = edit.sel;
        self.committed_sel = edit.sel;
        self.scroll_to_cursor = Some(None);
        self.store_sel(ctx, id);
    }

    fn undo_redo(&mut self, ctx: &egui::Context, id: Id, doc: &mut Document, redo: bool) {
        self.record(&mut doc.undo, &doc.text, ctx.input(|i| i.time));
        let undo = &mut doc.undo;
        let sel = if redo { undo.history.redo(&mut doc.text) } else { undo.history.undo(&mut doc.text) };
        if let Some(sel) = sel {
            self.sel = sel.clamp(doc.text.chars().count());
            self.committed_sel = self.sel;
            undo.replace_baseline(&doc.text);
            undo.version += 1;
            self.scroll_to_cursor = Some(None);
            self.store_sel(ctx, id);
        }
    }

    /// IME の変換中かどうかを更新し、このフレームに IME の入力があれば true。
    /// 他の入力欄のイベントやメニューのクリックだけでは未確定文字を確定扱いしない。
    fn track_ime(&mut self, ui: &egui::Ui, focused: bool) -> bool {
        if !focused { return false; }
        let mut any = false;
        ui.input(|i| {
            for event in &i.events {
                match event {
                    Event::Ime(ImeEvent::Preedit { text, .. }) if text != "\n" && text != "\r" => {
                        any = true;
                        self.composing = !text.is_empty();
                    }
                    Event::Ime(ImeEvent::Commit(text)) if text != "\n" && text != "\r" => {
                        any = true;
                        self.composing = false;
                    }
                    Event::Ime(_) => any = true,
                    Event::Text(text) if !text.is_empty() && text != "\n" && text != "\r" => self.composing = false,
                    Event::Paste(text) if !text.is_empty() => self.composing = false,
                    Event::Cut => self.composing = false,
                    _ => {}
                }
            }
        });
        any
    }

    /// X11 XIM can return Escape as an IME commit rather than a key event.
    /// egui-winit forwards IME commits verbatim (ordinary keyboard Text filters
    /// control characters), so this is a cancellation, not literal user text.
    /// Only the focused document editor does this: clipboard Paste, other
    /// control characters, terminal input and ordinary Escape remain untouched.
    fn normalize_ime_escape(ui: &egui::Ui, composing: bool) {
        ui.input_mut(|i| {
            let escape_text = |event: &Event| matches!(event,
                Event::Ime(ImeEvent::Commit(text)) | Event::Text(text) if text == "\u{1b}");
            let incoming_preedit = i.events.iter().any(|event| matches!(event,
                Event::Ime(ImeEvent::Preedit { text, .. }) if !text.is_empty() && text != "\n" && text != "\r"));
            let active = composing || incoming_preedit;
            let explicit_cancel = i.events.iter().any(|event| escape_text(event) || matches!(event,
                Event::Ime(ImeEvent::Preedit { text, .. } | ImeEvent::Commit(text)) if text.is_empty()));
            i.events.retain_mut(|event| {
                if escape_text(event) {
                    if !active { return false; }
                    // Winit may deliver Preedit("") then Commit("ESC") in one
                    // batch; treating the latter as text would replace the restored
                    // selection with an invisible byte. Preserve genuine commits.
                    *event = Event::Ime(ImeEvent::Preedit { text: String::new(), active_range_chars: None });
                    true
                } else {
                    // A paired physical Escape is already represented by the
                    // cancellation event. Don't let it block settlement of a
                    // batch that also includes committed text.
                    !(active && explicit_cancel && matches!(event,
                        Event::Key { key: Key::Escape, pressed: true, modifiers, .. } if modifiers.is_none()))
                }
            });
        });
    }

    /// TextEdit handles the visible IME range. Its empty Preedit/Commit, however,
    /// deletes that range rather than restoring the selection replaced by preedit.
    /// Also, it processes a whole batch before we can record a committed baseline.
    /// Normalize pure text/IME batches only when crossing these boundaries: keep
    /// real committed input, restore the original selection on cancellation, and
    /// hand the final provisional event back to TextEdit for native IME drawing.
    fn settle_ime_batch(&mut self, ui: &egui::Ui, id: Id, doc: &mut Document) -> bool {
        if !ui.memory(|m| m.owns_ime_events(id)) { return false; }
        let valid_ime_text = |s: &str| !s.is_empty() && s != "\n" && s != "\r";
        let plan = ui.input(|i| {
            // Most frames have no IME event, and ordinary single preedit/commit
            // events do not need an allocated copy of the buffer or event list.
            if !i.events.iter().any(|e| matches!(e, Event::Ime(ImeEvent::Preedit { .. } | ImeEvent::Commit(_)))) {
                return None;
            }
            let mut canceled = false;
            let mut composing = self.composing;
            let mut final_preedit = None;
            let mut committed = false;
            for (index, event) in i.events.iter().enumerate() {
                match event {
                    Event::Ime(ImeEvent::Preedit { text, .. }) if text != "\n" && text != "\r" => {
                        canceled |= composing && text.is_empty();
                        composing = !text.is_empty();
                        final_preedit = composing.then_some(index);
                    }
                    Event::Ime(ImeEvent::Commit(text)) if text != "\n" && text != "\r" => {
                        canceled |= composing && text.is_empty();
                        committed |= !text.is_empty();
                        composing = false;
                        final_preedit = None;
                    }
                    Event::Text(text) if valid_ime_text(text) => {
                        committed = true;
                        composing = false;
                        final_preedit = None;
                    }
                    Event::Paste(text) if !text.is_empty() => {
                        committed = true;
                        composing = false;
                        final_preedit = None;
                    }
                    #[allow(deprecated)]
                    Event::Ime(ImeEvent::Disabled) => {
                        canceled |= composing;
                        composing = false;
                        final_preedit = None;
                    }
                    // Do not reorder cursor commands, clipboard cuts, or surrounding
                    // deletion. The ordinary TextEdit path still handles them.
                    Event::Key { pressed: true, .. } | Event::PointerButton { pressed: true, .. }
                    | Event::Cut | Event::Copy | Event::Ime(ImeEvent::DeleteSurrounding { .. }) => return None,
                    _ => {}
                }
            }
            if !canceled && !(committed && final_preedit.is_some()) { return None; }
            let mut text = String::new();
            for event in &i.events {
                match event {
                    Event::Ime(ImeEvent::Commit(s)) | Event::Text(s) if valid_ime_text(s) => text.push_str(s),
                    Event::Paste(s) => text.push_str(s),
                    _ => {}
                }
            }
            Some((final_preedit, text))
        });
        let Some((final_preedit, committed)) = plan else { return false; };
        let ctx = ui.ctx();
        if doc.undo.composing == Some(self.salt) {
            if !doc.undo.cancel_preedit(&mut doc.text) { return false; }
            // The integration itself sent the cancellation/commit. Do not interrupt
            // a new native composition that is already arriving in the same batch.
            self.reset_preedit_view(ctx, id, doc);
        }
        if !committed.is_empty() {
            let edit = ops::replace_selection(&doc.text, self.sel.clamp_text(&doc.text), &committed);
            self.apply(ctx, id, doc, edit);
        }
        let mut index = 0;
        ui.input_mut(|i| i.events.retain(|event| {
            let keep = Some(index) == final_preedit || !matches!(event,
                Event::Ime(ImeEvent::Preedit { .. } | ImeEvent::Commit(_)) | Event::Text(_) | Event::Paste(_));
            index += 1;
            keep
        }));
        true
    }

    fn reset_preedit_view(&mut self, ctx: &egui::Context, id: Id, doc: &Document) {
        self.composing = false;
        self.sel = self.committed_sel.clamp_text(&doc.text);
        self.analysis = None;
        // cursor_purpose is private to egui. A new state removes a stale IME range,
        // so a later Commit cannot delete the old provisional selection.
        let mut state = egui::text_edit::TextEditState::default();
        state.cursor.set_char_range(Some(cursor_range(self.sel)));
        state.store(ctx, id);
        ctx.request_repaint();
    }

    fn cancel_preedit(&mut self, ctx: &egui::Context, id: Id, doc: &mut Document) {
        if doc.undo.composing == Some(self.salt) && !doc.undo.cancel_preedit(&mut doc.text) {
            return; // No known committed baseline: keep the save fence.
        }
        if ctx.memory(|m| m.owns_ime_events(id)) { ctx.memory_mut(|m| m.interrupt_ime()); }
        self.reset_preedit_view(ctx, id, doc);
    }

    fn file_key(&self) -> String {
        match (&self.language, self.syntax) {
            // 言語を選んでいれば、コメントや字下げの決まりもそれに合わせる。
            (Some(_), Some(syntax)) => {
                let extensions = &syntax.file_extensions;
                let known = extensions.iter().find(|e| !matches!(ops::comment_for(e), ops::Comment::None));
                known.or_else(|| extensions.first()).map(|e| e.to_lowercase()).unwrap_or_default()
            }
            _ => ops::file_key(self.path.as_deref()),
        }
    }

    /// このファイルで使う字下げ。利用者が選んでいればそれを、
    /// なければ内容から判定し、分からないところは設定に従う。
    fn indent(&self, chosen: Option<(bool, usize)>, tab_size: usize, insert_spaces: bool) -> Indent {
        if let Some((spaces, size)) = chosen {
            return Indent { size: size.clamp(1, 16), spaces };
        }
        let tab_size = tab_size.clamp(1, 16);
        match self.detected {
            Some((spaces, size)) => Indent { size: size.unwrap_or(tab_size), spaces },
            None => Indent { size: tab_size, spaces: insert_spaces },
        }
    }

    fn analyze(&mut self, doc: &Document) -> Rc<Analysis> {
        let key = (doc.undo.version, doc.text.len());
        // 変換中は版が進まないので、毎回作り直す。
        let stable = !self.composing && doc.undo.composing.is_none();
        match &self.analysis {
            Some((cached, analysis)) if stable && *cached == key => analysis.clone(),
            _ => {
                let analysis = Rc::new(Analysis::new(&doc.text, Lang::for_key(&self.file_key())));
                // A different pane may render the provisional IME text. It
                // can have the same byte length and undo version as the text
                // restored by cancellation. Never retain provisional analysis.
                self.analysis = stable.then(|| (key, analysis.clone()));
                analysis
            }
        }
    }

    /// コマンドによる編集と選択。
    fn run(
        &mut self,
        ctx: &egui::Context,
        id: Id,
        doc: &mut Document,
        command: EditCommand,
        indent: Indent,
    ) {
        use EditCommand as E;
        let sel = self.sel.clamp(doc.text.chars().count());
        self.sel = sel;
        let text = &doc.text;
        let edit = match command {
            E::MoveLinesUp => line_ops::move_lines(text, sel, true),
            E::MoveLinesDown => line_ops::move_lines(text, sel, false),
            E::CopyLinesUp => Some(line_ops::copy_lines(text, sel, true)),
            E::CopyLinesDown => Some(line_ops::copy_lines(text, sel, false)),
            E::DeleteLines => Some(line_ops::delete_lines(text, sel)),
            E::SelectLine => {
                let next = line_ops::select_line(text, sel);
                self.select(ctx, id, next);
                None
            }
            E::SelectNextOccurrence => {
                if let Some(next) = line_ops::select_next_occurrence(text, sel) {
                    self.select(ctx, id, next);
                }
                None
            }
            E::JumpToBracket => {
                let analysis = self.analyze(doc);
                let target = match analysis.bracket_at(sel.head) {
                    // 右側の括弧なら相手の手前、左側の括弧なら相手の後ろへ(往復できる)。
                    Some((at, other)) => Some(if at == sel.head { other } else { other + 1 }),
                    None => analysis.enclosing(sel.head).map(|pair| pair.1),
                };
                if let Some(target) = target {
                    self.select(ctx, id, Sel::caret(target));
                }
                None
            }
            E::IndentLines => line_ops::indent_lines(text, sel, indent),
            E::OutdentLines => ops::outdent(text, sel, indent),
            E::JoinLines => line_ops::join_lines(text, sel),
            E::SortLines => line_ops::sort_lines(text, sel),
            E::UpperCase => line_ops::transform_case(text, sel, true),
            E::LowerCase => line_ops::transform_case(text, sel, false),
            E::TrimTrailingWhitespace => line_ops::trim_trailing_whitespace(text, sel),
        };
        if let Some(edit) = edit {
            self.apply(ctx, id, doc, edit);
        }
    }
}

/// エディターが先に処理するキー入力。
enum Special {
    Tab { shift: bool, ctrl: bool },
    Enter { ctrl: bool, shift: bool },
    Backspace,
    Home { shift: bool },
    Page { down: bool, shift: bool },
    Text(String),
    Undo,
    Redo,
}

enum Input {
    Special(Special),
    /// カーソルや本文を動かすので、これ以降は TextEdit に任せる。
    Barrier,
    Ignore,
}

fn classify(event: &Event, wrap: bool) -> Input {
    match event {
        Event::Key { key, pressed: true, modifiers, .. } => classify_key(*key, *modifiers, wrap),
        Event::Text(text) if !text.is_empty() && text != "\n" && text != "\r" => {
            Input::Special(Special::Text(text.clone()))
        }
        Event::Paste(_) | Event::Cut | Event::Ime(_) => Input::Barrier,
        _ => Input::Ignore,
    }
}

fn classify_key(key: Key, m: Modifiers, wrap: bool) -> Input {
    let plain = !m.command && !m.alt;
    match key {
        Key::Tab if !m.alt => Input::Special(Special::Tab { shift: m.shift, ctrl: m.command }),
        Key::Enter if !m.alt => Input::Special(Special::Enter { ctrl: m.command, shift: m.shift }),
        Key::Backspace if plain && !m.shift => Input::Special(Special::Backspace),
        Key::Z if m.command && !m.alt => Input::Special(if m.shift { Special::Redo } else { Special::Undo }),
        Key::Y if m.command && !m.alt => Input::Special(Special::Redo),
        // 折り返し中の Home は、表示行の先頭へ(TextEdit に任せる)。
        Key::Home if plain && !wrap => Input::Special(Special::Home { shift: m.shift }),
        Key::PageUp | Key::PageDown if plain => {
            Input::Special(Special::Page { down: key == Key::PageDown, shift: m.shift })
        }
        Key::Backspace
        | Key::Delete
        | Key::ArrowLeft
        | Key::ArrowRight
        | Key::ArrowUp
        | Key::ArrowDown
        | Key::Home
        | Key::End => Input::Barrier,
        Key::A | Key::H | Key::K | Key::U | Key::W if m.command => Input::Barrier,
        _ => Input::Ignore,
    }
}

/// `handle_keys` が参照する、このファイルの書き方。
struct KeyContext<'a> {
    language: &'a str,
    indent: Indent,
    wrap: bool,
    full: Rect,
    minimap: bool,
    style: Style<'a>,
}

fn layout_editor_job(ui: &egui::Ui, job: LayoutJob) -> std::sync::Arc<egui::Galley> {
    if job.text.len() > highlight::MAX_HIGHLIGHT_BYTES {
        ui.fonts_mut(|f| f.layout_editor_metrics(job))
    } else if job.text.len() >= 8 * 1024 && job.sections.len() > 1 {
        ui.fonts_mut(|f| f.layout_rich_editor_metrics(job))
    } else {
        ui.fonts_mut(|f| f.layout_job(job))
    }
}

/// A fresh wrapped galley is needed if editing/Undo happened earlier in the
/// same frame. Egui caches the layout job; we only request this on a page key.
fn wrapped_page_target(ui: &mut egui::Ui, view: &mut DocView, doc: &Document, head: usize, down: bool, how: &KeyContext) -> usize {
    let key = view.layout_revision(doc);
    let rows = layout_guard::visible_rows(how.full.height(), how.style.line_height);
    if !view.layout_safety.check(&doc.text, rows, key) { return head; }
    let width = how.full.width();
    let char_width = ui.fonts_mut(|f| f.glyph_width(&how.style.font, '0'));
    let digits = view.layout.logical_lines(&doc.text).to_string().len().max(3);
    let fold_extra = if Lang::for_key(&view.file_key()).folding_supported() { folding::GUTTER_EXTRA } else { 0.0 };
    let overhead = |w: f32| {
        digits as f32 * char_width + 32.0 + fold_extra
            + if w > 320.0 { RULER_WIDTH } else { 0.0 }
            + if how.minimap && w > 420.0 { MINIMAP_WIDTH } else { 0.0 }
    };
    let wrap_width = view.page_wrap_width.map_or(
        width - overhead(width) - 36.0,
        |(old_width, old_wrap)| old_wrap + width - overhead(width) - old_width + overhead(old_width),
    ).max(1.0);
    let galley = view.layout.editor_galley(ui, &doc.text, &how.style, Instant::now() + TYPING_BUDGET, wrap_width);
    let rows = paint::Rows::new(&galley);
    let row = rows.row_of(head);
    // At a wrap boundary select the same visual row convention as Rows::row_of,
    // not a cursor rectangle that may prefer the end of the preceding row.
    let x = galley.rows.get(row).map_or(0.0, |r| {
        let col = head.saturating_sub(rows.start_of(row)).min(r.char_count_excluding_newline().0);
        r.pos.x + r.x_offset(egui::epaint::text::CharIndex(col))
    });
    let last = galley.rows.len().saturating_sub(1);
    let page = if view.page == 0 { ((how.full.height() / how.style.line_height) as usize).saturating_sub(2).max(1) } else { view.page };
    let destination = if down { row.saturating_add(page).min(last) } else { row.saturating_sub(page) };
    if destination == row {
        return if down { doc.text.chars().count() } else { 0 };
    }
    galley.rows.get(destination).map_or(head, |r| {
        galley.cursor_from_pos(vec2(x, r.rect().center().y)).index.0
    })
}

/// 字下げ・括弧の補完・undo などを TextEdit より先に処理し、そのイベントを取り除く。
fn handle_keys(ui: &mut egui::Ui, view: &mut DocView, id: Id, doc: &mut Document, how: &KeyContext) {
    let inputs: Vec<Input> = ui.input(|i| i.events.iter().map(|e| classify(e, how.wrap)).collect());
    // 通常の文字入力だけなら TextEdit に任せる。
    let needs_handling = |input: &Input| match input {
        Input::Special(Special::Text(t)) => t.chars().count() == 1 && "()[]{}\"'`".contains(t.as_str()),
        Input::Special(_) => true,
        _ => false,
    };
    let Some(last) = inputs.iter().rposition(needs_handling) else { return };

    let ctx = ui.ctx().clone();
    let key = view.file_key();
    let python = how.language == "Python" && matches!(key.as_str(), "py" | "pyw");
    let ind = how.indent;
    let mut consumed = vec![false; inputs.len()];
    for (index, input) in inputs.into_iter().enumerate().take(last + 1) {
        let special = match input {
            Input::Special(special) => special,
            Input::Barrier => break,
            Input::Ignore => continue,
        };
        let sel = view.sel.clamp(doc.text.chars().count());
        view.sel = sel;
        let moved = |target: usize, shift: bool| {
            if shift { Sel::new(sel.anchor, target) } else { Sel::caret(target) }
        };
        match special {
            Special::Undo => view.undo_redo(&ctx, id, doc, false),
            Special::Redo => view.undo_redo(&ctx, id, doc, true),
            Special::Tab { shift, ctrl } => {
                if ctrl {
                    // Ctrl+Tab でタブ文字が入らないようにする。
                } else if shift {
                    if let Some(edit) = ops::outdent(&doc.text, sel, ind) {
                        view.apply(&ctx, id, doc, edit);
                    }
                } else {
                    let edit = ops::indent(&doc.text, sel, ind);
                    view.apply(&ctx, id, doc, edit);
                }
            }
            Special::Enter { ctrl, shift } => {
                let sel = if ctrl {
                    // Ctrl+Enter は下に、Ctrl+Shift+Enter は上に行を追加する。
                    let (line, _) = ops::line_col(&doc.text, sel.head);
                    let end = if shift && line == 1 {
                        0
                    } else {
                        let target = if shift { line - 1 } else { line };
                        ops::index_of_line_col(&doc.text, target, usize::MAX)
                    };
                    Sel::caret(end)
                } else {
                    sel
                };
                let mut edit = ops::newline(&doc.text, sel, ind, python);
                if ctrl && shift && sel.head == 0 {
                    edit.sel = Sel::caret(0);
                }
                view.apply(&ctx, id, doc, edit);
            }
            Special::Backspace => match ops::backspace(&doc.text, sel, ind) {
                Some(edit) => view.apply(&ctx, id, doc, edit),
                // 通常の削除は TextEdit に任せる。
                None => break,
            },
            Special::Home { shift } => {
                let target = line_ops::smart_home(&doc.text, sel.head);
                view.select(&ctx, id, moved(target, shift));
            }
            Special::Page { down, shift } => {
                let target = if how.wrap {
                    wrapped_page_target(ui, view, doc, sel.head, down, how)
                } else {
                    let (line, col) = ops::line_col(&doc.text, sel.head);
                    let page = view.page.max(1);
                    let line = if down { line.saturating_add(page) } else { line.saturating_sub(page).max(1) };
                    ops::index_of_line_col(&doc.text, line, col)
                };
                view.select(&ctx, id, moved(target, shift));
            }
            Special::Text(typed) => {
                // 本文の改行は常に `\n`。
                let typed = typed.replace("\r\n", "\n").replace('\r', "\n");
                let single = typed.chars().next().filter(|_| typed.chars().count() == 1);
                match single.and_then(|c| ops::type_char(&doc.text, sel, c, &key)) {
                    Some(edit) => view.apply(&ctx, id, doc, edit),
                    None => {
                        // 同じフレームの後続キーと順序が入れ替わらないようにここで入力する。
                        let edit = ops::replace_selection(&doc.text, sel, &typed);
                        doc.text = edit.text;
                        view.sel = edit.sel;
                        view.record(&mut doc.undo, &doc.text, ctx.input(|i| i.time));
                        view.scroll_to_cursor = Some(None);
                        view.store_sel(&ctx, id);
                    }
                }
            }
        }
        consumed[index] = true;
    }
    ui.input_mut(|i| {
        let mut consumed = consumed.iter();
        i.events.retain(|_| !consumed.next().copied().unwrap_or(false));
    });
}

/// 本文を描いた結果。飾りはこの情報をもとに、あとから重ねる。
struct Painted {
    galley: std::sync::Arc<egui::Galley>,
    painted_selection: Option<paint::PaintedSelection>,
    origin: Pos2,
    painter: egui::Painter,
    /// 文字の下に描くために確保した場所。
    background: egui::layers::ShapeIdx,
    response: egui::Response,
}

/// カーソル位置の画面上の矩形。
// Signed scroll offset in points. Bound both the speed and a stalled frame,
// so a pointer far outside the editor cannot skip large parts of a document.
fn drag_scroll_step(position: f32, min: f32, max: f32, dt: f32) -> f32 {
    let outside = if position < min { position - min }
        else if position > max { position - max }
        else { return 0.0 };
    outside.signum() * (60.0 + outside.abs() * 8.0).min(1200.0) * dt.clamp(0.0, 0.05)
}

fn caret_rect(galley: &egui::Galley, origin: Pos2, index: usize) -> Rect {
    galley.pos_from_cursor(CCursor::new(index)).translate(origin.to_vec2())
}

/// 表示行の範囲を、同じものが重ならないように目印にする。
fn marks_for(
    rows: &paint::Rows,
    ranges: impl Iterator<Item = (usize, usize)>,
    lane: decor::Lane,
    color: Color32,
    out: &mut Vec<decor::Mark>,
) {
    let mut last = usize::MAX;
    for (from, to) in ranges {
        let (first, end) = (rows.row_of(from), rows.row_of(to) + 1);
        if first != last {
            out.push(decor::Mark { rows: first..end, lane, color });
            last = first;
        }
    }
}

impl EditorView {
    pub(crate) fn has_selection(&self, doc_id: u64) -> bool {
        self.docs.get(&doc_id).is_some_and(|view| !view.sel.is_empty())
    }

    /// `salt` は分割した表示ごとに違う値にする。
    pub fn new(salt: u64) -> Self {
        let find = FindState { salt, ..Default::default() };
        Self { salt, find, ..Default::default() }
    }

    /// ドキュメント `doc_id` を次に描くときに処理する操作を積む。
    pub fn request(&mut self, doc_id: u64, request: EditorRequest) {
        self.push_request(doc_id, request, true);
    }

    /// `request` と同じだが、入力中の別の欄からフォーカスを奪わない(自動で動くプラグイン用)。
    pub fn request_quietly(&mut self, doc_id: u64, request: EditorRequest) {
        self.push_request(doc_id, request, false);
    }

    fn push_request(&mut self, doc_id: u64, request: EditorRequest, take_focus: bool) {
        self.pending.push((doc_id, request, take_focus, Instant::now()));
        if let Some(ctx) = &self.ctx {
            ctx.request_repaint();
        }
    }

    /// まだ本文に反映していない、そのドキュメントへの置き換えがあるか。
    pub fn has_pending_edit(&self, doc_id: u64) -> bool {
        // 期限切れの依頼は適用されないので、数えない(閉じられなくなってしまう)。
        self.pending.iter().any(|p| {
            let edit = matches!(p.1, EditorRequest::ReplaceSelection(_) | EditorRequest::SetText(_));
            p.0 == doc_id && edit && p.3.elapsed() <= REQUEST_LIFETIME
        })
    }

    /// 入力候補で選んでいる項目の名前(テスト用)。
    #[cfg(test)]
    pub fn selected_completion(&self) -> Option<&str> {
        self.docs.get(&self.last_doc?)?.intel.selected_label()
    }

    /// This view owns the document-wide provisional IME buffer.
    pub(crate) fn owns_preedit(&self, doc: &Document) -> bool { doc.undo.composing == Some(self.salt) }

    pub(crate) fn cancel_hidden_preedit(&mut self, ctx: &egui::Context, doc: &mut Document) {
        if !self.owns_preedit(doc) { return; }
        let id = editor_id(self.salt, doc.id);
        if let Some(view) = self.docs.get_mut(&doc.id) {
            view.cancel_preedit(ctx, id, doc);
        } else {
            doc.undo.cancel_preedit(&mut doc.text);
        }
    }

    /// Reveal a caret without moving the user's selection.
    pub(crate) fn reveal_rename_caret(&mut self, doc_id: u64) {
        if let Some(view) = self.docs.get_mut(&doc_id) {
            view.scroll_to_cursor = Some(None);
        }
    }

    /// 他に入力先がなければ、本文へフォーカスを戻す。
    pub fn focus_if_free(&mut self) {
        self.want_focus = 3;
    }

    /// 次の描画で必ず本文へフォーカスを移す(操作するグループを切り替えたときなど)。
    pub fn grab_focus(&mut self) {
        self.force_focus = true;
        if let Some(ctx) = &self.ctx {
            ctx.request_repaint();
        }
    }

    /// 本文にキーボードフォーカスがある。
    pub fn has_focus(&self, ctx: &egui::Context) -> bool {
        self.last_doc.is_some_and(|id| ctx.memory(|m| m.has_focus(editor_id(self.salt, id))))
    }

    pub(crate) fn kotlin_insertion_ready(&self, ctx: &egui::Context, doc: &Document, at: crate::lsp::Pos, source: &str) -> bool {
        self.last_doc == Some(doc.id) && self.has_focus(ctx) && doc.text == source
            && self.docs.get(&doc.id).is_some_and(|view| {
                view.sel.is_empty() && !view.busy(&doc.undo)
                    && ops::line_col(&doc.text, view.sel.head) == (at.line, at.col)
            })
    }

    pub(crate) fn apply_kotlin_insertion(&mut self, ctx: &egui::Context, doc: &mut Document, at: crate::lsp::Pos,
        source: &str, insertion: &str) -> bool
    {
        if insertion.is_empty() || !self.kotlin_insertion_ready(ctx, doc, at, source) {
            return false;
        }
        let id = editor_id(self.salt, doc.id);
        let view = self.docs.get_mut(&doc.id).unwrap();
        let start = ops::byte_of(source, view.sel.head);
        let end = start + insertion.len();
        let version = doc.undo.version;
        let edit = ops::replace_selection(&doc.text, view.sel, insertion);
        if edit.text == doc.text { return false; }
        let caret = edit.sel;
        view.apply(ctx, id, doc, edit);
        // A render/size guard may refuse an edit. ACK only the exact committed
        // insertion, caret and new undo entry, without copying the full document again.
        let applied = doc.undo.version != version && view.sel == caret && view.committed_sel == caret
            && doc.text.len() == source.len() + insertion.len()
            && doc.text.get(..start) == Some(&source[..start])
            && doc.text.get(start..end) == Some(insertion)
            && doc.text.get(end..) == Some(&source[start..]);
        if applied {
            doc.sync_revision();
            ctx.request_repaint();
        }
        applied
    }

    pub(crate) fn focused_find_field(&self, ctx: &egui::Context, document: u64) -> Option<Id> {
        if self.last_doc != Some(document) || self.goto.is_some() { return None; }
        self.find.focused_field(ctx)
    }

    pub(crate) fn find_field_text(&self, document: u64, field: Id) -> Option<&str> {
        if self.last_doc != Some(document) || self.goto.is_some() { return None; }
        self.find.field_text(field)
    }

    /// ドキュメントの選択とスクロール位置。
    pub fn position_of(&self, doc_id: u64) -> Option<ViewPosition> {
        self.docs.get(&doc_id).map(|v| ViewPosition { sel: v.sel, offset: v.offset })
    }

    pub(crate) fn saved_cursor(&self, doc: &Document) -> (usize, usize, std::ops::Range<usize>) {
        let sel = self.docs.get(&doc.id).map(|view| view.committed_sel).unwrap_or_default().clamp(doc.text.chars().count());
        let (line, col) = ops::line_col(&doc.text, sel.head);
        (line, col, sel.min()..sel.max())
    }

    /// 別の表示で使っていた位置を引き継ぐ。
    pub fn set_position(&mut self, doc_id: u64, at: ViewPosition) {
        let salt = self.salt;
        let view = self.docs.entry(doc_id).or_insert_with(|| DocView { salt, ..Default::default() });
        (view.sel, view.committed_sel, view.pending_scroll, view.restore) = (at.sel, at.sel, Some(at.offset), true);
    }

    /// ドキュメントが閉じられたときにキャッシュを捨てる。
    pub fn forget(&mut self, doc_id: u64) {
        self.docs.remove(&doc_id);
        if self.find.key.as_ref().is_some_and(|key| key.0 == doc_id) {
            self.find.release_matches();
        }
        self.row_index = Default::default();
        if let Some(ctx) = &self.ctx {
            ctx.data_mut(|d| d.remove::<TextEditState>(editor_id(self.salt, doc_id)));
        }
        if self.last_doc == Some(doc_id) {
            self.last_doc = None;
            self.goto = None;
        }
    }

    /// Release only reconstructible layout data when a document is hidden in
    /// this pane. Keep focus history, popups, pending input, undo and scroll
    /// state intact; the document may still be visible in another pane.
    pub(crate) fn release_hidden_layout(&mut self) {
        if let Some(view) = self.last_doc.and_then(|id| self.docs.get_mut(&id)) {
            view.layout.job = None;
            view.layout.plain = None;
            view.analysis = None;
            view.folds.release_layout();
        }
        self.row_index = Default::default();
    }

    fn handle_requests(&mut self, ui: &egui::Ui, doc: &mut Document, id: Id, opts: &EditorOptions) {
        let ctx = ui.ctx().clone();
        let requests = std::mem::take(&mut self.pending);
        let Some(view) = self.docs.get_mut(&doc.id) else { return };
        for (target, request, take_focus, at) in requests {
            let replaces = matches!(request, EditorRequest::ReplaceSelection(_) | EditorRequest::SetText(_));
            // 変換中の本文は書き換えない。確定するまで待つ(待つ間は古くならない)。
            if replaces && target == doc.id && view.busy(&doc.undo) {
                self.pending.push((target, request, take_focus, Instant::now()));
                continue;
            }
            if at.elapsed() > REQUEST_LIFETIME {
                continue;
            }
            // 別のドキュメントへの操作は、そのドキュメントに戻るまで残す。
            if target != doc.id {
                self.pending.push((target, request, take_focus, at));
                continue;
            }
            match request {
                EditorRequest::Find | EditorRequest::Replace => {
                    self.find.open = true;
                    self.find.replace_visible = matches!(request, EditorRequest::Replace);
                    let seed = view.search_seed(&doc.text);
                    if !seed.is_empty() && !seed.contains('\n') {
                        self.find.set_literal_query(seed);
                    }
                    self.find.focus_query = true;
                    self.find.had_focus = true;
                    self.find.key = None;
                    self.goto = None;
                    self.want_focus = 0;
                }
                EditorRequest::GotoLineDialog => {
                    self.find.had_focus = false;
                    self.goto = Some(GotoState::new(self.salt));
                    self.want_focus = 0;
                }
                EditorRequest::FoldCode(collapse) => {
                    if !view.busy(&doc.undo) && Lang::for_key(&view.file_key()).folding_supported() {
                        view.sync_folds(doc);
                        let a = view.analyze(doc);
                        let line = a.line_of(view.sel.head);
                        if let Some(scope) = view.folds.set_at(line, &a.scopes, collapse)
                            && collapse && folding::Folds::hide_contains(scope, view.sel, &a)
                        {
                            view.select(&ctx,id,Sel::caret(a.line_start(scope.header)));
                        }
                        view.folds.remember_source(doc.undo.baseline.as_ref());
                        self.force_focus |= take_focus;
                        ctx.request_repaint();
                    }
                }
                EditorRequest::UnfoldAll => {
                    view.folds.reset();
                    view.scroll_to_cursor = Some(None);
                    self.force_focus |= take_focus;
                    ctx.request_repaint();
                }
                EditorRequest::ToggleComment => {
                    if view.busy(&doc.undo) {
                        continue;
                    }
                    let style = plugin_lang::comment_for(opts.contributions, &view.file_key());
                    if let Some(edit) = ops::toggle_comment(&doc.text, view.sel, style) {
                        view.apply(&ctx, id, doc, edit);
                    }
                    self.force_focus = true;
                }
                EditorRequest::Edit(command) => {
                    // 変換中の本文は組み替えない。
                    if !view.busy(&doc.undo) {
                        let indent = view.indent(doc.indent_override, opts.tab_size, opts.insert_spaces);
                        view.run(&ctx, id, doc, command, indent);
                        view.suggest.close();
                        self.force_focus |= take_focus;
                    }
                }
                EditorRequest::GotoPosition { line, col } => {
                    view.sel = Sel::caret(ops::index_of_line_col(&doc.text, line, col));
                    view.committed_sel = view.sel;
                    view.scroll_to_cursor = Some(Some(Align::Center));
                    view.store_sel(&ctx, id);
                    if take_focus {
                        self.goto = None;
                        self.force_focus = true;
                    }
                }
                EditorRequest::Intel(command) => {
                    self.force_focus |= take_focus;
                    if matches!(command, IntelCommand::TriggerSuggest) && !opts.lsp {
                        view.suggest.requested = true;
                    } else {
                        view.intel.command(command, &doc.text, view.sel);
                    }
                }
                EditorRequest::SetText(new) => {
                    let text = new.replace("\r\n", "\n");
                    let sel = view.sel.clamp(text.chars().count());
                    view.apply(&ctx, id, doc, Edit { text, sel });
                }
                EditorRequest::ReplaceSelection(insert) => {
                    let edit = ops::replace_selection(&doc.text, view.sel, &insert.replace("\r\n", "\n"));
                    view.apply(&ctx, id, doc, edit);
                    self.force_focus |= take_focus;
                }
            }
        }
    }

    fn update_matches(&mut self, doc: &Document) {
        let find = &mut self.find;
        let fresh = find.key.as_ref().is_some_and(|k| {
            k.0 == doc.id && k.1 == doc.undo.version && k.2 == find.query && k.3 == find.options
        });
        if fresh {
            return;
        }
        // The old range list is no longer valid. Drop it before allocating
        // another potentially very large one.
        find.release_matches();
        match Matcher::new(&find.query, &find.options) {
            Ok(matcher) => {
                find.matches = matcher.as_ref().map(|m| m.find_all(&doc.text)).unwrap_or_default();
                find.matcher = matcher;
                find.error = None;
            }
            Err(error) => {
                find.matcher = None;
                find.error = Some(error);
            }
        }
        find.key = Some((doc.id, doc.undo.version, find.query.clone(), find.options.clone()));
    }

    fn handle_find(&mut self, ctx: &egui::Context, doc: &mut Document, id: Id, action: FindAction) {
        if action == FindAction::Close {
            self.find.open = false;
            self.find.release_matches();
            self.find.had_focus = false;
            self.force_focus = true;
            return;
        }
        self.update_matches(doc);
        let Some(view) = self.docs.get_mut(&doc.id) else { return };
        let select = |view: &mut DocView, matches: &[(usize, usize)], index: Option<usize>| {
            if let Some(&(a, b)) = index.and_then(|i| matches.get(i)) {
                view.select(ctx, id, Sel::new(a, b));
            }
        };
        match action {
            FindAction::Changed => {
                let next = find::next_match(&self.find.matches, view.sel.min());
                select(view, &self.find.matches, next);
            }
            FindAction::Next => {
                let next = find::next_match(&self.find.matches, view.sel.max());
                select(view, &self.find.matches, next);
            }
            FindAction::Previous => {
                let previous = find::previous_match(&self.find.matches, view.sel.min());
                select(view, &self.find.matches, previous);
            }
            FindAction::Replace | FindAction::ReplaceAll if view.busy(&doc.undo) => {}
            FindAction::Replace => {
                if self.find.matches.contains(&(view.sel.min(), view.sel.max()))
                    && let Some(matcher) = &self.find.matcher
                    && let Some(with) = matcher.replacement_at(
                        &doc.text,
                        ops::byte_of(&doc.text, view.sel.min()),
                        &self.find.replacement,
                    )
                {
                    let edit = ops::replace_selection(&doc.text, view.sel, &with);
                    view.apply(ctx, id, doc, edit);
                    self.update_matches(doc);
                }
                let Some(view) = self.docs.get_mut(&doc.id) else { return };
                let next = find::next_match(&self.find.matches, view.sel.max());
                select(view, &self.find.matches, next);
            }
            FindAction::ReplaceAll => {
                let replaced =
                    self.find.matcher.as_ref().and_then(|m| m.replace_all(&doc.text, &self.find.replacement));
                if let Some(text) = replaced {
                    let sel = Sel::caret(view.sel.min().min(text.chars().count()));
                    view.apply(ctx, id, doc, Edit { text, sel });
                }
            }
            FindAction::Close => {}
        }
    }

    fn close_find_on_escape(&mut self, ui: &mut egui::Ui) {
        if self.find.open && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.find.open = false;
            self.find.release_matches();
            self.find.had_focus = false;
            self.force_focus = true;
        }
    }

    /// F3 / Shift+F3。検索欄を開いていなくても、選択中の語を次々に探せる。
    fn find_key(&mut self, ui: &mut egui::Ui, doc: &mut Document, id: Id) {
        let action = ui.input_mut(|i| {
            #[cfg(target_os = "macos")]
            if let Some(at) = i.events.iter().position(|e| matches!(e,
                egui::Event::Key { key: Key::G, pressed: true, modifiers: m, .. }
                    if m.command && !m.ctrl && !m.alt && !m.shift
            )) {
                i.events.remove(at);
                return Some(FindAction::Next);
            }
            if i.consume_key(Modifiers::SHIFT, Key::F3) {
                Some(FindAction::Previous)
            } else {
                i.consume_key(Modifiers::NONE, Key::F3).then_some(FindAction::Next)
            }
        });
        let Some(action) = action else { return };
        if self.find.query.is_empty()
            && let Some(view) = self.docs.get(&doc.id)
        {
            self.find.set_literal_query(view.search_seed(&doc.text));
        }
        if !self.find.query.is_empty() {
            self.find.open = true;
            let ctx = ui.ctx().clone();
            self.handle_find(&ctx, doc, id, action);
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, doc: &mut Document, opts: &EditorOptions) -> EditorResponse {
        let ctx = ui.ctx().clone();
        self.ctx = Some(ctx.clone());
        let salt = self.salt;
        let id = editor_id(salt, doc.id);
        let time = ctx.input(|i| i.time);
        // ダイアログ(モーダル)の下ではキーもフォーカスも扱わない。
        let modal_free = ui.memory(|m| m.allows_interaction(ui.layer_id()));

        let mut previous_editor = None;
        if self.last_doc != Some(doc.id) {
            previous_editor = self.last_doc.map(|last| editor_id(salt, last));
            self.release_hidden_layout();
            self.last_doc = Some(doc.id);
            self.want_focus = 3;
            self.goto = None;
        }
        if !opts.focus_allowed {
            self.want_focus = 0;
            self.force_focus = false;
        }
        doc.begin_undo();
        let view = self.docs.entry(doc.id).or_insert_with(|| DocView { salt, ..Default::default() });
        if previous_editor.is_some() { view.drag_select = false; }
        if view.syntax.is_none()
            || view.path != doc.path
            || view.language != doc.language
            || view.contrib_rev != opts.contributions.revision
        {
            view.contrib_rev = opts.contributions.revision;
            view.language.clone_from(&doc.language);
            view.path = doc.path.clone();
            view.intel.set_completion_path(doc.path.as_deref());
            let first_line = doc.text.lines().next().unwrap_or("");
            let chosen = doc.language.as_deref().and_then(highlight::syntax_named);
            view.syntax = Some(chosen.unwrap_or_else(|| {
                plugin_lang::syntax_for(opts.contributions, doc.path.as_deref(), first_line)
            }));
            view.detected = analysis::detect_indent(&doc.text);
            view.analysis = None;
            view.folds.reset();
        }
        if std::mem::take(&mut view.restore) {
            view.store_sel(&ctx, id);
        }
        let syntax = view.syntax.unwrap_or_else(|| highlight::syntax_for(None, ""));
        // A split/tab may be drawn after its previous IME owner loses focus. Restore
        // the committed buffer before releasing ownership; merely clearing the flag
        // would allow an unconfirmed string left by TextEdit to reach disk.
        let owns_input = modal_free && ui.memory(|m| m.owns_ime_events(id));
        if owns_input && doc.undo.composing.is_some_and(|owner| owner != salt) {
            doc.undo.cancel_preedit(&mut doc.text);
        }
        if view.composing && doc.undo.composing != Some(salt) {
            view.reset_preedit_view(&ctx, id, doc);
        }
        if owns_input {
            DocView::normalize_ime_escape(ui, doc.undo.composing == Some(salt));
        }
        if doc.undo.composing == Some(salt) {
            let (resolved, interrupted, escape) = ui.input(|i| {
                let resolved = i.events.iter().any(|event| match event {
                    Event::Ime(ImeEvent::Commit(text)) => text != "\n" && text != "\r",
                    Event::Ime(ImeEvent::Preedit { text, .. }) => text.is_empty(),
                    Event::Text(text) => !text.is_empty() && text != "\n" && text != "\r",
                    Event::Paste(text) => !text.is_empty(),
                    Event::Cut => true,
                    _ => false,
                });
                #[allow(deprecated)]
                let disabled = i.events.iter().any(|event| matches!(event, Event::Ime(ImeEvent::Disabled)));
                let escape = i.key_pressed(Key::Escape);
                // Only a press in this editor can reposition its IME cursor. A click
                // in the File menu must not make an unresolved composition saveable.
                let cursor_press = i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|pos| ui.max_rect().contains(pos));
                (resolved, disabled || escape || cursor_press, escape)
            });
            if !owns_input || !view.composing || (interrupted && !resolved) {
                view.cancel_preedit(&ctx, id, doc);
                if owns_input && escape { ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)); }
            }
        }
        // プラグインや再読み込みなど、外からの変更も undo できるようにする。
        view.sel = view.sel.clamp_text(&doc.text);
        view.record(&mut doc.undo, &doc.text, time);
        let version_before = doc.undo.version;

        // 検索欄で押した Esc。本文で押した場合は、候補などを閉じたあとに調べる。
        if self.find.had_focus && !ui.memory(|m| m.has_focus(id)) && modal_free {
            self.close_find_on_escape(ui);
        }
        self.handle_requests(ui, doc, id, opts);
        if modal_free && (self.find.had_focus || ui.memory(|m| m.has_focus(id))) {
            self.find_key(ui, doc, id);
        }
        let Some(view) = self.docs.get_mut(&doc.id) else { return EditorResponse::default() };
        let indent = view.indent(doc.indent_override, opts.tab_size, opts.insert_spaces);
        if opts.lsp {
            view.suggest.close();
        }

        let focused = modal_free && ui.memory(|m| m.has_focus(id));
        // App shortcuts are handled before drawing. A leftover modified Tab must not
        // reach TextEdit's unconditional multiline Tab handler, even during IME or
        // after a Paste/cursor event that stops our usual key processing.
        if cfg!(target_os = "macos") && modal_free {
            ui.input_mut(|i| i.events.retain(|event| !matches!(event,
                Event::Key { key: Key::Tab, pressed: true, modifiers, .. } if modifiers.ctrl || modifiers.command
            )));
        }
        let full = ui.available_rect_before_wrap();
        let line_height = (opts.font_size * 1.4).round();
        let render_rows = layout_guard::visible_rows(full.height(), line_height);
        let key = view.layout_revision(doc);
        let mut safe_before = view.layout_safety.check(&doc.text, render_rows, key);
        if !safe_before && doc.undo.composing == Some(salt) {
            // A resize can invalidate a previously safe preedit. Keep the committed
            // text rather than letting the provisional buffer become saveable.
            view.cancel_preedit(&ctx, id, doc);
            let key = view.layout_revision(doc);
            safe_before = view.layout_safety.check(&doc.text, render_rows, key);
        }
        if !safe_before && focused && !view.busy(&doc.undo) {
            // The safe placeholder still accepts Undo/Redo to recover an oversized
            // edit but does not type into a document the user cannot see.
            let commands = ui.input_mut(|i| {
                let mut redo = Vec::new();
                i.events.retain(|event| {
                    let Event::Key { key, pressed: true, modifiers, .. } = event else { return true };
                    match classify_key(*key, *modifiers, opts.word_wrap) {
                        Input::Special(Special::Undo) => { redo.push(false); false }
                        Input::Special(Special::Redo) => { redo.push(true); false }
                        _ => true,
                    }
                });
                redo
            });
            for redo in commands { view.undo_redo(&ctx, id, doc, redo); }
            let key = view.layout_revision(doc);
            safe_before = view.layout_safety.check(&doc.text, render_rows, key);
        }
        let was_composing = view.composing;
        let settled = safe_before && focused && view.settle_ime_batch(ui, id, doc);
        let ime_event = (safe_before && view.track_ime(ui, focused)) || settled;
        // 確定を待っていた書き換えを、次の描画で反映する。
        if was_composing && !view.composing && self.pending.iter().any(|p| p.0 == doc.id) {
            ctx.request_repaint();
        }
        if view.composing {
            doc.undo.composing = Some(salt);
        } else if doc.undo.composing == Some(salt) {
            doc.undo.composing = None;
        }
        if safe_before && focused && !ime_event && !view.composing {
            if !opts.lsp
                && let Some(edit) = view.suggest.before_keys(ui, &doc.text, view.sel, indent)
            {
                view.apply(&ctx, id, doc, edit);
            }
            if let Some(edit) = view.intel.before_keys(ui, &doc.text, view.sel) {
                view.apply(&ctx, id, doc, edit);
            }
            if self.find.open && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                self.find.open = false;
                self.find.release_matches();
                self.force_focus = true;
            }
            let font = FontId::monospace(opts.font_size);
            let space_width = ui.fonts_mut(|f| f.glyph_width(&font, ' '));
            let how = KeyContext { language: &syntax.name, indent, wrap: opts.word_wrap,
                full, minimap: opts.minimap, style: Style {
                    syntax, theme_name: opts.theme.syntax_key(), color: opts.theme.text,
                    font, line_height, tab_spacing: (indent.size as f32 - 4.0) * space_width,
                },
            };
            handle_keys(ui, view, id, doc, &how);
        }

        // Fold ranges belong to the exact committed revision. Plain text
        // insertion can keep unrelated unchanged scopes; more complex key
        // batches, deletion, paste, Undo, and IME conservatively reveal first.
        view.sync_folds(doc);
        if !view.folds.is_empty() {
            let input = focused && ui.input(|i| {
                let typing = i.events.iter().any(|e| matches!(e, Event::Text(s) if !s.is_empty() && !s.contains(['\n','\r'])));
                let pure_typing = typing && i.events.iter().all(|event| match event {
                    Event::Text(s) => !s.contains(['\n','\r']),
                    Event::Key { pressed: true, key, modifiers, .. } => !(modifiers.command || modifiers.ctrl || modifiers.alt)
                        && !matches!(key, Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight |
                            Key::Home | Key::End | Key::PageUp | Key::PageDown | Key::Escape | Key::Backspace |
                            Key::Delete | Key::Tab | Key::Enter),
                    Event::Paste(_) | Event::Cut | Event::Ime(_) | Event::MiddleClickPaste { .. } => false,
                    _ => true,
                });
                !pure_typing && i.events.iter().any(|event| match event {
                    Event::Key { pressed: true, key, .. } => !matches!(key,
                        Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight |
                        Key::Home | Key::End | Key::PageUp | Key::PageDown | Key::Escape),
                    Event::Text(_) | Event::Paste(_) | Event::Cut | Event::Ime(_) => true,
                    _ => false,
                })
            });
            if input || view.busy(&doc.undo) {
                view.folds.reset();
                view.scroll_to_cursor = Some(None);
            } else {
                let a = view.analyze(doc);
                if view.folds.reveal(view.sel, &a) { view.scroll_to_cursor = Some(None); }
            }
        }

        // ---- 配置 -------------------------------------------------------
        // Check again after requests, Undo and specialized key handling. The
        // TextEdit guard handles the remaining primitive edits inside relayout.
        let key = if was_composing || ime_event { None } else { view.layout_revision(doc) };
        if !view.layout_safety.check(&doc.text, render_rows, key) {
            if doc.undo.composing == Some(salt) {
                view.cancel_preedit(&ctx, id, doc);
            }
            view.layout = LayoutCache::default();
            view.analysis = None;
            view.suggest.close();
            let _ = view.intel.take_requests();
            view.drag_select = false;
            let response = ui.interact(full, id, Sense::click());
            if modal_free && opts.focus_allowed && (response.clicked() || self.force_focus
                || (self.want_focus > 0 && ui.memory(|m| m.focused().is_none() || m.focused() == previous_editor)))
            {
                response.request_focus();
                self.want_focus = 0;
                self.force_focus = false;
            }
            let mut message = ui.new_child(UiBuilder::new().max_rect(full.shrink2(vec2(
                full.width().clamp(0.0, 24.0) / 2.0,
                full.height().clamp(0.0, 24.0) / 2.0,
            ))));
            message.add(egui::Label::new(t("This document is too large to display safely. Its text is preserved.")).wrap());
            ui.advance_cursor_after_rect(full);
            return EditorResponse { cursor: view.layout_cursor(doc, syntax, indent), ..Default::default() };
        }

        let theme = opts.theme;
        let font = FontId::monospace(opts.font_size);
        let (char_width, space_width) = ui.fonts_mut(|f| (f.glyph_width(&font, '0'), f.glyph_width(&font, ' ')));
        let line_count = view.layout.logical_lines(&doc.text);
        let digits = line_count.to_string().len().max(3);
        let can_fold = Lang::for_key(&view.file_key()).folding_supported();
        let fold_extra = if can_fold { folding::GUTTER_EXTRA } else { 0.0 };
        let gutter_width = digits as f32 * char_width + 32.0 + fold_extra;
        let ruler_width = if full.width() > 320.0 { RULER_WIDTH } else { 0.0 };
        let minimap_width = if opts.minimap && full.width() > 420.0 { MINIMAP_WIDTH } else { 0.0 };
        let gutter_rect = Rect::from_min_max(full.min, pos2((full.left() + gutter_width).min(full.right()), full.bottom()));
        let text_rect = Rect::from_min_max(
            pos2(gutter_rect.right(), full.top()),
            pos2((full.right() - minimap_width - ruler_width).max(gutter_rect.right()), full.bottom()),
        );
        let overlay = if text_rect.width() < 376.0 { text_rect.with_min_x(full.left()) } else { text_rect };
        let finding = self.find.open && self.goto.is_none();
        if !finding { self.reserve_find_space = false; }
        // Keep wide editors unchanged unless a match would actually be obscured.
        let dock = if finding && (text_rect.width() <= 476.0 || self.reserve_find_space) {
            find::docked_text_top(overlay, self.find.replace_visible, line_height)
        } else { full.top() };
        let text_rect = text_rect.with_min_y(dock);
        let gutter_rect = gutter_rect.with_min_y(dock);
        let minimap_rect = Rect::from_min_max(
            pos2(text_rect.right(), dock),
            pos2(full.right() - ruler_width, full.bottom()),
        );
        let ruler_rect = Rect::from_min_max(pos2(full.right() - ruler_width, dock), full.max);

        // ---- 本文 -------------------------------------------------------
        let style = Style {
            syntax,
            theme_name: theme.syntax_key(),
            color: theme.text,
            font: font.clone(),
            line_height,
            tab_spacing: (indent.size as f32 - 4.0) * space_width,
        };
        let typing = ui.input(|i| i.events.iter().any(|e| matches!(e, Event::Key { .. } | Event::Text(_) | Event::Ime(_))));
        let deadline = Instant::now() + if typing { TYPING_BUDGET } else { HIGHLIGHT_BUDGET };
        let wrap = opts.word_wrap;
        let cache = &mut view.layout;
        let folded_source = (!view.folds.is_empty()).then(|| doc.undo.baseline.clone()).flatten();
        let folds = &mut view.folds;
        let mut last_wrap_width = None;
        let mut layouter = |ui: &egui::Ui, buffer: &dyn TextBuffer, wrap_width: f32| {
            if wrap && wrap_width.is_finite() { last_wrap_width = Some((full.width(), wrap_width)); }
            let full = cache.editor_galley(ui, buffer.as_str(), &style, deadline, if wrap { wrap_width } else { f32::INFINITY });
            // A pointer-originated PRIMARY paste or accessibility edit may
            // re-layout inside TextEdit. Retain the correct initial hit-test
            // coordinates, then immediately discard stale ranges on mutation.
            if !folds.is_empty() && folded_source.as_ref().is_none_or(|s| s.as_str() != buffer.as_str()) {
                // Do not use old line coordinates on a relayout inside an
                // edit event. Revalidate the exact unchanged spans at the
                // committed revision below, then draw them on the next frame.
                return full;
            }
            folds.layout(full)
        };

        let mut area = egui::ScrollArea::new([!wrap, true])
            .id_salt(("rustcode-editor-scroll", salt, doc.id))
            .auto_shrink(false);
        if let Some(offset) = view.pending_scroll.take() {
            area = area.vertical_scroll_offset(offset);
        }
        let mut child = ui.new_child(UiBuilder::new().max_rect(text_rect).id_salt(("rustcode-editor-area", salt)));
        child.set_clip_rect(text_rect.intersect(ui.clip_rect()));
        child.spacing_mut().item_spacing = vec2(0.0, 0.0);
        child.style_mut().scroll_animation = egui::style::ScrollAnimation::none();

        let mut sel = view.sel;
        let mut scroll_request = view.scroll_to_cursor.take();
        let above = (view.sticky + 2) as f32 * line_height;
        let mut text = layout_guard::GuardedBuffer::new(&mut doc.text, render_rows);
        let mut clicked_below = false;
        let scrolled = area.show_viewport(&mut child, |ui, viewport| {
            // 背景の強調は文字の下に描くので、先に場所を確保する。
            let background = ui.painter().add(Shape::Noop);
            let margin = Margin { left: 4, right: 16, top: 2, bottom: 2 };
            // Our ordered key handler may leave Undo/Redo after a barrier (e.g. Paste).
            // Retain the original widget transaction for that entire input batch.
            let keep_widget_undo = ui.input(|i| i.events.iter().any(|e|
                matches!(e, egui::Event::Key { key: egui::Key::Y | egui::Key::Z,
                    pressed: true, modifiers, .. } if modifiers.command || modifiers.ctrl || modifiers.mac_cmd)));
            let output = TextEdit::multiline(&mut text)
                .clip_selection_to_viewport(true)
                .keep_ime_when_clipped(cfg!(target_os = "windows"))
                .widget_undo(keep_widget_undo)
                .id(id)
                .font(font.clone())
                .frame(Frame::NONE.inner_margin(margin))
                .desired_width(f32::INFINITY)
                .desired_rows(1)
                .min_size(vec2(0.0, text_rect.height()))
                .cursor_at_end(false)
                .event_filter(EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                })
                .layouter(&mut layouter)
                .show(ui);
            // 最後の行を画面の上の方まで送れるようにする。
            // A short document already has empty space inside TextEdit's minimum height.
            // Count that space towards the scroll tail instead of adding a second viewport.
            let text_bottom = output.galley_pos.y + output.galley.size().y + f32::from(margin.bottom);
            let unused = (output.response.response.rect.bottom() - text_bottom).max(0.0);
            let extra = (text_rect.height() - line_height * 2.0 - unused).max(0.0);
            let below_clicked = extra > 0.0
                && ui.allocate_response(vec2((text_rect.width() - 20.0).max(0.0), extra), Sense::click()).clicked();

            let has_focus = ui.memory(|m| m.has_focus(id));
            let mut state = output.state.clone();
            if text.rejected() {
                // A failed selection replacement must not move either endpoint.
                state.cursor.set_char_range(Some(cursor_range(sel)));
            } else if below_clicked {
                sel = Sel::caret(text.as_str().chars().count());
                state.cursor.set_char_range(Some(cursor_range(sel)));
                state.clone().store(ui.ctx(), id);
                clicked_below = true;
            } else if has_focus {
                if let Some(range) = state.cursor.char_range() {
                    let now = Sel::new(range.secondary.index.0, range.primary.index.0);
                    // 選択の中の右クリックでは選択を保つ(メニューの「切り取り」「コピー」が効くように)。
                    let secondary = ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Secondary));
                    if secondary && !sel.is_empty() && now.is_empty() && (sel.min()..=sel.max()).contains(&now.head) {
                        state.cursor.set_char_range(Some(cursor_range(sel)));
                        state.clone().store(ui.ctx(), id);
                    } else {
                        sel = now;
                    }
                }
            } else {
                // TextEdit はフォーカスがないと選択を捨てるので、戻しておく。
                state.cursor.set_char_range(Some(cursor_range(sel)));
                state.clone().store(ui.ctx(), id);
            }
            // undo は history が担当する。TextEdit 側に本文の複製を溜めない。
            state.clear_undoer();
            state.clone().store(ui.ctx(), id);

            // egui continues extending its own char/word/line selection on each
            // drag frame, but does not scroll for pointer-driven caret changes.
            // Ask this ScrollArea (not the other split pane) to move by a small
            // step; its repaint gives TextEdit a fresh galley origin even when
            // the held pointer is stationary outside the viewport.
            let response = &output.response.response;
            let (pressed, down, pointer, dt, window_focused) = ui.input(|i| (
                i.pointer.button_pressed(egui::PointerButton::Primary),
                i.pointer.primary_down(),
                i.pointer.interact_pos(),
                i.stable_dt,
                i.focused,
            ));
            let visible = Rect::from_min_size(text_rect.min, viewport.size()).intersect(ui.clip_rect());
            if pressed {
                view.drag_select = response.hovered() && response.is_pointer_button_down_on()
                    && pointer.is_some_and(|p| visible.contains(p));
            }
            if !down || !window_focused || !modal_free || !opts.focus_allowed || !has_focus
                || view.composing || text.rejected() || pointer.is_none()
            {
                view.drag_select = false;
            }
            if view.drag_select && response.dragged_by(egui::PointerButton::Primary)
                && visible.is_positive() && let Some(pointer) = pointer
            {
                let top = visible.top() + (view.sticky as f32 * line_height).min(visible.height() * 0.5);
                let y = drag_scroll_step(pointer.y, top, visible.bottom(), dt)
                    .clamp(-viewport.min.y.max(0.0), (text_bottom - visible.bottom()).max(0.0));
                let x = if wrap { 0.0 } else {
                    let text_right = output.galley_pos.x + output.galley.size().x + f32::from(margin.right);
                    drag_scroll_step(pointer.x, visible.left(), visible.right(), dt)
                        .clamp(-viewport.min.x.max(0.0), (text_right - visible.right()).max(0.0))
                };
                let delta = vec2(x, y);
                if delta != egui::Vec2::ZERO {
                    // Positive offsets mean the displayed content moves up/left.
                    scroll_request = None;
                    ui.scroll_with_delta(-delta);
                    ui.ctx().request_repaint();
                }
            }
            let origin = output.galley_pos;
            if let Some(align) = scroll_request.take() {
                // 折り返し位置でどちらの行にいるかは state にしかない。
                let head = state
                    .cursor
                    .char_range()
                    .map(|r| r.primary)
                    .filter(|c| c.index.0 == sel.head)
                    .unwrap_or_else(|| CCursor::new(sel.head));
                let cursor = output.galley.pos_from_cursor(head).translate(origin.to_vec2());
                let target = match align {
                    Some(_) => cursor,
                    // 端に張り付かないよう少し余裕を持たせる。上は固定表示の分も空ける。
                    None => Rect::from_min_max(
                        cursor.min - vec2(40.0, above),
                        cursor.max + vec2(40.0, line_height * 2.0),
                    ),
                };
                ui.scroll_to_rect(target, align);
                ui.ctx().request_repaint();
            }
            Painted {
                galley: output.galley.clone(),
                painted_selection: output.painted_selection.map(paint::PaintedSelection::new),
                origin,
                painter: ui.painter().clone(),
                background,
                response: output.response.response.clone(),
            }
        });
        let rejected = text.rejected();
        drop(text);
        view.page_wrap_width = last_wrap_width;
        let notice = rejected.then(|| t("This edit was not applied because it would make the document too large to display safely.").into_owned());
        if rejected {
            if was_composing || ime_event || view.composing {
                // A rejected IME commit may already have dropped the composing flag.
                // Restore only the committed baseline (including any separately
                // settled input), not an unconfirmed string from the previous frame.
                if doc.undo.composing.is_none() { doc.undo.composing = Some(salt); }
                view.cancel_preedit(&ctx, id, doc);
            } else {
                let mut state = TextEditState::default();
                state.cursor.set_char_range(Some(cursor_range(view.sel)));
                state.store(&ctx,id);
            }
            view.layout = LayoutCache::default();
            view.analysis = None;
            view.layout_safety = layout_guard::Cache::default();
            ctx.request_repaint();
            ui.advance_cursor_after_rect(full);
            return EditorResponse { cursor: view.layout_cursor(doc, syntax, indent), notice, ..Default::default() };
        }
        let Painted { galley, painted_selection, origin, painter, background, response } = scrolled.inner;
        let clip = scrolled.inner_rect;
        let offset = scrolled.state.clamped_offset().y;
        view.offset = offset;
        if clicked_below {
            self.force_focus = true;
        }

        view.sel = sel;
        view.record(&mut doc.undo, &doc.text, time);
        if let Some(key) = view.layout_revision(doc) {
            view.layout_safety.verified(render_rows, key);
        }
        let analysis = view.analyze(doc);
        let had_folds = !view.folds.is_empty();
        let was_folded = had_folds && galley.rows.iter().any(|r| r.folded);
        view.sync_folds(doc);
        let redrawn_after_edit = had_folds && !was_folded && !view.folds.is_empty();
        if view.folds.reveal(sel, &analysis) || (had_folds && view.folds.is_empty()) || redrawn_after_edit {
            view.scroll_to_cursor = Some(None);
            ctx.request_repaint();
        }
        let rows = self.row_index.get(&galley);
        let visible = paint::Rows::visible(&galley, origin, clip);
        let page = decor::Page { galley: &galley, rows: &rows, origin, clip, visible: visible.clone() };
        view.page = ((clip.height() / line_height) as usize).saturating_sub(2);
        let (current_line, _) = analysis.line_col(sel.head);
        let lang = Lang::for_key(&view.file_key());

        // ---- 文字の下の飾り ---------------------------------------------
        let has_focus = ui.memory(|m| m.has_focus(id));
        let caret = caret_rect(&galley, origin, sel.head);
        let mut shapes = Vec::new();
        if sel.is_empty() {
            let line = Rect::from_x_y_ranges(clip.x_range(), caret.y_range());
            shapes.push(Shape::rect_filled(line, 0.0, theme.line_highlight));
        }
        if opts.indent_guides {
            decor::indent_guides(
                &mut shapes,
                &page,
                &analysis,
                &doc.text,
                indent.size,
                lang.offside,
                current_line - 1,
                space_width,
                theme,
            );
        }
        let placed = plugin_decor::visible(&page, &analysis, &doc.text, opts.decorations);
        plugin_decor::background(&mut shapes, &page, theme, &placed);
        let mut rects = Vec::new();
        let finding = self.find.open && !self.find.matches.is_empty();
        if !finding && !view.composing && !was_folded {
            for range in decor::occurrences(&page, &analysis, &doc.text, sel, has_focus) {
                page.rects(range, &mut rects);
                let fill = theme.selection.gamma_multiply(0.45);
                shapes.extend(rects.iter().map(|&r| Shape::rect_filled(r, 2.0, fill)));
            }
        }
        if finding {
            let start = rows.start_of(visible.start);
            let from = self.find.matches.partition_point(|m| m.1 <= start);
            let last = rows.right_edge_at_y(&galley, clip.bottom() - origin.y);
            for &(a, b) in self.find.matches[from..].iter().take_while(|m| m.0 <= last) {
                page.rects(a..b, &mut rects);
                let current = (a, b) == (sel.min(), sel.max());
                let color = if current { theme.find_match_current } else { theme.find_match };
                shapes.extend(rects.iter().map(|&r| Shape::rect_filled(r, 2.0, color)));
            }
        }
        if has_focus && sel.is_empty() && let Some((a, b)) = analysis.bracket_at(sel.head) {
            for at in [a, b] {
                page.rects(at..at + 1, &mut rects);
                shapes.extend(rects.iter().map(|&r| {
                    let fill = theme.bracket_match.gamma_multiply(0.2);
                    Shape::Rect(egui::epaint::RectShape::new(
                        r,
                        2.0,
                        fill,
                        Stroke::new(1.0, theme.bracket_match),
                        StrokeKind::Inside,
                    ))
                }));
            }
        }
        if !has_focus && !sel.is_empty() {
            page.rects(sel.min()..sel.max(), &mut rects);
            let color = theme.selection.gamma_multiply(0.6);
            shapes.extend(rects.iter().map(|&r| Shape::rect_filled(r, 0.0, color)));
        }
        painter.set(background, Shape::Vec(shapes));
        if was_folded { folding::markers(&painter, &page, &view.folds, theme); }

        // 全角空白は、文章以外では常に見えるようにする。
        let key = view.file_key();
        let wide = !matches!(key.as_str(), "" | "md" | "markdown" | "txt" | "log" | "csv");
        if opts.render_whitespace || !sel.is_empty() || wide {
            let selection = sel.min()..sel.max();
            decor::whitespace(&painter, &page, theme, selection, opts.render_whitespace, wide);
        }

        // ---- 固定表示の見出し ---------------------------------------------
        let top_row = (visible.start..visible.end)
            .find(|&r| !galley.rows[r].folded && origin.y + galley.rows[r].max_y() > clip.top() + 1.0)
            .unwrap_or(visible.start);
        let top_line = rows.lines.get(top_row).copied().unwrap_or(0);
        let max = ((clip.height() / line_height) as usize / 3).min(MAX_STICKY);
        let mut headers = analysis::sticky_lines(&analysis.scopes, top_line, max);
        headers.retain(|&line| !view.folds.is_collapsed(line));
        // Sticky headers are arbitrary off-screen lines, not covered by the
        // consecutive visible-row budget. Omit abnormally large header copies.
        headers.retain(|line| analysis.line(&doc.text, *line).len() <= 4096);
        view.sticky = headers.len();
        let sticky_height = headers.len() as f32 * line_height;

        // 固定表示の下にカーソルが隠れたら、見える位置まで戻す。
        if view.last_head != sel.head {
            view.last_head = sel.head;
            view.reveal = 2;
        }
        if view.reveal > 0 {
            view.reveal -= 1;
            let content = caret.top() - origin.y;
            let hidden = sticky_height > 0.0 && content - offset < sticky_height;
            if hidden && !ui.input(|i| i.pointer.any_down()) {
                view.pending_scroll = Some((content - sticky_height).max(0.0));
                ctx.request_repaint();
            }
        }

        // ---- 行番号 -------------------------------------------------------
        let gutter_clip = Rect::from_x_y_ranges(gutter_rect.x_range(), clip.y_range());
        let number_gutter = gutter_clip.with_max_x((gutter_clip.right()-fold_extra).max(gutter_clip.left()));
        paint::gutter(ui.painter(), number_gutter, theme, &font, &galley, &rows, origin, current_line - 1);
        paint::line_markers(ui.painter(), gutter_clip, theme, &galley, &rows, origin, opts.line_markers);
        // プラグインの行番号の印・行末の文字。吹き出しは、ポインターが他の部品の上にあるときは出さない。
        let (hovers, after) = plugin_decor::overlay(ui.painter(), gutter_clip, &page, theme, opts.font_size, &placed);
        if !hovers.is_empty() {
            let pointer = ui.input(|i| i.pointer.hover_pos());
            let on_top = pointer.is_some_and(|p| ctx.layer_id_at(p).is_none_or(|l| l == ui.layer_id()));
            // 切り取られて見えない部分や、固定表示の裏の飾りには出さない。
            let shown = |p: Pos2| {
                on_top && clip.y_range().contains(p.y) && p.y >= clip.top() + sticky_height
                    && p.x >= gutter_clip.left() && p.x <= text_rect.right()
            };
            plugin_decor::tooltip(ui, id.with("plugin-hover"), pointer.filter(|&p| shown(p)), &hovers);
        }
        // 行番号を押すと行を選ぶ。ドラッグで複数行。
        let gutter_select = if can_fold {
            gutter_clip.with_max_x((gutter_clip.right()-folding::CONTROL_LANE).max(gutter_clip.left()))
        } else { gutter_clip };
        let gutter = ui.interact(gutter_select, id.with("gutter"), Sense::click_and_drag());
        let pressed = gutter.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_down());
        match gutter.interact_pointer_pos().filter(|_| pressed) {
            Some(pointer) => {
                let y = pointer.y - origin.y;
                let row = galley.rows.partition_point(|r| r.max_y() <= y).min(galley.rows.len() - 1);
                let row = (row..galley.rows.len()).find(|i| !galley.rows[*i].folded).unwrap_or_else(|| {
                    (0..row).rfind(|i| !galley.rows[*i].folded).unwrap_or(row)
                });
                let line = rows.lines[row];
                let shift = ui.input(|i| i.modifiers.shift);
                let anchor = *view
                    .gutter_anchor
                    .get_or_insert_with(|| if shift { analysis.line_of(view.sel.anchor) } else { line });
                let start = analysis.line_start(line.min(anchor));
                let end = analysis.line_start(line.max(anchor) + 1);
                view.sel = if line >= anchor { Sel::new(start, end) } else { Sel::new(end, start) };
                view.committed_sel = view.sel;
                view.store_sel(&ctx, id);
                self.force_focus = true;
            }
            None => view.gutter_anchor = None,
        }

        if can_fold {
            let control_clip = gutter_clip.with_min_y((gutter_clip.top()+sticky_height).min(gutter_clip.bottom()));
            if let Some(scope) = folding::gutter(ui,id,gutter_clip,control_clip,&galley,&rows,origin,&analysis.scopes,
                &view.folds,theme,modal_free && !view.busy(&doc.undo))
            {
                let collapsing = !view.folds.is_collapsed(scope.header);
                view.folds.toggle(scope);
                view.folds.remember_source(doc.undo.baseline.as_ref());
                if collapsing && folding::Folds::hide_contains(scope, view.sel, &analysis) {
                    view.select(&ctx,id,Sel::caret(analysis.line_start(scope.header)));
                }
                ctx.request_repaint();
            }
        }

        let sticky = decor::Sticky {
            theme,
            font: &font,
            line_height,
            gutter: number_gutter,
            text: Rect::from_x_y_ranges(text_rect.x_range(), clip.y_range()),
            text_x: origin.x,
            salt,
        };
        let layout = &view.layout;
        let jump = sticky.show(ui, &headers, |line| layout.line_job(line, analysis.line(&doc.text, line), &style));
        if let Some(line) = jump {
            let content = analysis.line(&doc.text, line);
            let indent_chars = content.chars().take_while(|c| c.is_whitespace()).count();
            view.sel = Sel::caret(analysis.line_start(line) + indent_chars);
            view.committed_sel = view.sel;
            view.scroll_to_cursor = Some(Some(Align::Center));
            view.store_sel(&ctx, id);
            self.force_focus = true;
            ctx.request_repaint();
        }

        // ---- 言語機能(波線・ホバー・候補) -------------------------------
        let mut inner_clip = clip;
        inner_clip.min.y += sticky_height;
        let intel_frame = IntelFrame {
            galley: &galley,
            origin,
            rows: &rows,
            after: &after,
            clip: inner_clip,
            response: &response,
            text: &doc.text,
            sel,
            theme,
            diagnostics: opts.diagnostics,
            // The palette/menu command already asked the host to restore
            // editor focus, which happens after this frame's keyboard handling.
            focused: focused || (modal_free && opts.focus_allowed && self.force_focus),
            changed: doc.undo.version != version_before,
            enabled: opts.lsp,
            hover_generation: opts.hover_generation,
            composing: view.busy(&doc.undo),
        };
        let changed = intel_frame.changed;
        let mut edit = view.intel.after_layout(ui, &intel_frame);
        if !opts.lsp {
            let at = |index: usize| caret_rect(&galley, origin, index);
            let frame = suggest::Frame {
                text: &doc.text,
                sel,
                key: &key,
                theme,
                changed,
                composing: view.composing,
                focused: focused || self.force_focus,
                editor_id: id,
                caret: &at,
                clip: inner_clip,
                font_size: opts.font_size,
                indent,
                contributions: opts.contributions,
            };
            edit = view.suggest.after_layout(ui, &frame).or(edit);
        }
        if let Some(edit) = edit {
            view.apply(&ctx, id, doc, edit);
            sel = view.sel;
            ctx.request_repaint();
        }
        let intel = view.intel.take_requests();
        let mut menu = None;
        let mut command = None;
        let has_selection = !sel.is_empty();
        response.context_menu(|ui| {
            for (id, label, needs_selection) in [
                ("edit.cut", t("Cut"), true),
                ("edit.copy", t("Copy"), true),
                ("edit.paste", t("Paste"), false),
            ] {
                if ui.add_enabled(has_selection || !needs_selection, egui::Button::new(label)).clicked() {
                    command = Some(id);
                    ui.close();
                }
            }
            if ui.button(t("Select All")).clicked() {
                command = Some("edit.selectAll");
                ui.close();
            }
            // 閉じているメニューの文字列や引数は作らない。
            let items = opts.menus.items(
                MenuLocation::EditorContext,
                &MenuContext { path: doc.path.as_deref(), is_dir: false, has_selection },
            );
            if !items.is_empty() {
                ui.separator();
            }
            for item in items {
                if ui.button(&item.title).clicked() {
                    menu = Some(item);
                    ui.close();
                }
            }
        });
        if view.layout.highlight.as_ref().is_some_and(|h| !h.is_complete()) {
            ctx.request_repaint();
        }
        // 画面が移動したら、色を付ける範囲も追従させる(次のフレームで反映)。
        let window_start = top_line.saturating_sub(WINDOW_MARGIN) / 100 * 100;
        if view.layout.window_start != window_start {
            view.layout.window_start = window_start;
            ctx.request_repaint();
        }

        // ---- ミニマップと右端の目印 ---------------------------------------
        let analysis = view.analyze(doc);
        let git_color = |kind| match kind {
            MarkerKind::Added => theme.git_added,
            MarkerKind::Modified => theme.git_modified,
            MarkerKind::Deleted => theme.git_deleted,
        };
        let severity_color = |severity| match severity {
            Severity::Error => theme.error,
            Severity::Warning => theme.warning,
            Severity::Info | Severity::Hint => theme.info,
        };
        let matches: &[(usize, usize)] = if self.find.open { &self.find.matches } else { &[] };
        if minimap_width > 0.0 {
            let mut bands = Vec::new();
            let band = |from: usize, to: usize| rows.row_of(from)..rows.row_of(to) + 1;
            for diagnostic in opts.diagnostics {
                let line = analysis.line_start(diagnostic.span.start.line.saturating_sub(1));
                bands.push((band(line, line), severity_color(diagnostic.severity).gamma_multiply(0.25)));
            }
            if !view.sel.is_empty() {
                bands.push((band(view.sel.min(), view.sel.max()), theme.selection.gamma_multiply(0.7)));
            }
            bands.extend(matches.iter().take(3000).map(|&(a, b)| (band(a, b), theme.find_match)));
            let scroll = paint::Scroll {
                offset: scrolled.state.clamped_offset().y,
                view: clip.height(),
                content: scrolled.content_size.y,
                folded: was_folded,
            };
            if let Some(offset) = paint::minimap(
                ui,
                minimap_rect,
                theme,
                &galley,
                scroll,
                line_height,
                char_width,
                &mut view.minimap_grab,
                &bands,
                painted_selection,
            ) {
                view.pending_scroll = Some(offset);
                ctx.request_repaint();
            }
        }
        if ruler_width > 0.0 {
            let mut marks = Vec::new();
            let line_range = |marker: &LineMarker| {
                (analysis.line_start(marker.start.saturating_sub(1)), analysis.line_start(marker.end.saturating_sub(1)))
            };
            for marker in opts.line_markers {
                let color = git_color(marker.kind);
                marks_for(&rows, std::iter::once(line_range(marker)), decor::Lane::Left, color, &mut marks);
            }
            plugin_decor::ruler_marks(&analysis, &doc.text, theme, opts.decorations, |i| rows.row_of(i), &mut marks);
            let found = theme.find_match_current.to_opaque();
            marks_for(&rows, matches.iter().copied().take(20_000), decor::Lane::Center, found, &mut marks);
            for diagnostic in opts.diagnostics {
                let at = analysis.line_start(diagnostic.span.start.line.saturating_sub(1));
                let color = severity_color(diagnostic.severity);
                marks_for(&rows, std::iter::once((at, at)), decor::Lane::Right, color, &mut marks);
            }
            let cursor = std::iter::once((view.sel.head, view.sel.head));
            marks_for(&rows, cursor, decor::Lane::Full, theme.text_dim, &mut marks);
            let area = Rect::from_x_y_ranges(ruler_rect.x_range(), clip.y_range());
            let visible_rows = was_folded.then(|| galley.rows.iter().enumerate()
                .filter_map(|(i,r)| (!r.folded).then_some(i)).collect::<Vec<_>>());
            let total = visible_rows.as_ref().map_or(galley.rows.len(), Vec::len);
            if let Some(rows) = &visible_rows {
                for mark in &mut marks {
                    let start = rows.partition_point(|r| *r <= mark.rows.start).saturating_sub(1);
                    let end = rows.partition_point(|r| *r < mark.rows.end).max(start+1);
                    mark.rows = start..end;
                }
            }
            if let Some(row) = decor::overview_ruler(ui, area, theme, total, &marks, salt) {
                let source = visible_rows.as_ref().map_or(row, |rows| rows[row]);
                let y = galley.rows.get(source).map_or(0.0, |r| r.min_y());
                view.pending_scroll = Some((y - clip.height() / 2.0).max(0.0));
                ctx.request_repaint();
            }
        }

        // ---- 浮いているウィジェット ---------------------------------------
        // 狭いときは行番号の上も使う。隣のグループや右のミニマップにはかぶせない。
        if self.find.open && self.goto.is_none() {
            self.update_matches(doc);
            let current = self
                .docs
                .get(&doc.id)
                .and_then(|v| self.find.matches.binary_search(&(v.sel.min(), v.sel.max())).ok());
            if current.is_some() && dock == full.top() && !self.reserve_find_space {
                let matched = caret_rect(&galley, origin, sel.min()).union(caret_rect(&galley, origin, sel.max()));
                if find::obscures_match(overlay, self.find.replace_visible, matched) {
                    self.reserve_find_space = true;
                    ctx.request_repaint();
                }
            }
            let actions = find::find_widget(ui, overlay, theme, &mut self.find, current);
            for action in actions {
                self.handle_find(&ctx, doc, id, action);
                ctx.request_repaint();
            }
        }
        if let Some(goto) = &mut self.goto {
            let last_column = |line: usize| {
                let line = line - 1;
                let len = analysis.line_start(line + 1) - analysis.line_start(line);
                if line + 1 == analysis.line_count() { len + 1 } else { len }
            };
            match find::goto_widget(ui, overlay, theme, goto, current_line, analysis.line_count(), last_column) {
                GotoResult::Open => {}
                GotoResult::Cancel => {
                    self.goto = None;
                    self.want_focus = 2;
                    ctx.request_repaint();
                }
                GotoResult::Jump { line, col } => {
                    self.goto = None;
                    self.request(doc.id, EditorRequest::GotoPosition { line, col });
                }
            }
        }

        // ---- フォーカス ---------------------------------------------------
        // このフレームのキー入力を本文が拾わないよう、描画の最後に移す。
        if modal_free {
            let focus = ui.memory(|m| m.focused());
            if self.force_focus {
                ui.memory_mut(|m| m.request_focus(id));
                self.force_focus = false;
                self.want_focus = 0;
                ctx.request_repaint();
            } else if self.want_focus > 0 {
                if focus.is_none() || focus == Some(id) || (focus.is_some() && focus == previous_editor) {
                    ui.memory_mut(|m| m.request_focus(id));
                    self.want_focus = 0;
                } else {
                    self.want_focus -= 1;
                }
                ctx.request_repaint();
            }
        }
        ui.advance_cursor_after_rect(full);

        // 置換などで変わっていることがあるので、最後の状態を返す。
        let painted_sel=sel;
        let sel = self.docs.get(&doc.id).map_or(sel, |v| v.sel);
        let (line, col) = ops::line_col(&doc.text, sel.head);
        let cursor = CursorInfo {
            line,
            col,
            selection: sel.min()..sel.max(),
            language: syntax.name.clone(),
            indent_size: indent.size,
            insert_spaces: indent.spaces,
            rename_anchor: (painted_sel.head==sel.head && caret.is_finite() && clip.is_positive()).then_some((caret,clip)),
        };
        EditorResponse { cursor, intel, menu, command, notice }
    }
}

#[cfg(test)]
mod tests;
