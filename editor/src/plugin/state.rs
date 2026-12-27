//! 1 回の呼び出し中にスクリプトが見て、書き換える仮想的なエディター状態。
use std::ops::Range;
use std::path::PathBuf;

use serde_json::Value;

use super::{EditorContext, PluginEffect};

/// 1 回の呼び出しで依頼できる操作の数の上限。
const MAX_EFFECTS: usize = 200;
/// 1 回の呼び出しで実行できる file.new とプラグインコマンドの数。
/// 多いと、コマンドがコマンドを呼ぶたびに実行回数が掛け算で増えて固まる。
const MAX_SWITCHING_COMMANDS: u8 = 2;
/// 1 回の呼び出しで本文の写しを作れる回数(大きな本文を何度も複製しないように)。
const MAX_SNAPSHOTS: u8 = 8;
/// 挿入で本文が増やせる大きさ。
const MAX_GROWTH: usize = 32 * 1024 * 1024;

/// 位置はすべて UTF-8 のバイト位置で持ち、外に出すときだけ文字数に直す。
#[derive(Clone)]
pub(crate) struct CallState {
    pub text: String,
    selected: Range<usize>,
    head: usize,
    /// 本文内の選択範囲が特定できなかったときの選択文字列。
    unlocated: Option<String>,
    pub file_path: Option<PathBuf>,
    /// `file.save` が書き込むファイル(プレビューの表示中は `file_path` がなくても、こちらはある)。
    pub save_path: Option<PathBuf>,
    pub language: String,
    pub workspace_root: Option<PathBuf>,
    pub workspace_trusted: bool,
    /// 表示中のファイルは、プラグインが開いたもの(`EditorContext::plugin_opened`)。
    pub plugin_opened: bool,
    /// いま呼んでいるプラグインには、本文と選択を見せない(`restrict_for`)。
    text_hidden: bool,
    effects: Vec<PluginEffect>,
    /// まだ確定していない編集(ReplaceSelection / GotoPosition)。
    pending: Vec<PluginEffect>,
    /// set_text が呼ばれたので、本文全体を差し替える。
    rewritten: bool,
    /// 別のファイルに切り替わった可能性があり、これ以上の編集は危険。
    detached: bool,
    /// on_save の中。ここから保存すると on_save が無限に呼ばれる。
    pub saving: bool,
    /// 本文の長さの上限。
    max_text: usize,
    /// ここから下は呼び出し(プラグイン)ごとに数え直す。
    base_effects: usize,
    switching: u8,
    snapshots: u8,
}

/// (行, 列)(1 始まり、文字数)に対応するバイト位置。範囲外は端に丸める。
fn offset_of(text: &str, line: usize, col: usize) -> usize {
    let mut start = 0;
    for _ in 1..line.max(1) {
        match text[start..].find('\n') {
            Some(i) => start += i + 1,
            None => break,
        }
    }
    let rest = &text[start..];
    let line_text = &rest[..rest.find('\n').unwrap_or(rest.len())];
    start
        + line_text
            .char_indices()
            .nth(col.max(1) - 1)
            .map_or(line_text.len(), |(i, _)| i)
}

fn line_col_of(text: &str, offset: usize) -> (usize, usize) {
    let head = &text[..offset];
    let line = head.matches('\n').count() + 1;
    let col = head.rsplit('\n').next().unwrap_or("").chars().count() + 1;
    (line, col)
}

fn normalize(text: &str) -> String {
    text.replace("\r\n", "\n")
}

impl CallState {
    pub fn new(ctx: &EditorContext) -> Self {
        let text = ctx.text.clone();
        let cursor = offset_of(&text, ctx.line, ctx.col);
        let len = ctx.selection.len();
        let mut unlocated = None;
        // Production contexts carry the exact range. A legacy/synthetic
        // context may infer a selection only when exactly one side matches.
        let selected = if let Some(range) = &ctx.selection_range {
            let byte = |at| text.char_indices().nth(at).map(|(i, _)| i)
                .or_else(|| (at == text.chars().count()).then_some(text.len()));
            match (byte(range.start), byte(range.end)) {
                (Some(start), Some(end)) if start <= end
                    && (cursor == start || cursor == end)
                    && text.get(start..end) == Some(ctx.selection.as_str()) => start..end,
                _ => {
                    unlocated = Some(ctx.selection.clone());
                    cursor..cursor
                }
            }
        } else if len == 0 {
            cursor..cursor
        } else {
            match (text[..cursor].ends_with(&ctx.selection), text[cursor..].starts_with(&ctx.selection)) {
                (true, false) => cursor - len..cursor,
                (false, true) => cursor..cursor + len,
                _ => {
                    unlocated = Some(ctx.selection.clone());
                    cursor..cursor
                }
            }
        };
        Self {
            max_text: text.len() + MAX_GROWTH,
            base_effects: 0,
            switching: 0,
            snapshots: 0,
            text,
            selected,
            head: cursor,
            unlocated,
            file_path: ctx.file_path.clone(),
            save_path: ctx.save_path.clone(),
            language: ctx.language.clone(),
            workspace_root: ctx.workspace_root.clone(),
            workspace_trusted: ctx.workspace_trusted,
            plugin_opened: ctx.plugin_opened,
            text_hidden: false,
            effects: Vec::new(),
            pending: Vec::new(),
            rewritten: false,
            detached: false,
            saving: false,
        }
    }

