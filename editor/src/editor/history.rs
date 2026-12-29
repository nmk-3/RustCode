//! 差分で持つ undo / redo。
//!
//! egui の TextEdit の undo は本文全体を何十個も複製するうえ、プログラムからの
//! 編集を安く追加できないので、エディター側で管理する。
use super::ops::Sel;
use std::sync::Arc;

const MAX_STEPS: usize = 2000;
const MAX_BYTES: usize = 32 * 1024 * 1024;
/// これより間が空いた入力は別の undo 単位にする(秒)。
const MERGE_SECONDS: f64 = 1.0;

struct Change {
    /// 変更位置(バイト)。
    at: usize,
    removed: String,
    inserted: String,
    before: Sel,
    after: Sel,
}

#[derive(Default)]
pub struct History {
    undo: Vec<Change>,
    redo: Vec<Change>,
    last_time: f64,
    /// 直前の操作が記録(undo / redo ではない)なら、続きの入力をまとめられる。
    mergeable: bool,
    bytes: usize,
}

/// ドキュメントの undo の状態。分割した左右の表示で共有するので、`Document` が持つ。
#[derive(Default)]
pub struct UndoState {
    pub(super) history: History,
    /// undo の基準になる本文(IME の変換中は更新しない)。まだ一度も見ていなければ None。
    pub(super) baseline: Option<Arc<String>>,
    /// 基準の本文が変わるたびに増える。
    pub(super) version: u64,
    /// IME で変換中のエディター(salt)。ほかの表示は、変換中の本文を記録しない。
    pub(super) composing: Option<u64>,
    /// 最後に変更を記録したエディター(salt)。左右をまたいで undo の単位をまとめない。
    pub(super) last_editor: u64,
}

impl UndoState {
    /// True while the displayed buffer includes an unconfirmed IME edit.
    pub(crate) fn has_preedit(&self) -> bool { self.composing.is_some() }

    /// If the input target disappears or the IME is interrupted, restore the
    /// last committed buffer instead of treating provisional text as a saveable edit.
    pub(crate) fn cancel_preedit(&mut self, text: &mut String) -> bool {
        if self.composing.is_none() { return true; }
        let Some(baseline) = &self.baseline else { return false; };
        text.clone_from(baseline);
        self.composing = None;
        true
    }

    /// 今の本文を基準にする。開いた直後に呼ぶと、描画より前の変更も戻せる。
    pub(crate) fn begin(&mut self, text: &str, snapshot: &Arc<String>) {
        self.baseline.get_or_insert_with(|| {
            if text == snapshot.as_str() { Arc::clone(snapshot) } else { Arc::new(text.to_owned()) }
        });
    }

    /// Record one sealed external edit, independent of whether its tab has
    /// a painted view. Preserve any preceding unrecorded typing as a separate
    /// undo step. The caller has preflighted IME composition.
    pub(crate) fn record_external(&mut self, old: &str, new: &str, time: f64) {
        if old == new { return; }
        debug_assert!(!self.has_preedit());
        self.history.seal();
        let before = Sel::caret(0);
        if let Some(baseline) = self.baseline.as_ref().filter(|baseline| baseline.as_str() != old) {
            self.history.record(baseline, old, before, before, time);
            self.history.seal();
        }
        self.history.record(old, new, before, before, time);
        self.history.seal();
        self.replace_baseline(new);
        self.version += 1;
    }

    // The opened file can use the existing immutable revision. Once editing begins,
    // keep a reusable private buffer; never clone the old shared text just to overwrite it.
    pub(super) fn replace_baseline(&mut self, text: &str) {
        if let Some(buffer) = self.baseline.as_mut().and_then(Arc::get_mut) {
            text.clone_into(buffer);
        } else {
            self.baseline = Some(Arc::new(text.to_owned()));
        }
    }
}

/// 共通の先頭と末尾を除いた差分: (開始バイト, 消えた部分, 増えた部分)。
fn diff<'a>(old: &'a str, new: &'a str) -> (usize, &'a str, &'a str) {
    let (a, b) = (old.as_bytes(), new.as_bytes());
    let mut start = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    while !old.is_char_boundary(start) {
        start -= 1;
    }
    let mut tail = a[start..].iter().rev().zip(b[start..].iter().rev()).take_while(|(x, y)| x == y).count();
    while !old.is_char_boundary(a.len() - tail) {
        tail -= 1;
    }
    (start, &old[start..a.len() - tail], &new[start..b.len() - tail])
}

