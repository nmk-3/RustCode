//! アプリと `GitState` の橋渡し(担当: git エージェント)。
use crate::i18n::t;
use std::path::Path;
use std::sync::Arc;

use eframe::egui;

use super::{App, TabContent};
use crate::commands::AppAction;
use crate::editor::EditorRequest;
use crate::git::{GitAction, LineMarker, Source};

#[derive(Default)]
pub(crate) struct GitGlue {
    /// 次のフレームで状態を読み直す。
    refresh_wanted: bool,
}

impl App {
    /// 開いているフォルダーが変わった。
    pub(crate) fn git_root_changed(&mut self) {
        self.git.set_root(self.explorer.root());
        self.git_glue.refresh_wanted = true;
    }

    /// ファイルを保存した、またはディスクが変わったかもしれない。
    pub(crate) fn git_after_save(&mut self) {
        self.git_glue.refresh_wanted = true;
    }

    pub(crate) fn git_frame(&mut self, ctx: &egui::Context) {
        if std::mem::take(&mut self.git_glue.refresh_wanted) {
            self.git.refresh(ctx);
        }
        self.git_count_unsaved();
        let mut actions = self.git.poll(ctx);
        let was_open = self.git.dialog_open();
        actions.extend(self.git.overlay_ui(ctx, &self.theme));
        // 閉じた画面の入力欄にフォーカスが残らないようにする(このあと本文へ戻す)。
        if was_open
            && !self.git.dialog_open()
            && let Some(id) = ctx.memory(|m| m.focused())
        {
            ctx.memory_mut(|m| m.surrender_focus(id));
        }
        for action in actions {
            self.handle_action(action, ctx);
        }
    }

    /// 開いているフォルダーの中の、未保存のファイルの数を git 側に伝える。
    fn git_count_unsaved(&mut self) {
        let count = match self.explorer.root() {
            Some(root) => self
                .docs
                .iter()
                .filter(|d| d.path.as_ref().is_some_and(|p| crate::plugin::inside(p, root)) && d.is_dirty())
                .count(),
            None => 0,
        };
        self.git.set_unsaved(count);
    }

    /// ドキュメント `index` の行番号の横に出す印。
    pub(crate) fn git_line_markers(&mut self, index: usize, ctx: &egui::Context) -> Arc<[LineMarker]> {
        let doc = &self.docs[index];
        match &doc.path {
            Some(path) => self.git.line_markers(path, doc.revision, &doc.text, ctx),
            None => Arc::from([]),
        }
    }

    pub(crate) fn open_diff(&mut self, path: &Path, source: Source) {
        let view = self.git.diff_view(path, source);
        self.show_tab(TabContent::Diff(view));
    }

    pub(crate) fn git_action(&mut self, action: GitAction, ctx: &egui::Context) {
        self.git_count_unsaved();
        self.git.run(action, ctx);
    }

    /// git のコマンドなら実行して true。
    pub(crate) fn run_git_command(&mut self, id: &str, ctx: &egui::Context) -> bool {
        if !id.starts_with("git.") {
            return false;
        }
        let active = self.active_path().map(Path::to_path_buf);
        match id {
            "git.openChanges" => match active {
                Some(path) => {
                    let staged = self.git.only_staged(&path);
                    self.handle_action(AppAction::OpenDiff { path, staged }, ctx);
                }
                None => self.notify(t("Open a file first")),
            },
            "git.nextChange" => self.jump_to_change(false, ctx),
            "git.previousChange" => self.jump_to_change(true, ctx),
            _ => {
                self.git_count_unsaved();
                for action in self.git.command(id, active.as_deref(), ctx) {
                    self.handle_action(action, ctx);
                }
            }
        }
        true
    }

    /// カーソルの次(`back` なら前)の変更箇所へ移る。端まで来たら反対側に戻る。
    fn jump_to_change(&mut self, back: bool, ctx: &egui::Context) {
        let Some(index) = self.active_text_doc() else { return };
        let markers = self.git_line_markers(index, ctx);
        let line = self.group().cursor.line;
        let target = if back {
            markers.iter().rev().find(|m| m.start < line).or_else(|| markers.last())
        } else {
            markers.iter().find(|m| m.start > line).or_else(|| markers.first())
        };
        if let Some(target) = target {
            self.request(EditorRequest::GotoPosition { line: target.start, col: 1 });
        }
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Event, Key, Modifiers, PointerButton};

    use super::*;
    use crate::app::tests::Harness;

