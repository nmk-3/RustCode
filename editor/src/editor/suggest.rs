//! 言語サーバーがないファイルの入力候補: 本文の単語、キーワード、スニペット。
//!
//! 言語サーバーが使えるファイルでは `intel` が候補を出すので、こちらは何もしない。
//! IME の変換中は出さず、キーも横取りしない。
use std::collections::HashSet;

use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{
    self, Align2, Area, Event, FontId, Id, Key, Order, Pos2, Rect, Sense, Stroke, StrokeKind, pos2,
    vec2,
};

use super::line_ops::is_word;
use super::ops::{self, Edit, Indent, Sel};
use super::plugin_lang;
use crate::plugin::contrib::EditorContributions;
use crate::i18n::t;
use crate::search::fold;
use crate::theme::Theme;

const VISIBLE_ROWS: usize = 10;
const ROW: f32 = 22.0;
const WIDTH: f32 = 340.0;
/// これより大きい本文からは単語を集めない。
const MAX_SCAN_BYTES: usize = 1024 * 1024;
const MAX_WORDS: usize = 5000;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Kind {
    Snippet,
    Keyword,
    Word,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Item {
    pub label: String,
    /// 入れる文字列。`$0` はキャレット、`${名前}` は選択する場所。
    pub insert: String,
    pub kind: Kind,
    /// 右端に出す短い説明(プラグインの候補)。空なら種類の名前。
    pub detail: String,
}

struct List {
    /// 置き換える単語の先頭(文字位置)。
    anchor: usize,
    items: Vec<Item>,
    /// 絞り込んで並べた (items の番号, 一致した文字の位置)。
    filtered: Vec<(usize, Vec<usize>)>,
    selected: usize,
    scroll: usize,
    /// 画面に収まる行数(描くまでは未定)。
    fit: Option<usize>,
    wheel: f32,
    /// Ctrl+Space で出した(単語が空でも閉じない)。
    explicit: bool,
    /// 直近に描いた範囲。
    rect: Option<Rect>,
}

#[derive(Default)]
pub struct Suggest {
    list: Option<List>,
    /// このフレームで打たれた文字。
    typed: Option<char>,
    last_sel: Sel,
    /// Ctrl+Space が押された。
    pub requested: bool,
}

/// `after_layout` に渡す情報。
pub struct Frame<'a> {
    pub text: &'a str,
    pub sel: Sel,
    /// 拡張子(なければファイル名)の小文字。
    pub key: &'a str,
    pub theme: &'a Theme,
    pub changed: bool,
    pub composing: bool,
    pub focused: bool,
    pub editor_id: Id,
    /// 文字位置の画面上の矩形。
    pub caret: &'a dyn Fn(usize) -> Rect,
    pub clip: Rect,
    pub font_size: f32,
    pub indent: Indent,
    /// プラグインのスニペット・キーワード・候補・コメントの記号。
    pub contributions: &'a EditorContributions,
}

/// 文章のファイルでは、打つだけでは候補を出さない。
fn prose(key: &str) -> bool {
    matches!(key, "" | "md" | "markdown" | "txt" | "log" | "csv" | "tsv")
}

/// カーソルまでの行がコメントか文字列の中らしい。
fn in_comment_or_string(before: &str, key: &str, style: ops::Comment) -> bool {
    let line = before.rsplit('\n').next().unwrap_or("");
    let comment = match style {
        ops::Comment::Line(token) => Some(token),
        ops::Comment::Block(open, _) => Some(open),
        ops::Comment::None => None,
    };
    let mut quote = None;
    let mut chars = line.char_indices();
    while let Some((i, c)) = chars.next() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) if c == '\\' => {
                chars.next();
            }
            Some(_) => {}
            None if comment.is_some_and(|t| line[i..].starts_with(t)) => return true,
            // Rust の ' はライフタイムにも使う。
            None if c == '"' || c == '`' || (c == '\'' && key != "rs") => quote = Some(c),
            None => {}
        }
    }
    quote.is_some()
}