fn one_char(s: &str) -> Option<char> {
    let mut chars = s.chars();
    chars.next().filter(|_| chars.next().is_none())
}

impl History {
    /// `old` から `new` への変更を記録する。
    pub fn record(&mut self, old: &str, new: &str, before: Sel, after: Sel, time: f64) {
        if old == new {
            return;
        }
        let (at, removed, inserted) = diff(old, new);
        // 捨てる分はバイト数の上限から外す。
        for change in self.redo.drain(..) {
            self.bytes = self.bytes.saturating_sub(change.removed.len() + change.inserted.len());
        }
        let recent = self.mergeable && time - self.last_time < MERGE_SECONDS;
        self.last_time = time;
        self.mergeable = true;
        self.bytes += removed.len() + inserted.len();
        if recent && let Some(last) = self.undo.last_mut() {
            // 連続する 1 文字入力は、空白を区切りにしてまとめる。
            let typing = removed.is_empty()
                && last.removed.is_empty()
                && at == last.at + last.inserted.len()
                && one_char(inserted).is_some_and(|c| {
                    c != '\n' && (c.is_whitespace() || !last.inserted.ends_with(char::is_whitespace))
                });
            if typing {
                last.inserted.push_str(inserted);
                last.after = after;
                self.enforce_limits();
                return;
            }
            // 連続する Backspace。
            let erasing = inserted.is_empty()
                && last.inserted.is_empty()
                && at + removed.len() == last.at
                && one_char(removed).is_some_and(|c| c != '\n');
            if erasing {
                last.at = at;
                last.removed.insert_str(0, removed);
                last.after = after;
                self.enforce_limits();
                return;
            }
        }
        self.undo.push(Change { at, removed: removed.to_owned(), inserted: inserted.to_owned(), before, after });
        self.enforce_limits();
    }

    // Apply the same multi-step budget on a merged keystroke as on a fresh
    // step. Keep the newest undo step even if a single edit exceeds the budget.
    // Older versions could retain over-budget history until the next new step.
    fn enforce_limits(&mut self) {
        while self.undo.len() > 1 && (self.undo.len() > MAX_STEPS || self.bytes > MAX_BYTES) {
            let old = self.undo.remove(0);
            self.bytes = self.bytes.saturating_sub(old.removed.len() + old.inserted.len());
        }
    }

    /// 戻した後の選択範囲を返す。
    pub fn undo(&mut self, text: &mut String) -> Option<Sel> {
        let change = self.undo.pop()?;
        self.mergeable = false;
        if !apply(text, change.at, &change.inserted, &change.removed) {
            self.bytes -= change.removed.len() + change.inserted.len();
            return None;
        }
        let sel = change.before;
        self.redo.push(change);
        Some(sel)
    }

    /// これまでの操作に、次の変更をまとめないようにする。
    pub fn seal(&mut self) {
        self.mergeable = false;
    }

    pub fn redo(&mut self, text: &mut String) -> Option<Sel> {
        let change = self.redo.pop()?;
        self.mergeable = false;
        if !apply(text, change.at, &change.removed, &change.inserted) {
            self.bytes -= change.removed.len() + change.inserted.len();
            return None;
        }
        let sel = change.after;
        self.undo.push(change);
        Some(sel)
    }
}