    /// 読み込みが終わるまで画面を進める。
    fn until(h: &mut Harness, what: &str, done: impl Fn(&Harness) -> bool) {
        for _ in 0..600 {
            h.frame(Vec::new());
            if done(h) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        panic!("{what} が終わりません");
    }

    /// リンク(Windows はジャンクション)でフォルダーを開いても、ソース管理から開くタブは
    /// 開いたときの名前を使う。実体の名前で開くと、名前の変更や削除にタブが付いてこない。
    #[test]
    fn source_control_opens_files_by_the_spelling_of_the_opened_folder() {
        let temp = crate::paths::TempDir::new("git-link");
        let real = temp.0.join("real");
        std::fs::create_dir_all(&real).unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git").current_dir(&real).args(args).output().unwrap();
            assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        git(&["init", "-q"]);
        for (name, value) in
            [("user.name", "テスト"), ("user.email", "test@example.com"), ("core.autocrlf", "false"), ("commit.gpgsign", "false")]
        {
            git(&["config", name, value]);
        }
        std::fs::write(real.join("note.txt"), "一行目\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "最初"]);
        std::fs::write(real.join("note.txt"), "一行目を変更\n").unwrap();
        let link = temp.0.join("link");
        #[cfg(windows)]
        {
            let made = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&link).arg(&real).output().unwrap();
            assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real, &link).unwrap();

        let mut h = Harness::new();
        h.app.explorer.set_root(link.clone());
        h.app.git_root_changed();
        until(&mut h, "状態の読み込み", |h| h.app.git.change_count() == 1);
        let ctx = h.ctx.clone();
        h.app.run_command("view.scm", Some(&ctx));
        h.idle();
        let row = h.text_position("note.txt").expect("変更の一覧の行");
        for pressed in [true, false] {
            h.frame(vec![
                Event::PointerMoved(row),
                Event::PointerButton { pos: row, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE },
            ]);
        }
        h.idle();
        assert!(matches!(h.app.group().active_tab().unwrap().content, TabContent::Diff(_)));
        assert_eq!(h.app.active_path(), Some(link.join("note.txt").as_path()));
    }

    #[test]
    fn source_control_works_through_the_app() {
        let dir = std::env::temp_dir().join(format!("rustcode-git-app-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git").current_dir(&dir).args(args).output().unwrap();
            assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        git(&["init", "-q"]);
        for (name, value) in
            [("user.name", "テスト"), ("user.email", "test@example.com"), ("core.autocrlf", "false"), ("commit.gpgsign", "false")]
        {
            git(&["config", name, value]);
        }
        let file = dir.join("日本語 メモ.txt");
        std::fs::write(&file, "一行目\n二行目\n三行目\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "最初"]);
        std::fs::write(&file, "一行目\n二行目を変更\n三行目\n四行目\n").unwrap();

        let mut h = Harness::new();
        h.app.explorer.set_root(dir.clone());
        h.app.git_root_changed();
        until(&mut h, "状態の読み込み", |h| h.app.git.change_count() == 1);
        assert!(h.app.git.status_of(&file).is_some());

        // 行の印が付き、次の変更へ移れる。
        assert!(h.app.open_file(&file));
        until(&mut h, "行の印", |h| h.app.docs.len() == 2);
        let ctx = h.ctx.clone();
        let index = h.app.active_text_doc().unwrap();
        for _ in 0..600 {
            if !h.app.git_line_markers(index, &ctx).is_empty() {
                break;
            }
            h.frame(Vec::new());
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let markers = h.app.git_line_markers(index, &ctx);
        assert_eq!(markers.iter().map(|m| (m.start, m.end)).collect::<Vec<_>>(), [(2, 2), (4, 4)]);
        h.press(Key::F5, Modifiers::ALT);
        h.idle();
        assert_eq!(h.app.group().cursor.line, 2);

        // ソース管理と差分タブ(並べる表示)を描く。
        h.app.run_command("view.scm", Some(&ctx));
        h.app.run_command("git.openChanges", Some(&ctx));
        assert!(matches!(h.app.group().active_tab().unwrap().content, TabContent::Diff(_)));
        for _ in 0..20 {
            h.frame(Vec::new());
            std::thread::sleep(std::time::Duration::from_millis(20));
        }

        // 全部ステージする。メッセージが空なら、コミットは何もしない。
        h.app.run_command("git.stageAll", Some(&ctx));
        until(&mut h, "ステージ", |h| h.app.git.only_staged(&file));
        h.app.run_command("git.commit", Some(&ctx));
        h.idle();
        assert_eq!(h.app.git.change_count(), 1);

        h.app.git.set_message("日本語のコミット");
        h.app.run_command("git.commit", Some(&ctx));
        until(&mut h, "コミット", |h| h.app.git.change_count() == 0);
        assert!(h.app.git.status_of(&file).is_none());

        // ブランチの画面はコマンドから開け、閉じると本文にフォーカスが戻る。
        h.app.new_file();
        h.idle();
        h.app.run_command("git.checkout", Some(&ctx));
        h.idle();
        assert!(h.app.git.dialog_open());
        h.press(Key::Escape, Modifiers::NONE);
        h.idle();
        assert!(!h.app.git.dialog_open());
        assert!(h.app.group().editor.has_focus(&ctx));

        // 設定を書き換えないように、`close_folder` は使わずに監視を止める。
        h.app.git.set_root(None);
        h.idle();
        // 実行中の git が終わるまで、フォルダーは消せないことがある。
        for _ in 0..100 {
            if std::fs::remove_dir_all(&dir).is_ok() {
                break;
            }
            h.frame(Vec::new());
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(!dir.exists(), "一時フォルダーが残っています");
    }
}