fn keywords(key: &str) -> &'static str {
    match key {
        "rs" => {
            "as async await break const continue crate dyn else enum extern false fn for if impl in let loop \
             match mod move mut pub ref return self Self static struct super trait true type unsafe use where \
             while String Vec Option Some None Result Ok Err Box usize u8 u32 u64 i32 i64 f32 f64 bool str \
             println format vec"
        }
        "py" | "pyw" => {
            "and as assert async await break class continue def del elif else except False finally for from \
             global if import in is lambda None nonlocal not or pass raise return True try while with yield \
             self print len range str int float list dict set tuple enumerate isinstance"
        }
        "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts" => {
            "abstract any as async await boolean break case catch class const continue debugger default delete \
             do else enum export extends false finally for from function if implements import in instanceof \
             interface let new null number of private protected public readonly return static string super \
             switch this throw true try type typeof undefined var void while yield console document window"
        }
        "c" | "h" | "cpp" | "cc" | "cxx" | "hpp" => {
            "auto bool break case catch char class const constexpr continue default delete do double else enum \
             explicit extern false float for friend if inline int long namespace new nullptr operator private \
             protected public return short signed sizeof static struct switch template this throw true try \
             typedef typename union unsigned using virtual void volatile while"
        }
        "cs" | "java" | "kt" => {
            "abstract boolean break byte case catch char class const continue default do double else enum \
             extends final finally float for if implements import instanceof int interface long namespace new \
             null package private protected public return short static string super switch this throw throws \
             true try using var void volatile while"
        }
        "go" => {
            "break case chan const continue default defer else fallthrough for func go goto if import interface \
             map nil package range return select struct switch true false type var string int error"
        }
        "rhai" => "break const continue do else false fn for if import in let loop return switch throw true try catch while",
        "sh" | "bash" | "zsh" => "case do done elif else esac exit export fi for function if in local read return then while echo",
        "ps1" | "psm1" => "begin break catch class continue do else elseif end exit filter finally for foreach function if in param process return switch throw trap try until while",
        "sql" => "SELECT FROM WHERE INSERT INTO VALUES UPDATE SET DELETE CREATE TABLE DROP ALTER JOIN LEFT RIGHT INNER OUTER ON GROUP BY ORDER HAVING LIMIT AND OR NOT NULL AS DISTINCT",
        "html" | "htm" | "vue" | "svelte" => "div span class style script link meta head body title section header footer nav button input form label table",
        "css" | "scss" | "less" => "color background margin padding border display flex grid position absolute relative width height font-size font-weight align-items justify-content transform transition overflow",
        _ => "",
    }
}

/// (呼び出し名, 本体)。本体の `\t` は 1 段の字下げになる。
fn snippets(key: &str) -> &'static [(&'static str, &'static str)] {
    match key {
        "rs" => &[
            ("fn", "fn ${name}() {\n\t\n}"),
            ("main", "fn main() {\n\t$0\n}"),
            ("test", "#[test]\nfn ${name}() {\n\t\n}"),
            ("struct", "struct ${Name} {\n\t\n}"),
            ("impl", "impl ${Name} {\n\t\n}"),
            ("match", "match ${value} {\n\t\n}"),
            ("for", "for item in ${items} {\n\t\n}"),
            ("println", "println!(\"{$0}\");"),
        ],
        "py" | "pyw" => &[
            ("def", "def ${name}():\n\t"),
            ("class", "class ${Name}:\n\tdef __init__(self):\n\t\tpass"),
            ("for", "for item in ${items}:\n\t"),
            ("ifmain", "if __name__ == \"__main__\":\n\t$0"),
            ("with", "with open(${path}, encoding=\"utf-8\") as f:\n\t"),
            ("try", "try:\n\t$0\nexcept Exception as e:\n\tprint(e)"),
        ],
        "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts" => &[
            ("function", "function ${name}() {\n\t\n}"),
            ("for", "for (const item of ${items}) {\n\t\n}"),
            ("if", "if (${condition}) {\n\t\n}"),
            ("log", "console.log($0);"),
            ("arrow", "const ${name} = () => {\n\t\n};"),
            ("trycatch", "try {\n\t$0\n} catch (error) {\n\tconsole.error(error);\n}"),
        ],
        "c" | "h" | "cpp" | "cc" | "cxx" | "hpp" => &[
            ("main", "int main(int argc, char *argv[]) {\n\t$0\n\treturn 0;\n}"),
            ("for", "for (int i = 0; i < ${count}; i++) {\n\t\n}"),
            ("inc", "#include <${stdio.h}>"),
        ],
        "go" => &[
            ("func", "func ${name}() {\n\t\n}"),
            ("iferr", "if err != nil {\n\t$0\n}"),
        ],
        "html" | "htm" => &[(
            "html5",
            "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n\t<meta charset=\"utf-8\">\n\t<title>${title}</title>\n</head>\n<body>\n\t\n</body>\n</html>",
        )],
        _ => &[],
    }
}