    /// 1 つのプラグインの呼び出しを始める。
    pub fn begin_call(&mut self) {
        self.base_effects = self.effects.len() + self.pending.len();
        self.switching = 0;
        self.snapshots = 0;
    }

    fn check_room(&self) -> Result<(), &'static str> {
        if (self.effects.len() + self.pending.len()).saturating_sub(self.base_effects) >= MAX_EFFECTS {
            return Err(crate::i18n::mark("Too many operations were requested in one call"));
        }
        Ok(())
    }

    /// この呼び出しの中で、別のファイルに切り替わる操作(`open_file` など)を依頼した。
    /// それ以降の「表示中のファイル」は、`file_path` とは別のものかもしれない。
    pub fn switched(&self) -> bool {
        self.detached
    }

    /// これから呼ぶプラグインが、本文を読んでよいかで見せ方を決める。プラグインが `open_file` で開いた
    /// ファイルは、`workspace.read`(か `fs`)がなければ、本文も選択も読ませない。権限なしで、
    /// フォルダー内のどのファイルでも読める道になってしまうため。
    pub fn restrict_for(&mut self, permissions: &std::collections::BTreeSet<super::permission::Permission>) {
        use super::permission::Permission;
        self.text_hidden = self.plugin_opened && !permissions.contains(&Permission::Fs)
            && !(permissions.contains(&Permission::WorkspaceRead)
                && self.file_path.as_deref().zip(self.workspace_root.as_deref()).is_some_and(|(path, root)| {
                    super::guard::probe_is_safe(path, Some(root))
                    && path.to_str().is_some_and(|path| super::guard::within(root, path).is_ok())
                }));
    }

    /// プラグインに見せる本文。
    pub fn shown_text(&self) -> &str {
        if self.text_hidden { "" } else { &self.text }
    }

    /// プラグインに見せる選択範囲の文字列。
    pub fn shown_selection(&self) -> &str {
        if self.text_hidden { "" } else { self.selection() }
    }

    pub fn selection(&self) -> &str {
        match &self.unlocated {
            Some(selection) => selection,
            None => &self.text[self.selected.clone()],
        }
    }

    /// プラグインに見せるキャレットの位置。本文を見せないときは、行数や行の長さも分からないようにする。
    pub fn line_col(&self) -> (usize, usize) {
        if self.text_hidden { (1, 1) } else { self.position() }
    }

    fn position(&self) -> (usize, usize) {
        line_col_of(&self.text, self.head)
    }

    fn check_editable(&self) -> Result<(), &'static str> {
        if self.detached {
            Err(crate::i18n::mark("Cannot edit after switching files with open_file or run_command"))
        } else {
            Ok(())
        }
    }

    pub fn replace_selection(&mut self, replacement: &str) -> Result<(), &'static str> {
        self.check_editable()?;
        if self.unlocated.is_some() {
            return Err(crate::i18n::mark("The file on screen changed, so nothing was edited"));
        }
        let replacement = normalize(replacement);
        if self.text.len() - self.selected.len() + replacement.len() > self.max_text {
            return Err(crate::i18n::mark("The text to insert is too large"));
        }
        let merges = matches!(self.pending.last(), Some(PluginEffect::ReplaceSelection(_)));
        if !self.rewritten && !merges {
            self.check_room()?;
        }
        self.text.replace_range(self.selected.clone(), &replacement);
        let cursor = self.selected.start + replacement.len();
        self.selected = cursor..cursor;
        self.head = cursor;
        self.unlocated = None;
        if !self.rewritten {
            match self.pending.last_mut() {
                Some(PluginEffect::ReplaceSelection(previous)) => previous.push_str(&replacement),
                _ => self.pending.push(PluginEffect::ReplaceSelection(replacement)),
            }
        }
        Ok(())
    }

    pub fn set_text(&mut self, text: &str) -> Result<(), &'static str> {
        self.check_editable()?;
        let (line, col) = self.position();
        self.text = normalize(text);
        let cursor = offset_of(&self.text, line, col);
        self.selected = cursor..cursor;
        self.head = cursor;
        self.unlocated = None;
        self.pending.clear();
        self.rewritten = true;
        Ok(())
    }

    pub fn goto(&mut self, line: usize, col: usize) -> Result<(), &'static str> {
        let (mut line, mut col) = (line.max(1), col.max(1));
        // 別のファイルを開いた後は本文が分からないので、指定値をそのまま渡す。
        if !self.detached {
            let cursor = offset_of(&self.text, line, col);
            self.selected = cursor..cursor;
            self.head = cursor;
            self.unlocated = None;
            (line, col) = line_col_of(&self.text, cursor);
        }
        if !self.rewritten {
            let effect = PluginEffect::GotoPosition { line, col };
            // 続けて移動した場合は最後の位置だけが意味を持つ。
            if let Some(last @ PluginEffect::GotoPosition { .. }) = self.pending.last_mut() {
                *last = effect;
            } else {
                self.check_room()?;
                self.pending.push(effect);
            }
        }
        Ok(())
    }

    fn needs_snapshot(&self, immediate: bool) -> bool {
        let replaces = self.pending.iter().any(|e| matches!(e, PluginEffect::ReplaceSelection(_)));
        self.rewritten || (immediate && replaces)
    }

    fn flush_before_command(&mut self) -> Result<(), &'static str> {
        self.check_room()?;
        if self.needs_snapshot(true) {
            if self.snapshots >= MAX_SNAPSHOTS {
                return Err(crate::i18n::mark("Too many repeated edits and commands"));
            }
            self.snapshots += 1;
        }
        self.flush(true);
        Ok(())
    }

    /// 未確定の編集を effects に移す。`immediate` なら後続の操作より前に本文へ反映される形にする。
    fn flush(&mut self, immediate: bool) {
        if self.needs_snapshot(immediate) {
            let (line, col) = self.position();
            self.effects.push(PluginEffect::SetText(self.text.clone()));
            self.effects.push(PluginEffect::GotoPosition { line, col });
            self.pending.clear();
            self.rewritten = false;
        } else {
            self.effects.append(&mut self.pending);
        }
    }

    fn push(&mut self, effect: PluginEffect) -> Result<(), &'static str> {
        self.check_room()?;
        self.effects.push(effect);
        Ok(())
    }

    pub fn notify(&mut self, message: String) -> Result<(), &'static str> {
        self.push(PluginEffect::Notify(message))
    }

    pub fn open_file(&mut self, path: PathBuf) -> Result<(), &'static str> {
        self.flush_before_command()?;
        self.push(PluginEffect::OpenFile(path))?;
        self.detached = true;
        Ok(())
    }

    /// `arg` が null でなければ、コマンドに引数を渡す。
    pub fn run_command(&mut self, id: String, arg: Value) -> Result<(), &'static str> {
        // プラグインコマンド経由でも保存できてしまうので、まとめて禁止する。
        if self.saving && (id == "file.save" || id.starts_with("plugin.")) {
            return Err(crate::i18n::mark("file.save and plugin commands cannot be run from on_save"));
        }
        let switches = id == "file.new" || id.starts_with("plugin.");
        if switches && self.switching >= MAX_SWITCHING_COMMANDS {
            return Err(crate::i18n::mark("Only 2 file.new calls and plugin commands can run in one call"));
        }
        self.flush_before_command()?;
        self.push(if arg.is_null() {
            PluginEffect::RunCommand(id)
        } else {
            PluginEffect::RunCommandWith { id, arg }
        })?;
        self.switching += u8::from(switches);
        self.detached |= switches;
        Ok(())
    }

    /// フォルダー外のファイルを開く(`fs` 権限を確かめてから呼ぶ)。
    pub fn open_any_file(&mut self, path: PathBuf) -> Result<(), &'static str> {
        self.flush_before_command()?;
        self.push(PluginEffect::OpenAnyFile(path))?;
        self.detached = true;
        Ok(())
    }

    /// 内容を持つ、名前のない新しいタブを開く。`file.new` と同じ数の上限がある。
    pub fn new_document(&mut self, text: String, language: Option<String>) -> Result<(), &'static str> {
        if self.switching >= MAX_SWITCHING_COMMANDS {
            return Err(crate::i18n::mark("Only 2 new tabs can be opened in one call, including file.new"));
        }
        self.flush_before_command()?;
        self.push(PluginEffect::NewDocument { text, language })?;
        self.switching += 1;
        self.detached = true;
        Ok(())
    }

    /// 保存のイベントを起こさずに、表示中のファイルを保存する。
    pub fn save_quietly(&mut self) -> Result<(), &'static str> {
        self.flush_before_command()?;
        self.push(PluginEffect::SaveFile)
    }

    pub fn show_view(&mut self, key: u64) -> Result<(), &'static str> {
        self.push(PluginEffect::ShowView(key))
    }

    /// クリップボードへの書き込み(`clipboard` 権限の処理が使う)。
    pub fn copy_text(&mut self, text: String) -> Result<(), &'static str> {
        self.push(PluginEffect::CopyText(text))
    }

    /// まだアプリに渡していない、クリップボードに入れる内容。
    pub fn pending_copy(&self) -> Option<&str> {
        self.effects.iter().rev().find_map(|e| match e {
            PluginEffect::CopyText(text) => Some(text.as_str()),
            _ => None,
        })
    }

    /// ディスクのファイルを変えたので、開いている内容と一覧を読み直す。
    pub fn files_changed(&mut self) -> Result<(), &'static str> {
        if self.effects.contains(&PluginEffect::FilesChanged) {
            return Ok(());
        }
        self.push(PluginEffect::FilesChanged)
    }

    pub fn finish(mut self) -> Vec<PluginEffect> {
        self.flush(false);
        self.effects
    }

    /// Change handlers must apply their own text edits before the application
    /// captures its change baseline. Ordinary commands still use editor requests.
    pub fn finish_change(mut self) -> Vec<PluginEffect> {
        self.flush(true);
        self.effects
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context(text: &str, selection: &str, line: usize, col: usize) -> EditorContext {
        EditorContext {
            text: text.into(),
            selection: selection.into(),
            line,
            col,
            ..Default::default()
        }
    }

    #[test]
    fn positions_are_counted_in_characters() {
        let mut s = CallState::new(&context("あい\nうえお\n", "えお", 2, 4));
        assert_eq!(s.selection(), "えお");
        s.replace_selection("😀").unwrap();
        assert_eq!(s.text, "あい\nう😀\n");
        assert_eq!(s.line_col(), (2, 3));
        s.goto(99, 99).unwrap();
        assert_eq!(s.line_col(), (3, 1));
    }

    #[test]
    fn exact_reverse_selection_is_used_before_save() {
        let mut context = context("foofoo", "foo", 1, 4);
        // Both sides of the caret contain "foo"; the selected text is on the right.
        context.selection_range = Some(3..6);
        let mut state = CallState::new(&context);
        assert_eq!(state.line_col(), (1, 4));
        state.replace_selection("bar").unwrap();
        state.save_quietly().unwrap();
        assert_eq!(state.finish()[0], PluginEffect::SetText("foobar".into()));
        context.selection_range = None;
        assert!(CallState::new(&context).replace_selection("bar").is_err());
    }

    #[test]
    fn consecutive_inserts_merge() {
        let mut s = CallState::new(&context("abc", "", 1, 2));
        s.replace_selection("1").unwrap();
        s.replace_selection("2").unwrap();
        assert_eq!(s.text, "a12bc");
        assert_eq!(s.finish(), vec![PluginEffect::ReplaceSelection("12".into())]);
    }

    #[test]
    fn set_text_absorbs_earlier_edits() {
        let mut s = CallState::new(&context("abc", "b", 1, 3));
        s.replace_selection("X").unwrap();
        s.set_text("新しい\r\n本文").unwrap();
        s.replace_selection("!").unwrap();
        assert_eq!(
            s.finish(),
            vec![
                PluginEffect::SetText("新し!い\n本文".into()),
                PluginEffect::GotoPosition { line: 1, col: 4 },
            ]
        );
    }

    #[test]
    fn edits_are_applied_before_commands_and_blocked_after_opening() {
        let mut s = CallState::new(&context("", "", 1, 1));
        s.replace_selection("x").unwrap();
        s.run_command("file.save".into(), Value::Null).unwrap();
        s.open_file("a.txt".into()).unwrap();
        assert!(s.set_text("y").is_err());
        assert_eq!(
            s.finish(),
            vec![
                PluginEffect::SetText("x".into()),
                PluginEffect::GotoPosition { line: 1, col: 2 },
                PluginEffect::RunCommand("file.save".into()),
                PluginEffect::OpenFile("a.txt".into()),
            ]
        );
    }
    #[test]
    fn hidden_text_does_not_reveal_line_lengths() {
        let mut s = CallState::new(&EditorContext { plugin_opened: true, ..context("abc\ndefgh", "", 1, 1) });
        s.restrict_for(&Default::default());
        s.goto(99, 99).unwrap();
        assert_eq!(s.line_col(), (1, 1));
    }
}
