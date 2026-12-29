//! 本文を編集するコマンドと、エディターへの依頼(担当: editor エージェント)。
use crate::i18n::t;
use eframe::egui;

use super::{App, TabContent};
use crate::editor::{EditCommand, EditorRequest};
use crate::preview::PreviewState;

impl App {
    /// 表示中のドキュメントへの操作をエディターに積む。
    pub(crate) fn request(&mut self, request: EditorRequest) {
        if let Some(i) = self.active_text_doc() {
            let id = self.docs[i].id;
            self.groups[self.focused].editor.request(id, request);
        }
    }

    /// パレットか、何かのダイアログが開いている。
    pub(crate) fn modal_open(&self, ctx: &egui::Context) -> bool {
        self.palette.is_open()
            || self.dialog.is_some()
            || self.lsp_feature_blocks_editor()
            || self.git.dialog_open()
            || self.plugins.has_dialog()
            || ctx.memory(|m| m.top_modal_layer().is_some())
    }

    /// 本文ではない欄(検索、コミットメッセージ、ターミナル、パレットなど)を使っている。
    /// 遅れて届いた返事で、そこからフォーカスを奪わない。
    pub(crate) fn typing_elsewhere(&self, ctx: &egui::Context) -> bool {
        self.modal_open(ctx)
            || ctx.memory(|m| m.focused()).is_some() && !self.groups.iter().any(|g| g.editor.has_focus(ctx))
    }

    /// イベントから動いたプラグイン(`take_focus` が false)は、フォーカスを動かさない。
    pub(crate) fn request_from_plugin(&mut self, request: EditorRequest, take_focus: bool) {
        match self.active_text_doc() {
            Some(i) if !take_focus => {
                let id = self.docs[i].id;
                self.groups[self.focused].editor.request_quietly(id, request);
            }
            _ => self.request(request),
        }
    }

    /// 編集まわりのコマンドなら実行して true。
    pub(crate) fn run_editor_command(&mut self, id: &str) -> bool {
        use EditCommand as E;
        let edit = match id {
            "edit.moveLineUp" => Some(E::MoveLinesUp),
            "edit.moveLineDown" => Some(E::MoveLinesDown),
            "edit.copyLineUp" => Some(E::CopyLinesUp),
            "edit.copyLineDown" => Some(E::CopyLinesDown),
            "edit.deleteLine" => Some(E::DeleteLines),
            "edit.selectLine" => Some(E::SelectLine),
            "edit.selectNextOccurrence" => Some(E::SelectNextOccurrence),
            "edit.jumpToBracket" => Some(E::JumpToBracket),
            "edit.indentLines" => Some(E::IndentLines),
            "edit.outdentLines" => Some(E::OutdentLines),
            "edit.joinLines" => Some(E::JoinLines),
            "edit.sortLines" => Some(E::SortLines),
            "edit.toUpperCase" => Some(E::UpperCase),
            "edit.toLowerCase" => Some(E::LowerCase),
            "edit.trimTrailingWhitespace" => Some(E::TrimTrailingWhitespace),
            _ => None,
        };
        if let Some(command) = edit {
            self.request(EditorRequest::Edit(command));
            return true;
        }
        match id {
            "edit.find" => self.request(EditorRequest::Find),
            "edit.replace" => self.request(EditorRequest::Replace),
            "edit.gotoLine" => self.request(EditorRequest::GotoLineDialog),
            "edit.toggleComment" => self.request(EditorRequest::ToggleComment),
            "edit.foldCode" => self.request(EditorRequest::FoldCode(true)),
            "edit.unfoldCode" => self.request(EditorRequest::FoldCode(false)),
            "edit.unfoldAllCode" => self.request(EditorRequest::UnfoldAll),
            "view.toggleRenderWhitespace" => self.toggle_setting(|s| &mut s.render_whitespace),
            "view.toggleIndentGuides" => self.toggle_setting(|s| &mut s.indent_guides),
            "markdown.preview" => self.open_preview(),
            _ => return false,
        }
        true
    }

    /// 表示中の Markdown のプレビューを反対側に開く。操作は元の本文に残す。
    fn open_preview(&mut self) {
        let Some(i) = self.active_text_doc() else {
            self.notify(t("Open a Markdown file"));
            return;
        };
        let doc = self.docs[i].id;
        let source = self.focused;
        self.open_to_side(TabContent::Preview { doc, state: PreviewState::default() });
        self.focus_group(source.min(self.groups.len() - 1));
    }
}