/// 本文の識別子。`skip` は入力中の単語の先頭(バイト位置)。
fn words(text: &str, skip: usize) -> Vec<&str> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    if text.len() > MAX_SCAN_BYTES {
        return out;
    }
    let mut start = None;
    for (i, c) in text.char_indices().chain([(text.len(), ' ')]) {
        if is_word(c) {
            start.get_or_insert(i);
            continue;
        }
        let Some(from) = start.take() else { continue };
        let word = &text[from..i];
        let usable = from != skip
            && (2..=60).contains(&word.chars().count())
            && !word.starts_with(|c: char| c.is_ascii_digit());
        if usable && seen.insert(word) {
            out.push(word);
            if out.len() >= MAX_WORDS {
                break;
            }
        }
    }
    out
}

fn candidates(text: &str, key: &str, anchor_byte: usize, contributions: &EditorContributions) -> Vec<Item> {
    let item = |label: &str, insert: &str, kind| Item { label: label.to_owned(), insert: insert.to_owned(), kind, detail: String::new() };
    // プラグインのものを先に並べる(同じ点数なら先のものが上に出る)。
    let mut items = plugin_lang::items(contributions, key);
    items.extend(snippets(key).iter().map(|&(l, body)| item(l, body, Kind::Snippet)));
    items.extend(keywords(key).split_whitespace().map(|word| item(word, word, Kind::Keyword)));
    let mut words = words(text, anchor_byte);
    {
        // 一覧の文字列は借りるだけ。本文の単語も候補に採用する分だけ複製する。
        let known: HashSet<&str> = items.iter().map(|i| i.label.as_str()).collect();
        words.retain(|word| !known.contains(*word));
    }
    items.extend(words.into_iter().map(|word| item(word, word, Kind::Word)));
    items
}

/// 小さいほど良い。一致しなければ None。matched には一致した文字の番号を渡す。
fn score(pattern: &str, candidate: &str, mut matched: impl FnMut(usize)) -> Option<u32> {
    let prefix = pattern.chars().count();
    if candidate.starts_with(pattern) {
        (0..prefix).for_each(matched);
        return Some(0);
    }
    let mut count = 0;
    let mut consecutive = true;
    let mut wanted = pattern.chars().map(fold).peekable();
    for (i, c) in candidate.chars().map(fold).enumerate() {
        if wanted.next_if_eq(&c).is_some() {
            consecutive &= i == count;
            count += 1;
            matched(i);
            if count == prefix {
                break;
            }
        } else if i == 0 {
            // 1 文字目は一致が必要。
            return None;
        }
    }
    if wanted.peek().is_some() {
        return None;
    }
    Some(if consecutive { 1 } else { 2 })
}

fn filter(items: &[Item], pattern: &str) -> Vec<(usize, Vec<usize>)> {
    // 順位付けでは一致位置の配列は作らず、表示する候補だけで作る。
    let mut found: Vec<(u32, usize)> = items
        .iter()
        .enumerate()
        .filter_map(|(i, item)| score(pattern, &item.label, |_| {}).map(|s| (s, i)))
        .collect();
    found.sort_unstable_by_key(|&(s, i)| (s, items[i].kind, items[i].label.len(), i));
    found.truncate(100);
    found.into_iter().map(|(rank, i)| {
        let mut at = Vec::new();
        let checked = score(pattern, &items[i].label, |position| at.push(position));
        debug_assert_eq!(checked, Some(rank));
        (i, at)
    }).collect()
}