/// `at` にある `from` を `to` に置き換える。本文が想定と違えば何もしない。
fn apply(text: &mut String, at: usize, from: &str, to: &str) -> bool {
    let end = at + from.len();
    if text.get(at..end) != Some(from) {
        return false;
    }
    text.replace_range(at..end, to);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(history: &mut History, text: &mut String, new: &str, time: f64) {
        history.record(text, new, Sel::default(), Sel::default(), time);
        *text = new.to_owned();
    }

    #[test]
    fn typing_merges_into_words_and_undoes_multibyte() {
        let mut h = History::default();
        let mut text = String::new();
        for (i, new) in ["a", "ab", "ab ", "ab c", "ab cd"].into_iter().enumerate() {
            step(&mut h, &mut text, new, i as f64 * 0.1);
        }
        h.undo(&mut text);
        assert_eq!(text, "ab ");
        h.undo(&mut text);
        assert_eq!(text, "");
        h.redo(&mut text);
        h.redo(&mut text);
        assert_eq!(text, "ab cd");
        step(&mut h, &mut text, "ab あい", 10.0);
        h.undo(&mut text);
        assert_eq!(text, "ab cd");
        assert!(h.redo(&mut text).is_some());
        assert_eq!(text, "ab あい");
    }

    #[test]
    fn diff_stays_on_char_boundaries() {
        // "あ" と "い" は先頭 2 バイトが同じ。
        assert_eq!(diff("xあy", "xいy"), (1, "あ", "い"));
        assert_eq!(diff("aaa", "aaaa"), (3, "", "a"));
        assert_eq!(diff("abc", ""), (0, "abc", ""));
    }

    /// 捨てた redo の分を数え続けると、上限に達したとみなして古い履歴を消してしまう。
    #[test]
    fn discarded_redo_does_not_shrink_the_history() {
        let mut h = History::default();
        let mut text = String::new();
        step(&mut h, &mut text, "a", 0.0);
        let big = format!("a{}", "x".repeat(MAX_BYTES / 3));
        for i in 0..4 {
            step(&mut h, &mut text, &big, 10.0 * f64::from(i + 1));
            h.undo(&mut text);
        }
        step(&mut h, &mut text, "ab", 100.0);
        h.undo(&mut text);
        h.undo(&mut text);
        assert_eq!(text, "");
    }

    #[test]
    fn undo_baseline_shares_matching_snapshot_until_first_committed_edit() {
        let snapshot = Arc::new(String::from("saved contents"));
        let mut state = UndoState::default();
        state.begin(&snapshot, &snapshot);
        assert!(Arc::ptr_eq(state.baseline.as_ref().unwrap(), &snapshot));
        // An IME cancellation restores the same committed bytes without detaching.
        state.composing = Some(4);
        let mut draft = String::from("provisional");
        assert!(state.cancel_preedit(&mut draft));
        assert_eq!(&draft, snapshot.as_ref());
        assert!(Arc::ptr_eq(state.baseline.as_ref().unwrap(), &snapshot));
        state.replace_baseline("updated contents");
        assert_eq!(snapshot.as_str(), "saved contents");
        assert!(!Arc::ptr_eq(state.baseline.as_ref().unwrap(), &snapshot));
        let previous = state.baseline.as_ref().unwrap().as_ptr();
        state.replace_baseline("shorter");
        assert_eq!(state.baseline.as_ref().unwrap().as_ptr(), previous);
        state.begin(&snapshot, &snapshot);
        assert_eq!(state.baseline.as_deref().unwrap().as_str(), "shorter");

        let mut initial_dirty = UndoState::default();
        initial_dirty.begin("modified before first paint", &snapshot);
        assert_eq!(initial_dirty.baseline.as_deref().unwrap().as_str(), "modified before first paint");
    }

    #[test]
    fn merged_typing_and_backspace_still_enforce_the_byte_budget() {
        for erase in [false, true] {
            let mut h = History::default();
            let mut text = String::from("12345678");
            // The actual history contains exactly MAX_BYTES - 2 changed bytes.
            let old = "x".repeat(MAX_BYTES - text.len() - 2);
            h.record(&old, &text, Sel::default(), Sel::default(), 0.);
            drop(old);
            for i in 0..3 {
                let next = if erase { text[..text.len()-1].to_owned() } else { format!("{text}a") };
                step(&mut h, &mut text, &next, 2.0 + (i as f64) * 0.1);
            }
            assert_eq!(h.bytes, 3);
            assert_eq!(h.undo.len(), 1);
            assert!(h.undo(&mut text).is_some());
            assert_eq!(text, "12345678");
        }
    }

    #[test]
    fn refused_undo_or_redo_releases_its_budget_too() {
        let mut h = History::default();
        let mut text = String::from("old");
        step(&mut h, &mut text, "new", 0.);
        assert!(h.undo(&mut String::from("bad")).is_none());
        assert_eq!(h.bytes, 0);
        step(&mut h, &mut text, "old", 2.);
        assert!(h.undo(&mut text).is_some());
        assert!(h.redo(&mut String::from("bad")).is_none());
        assert_eq!(h.bytes, 0);
    }

    #[test]
    fn new_edit_clears_redo() {
        let mut h = History::default();
        let mut text = String::new();
        step(&mut h, &mut text, "one", 0.0);
        h.undo(&mut text);
        step(&mut h, &mut text, "two", 5.0);
        assert!(h.redo(&mut text).is_none());
        assert_eq!(text, "two");
    }
}