/// 候補を確定した結果。`anchor..caret` を置き換える。
pub fn accept(text: &str, anchor: usize, caret: usize, item: &Item, indent: Indent) -> Edit {
    let byte = ops::byte_of(text, anchor);
    let line = text[..byte].rsplit('\n').next().unwrap_or("");
    let base = &line[..line.len() - line.trim_start_matches([' ', '\t']).len()];
    let mut body = item.insert.clone();
    if item.kind == Kind::Snippet {
        body = body.replace('\t', &indent.unit()).replace('\n', &format!("\n{base}"));
    }
    // 選ぶ場所: `$0` はキャレットだけ、`${名前}` は名前を選ぶ。
    let mut select = None;
    if let Some(at) = body.find("$0").filter(|_| item.kind == Kind::Snippet) {
        body.replace_range(at..at + 2, "");
        select = Some((at, at));
    } else if let Some(at) = body.find("${").filter(|_| item.kind == Kind::Snippet)
        && let Some(end) = body[at..].find('}').map(|e| at + e)
    {
        let name = body[at + 2..end].to_owned();
        body.replace_range(at..=end, &name);
        select = Some((at, at + name.len()));
    }
    let mut edit = ops::replace_selection(text, Sel::new(anchor, caret), &body);
    if let Some((from, to)) = select {
        let chars = |bytes: usize| anchor + body[..bytes].chars().count();
        edit.sel = Sel::new(chars(from), chars(to));
    }
    edit
}

/// 修飾キーなしで押されたキーを取り除く(Shift+Enter や Shift+↓ は本文に渡す)。
fn take(ui: &mut egui::Ui, key: Key) -> bool {
    ui.input_mut(|i| {
        let before = i.events.len();
        // 同じ回に文字が入力されていれば、その後のキーは順序が入れ替わらないように残す。
        let mut typed = false;
        i.events.retain(|e| {
            typed |= matches!(e, Event::Text(_));
            typed || !plain_press(e, key)
        });
        i.events.len() != before
    })
}

fn plain_press(event: &Event, wanted: Key) -> bool {
    matches!(event, Event::Key { key, pressed: true, modifiers, .. } if *key == wanted && modifiers.is_none())
}

impl Suggest {
    pub fn close(&mut self) {
        self.list = None;
    }

    #[cfg(test)]
    pub fn is_open(&self) -> bool {
        self.list.as_ref().is_some_and(|l| l.rect.is_some())
    }

    /// 一覧が出ている間の矩形(本文のクリックと区別する)。
    pub fn contains(&self, pos: Pos2) -> bool {
        self.list.as_ref().and_then(|l| l.rect).is_some_and(|r| r.contains(pos))
    }

    /// 本文のほかのキー処理より先に呼ぶ。
    pub fn before_keys(&mut self, ui: &mut egui::Ui, text: &str, sel: Sel, indent: Indent) -> Option<Edit> {
        self.typed = ui.input(|i| {
            i.events.iter().rev().find_map(|e| match e {
                Event::Text(t) => t.chars().last(),
                _ => None,
            })
        });
        let list = self.list.as_mut().filter(|l| l.rect.is_some())?;
        // 行ジャンプなどでキャレットが単語の外へ移っていたら閉じる。そのまま確定すると間の本文が消える。
        let caret = sel.head;
        let typed = (sel.is_empty() && caret >= list.anchor)
            .then(|| &text[ops::byte_of(text, list.anchor)..ops::byte_of(text, caret)])
            .filter(|typed| typed.chars().all(is_word));
        let Some(typed) = typed else {
            self.list = None;
            return None;
        };
        if take(ui, Key::Escape) {
            self.list = None;
            return None;
        }
        let count = list.filtered.len();
        if take(ui, Key::ArrowDown) {
            list.selected = (list.selected + 1) % count;
        }
        if take(ui, Key::ArrowUp) {
            list.selected = (list.selected + count - 1) % count;
        }
        if take(ui, Key::PageDown) {
            list.selected = (list.selected + VISIBLE_ROWS).min(count - 1);
        }
        if take(ui, Key::PageUp) {
            list.selected = list.selected.saturating_sub(VISIBLE_ROWS);
        }
        list.reveal();
        let item = &list.items[list.filtered.get(list.selected)?.0];
        // 打ち終えた単語と同じ候補なら、Enter は改行にする。
        if item.insert == typed && ui.input(|i| i.events.iter().any(|e| plain_press(e, Key::Enter))) {
            self.list = None;
            return None;
        }
        if take(ui, Key::Tab) || take(ui, Key::Enter) {
            let edit = accept(text, list.anchor, caret, item, indent);
            self.list = None;
            self.last_sel = edit.sel;
            return Some(edit);
        }
        None
    }

    /// 本文の変化に合わせて一覧を開閉する。
    fn update(&mut self, frame: &Frame) {
        let caret = frame.sel.head;
        let moved = frame.sel != self.last_sel;
        self.last_sel = frame.sel;
        let typed = self.typed.take();
        let requested = std::mem::take(&mut self.requested);
        if frame.composing || !frame.sel.is_empty() {
            self.list = None;
            return;
        }
        if !requested && !frame.changed && !moved {
            return;
        }
        let byte = ops::byte_of(frame.text, caret);
        let before = &frame.text[..byte];
        let (length, width) = word_before(before.chars());
        let prefix_start = byte - width;
        let prefix = &frame.text[prefix_start..byte];
        let anchor = caret - length;
        let number = prefix.starts_with(|c: char| c.is_ascii_digit());

        if let Some(list) = &mut self.list {
            if list.anchor == anchor && (length > 0 || list.explicit) && !requested {
                // 単語の途中へ移動した場合も、前の部分で絞り直す。
                if frame.changed || moved {
                    list.filtered = filter(&list.items, prefix);
                    (list.selected, list.scroll) = (0, 0);
                    if list.filtered.is_empty() {
                        self.list = None;
                    }
                }
                return;
            }
            self.list = None;
        }
        let automatic = frame.changed
            && typed.is_some_and(|c| is_word(c) && before.ends_with(c))
            && length > 0
            && !prose(frame.key)
            && !in_comment_or_string(before, frame.key, plugin_lang::comment_for(frame.contributions, frame.key));
        if number || !(requested || automatic) {
            return;
        }
        let items = candidates(frame.text, frame.key, prefix_start, frame.contributions);
        let filtered = filter(&items, prefix);
        // 打った単語そのものしかなければ出さない。
        let only_exact = filtered.len() == 1 && items[filtered[0].0].insert == prefix;
        if filtered.is_empty() || (only_exact && !requested) {
            return;
        }
        self.list =
            Some(List { anchor, items, filtered, selected: 0, scroll: 0, fit: None, wheel: 0.0, explicit: requested, rect: None });
    }

    /// 本文を描いたあとに呼ぶ。クリックで確定したら編集を返す。
    pub fn after_layout(&mut self, ui: &mut egui::Ui, frame: &Frame) -> Option<Edit> {
        self.update(frame);
        let pointer = ui.input(|i| i.pointer.latest_pos());
        let over = pointer.is_some_and(|p| self.contains(p));
        if !frame.focused && !over && !ui.memory(|m| m.has_focus(frame.editor_id)) {
            self.list = None;
        }
        let list = self.list.as_mut()?;
        let anchor = (frame.caret)(list.anchor);
        if anchor.bottom() < frame.clip.top() || anchor.top() > frame.clip.bottom() {
            self.list = None;
            return None;
        }
        let clicked = list.show(ui, frame.editor_id.with("suggest"), frame.theme, anchor, frame.font_size);
        let index = clicked?;
        let item = &list.items[list.filtered.get(index)?.0];
        let edit = accept(frame.text, list.anchor, frame.sel.head, item, frame.indent);
        self.list = None;
        self.last_sel = edit.sel;
        ui.memory_mut(|m| m.request_focus(frame.editor_id));
        Some(edit)
    }
}

impl List {
    /// 選択中の行が見えるようにする。
    fn reveal(&mut self) {
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + self.fit.unwrap_or(VISIBLE_ROWS) {
            self.scroll = self.selected + 1 - self.fit.unwrap_or(VISIBLE_ROWS);
        }
    }

    fn show(&mut self, ui: &mut egui::Ui, id: Id, theme: &Theme, anchor: Rect, font_size: f32) -> Option<usize> {
        let screen = ui.ctx().content_rect();
        // 低い画面では、入力中の行を覆わないように行数を減らす。
        let room = (anchor.top() - screen.top()).max(screen.bottom() - anchor.bottom()) - 10.0;
        let fit = ((room / ROW) as usize).clamp(3, VISIBLE_ROWS);
        if self.fit.replace(fit) != Some(fit) {
            self.reveal();
        }
        let rows = self.filtered.len().min(fit);
        let size = vec2(WIDTH, rows as f32 * ROW + 8.0);
        let below = anchor.bottom() + 2.0;
        let y = if below + size.y <= screen.bottom() { below } else { anchor.top() - size.y - 2.0 };
        let x = (anchor.left() - 30.0).min(screen.right() - size.x - 4.0).max(screen.left() + 4.0);
        let position = pos2(x, y.max(screen.top()));
        let mut clicked = None;
        let area = Area::new(id).order(Order::Foreground).fixed_pos(position).show(ui.ctx(), |ui| {
            let (rect, response) = ui.allocate_exact_size(size, Sense::click());
            let painter = ui.painter();
            painter.add(theme.shadow().as_shape(rect, 8.0));
            painter.rect(rect, 8.0, theme.popup_bg, Stroke::new(1.0, theme.border_strong()), StrokeKind::Inside);
            if response.hovered() {
                self.wheel += ui.input(|i| i.smooth_scroll_delta().y);
                let steps = (self.wheel / ROW).trunc();
                self.wheel -= steps * ROW;
                let limit = self.filtered.len().saturating_sub(rows);
                self.scroll = self.scroll.saturating_add_signed(-(steps as isize)).min(limit);
            }
            let font = FontId::monospace(font_size.min(16.0));
            let moving = ui.input(|i| i.pointer.is_moving());
            let visible = self.filtered.iter().enumerate().skip(self.scroll).take(rows);
            for (n, (index, matched)) in visible {
                let top = rect.top() + 4.0 + (n - self.scroll) as f32 * ROW;
                let row = Rect::from_min_size(pos2(rect.left() + 4.0, top), vec2(rect.width() - 8.0, ROW));
                let hovered = response.hover_pos().is_some_and(|p| row.contains(p));
                if hovered && moving {
                    self.selected = n;
                }
                if hovered && response.clicked() {
                    clicked = Some(n);
                }
                if n == self.selected {
                    painter.rect_filled(row, 6.0, theme.selected_row_on(theme.popup_bg));
                }
                let item = &self.items[*index];
                kind_icon(painter, pos2(row.left() + 11.0, row.center().y), item.kind, theme);
                let galley = ui.fonts_mut(|f| f.layout_job(label_job(&item.label, matched, &font, theme)));
                let text_area = Rect::from_min_max(pos2(row.left() + 24.0, row.top()), pos2(row.right() - 74.0, row.bottom()));
                painter.with_clip_rect(text_area).galley(
                    pos2(text_area.left(), row.center().y - galley.size().y / 2.0),
                    galley,
                    theme.text,
                );
                let short;
                let detail = if item.detail.is_empty() {
                    match item.kind {
                        Kind::Snippet => t("Snippet"),
                        Kind::Keyword => t("Keyword"),
                        Kind::Word => t("Text"),
                    }
                } else {
                    short = item.detail.lines().next().unwrap_or("").chars().take(8).collect::<String>();
                    std::borrow::Cow::Borrowed(short.as_str())
                };
                // 長い補足が候補の名前に重ならないように切り取る。
                painter.with_clip_rect(row.with_min_x(text_area.right() + 2.0)).text(
                    pos2(row.right() - 6.0, row.center().y),
                    Align2::RIGHT_CENTER,
                    detail,
                    FontId::proportional(11.0),
                    theme.text_dim,
                );
            }
            // 続きがあることを示すつまみ。
            if self.filtered.len() > rows {
                let track = rect.height() - 8.0;
                let height = (track * rows as f32 / self.filtered.len() as f32).max(16.0);
                let limit = (self.filtered.len() - rows) as f32;
                let top = rect.top() + 4.0 + (track - height) * self.scroll as f32 / limit;
                let bar = Rect::from_min_size(pos2(rect.right() - 4.0, top), vec2(2.5, height));
                painter.rect_filled(bar, 1.0, theme.text_dim.gamma_multiply(0.6));
            }
        });
        self.rect = Some(area.response.rect);
        clicked
    }
}

/// 種類の小さな印。
fn kind_icon(painter: &egui::Painter, center: Pos2, kind: Kind, theme: &Theme) {
    let at = |x: f32, y: f32| center + vec2(x, y);
    match kind {
        // 点線の枠。
        Kind::Snippet => {
            let stroke = Stroke::new(1.2, theme.warning);
            for (a, b) in [((-5.0, -5.0), (-2.0, -5.0)), ((2.0, -5.0), (5.0, -5.0)), ((5.0, -5.0), (5.0, -2.0))] {
                painter.line_segment([at(a.0, a.1), at(b.0, b.1)], stroke);
                painter.line_segment([at(-a.0, -a.1), at(-b.0, -b.1)], stroke);
                painter.line_segment([at(-a.1, a.0), at(-b.1, b.0)], stroke);
                painter.line_segment([at(a.1, -a.0), at(b.1, -b.0)], stroke);
            }
        }
        // 鍵の形。
        Kind::Keyword => {
            let stroke = Stroke::new(1.3, theme.info);
            painter.circle_stroke(at(-3.0, 0.0), 2.8, stroke);
            painter.line_segment([at(-0.2, 0.0), at(6.0, 0.0)], stroke);
            painter.line_segment([at(3.0, 0.0), at(3.0, 3.0)], stroke);
            painter.line_segment([at(6.0, 0.0), at(6.0, 3.0)], stroke);
        }
        // 文章の行。
        Kind::Word => {
            let stroke = Stroke::new(1.2, theme.text_dim);
            for (y, width) in [(-4.0, 10.0), (0.0, 7.0), (4.0, 9.0)] {
                painter.line_segment([at(-5.0, y), at(-5.0 + width, y)], stroke);
            }
        }
    }
}

fn label_job(label: &str, matched: &[usize], font: &FontId, theme: &Theme) -> LayoutJob {
    let mut job = LayoutJob::default();
    for (i, c) in label.chars().enumerate() {
        let color = if matched.contains(&i) { theme.info } else { theme.text };
        job.append(c.encode_utf8(&mut [0; 4]), 0.0, TextFormat::simple(font.clone(), color));
    }
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    const INDENT: Indent = Indent { size: 4, spaces: true };

    #[test]
    fn words_keywords_and_snippets_are_ranked() {
        let text = "let format_name = 1;\nfo";
        let items = candidates(text, "rs", text.len() - 2, &EditorContributions::default());
        let labels: Vec<&str> =
            filter(&items, "fo").iter().map(|f| items[f.0].label.as_str()).collect();
        assert_eq!(labels[..3], ["for", "for", "format"]);
        assert!(labels.contains(&"format_name"));
        assert!(!labels.contains(&"fo"));
        assert_eq!(score("fn", "format_name", |_| {}), Some(2));
        assert_eq!(score("n", "fn", |_| {}), None);
    }

    #[test]
    fn extracted_words_borrow_the_original_unique_identifiers() {
        let text = "let alpha alpha 日本語 beta 12x a skipme";
        let found = words(text, text.find("skipme").unwrap());
        assert_eq!(found, ["let", "alpha", "日本語", "beta"]);
        for word in found {
            // A returned identifier is always a slice of this input, never a copied String.
            assert!(std::ptr::eq(word, &text[text.find(word).unwrap()..][..word.len()]));
        }
        let text = "long_word ".repeat(MAX_SCAN_BYTES / 10 + 1);
        assert!(words(&text, text.len()).is_empty());
    }

    // The old allocating scorer is an oracle for ordering and highlighted character indices.
    fn reference_score(pattern: &str, candidate: &str) -> Option<(u32, Vec<usize>)> {
        let prefix = pattern.chars().count();
        if candidate.starts_with(pattern) {
            return Some((0, (0..prefix).collect()));
        }
        let mut at = Vec::new();
        let mut wanted = pattern.chars().map(fold).peekable();
        for (i, c) in candidate.chars().map(fold).enumerate() {
            if wanted.next_if_eq(&c).is_some() {
                at.push(i);
                if at.len() == prefix {
                    break;
                }
            } else if i == 0 {
                return None;
            }
        }
        if wanted.peek().is_some() {
            return None;
        }
        let consecutive = at.iter().enumerate().all(|(i, &p)| i == p);
        Some((if consecutive { 1 } else { 2 }, at))
    }

    #[test]
    fn top_one_hundred_keep_the_old_order_and_highlight_positions() {
        let item = |label: String, kind| Item { insert: label.clone(), label, kind, detail: String::new() };
        let mut items: Vec<_> = (0..220).map(|i| {
            let label = format!("{}n_{i:03}", if i % 2 == 0 { "format" } else { "FORMAT" });
            item(label, [Kind::Snippet, Kind::Keyword, Kind::Word][i % 3])
        }).collect();
        for label in ["format_name", "Foo", "FOO", "fN", "format", "format",
            "Kelvin", "kelvin", "日本語", "日語", "ÄÖ", "äö", ""] {
            items.push(item(label.into(), Kind::Keyword));
        }
        for pattern in ["", "fo", "FO", "fn", "format", "n", "K", "k", "日語", "äö", "missing"] {
            let mut expected: Vec<_> = items.iter().enumerate().filter_map(|(i, item)| {
                reference_score(pattern, &item.label).map(|(s, at)| (s, i, at))
            }).collect();
            expected.sort_unstable_by_key(|&(s, i, _)| (s, items[i].kind, items[i].label.len(), i));
            expected.truncate(100);
            assert_eq!(filter(&items, pattern), expected.into_iter().map(|(_, i, at)| (i, at)).collect::<Vec<_>>(), "{pattern:?}");
        }
    }

    #[test]
    fn accepting_a_snippet_indents_and_selects_the_placeholder() {
        let item = Item { label: "fn".into(), insert: "fn ${name}() {\n\t\n}".into(), kind: Kind::Snippet, detail: String::new() };
        let edit = accept("    日本\n    f", 11, 12, &item, INDENT);
        assert_eq!(edit.text, "    日本\n    fn name() {\n        \n    }");
        assert_eq!(edit.sel, Sel::new(14, 18));
        let log = Item { label: "log".into(), insert: "console.log($0);".into(), kind: Kind::Snippet, detail: String::new() };
        assert_eq!(accept("log", 0, 3, &log, INDENT).sel, Sel::caret(12));
        let word = Item { label: "$0".into(), insert: "$0".into(), kind: Kind::Word, detail: String::new() };
        assert_eq!(accept("x", 0, 1, &word, INDENT).text, "$0");
    }

    #[test]
    fn comments_and_strings_do_not_open_the_list() {
        assert!(in_comment_or_string("a // b", "rs", ops::comment_for("rs")));
        assert!(in_comment_or_string("x = \"ab", "rs", ops::comment_for("rs")));
        assert!(in_comment_or_string("# c", "py", ops::comment_for("py")));
        assert!(!in_comment_or_string("fn f<'a>(x: &'a st", "rs", ops::comment_for("rs")));
        assert!(!in_comment_or_string("let s = \"//\"; a", "rs", ops::comment_for("rs")));
    }
}

/// `before` の末尾にある単語の (文字数, バイト数)。キャレットを動かすたびに呼ぶので、単語より前は読まない。
fn word_before(before: impl DoubleEndedIterator<Item = char>) -> (usize, usize) {
    before.rev().take_while(|&c| is_word(c)).fold((0, 0), |(n, bytes), c| (n + 1, bytes + c.len_utf8()))
}

#[cfg(test)]
mod word_before_tests {
    use super::*;

    #[test]
    fn only_the_word_itself_is_scanned() {
        // 単語と直前の区切りだけを読む。処理時間ではなく実際に読んだ文字数を確かめる。
        for (text, word, expected_reads) in [
            ("long prefix 日本", (2, 6), 3),
            ("long prefix ", (0, 0), 1),
            ("日本", (2, 6), 2),
            ("", (0, 0), 0),
        ] {
            let mut reads = 0;
            assert_eq!(word_before(text.chars().inspect(|_| reads += 1)), word);
            assert_eq!(reads, expected_reads);
        }
    }
}
