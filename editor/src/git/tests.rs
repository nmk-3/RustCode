//! 一時フォルダーに本物のリポジトリを作って、日本語のファイル名で一通り動かす。
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use eframe::egui::{self, Pos2, RawInput, Rect, vec2};

use super::*;

/// 本物のごみ箱は使わずに、テストの一時フォルダー(作業フォルダーの隣)の `bin` へ移す。
fn fake_trash(path: &Path) -> Result<(), String> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let work = path.ancestors().find(|p| p.ends_with(WORK)).ok_or("作業フォルダーの外です")?;
    let dir = work.with_file_name("bin").join(NEXT.fetch_add(1, Ordering::Relaxed).to_string());
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let name = path.file_name().ok_or("名前がありません")?;
    std::fs::rename(path, dir.join(name)).map_err(|e| e.to_string())
}

const WORK: &str = "作業 フォルダー";

struct Fixture {
    base: PathBuf,
    dir: PathBuf,
    state: GitState,
    ctx: egui::Context,
    notices: Vec<String>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // 監視を止めてから消す。
        self.state = GitState::default();
        for _ in 0..50 {
            if std::fs::remove_dir_all(&self.base).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Fixture {
    fn empty(tag: &str) -> Self {
        let base = std::env::temp_dir().join(format!("rustcode-git-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dir = base.join(WORK);
        std::fs::create_dir_all(&dir).unwrap();
        // Ordinary workflow tests exercise an explicitly trusted workspace.
        let trust = crate::trust::Trust::load(None);
        trust.grant(&dir).unwrap();
        let state = GitState { trash: Some(fake_trash), trust, ..GitState::default() };
        Self { base, dir, state, ctx: egui::Context::default(), notices: Vec::new() }
    }

    fn new(tag: &str) -> Self {
        let f = Self::empty(tag);
        f.git(&["init", "-q"]);
        f.configure();
        f
    }

    fn configure(&self) {
        self.git(&["symbolic-ref", "HEAD", "refs/heads/main"]);
        for (name, value) in [
            ("user.name", "テスト 太郎"),
            ("user.email", "test@example.com"),
            ("core.autocrlf", "false"),
            ("commit.gpgsign", "false"),
            ("core.hooksPath", "/dev/null"),
        ] {
            self.git(&["config", name, value]);
        }
    }

    fn git(&self, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .current_dir(&self.dir)
            .args(["-c", "core.quotepath=false"])
            .args(args)
            .env("MSYS", "noglob")
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn write(&self, rel: &str, content: impl AsRef<[u8]>) {
        let path = self.dir.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.dir.join(rel)).unwrap()
    }

    fn commit_all(&self, message: &str) {
        self.git(&["add", "-A"]);
        // MSYS 版の git は引数の改行で区切ってしまうので、段落は分けて渡す。
        let mut args = vec!["commit", "-q"];
        args.extend(message.split("\n\n").flat_map(|p| ["-m", p]));
        self.git(&args);
    }

    fn open(&mut self, root: &Path) {
        self.state.set_root(Some(root));
        self.reload();
    }

    fn reload(&mut self) {
        let ctx = self.ctx.clone();
        self.state.refresh(&ctx);
        self.settle();
    }

    /// 別スレッドの仕事が終わるまで待つ。
    fn settle(&mut self) {
        let start = Instant::now();
        loop {
            let ctx = self.ctx.clone();
            for action in self.state.poll(&ctx) {
                if let AppAction::Notify(text) = action {
                    self.notices.push(text);
                }
            }
            if self.state.is_idle() {
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(60), "git が終わりません");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn run(&mut self, action: GitAction) {
        let ctx = self.ctx.clone();
        self.state.run(action, &ctx);
        self.settle();
    }

    fn accept(&mut self) {
        let ctx = self.ctx.clone();
        self.state.accept(&ctx);
        self.settle();
    }

    fn snapshot(&self) -> &Snapshot {
        self.state.snapshot().expect("リポジトリとして読めていません")
    }

    fn select_amend(&mut self) {
        let commit = self.snapshot().amendable_head().unwrap().clone();
        self.state.panel.set_amend(Some(&commit));
    }

    /// (パス, インデックスの状態, 作業ツリーの状態)
    fn entries(&self) -> Vec<(String, String, String)> {
        let letter = |s: Option<FileStatus>| s.map_or("-", FileStatus::letter).to_owned();
        let mut out: Vec<_> =
            self.snapshot().entries.iter().map(|e| (e.rel.clone(), letter(e.index), letter(e.work))).collect();
        out.sort();
        out
    }

    fn entry(&self, rel: &str) -> (String, String) {
        self.entries()
            .into_iter()
            .find(|e| e.0 == rel)
            .map(|e| (e.1, e.2))
            .unwrap_or_else(|| ("-".into(), "-".into()))
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }

    /// ごみ箱に入れたファイルの名前。
    fn trashed(&self) -> Vec<String> {
        std::fs::read_dir(self.base.join("bin"))
            .into_iter()
            .flatten()
            .flatten()
            .flat_map(|slot| std::fs::read_dir(slot.path()).into_iter().flatten().flatten())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect()
    }
}

fn pair(a: &str, b: &str) -> (String, String) {
    (a.into(), b.into())
}

#[test]
fn stage_unstage_and_discard_japanese_files() {
    let mut f = Fixture::new("stage");
    let bracket = "資料/[下書き] {案} その1.txt";
    f.write(bracket, "元の内容\n");
    f.write("削除する.txt", "消える\n");
    f.write("そのまま.txt", "そのまま\n");
    f.commit_all("最初のコミット");
    f.write(bracket, "新しい内容\n");
    std::fs::remove_file(f.path("削除する.txt")).unwrap();
    f.write("新規 [1].txt", "新しい\n");
    f.write("未追跡フォルダー/中身.txt", "中\n");
    f.open(&f.dir.clone());

    assert_eq!(f.state.change_count(), 4);
    assert_eq!(f.state.branch(), Some("main*"));
    assert_eq!(f.entry(bracket), pair("-", "M"));
    assert_eq!(f.entry("削除する.txt"), pair("-", "D"));
    assert_eq!(f.entry("未追跡フォルダー/中身.txt"), pair("-", "U"));
    assert_eq!(f.state.status_of(&f.path("資料")), Some(FileStatus::Modified));
    assert_eq!(f.state.status_of(&f.path("未追跡フォルダー")), Some(FileStatus::Untracked));
    assert_eq!(f.state.status_of(&f.path("そのまま.txt")), None);

    f.run(GitAction::Stage(vec![f.path(bracket), f.path("削除する.txt")]));
    assert_eq!(f.entry(bracket), pair("M", "-"));
    assert_eq!(f.entry("削除する.txt"), pair("D", "-"));
    assert!(f.state.only_staged(&f.path(bracket)));
    f.run(GitAction::Unstage(vec![f.path(bracket)]));
    assert_eq!(f.entry(bracket), pair("-", "M"));
    f.run(GitAction::StageAll);
    assert_eq!(f.entry("新規 [1].txt"), pair("A", "-"));
    f.run(GitAction::UnstageAll);
    assert_eq!(f.entry("新規 [1].txt"), pair("-", "U"));

    // 破棄は確認してから。
    f.run(GitAction::Discard(vec![f.path(bracket), f.path("削除する.txt"), f.path("新規 [1].txt")]));
    assert_eq!(f.state.dialog_title(), Some("Discard Changes"));
    assert_eq!(f.read(bracket), "新しい内容\n");
    f.accept();
    assert_eq!(f.read(bracket), "元の内容\n", "{:?}", f.notices);
    assert_eq!(f.read("削除する.txt"), "消える\n");
    assert!(!f.path("新規 [1].txt").exists());
    let bin = f.trashed();
    assert!(bin.contains(&"新規 [1].txt".to_owned()), "{bin:?}");
    assert!(bin.contains(&"[下書き] {案} その1.txt".to_owned()), "{bin:?}");
    assert_eq!(f.entries(), [("未追跡フォルダー/中身.txt".into(), "-".into(), "U".into())]);
}

#[test]
fn a_failing_recycle_bin_keeps_the_files() {
    let mut f = Fixture::new("nobin");
    f.write("大事.txt", "元\n");
    f.commit_all("最初");
    f.write("大事.txt", "大事な変更\n");
    f.write("未追跡.txt", "残る\n");
    f.state.trash = Some(|_| Err("使えません".into()));
    f.open(&f.dir.clone());
    f.run(GitAction::DiscardAll);
    f.accept();
    assert_eq!(f.read("大事.txt"), "大事な変更\n");
    assert_eq!(f.read("未追跡.txt"), "残る\n");
    assert!(f.notices.iter().any(|n| n.contains("cancelled") || n.contains("Cancelled")), "{:?}", f.notices);
}

#[test]
fn commits_in_a_new_repository_and_undoes_them() {
    let mut f = Fixture::new("commit");
    f.write("一.txt", "1\n");
    f.open(&f.dir.clone());
    assert!(f.snapshot().head.unborn);
    // コミットがない状態でも、ステージと解除ができる。
    f.run(GitAction::StageAll);
    assert_eq!(f.entry("一.txt"), pair("A", "-"));
    f.run(GitAction::UnstageAll);
    assert_eq!(f.entry("一.txt"), pair("-", "U"));

    f.run(GitAction::Commit);
    assert!(f.state.panel.focus_commit && f.state.dialog_title().is_none());
    f.state.panel.message = "最初のコミット\n\n本文 # これは残る".into();
    // 何もステージしていなければ、すべてコミットするか確認する。
    f.run(GitAction::Commit);
    assert_eq!(f.state.dialog_title(), Some("Commit All"));
    f.accept();
    assert_eq!(f.state.change_count(), 0, "{:?}", f.notices);
    assert!(f.state.panel.message.is_empty());
    assert_eq!(f.snapshot().history[0].subject, "最初のコミット");
    assert_eq!(f.snapshot().history[0].author, "テスト 太郎");
    assert!(f.git(&["log", "-1", "--format=%B"]).contains("本文 # これは残る"));

    f.write("一.txt", "2\n");
    f.reload();
    f.state.panel.message = "二番目".into();
    f.run(GitAction::StageAll);
    f.run(GitAction::Commit);
    assert_eq!(f.snapshot().history.len(), 2);

    f.run(GitAction::UndoCommit);
    f.accept();
    assert_eq!(f.snapshot().history.len(), 1);
    assert_eq!(f.state.panel.message, "二番目");
    assert_eq!(f.entry("一.txt"), pair("M", "-"));

    // 直前のコミットの修正。
    f.state.panel.message = "直した最初".into();
    f.select_amend();
    f.run(GitAction::Commit);
    assert_eq!(f.snapshot().history.len(), 1);
    assert_eq!(f.snapshot().history[0].subject, "直した最初");
    assert!(f.state.panel.amend_target().is_none());

    // 最初のコミットも取り消せる。
    f.run(GitAction::UndoCommit);
    f.accept();
    assert!(f.snapshot().head.unborn);
    assert_eq!(f.entry("一.txt"), pair("A", "-"));
}

#[test]
fn switching_branches_does_not_lose_work() {
    let mut f = Fixture::new("branch");
    f.write("共通.txt", "main の内容\n");
    f.commit_all("最初");
    f.open(&f.dir.clone());
    let ctx = f.ctx.clone();

    f.state.start(Op::CreateBranch { name: "作業/機能".into(), from: None }, &ctx);
    f.settle();
    assert_eq!(f.snapshot().head.name, "作業/機能", "{:?}", f.notices);
    f.write("共通.txt", "作業の内容\n");
    f.commit_all("作業のコミット");
    f.state.start(Op::Switch { name: "main".into(), remote: false }, &ctx);
    f.settle();
    assert_eq!(f.read("共通.txt"), "main の内容\n");
    let names: Vec<_> = f.snapshot().branches.iter().map(|b| (b.name.clone(), b.current)).collect();
    assert!(names.contains(&("main".into(), true)) && names.contains(&("作業/機能".into(), false)), "{names:?}");

    // 上書きされる変更があると切り替えず、退避を提案する。
    f.write("共通.txt", "未コミットの変更\n");
    f.state.start(Op::Switch { name: "作業/機能".into(), remote: false }, &ctx);
    f.settle();
    assert_eq!(f.state.dialog_title(), Some("Cannot Switch"), "{:?}", f.notices);
    assert_eq!(f.read("共通.txt"), "未コミットの変更\n");
    f.accept();
    assert_eq!(f.read("共通.txt"), "作業の内容\n", "{:?}", f.notices);
    assert_eq!(f.snapshot().stashes, 1);
    f.state.start(Op::Switch { name: "main".into(), remote: false }, &ctx);
    f.settle();
    f.run(GitAction::StashPop);
    assert_eq!(f.read("共通.txt"), "未コミットの変更\n", "{:?}", f.notices);
    assert_eq!(f.snapshot().stashes, 0);

    // マージしていないブランチは消さない。
    f.notices.clear();
    f.state.start(Op::DeleteBranch("作業/機能".into()), &ctx);
    f.settle();
    assert!(f.notices.iter().any(|n| n.contains("not merged")), "{:?}", f.notices);
    f.state.start(Op::CreateBranch { name: "空白 は だめ".into(), from: None }, &ctx);
    f.settle();
    assert!(f.notices.iter().any(|n| n.contains("invalid characters")), "{:?}", f.notices);
}

#[test]
fn stash_round_trip_restores_untracked_files_and_index() {
    let mut f = Fixture::new("stash-untracked");
    f.write("staged.txt", "old staged\n");
    f.write("unstaged.txt", "old unstaged\n");
    f.write(".gitignore", "ignored.txt\n");
    f.commit_all("base");
    f.write("staged.txt", "new staged\n");
    f.git(&["add", "--", "staged.txt"]);
    f.write("unstaged.txt", "new unstaged\n");
    f.write("新規 [1].txt", "untracked\n");
    f.write("新規  フォルダー/中身.txt", "nested\n");
    f.write("ignored.txt", "ignored\n");
    f.open(&f.dir.clone());

    f.run(GitAction::Stash);
    assert_eq!(f.snapshot().stashes, 1, "{:?}", f.notices);
    assert_eq!(f.state.change_count(), 0, "{:?}", f.notices);
    assert_eq!(f.read("staged.txt"), "old staged\n");
    assert_eq!(f.read("unstaged.txt"), "old unstaged\n");
    assert!(!f.path("新規 [1].txt").exists());
    assert!(!f.path("新規  フォルダー/中身.txt").exists());
    assert_eq!(f.read("ignored.txt"), "ignored\n");

    f.run(GitAction::StashPop);
    assert_eq!(f.snapshot().stashes, 0, "{:?}", f.notices);
    assert_eq!(f.read("staged.txt"), "new staged\n");
    assert_eq!(f.read("unstaged.txt"), "new unstaged\n");
    assert_eq!(f.read("新規 [1].txt"), "untracked\n");
    assert_eq!(f.read("新規  フォルダー/中身.txt"), "nested\n");
    assert_eq!(f.read("ignored.txt"), "ignored\n");
    assert_eq!(f.entry("staged.txt"), pair("M", "-"));
    assert_eq!(f.entry("unstaged.txt"), pair("-", "M"));
    assert_eq!(f.entry("新規 [1].txt"), pair("-", "U"));
}

#[test]
fn stash_and_switch_restores_untracked_work_after_failure() {
    let mut f = Fixture::new("stash-switch-untracked");
    f.write("base.txt", "main\n");
    f.commit_all("base");
    f.git(&["switch", "-c", "work"]);
    f.write("new.txt", "committed on work\n");
    f.commit_all("work");
    f.git(&["switch", "main"]);
    f.write("new.txt", "untracked on main\n");
    f.open(&f.dir.clone());
    let ctx = f.ctx.clone();

    // The untracked file prevents a normal switch. Stash-and-switch must
    // remove it, then restore it when we return to the original branch.
    f.state.start(Op::Switch { name: "work".into(), remote: false }, &ctx);
    f.settle();
    assert_eq!(f.state.dialog_title(), Some("Cannot Switch"), "{:?}", f.notices);
    f.accept();
    assert_eq!(f.snapshot().head.name, "work", "{:?}", f.notices);
    assert_eq!(f.read("new.txt"), "committed on work\n");
    assert_eq!(f.snapshot().stashes, 1);
    f.state.start(Op::Switch { name: "main".into(), remote: false }, &ctx);
    f.settle();
    f.run(GitAction::StashPop);
    assert_eq!(f.snapshot().stashes, 0, "{:?}", f.notices);
    assert_eq!(f.read("new.txt"), "untracked on main\n");

    // If switching fails with unchanged branch and HEAD, restore exactly
    // the new stash but leave its backup until the user chooses to remove it.
    f.state.start(Op::StashAndSwitch { name: "missing-branch".into(), remote: false }, &ctx);
    f.settle();
    assert_eq!(f.snapshot().head.name, "main");
    assert_eq!(f.snapshot().stashes, 1, "{:?}", f.notices);
    assert_eq!(f.read("new.txt"), "untracked on main\n");
    assert_eq!(f.entry("new.txt"), pair("-", "U"));
    assert!(f.notices.iter().any(|message| message.contains("restored") && message.contains("backup")), "{:?}", f.notices);
}

#[test]
fn single_hunks_can_be_staged_and_unstaged() {
    let mut f = Fixture::new("hunk");
    f.git(&["config", "core.autocrlf", "true"]);
    let lines = |edit: &[(usize, &str)]| -> String {
        (0..20)
            .map(|i| edit.iter().find(|e| e.0 == i).map_or_else(|| format!("行{i}"), |e| e.1.to_owned()))
            .map(|l| l + "\r\n")
            .collect()
    };
    let name = "部分 ステージ.txt";
    f.write(name, lines(&[]));
    f.commit_all("最初");
    f.write(name, lines(&[(2, "二を変更"), (15, "十五を変更")]));
    f.open(&f.dir.clone());

    let path = f.path(name);
    let hunk = |old: usize, stage| {
        let seen = ("行15".to_owned(), "十五を変更".to_owned());
        GitAction::Hunk { path: path.clone(), old: old..old + 1, new: old..old + 1, seen, stage }
    };
    let (second, back) = (hunk(15, true), hunk(15, false));
    f.run(second);
    assert_eq!(f.entry(name), pair("M", "M"), "{:?}", f.notices);
    let staged = f.git(&["show", &format!(":{name}")]);
    assert!(staged.contains("十五を変更\n") && staged.contains("行2\n") && !staged.contains('\r'), "{staged:?}");
    // 作業ツリーは変わらない。
    assert_eq!(f.read(name), lines(&[(2, "二を変更"), (15, "十五を変更")]));

    f.run(back);
    assert_eq!(f.entry(name), pair("-", "M"), "{:?}", f.notices);
    // 古い範囲を指定しても、何も壊さない。
    f.notices.clear();
    let seen = ("行7".to_owned(), "行7".to_owned());
    f.run(GitAction::Hunk { path: f.path(name), old: 7..8, new: 7..8, seen, stage: true });
    assert!(f.notices.iter().any(|n| n.contains("content has changed")), "{:?}", f.notices);
    assert_eq!(f.entry(name), pair("-", "M"));
    // 差分を描いた後で同じ行が書き換わっていたら、見ていない内容はステージしない。
    f.write(name, lines(&[(2, "二を変更"), (15, "見ていない内容")]));
    f.notices.clear();
    f.run(hunk(15, true));
    assert!(f.notices.iter().any(|n| n.contains("content has changed")), "{:?}", f.notices);
    assert_eq!(f.entry(name), pair("-", "M"));
}

#[test]
fn partial_stage_and_unstage_refuse_different_git_blob_line_endings() {
    let f = Fixture::new("hunk-eol-changed");
    f.git(&["config", "core.autocrlf", "false"]);
    let old = "alpha\r\nbeta\r\ngamma\r\ndelta\r\n";
    let new = "alpha\r\nBETA\r\ngamma\r\nDELTA\r\n";
    f.write("note.txt", old);
    f.commit_all("CRLF baseline");
    // A normal local configuration change can leave CRLF in the old index
    // while Git converts the current working copy to LF.
    f.git(&["config", "core.autocrlf", "true"]);
    f.write("note.txt", new);
    let operation = |stage| Op::Hunk {
        rel: "note.txt".into(), orig: None,
        old: 1..2, new: 1..2, seen: ("beta".into(), "BETA".into()), stage,
    };
    let assert_rejected = |stage, expected: &str| {
        let before = f.git(&["ls-files", "--stage", "--", "note.txt"]);
        let result = ops::run(&f.dir, &operation(stage), fake_trash);
        assert!(matches!(&result, Err(Failure::Other(reason)) if reason.contains("mixed line endings")), "{result:?}");
        assert_eq!(f.git(&["ls-files", "--stage", "--", "note.txt"]), before);
        assert_eq!(f.git(&["show", ":note.txt"]), expected);
        assert_eq!(f.read("note.txt"), new);
    };
    assert_rejected(true, old);
    // Explicit whole-file renormalization can produce LF in the index
    // while HEAD still stores CRLF. Ordinary add may retain existing CRLF.
    // Partial Unstage must not combine the two blob formats either.
    f.git(&["add", "--renormalize", "note.txt"]);
    assert_rejected(false, &new.replace("\r\n", "\n"));
}

#[test]
fn partial_hunks_keep_uniform_crlf_when_git_does_not_normalize() {
    let f = Fixture::new("hunk-uniform-crlf");
    f.git(&["config", "core.autocrlf", "false"]);
    let old = "alpha\r\nbeta\r\ngamma\r\ndelta\r\n";
    let new = "alpha\r\nBETA\r\ngamma\r\nDELTA\r\n";
    let staged = "alpha\r\nBETA\r\ngamma\r\ndelta\r\n";
    f.write("note.txt", old);
    f.commit_all("CRLF baseline");
    f.write("note.txt", new);
    let operation = |stage| Op::Hunk {
        rel: "note.txt".into(), orig: None,
        old: 1..2, new: 1..2, seen: ("beta".into(), "BETA".into()), stage,
    };
    ops::run(&f.dir, &operation(true), fake_trash).unwrap();
    assert_eq!(f.git(&["show", ":note.txt"]), staged);
    assert_eq!(f.read("note.txt"), new);
    ops::run(&f.dir, &operation(false), fake_trash).unwrap();
    assert_eq!(f.git(&["show", ":note.txt"]), old);
    assert_eq!(f.read("note.txt"), new);
}

#[test]
fn not_a_repository_until_initialized() {
    let mut f = Fixture::empty("init");
    f.state.trust.revoke(&f.dir).unwrap();
    let ctx = f.ctx.clone();
    // フォルダーがなくても、コマンドは通知を返すだけ。
    assert!(matches!(f.state.command("git.commit", None, &ctx)[..], [AppAction::Notify(_)]));
    f.open(&f.dir.clone());
    assert!(matches!(f.state.repo, Repo::Missing));
    assert_eq!(f.state.branch(), None);
    assert!(matches!(f.state.command("git.stageAll", None, &ctx)[..], [AppAction::Notify(_)]));
    f.run(GitAction::Init);
    assert_eq!(f.state.dialog_title(), Some("Do you trust this repository?"));
    assert!(!f.path(".git").exists());
    f.accept();
    assert!(matches!(f.state.repo, Repo::Ready(_)), "{:?}", f.notices);
    assert!(f.path(".git").is_dir());
}

#[test]
fn ordinary_untrusted_stage_waits_for_consent_even_with_no_named_programs() {
    let mut f = Fixture::new("plain-consent");
    f.state.trust.revoke(&f.dir).unwrap();
    f.write("pending.txt", "pending");
    f.open(&f.dir.clone());
    f.run(GitAction::StageAll);
    assert_eq!(f.state.dialog_title(), Some("Do you trust this repository?"));
    assert!(f.git(&["ls-files"]).is_empty());
    f.accept();
    assert_eq!(f.git(&["ls-files"]).trim(), "pending.txt");
}

#[test]
fn stale_consent_neither_grants_trust_nor_stages() {
    let mut f = Fixture::new("outdated-consent");
    f.state.trust.revoke(&f.dir).unwrap();
    f.write("note", "unchanged");
    f.open(&f.dir.clone());
    let ctx = f.ctx.clone();
    let consent = (f.snapshot().top.clone(), Some(b"previous repository".to_vec()));
    f.state.start_checked(Op::Stage(vec!["note".into()]), &ctx, Some(consent));
    f.settle();
    assert!(!f.state.trust.trusted_now(&f.dir));
    assert!(f.git(&["ls-files"]).is_empty());
    assert!(f.notices.iter().any(|n| n.contains("cancelled")), "{:?}", f.notices);
}

#[cfg(unix)]
#[test]
fn symlinked_subfolder_uses_the_real_repository_top() {
    let mut f = Fixture::new("alias-subfolder");
    f.write("sub/note", "note");
    let alias = f.base.join("alias");
    std::os::unix::fs::symlink(f.path("sub"), &alias).unwrap();
    f.open(&alias);
    assert_eq!(f.snapshot().top, f.dir.canonicalize().unwrap());
    f.run(GitAction::Stage(vec![alias.join("note")]));
    assert_eq!(f.git(&["ls-files"]).trim(), "sub/note");
}

#[test]
fn a_subfolder_of_a_repository_and_line_markers() {
    let mut f = Fixture::new("sub");
    f.write("下の階層/奥/ファイル.txt", "a\nb\nc\n");
    f.commit_all("最初");
    f.write("下の階層/奥/ファイル.txt", "a\nB\nc\n");
    f.write("外.txt", "外\n");
    f.open(&f.path("下の階層"));
    // Windows may spell TEMP with an 8.3 alias; compare resolved directories.
    assert_eq!(f.snapshot().top.canonicalize().unwrap(), f.dir.canonicalize().unwrap());
    let file = f.path("下の階層").join("奥").join("ファイル.txt");
    assert_eq!(f.state.status_of(&file), Some(FileStatus::Modified));

    let ctx = f.ctx.clone();
    let markers = |f: &mut Fixture, revision, text: &str| {
        for _ in 0..3 {
            f.state.line_markers(&file, revision, text, &ctx);
            f.settle();
        }
        f.state.line_markers(&file, revision, text, &ctx).to_vec()
    };
    let changed = LineMarker { start: 2, end: 2, kind: MarkerKind::Modified };
    assert_eq!(markers(&mut f, 1, "a\nB\nc\n"), [changed]);
    assert_eq!(markers(&mut f, 2, "a\nb\nc\n"), []);
    // ステージすると、比べる元が変わる。
    f.run(GitAction::Stage(vec![file.clone()]));
    assert_eq!(markers(&mut f, 1, "a\nB\nc\n"), []);
    // 追跡していないファイルと、外のファイルには付けない。
    let untracked = f.path("外.txt");
    for path in [untracked, std::env::temp_dir().join("無関係.txt")] {
        f.state.line_markers(&path, 9, "x", &ctx);
        f.settle();
        assert!(f.state.line_markers(&path, 9, "x", &ctx).is_empty());
    }
}

#[test]
fn outside_changes_are_noticed() {
    let mut f = Fixture::new("watch");
    f.write("a.txt", "a\n");
    f.commit_all("最初");
    f.open(&f.dir.clone());
    let ctx = f.ctx.clone();
    let start = Instant::now();
    while f.state.watch.is_none() {
        f.state.poll(&ctx);
        assert!(start.elapsed() < Duration::from_secs(10), "監視が始まりません");
        std::thread::sleep(Duration::from_millis(10));
    }
    f.write("外で作った.txt", "x\n");
    while f.state.change_count() == 0 {
        f.state.poll(&ctx);
        assert!(start.elapsed() < Duration::from_secs(20), "変更に気づきません");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn panel_dialogs_and_diff_views_draw() {
    let mut f = Fixture::new("draw");
    let text = |n: usize| (0..200).map(|i| if i % 40 == n { "変更した行 long ".repeat(20) } else { format!("fn f{i}() {{}}") } + "\n").collect::<String>();
    f.write("コード.rs", text(999));
    f.write("古い.txt", "名前を変える\n内容\n");
    f.write("画像.bin", [0u8, 1, 2]);
    f.commit_all("最初");
    f.write("コード.rs", text(3));
    f.git(&["mv", "古い.txt", "新しい.txt"]);
    f.write("画像.bin", [0u8, 9]);
    f.write("追加.txt", "あ\n");
    f.open(&f.dir.clone());
    assert_eq!(f.entry("新しい.txt"), pair("R", "-"));

    let theme = Theme::dark();
    let mut views: Vec<DiffView> = [("コード.rs", false), ("新しい.txt", true), ("画像.bin", false), ("追加.txt", false)]
        .iter()
        .map(|&(name, staged)| f.state.diff_view(&f.path(name), if staged { Source::Staged } else { Source::Work }))
        .collect();
    let draw = |f: &mut Fixture, views: &mut [DiffView], width: f32| {
        let ctx = f.ctx.clone();
        let input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 700.0))), ..Default::default() };
        let mut output = ctx.run_ui(input, |ui| {
            egui::Panel::left("s").exact_size(260.0).show(ui, |ui| {
                f.state.sidebar_ui(ui, &theme);
            });
            for (i, view) in views.iter_mut().enumerate() {
                ui.push_id(i, |ui| {
                    ui.allocate_ui(vec2(ui.available_width(), 150.0), |ui| view.ui(ui, &theme, &f.state, 14.0));
                });
            }
            let ctx = ui.ctx().clone();
            f.state.overlay_ui(&ctx, &theme);
        });
        output.textures_delta.clear();
    };
    for width in [1400.0, 700.0] {
        for _ in 0..40 {
            draw(&mut f, &mut views, width);
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    let ctx = f.ctx.clone();
    for action in [GitAction::PickBranch, GitAction::DiscardAll, GitAction::UndoCommit] {
        f.state.run(action, &ctx);
        assert!(f.state.dialog_title().is_some());
        for _ in 0..3 {
            draw(&mut f, &mut views, 1000.0);
        }
        f.state.dialog = None;
    }
}

#[test]
fn a_merge_conflict_is_resolved_and_committed() {
    let mut f = Fixture::new("conflict");
    let name = "競合する ファイル.txt";
    f.write(name, "元\n");
    f.commit_all("最初");
    f.git(&["switch", "-q", "-c", "other"]);
    f.write(name, "あちら\n");
    f.commit_all("あちらの変更");
    f.git(&["switch", "-q", "main"]);
    f.write(name, "こちら\n");
    f.commit_all("こちらの変更");
    let merged = std::process::Command::new("git").current_dir(&f.dir).args(["merge", "-q", "other"]).output().unwrap();
    assert!(!merged.status.success());
    f.open(&f.dir.clone());
    assert_eq!(f.entry(name), pair("-", "!"));
    assert_eq!(f.state.status_of(&f.path(name)), Some(FileStatus::Conflicted));
    // 用意されたメッセージが入る。
    assert!(f.state.panel.message.starts_with("Merge branch 'other'"), "{:?}", f.state.panel.message);

    // すべてステージしても、競合は勝手に解決しない。コミットもできない。
    f.run(GitAction::StageAll);
    assert_eq!(f.entry(name), pair("-", "!"));
    f.run(GitAction::Commit);
    assert_eq!(f.state.dialog_title(), Some("Cannot Commit"));
    f.state.dialog = None;

    f.write(name, "両方\n");
    f.run(GitAction::Stage(vec![f.path(name)]));
    assert_eq!(f.state.dialog_title(), Some("Resolve Conflicts"));
    f.accept();
    assert_eq!(f.entry(name), pair("M", "-"), "{:?}", f.notices);
    f.run(GitAction::Commit);
    assert_eq!(f.state.change_count(), 0, "{:?}", f.notices);
    assert!(f.snapshot().merging.is_none());
    assert!(f.snapshot().history[0].subject.starts_with("Merge branch"));
}

#[test]
fn commit_all_stages_first_and_file_commands_explain_themselves() {
    let mut f = Fixture::new("all");
    f.write("a.txt", "a\n");
    f.commit_all("最初\n\n本文の行");
    f.open(&f.dir.clone());
    assert_eq!(f.snapshot().history[0].message, "最初\n\n本文の行");
    let ctx = f.ctx.clone();
    let file = f.path("a.txt");
    // 変更のないファイルを指定しても、何も起きないことを知らせる。
    for id in ["git.stageFile", "git.unstageFile", "git.discardFile"] {
        assert!(matches!(f.state.command(id, Some(&file), &ctx)[..], [AppAction::Notify(_)]), "{id}");
        assert!(matches!(f.state.command(id, None, &ctx)[..], [AppAction::Notify(_)]), "{id}");
    }
    assert!(f.state.command("git.checkout", None, &ctx).is_empty());
    assert_eq!(f.state.dialog_title(), Some("Branches"));
    f.state.dialog = None;

    f.write("a.txt", "b\n");
    f.write("b.txt", "b\n");
    f.reload();
    f.run(GitAction::Stage(vec![file]));
    f.state.panel.message = "まとめて".into();
    f.run(GitAction::CommitAll);
    assert_eq!(f.state.change_count(), 0, "{:?}", f.notices);
}

/// 中身は同じまま日時だけ変えて、git に中身を比べ直させる。
fn age(f: &Fixture, rel: &str, seconds: u64) {
    let file = std::fs::File::options().write(true).open(f.path(rel)).unwrap();
    file.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(seconds)).unwrap();
}

#[test]
fn opening_a_folder_does_not_run_filters_from_the_repository() {
    let mut f = Fixture::new("filter");
    f.state.trust.revoke(&f.dir).unwrap();
    f.write(".gitattributes", "*.txt filter=a=b\n");
    f.write("a.txt", "中身\n");
    f.commit_all("最初");
    let config = f.path(".git/config");
    let mut text = std::fs::read_to_string(&config).unwrap();
    text.push_str("[filter \"a=b\"]\n\tclean = \"echo ran >> ../ran; cat\"\n\trequired = true\n");
    std::fs::write(&config, text).unwrap();
    age(&f, "a.txt", 1_000_000);
    let marker = f.base.join("ran");

    f.open(&f.dir.clone());
    assert!(!marker.exists(), "フォルダーを開いただけでフィルターが動きました");
    assert_eq!(f.state.change_count(), 0, "{:?}", f.entries());

    // 仕込みが正しいこと(対策のない git では動く)。
    age(&f, "a.txt", 2_000_000);
    f.git(&["status", "--porcelain"]);
    assert!(marker.exists());
}

#[test]
fn a_work_tree_set_above_the_folder_is_refused() {
    let mut f = Fixture::new("worktree");
    std::fs::write(f.base.join("関係ないファイル.txt"), "大事\n").unwrap();
    f.git(&["config", "core.worktree", "../.."]);
    f.open(&f.dir.clone());
    assert!(matches!(f.state.repo, Repo::Failed(_)));
    assert_eq!(f.state.change_count(), 0);
}

#[cfg(windows)]
#[test]
fn discarding_does_not_reach_through_a_junction() {
    use std::os::windows::process::CommandExt;
    let mut f = Fixture::new("junction");
    f.write("資料/表.txt", "元\n");
    f.commit_all("最初");
    let outside = f.base.join("外");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("表.txt"), "外の大事な内容\n").unwrap();
    std::fs::remove_dir_all(f.path("資料")).unwrap();
    let line = format!("/c mklink /J \"{}\" \"{}\"", f.path("資料").display(), outside.display());
    let made = std::process::Command::new("cmd").raw_arg(line).output().unwrap();
    assert!(made.status.success(), "{made:?}");
    f.open(&f.dir.clone());
    // Git for Windows は変更、MSYS 版は削除と報告する。どちらでもリンク自体だけを退避する。
    let status = f.git(&["status", "--porcelain", "--", "資料/表.txt"]);
    let letter = match status.get(..2) {
        Some(" M") => "M",
        Some(" D") => "D",
        _ => panic!("{status:?}"),
    };
    assert_eq!(f.entry("資料/表.txt"), pair("-", letter));

    f.run(GitAction::Discard(vec![f.path("資料/表.txt")]));
    f.accept();
    assert_eq!(f.trashed(), ["資料"], "{:?}", f.notices);
    assert_eq!(std::fs::read_to_string(outside.join("表.txt")).unwrap(), "外の大事な内容\n");
    assert_eq!(f.read("資料/表.txt"), "元\n");
    assert!(!std::fs::symlink_metadata(f.path("資料")).unwrap().file_type().is_symlink());
}

#[cfg(windows)]
#[test]
fn discarding_an_untracked_child_does_not_follow_a_replaced_parent() {
    use std::os::windows::process::CommandExt;
    let mut f = Fixture::new("junction-untracked");
    f.write("資料/表.txt", "未追跡\n");
    f.open(&f.dir.clone());
    f.run(GitAction::Discard(vec![f.path("資料/表.txt")]));

    // 確認画面を開いた後で、親フォルダーがジャンクションに入れ替わる。
    let outside = f.base.join("外");
    std::fs::rename(f.path("資料"), &outside).unwrap();
    let line = format!("/c mklink /J \"{}\" \"{}\"", f.path("資料").display(), outside.display());
    let made = std::process::Command::new("cmd").raw_arg(line).output().unwrap();
    assert!(made.status.success(), "{made:?}");
    f.accept();
    assert!(f.trashed().is_empty());
    assert!(std::fs::symlink_metadata(f.path("資料")).unwrap().file_type().is_symlink());
    assert_eq!(std::fs::read_to_string(outside.join("表.txt")).unwrap(), "未追跡\n");
}

#[test]
fn files_swapped_with_folders_go_to_the_recycle_bin_before_restoring() {
    let mut f = Fixture::new("swap");
    f.write("一", "ファイル\n");
    f.write("二/中.txt", "フォルダー\n");
    f.commit_all("最初");
    std::fs::remove_file(f.path("一")).unwrap();
    f.write("一/新しい作業.txt", "消えては困る\n");
    std::fs::remove_dir_all(f.path("二")).unwrap();
    f.write("二", "これも困る\n");
    f.open(&f.dir.clone());

    f.run(GitAction::Discard(vec![f.path("一"), f.path("二/中.txt")]));
    f.accept();
    assert_eq!(f.read("一"), "ファイル\n");
    assert_eq!(f.read("二/中.txt"), "フォルダー\n");
    let mut trashed = f.trashed();
    trashed.sort();
    assert_eq!(trashed, ["一", "二"], "{:?}", f.notices);
}

#[test]
fn discarding_a_renamed_file_in_the_work_tree_restores_the_old_name() {
    let mut f = Fixture::new("renamed");
    f.write("旧 名前.txt", "一\n二\n三\n");
    f.commit_all("最初");
    std::fs::rename(f.path("旧 名前.txt"), f.path("新 名前.txt")).unwrap();
    f.git(&["add", "-N", "新 名前.txt"]);
    f.open(&f.dir.clone());
    assert_eq!(f.entry("新 名前.txt"), pair("-", "R"));

    f.run(GitAction::Discard(vec![f.path("新 名前.txt")]));
    f.accept();
    assert_eq!(f.read("旧 名前.txt"), "一\n二\n三\n");
    assert!(!f.path("新 名前.txt").exists());
    assert_eq!(f.trashed(), ["新 名前.txt"]);
    assert_eq!(f.state.change_count(), 0, "{:?}", f.entries());
}

#[test]
fn switching_does_not_overwrite_ignored_files_and_nested_repositories_survive() {
    let mut f = Fixture::new("ignored");
    f.write(".gitignore", "秘密.env\n");
    f.commit_all("最初");
    f.git(&["switch", "-q", "-c", "other"]);
    f.write("秘密.env", "ブランチの内容\n");
    f.git(&["add", "-f", "秘密.env"]);
    f.git(&["commit", "-q", "-m", "other"]);
    f.git(&["switch", "-q", "main"]);
    f.write("秘密.env", "手元の大事な内容\n");
    f.write("別の/中身.txt", "中\n");
    f.git(&["init", "-q", "別の"]);
    f.open(&f.dir.clone());

    let ctx = f.ctx.clone();
    f.state.start(Op::Switch { name: "other".into(), remote: false }, &ctx);
    f.settle();
    assert_eq!(f.read("秘密.env"), "手元の大事な内容\n");
    // 退避を選んでも、無視しているファイルは退避されないので、切り替えずに残る。
    assert_eq!(f.state.dialog_title(), Some("Cannot Switch"));
    f.accept();
    assert_eq!(f.read("秘密.env"), "手元の大事な内容\n");
    assert!(f.state.branch().unwrap().starts_with("main"));
    assert!(f.path("別の/中身.txt").exists());

    // 「すべて破棄」は、中の別のリポジトリを消さない。
    f.run(GitAction::DiscardAll);
    assert_eq!(f.state.dialog_title(), None, "{:?}", f.entries());
    assert!(f.path("別の/中身.txt").exists());
}

#[test]
fn undo_is_refused_when_another_commit_was_made_meanwhile() {
    let mut f = Fixture::new("undo");
    f.write("a.txt", "1\n");
    f.commit_all("一つ目");
    f.open(&f.dir.clone());
    f.run(GitAction::UndoCommit);
    f.write("a.txt", "2\n");
    f.commit_all("ターミナルで作った二つ目");
    f.accept();
    assert_eq!(f.git(&["rev-list", "--count", "HEAD"]).trim(), "2");
    assert!(f.notices.iter().any(|n| n.contains("changed")), "{:?}", f.notices);
}

/// sh で動くフックを一時リポジトリに置く。
fn hook(f: &Fixture, name: &str, script: &str) {
    f.git(&["config", "core.hooksPath", "hooks"]);
    let hook_path = format!("hooks/{name}");
    f.write(&hook_path, format!("#!/bin/sh\n{script}\n"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(f.path(&hook_path), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    f.write(".git/info/exclude", "hooks/\n");
}

#[test]
fn hooks_in_an_untrusted_repository_run_only_after_confirmation() {
    let mut f = Fixture::new("trust-hook");
    f.state.trust.revoke(&f.dir).unwrap();
    f.write("a.txt", "一\n");
    f.commit_all("最初");
    hook(&f, "pre-commit", "echo ran >> ../ran");
    let marker = f.base.join("ran");
    f.write("a.txt", "二\n");
    f.open(&f.dir.clone());

    f.state.set_message("二回目");
    f.run(GitAction::CommitAll);
    assert_eq!(f.state.dialog_title(), Some("Do you trust this repository?"), "{:?}", f.notices);
    assert!(!marker.exists(), "確認の前にフックが動きました");
    assert_eq!(f.git(&["log", "--format=%s"]).trim(), "最初");

    f.accept();
    assert!(marker.exists(), "{:?}", f.notices);
    assert_eq!(f.git(&["log", "--format=%s", "-1"]).trim(), "二回目");
    // 一度信頼すれば、もう聞かない。
    f.write("a.txt", "三\n");
    f.reload();
    f.state.set_message("三回目");
    f.run(GitAction::CommitAll);
    assert_eq!(f.state.dialog_title(), None);
    assert_eq!(f.git(&["log", "--format=%s", "-1"]).trim(), "三回目");
}

#[test]
fn a_hanging_hook_can_be_cancelled_without_leaving_the_index_locked() {
    let mut f = Fixture::new("cancel");
    f.write("a.txt", "一\n");
    f.commit_all("最初");
    hook(&f, "pre-commit", "echo started > ../started\nsleep 60");
    f.state.trust.grant(&f.dir).unwrap();
    f.write("a.txt", "二\n");
    f.open(&f.dir.clone());

    f.state.set_message("止まる");
    let ctx = f.ctx.clone();
    f.state.run(GitAction::CommitAll, &ctx);
    let started = Instant::now();
    while !f.base.join("started").exists() {
        assert!(started.elapsed() < Duration::from_secs(30), "フックが始まりません");
        std::thread::sleep(Duration::from_millis(20));
    }
    let asked = Instant::now();
    f.state.run(GitAction::Cancel, &ctx);
    f.settle();
    assert!(asked.elapsed() < Duration::from_secs(20), "子のプロセスが残っています");
    assert!(f.notices.iter().any(|n| n.contains("cancelled") || n.contains("Cancelled")), "{:?}", f.notices);
    assert!(!f.path(".git/index.lock").exists());
    assert_eq!(f.git(&["log", "--format=%s"]).trim(), "最初");
    // 次の操作はそのまま使える。
    std::fs::remove_file(f.path("hooks/pre-commit")).unwrap();
    f.state.set_message("やり直し");
    f.run(GitAction::CommitAll);
    assert_eq!(f.git(&["log", "--format=%s", "-1"]).trim(), "やり直し", "{:?}", f.notices);
}

#[test]
fn an_external_commit_cancels_amend_but_keeps_a_typed_draft() {
    let mut f = Fixture::new("amend-head");
    f.write("a.txt", "1\n");
    f.commit_all("最初");
    f.open(&f.dir.clone());
    f.select_amend();
    let target = f.state.panel.amend_target().unwrap().to_owned();
    f.state.panel.message = "下書き".into();
    f.reload();
    assert_eq!(f.state.panel.amend_target(), Some(target.as_str()));

    // 信頼や作者の確認中に、別のプログラムがコミットした場合。
    f.write("a.txt", "2\n");
    f.commit_all("別のコミット");
    f.write("a.txt", "3\n");
    let op = Op::Commit { message: "下書き".into(), amend: Some(target), stage: vec!["a.txt".into()] };
    assert!(matches!(ops::run(&f.dir, &op, fake_trash), Err(Failure::Other(_))));
    assert!(f.git(&["diff", "--cached", "--name-only"]).is_empty());
    assert_eq!(f.git(&["log", "-1", "--format=%s"]).trim(), "別のコミット");
    f.reload();
    assert!(f.state.panel.amend_target().is_none());
    assert_eq!(f.state.panel.message, "下書き");
}

#[test]
fn publishing_pushing_and_pulling_with_a_local_remote() {
    let mut f = Fixture::new("remote");
    f.write("a.txt", "一\n");
    f.write(".gitignore", "secret.env\n");
    f.commit_all("最初");
    let remote = f.base.join("remote.git");
    let plain = |dir: &Path, args: &[&str]| {
        let out = std::process::Command::new("git").current_dir(dir).args(args).env("MSYS", "noglob").output().unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    plain(&f.base, &["init", "-q", "--bare", "remote.git"]);
    plain(&remote, &["symbolic-ref", "HEAD", "refs/heads/main"]);
    f.git(&["remote", "add", "origin", "../remote.git"]);
    f.open(&f.dir.clone());

    // 追跡先がなければ、公開してよいか確かめる。
    f.run(GitAction::Push);
    assert_eq!(f.state.dialog_title(), Some("Publish Branch"), "{:?}", f.notices);
    f.accept();
    assert_eq!(f.snapshot().head.upstream.as_deref(), Some("origin/main"), "{:?}", f.notices);

    // 別の人が送信する。
    plain(&f.base, &["clone", "-q", "remote.git", "other"]);
    let other = f.base.join("other");
    for (name, value) in [("user.name", "別の人"), ("user.email", "other@example.com"), ("core.autocrlf", "false")] {
        plain(&other, &["config", name, value]);
    }
    let send = |file: &str, text: &str, message: &str| {
        std::fs::write(other.join(file), text).unwrap();
        plain(&other, &["add", "-A", "-f"]);
        plain(&other, &["commit", "-q", "-m", message]);
        plain(&other, &["push", "-q"]);
    };
    send("b.txt", "二\n", "相手の一つ目");
    f.select_amend();
    f.run(GitAction::Fetch);
    assert_eq!((f.snapshot().head.ahead, f.snapshot().head.behind), (0, 1), "{:?}", f.notices);
    assert!(f.state.panel.amend_target().is_some());
    assert_eq!(f.state.panel.message, "最初");
    f.run(GitAction::Pull);
    assert_eq!(f.read("b.txt"), "二\n", "{:?}", f.notices);
    assert!(f.state.panel.amend_target().is_none());
    assert!(f.state.panel.message.is_empty());

    // 無視しているファイルは、取り込みで上書きしない。
    f.write("secret.env", "手元の秘密\n");
    send("secret.env", "相手の内容\n", "無視されるはずのファイル");
    f.notices.clear();
    f.run(GitAction::Pull);
    assert_eq!(f.read("secret.env"), "手元の秘密\n", "{:?}", f.notices);
    std::fs::remove_file(f.path("secret.env")).unwrap();
    f.select_amend();
    f.state.panel.message = "手元".into();
    f.run(GitAction::Pull);
    assert!(f.state.panel.amend_target().is_none());
    assert_eq!(f.state.panel.message, "手元");

    // 両方にコミットがあると、送信は断られ、取り込みは併合してよいか確かめる。
    let pulled = f.git(&["rev-parse", "HEAD"]);
    f.write("c.txt", "三\n");
    f.reload();
    f.run(GitAction::CommitAll);
    assert_eq!(f.git(&["rev-parse", "HEAD^"]), pulled, "{:?}", f.notices);
    send("d.txt", "四\n", "相手の二つ目");
    f.reload();
    f.notices.clear();
    f.run(GitAction::Push);
    assert!(f.notices.iter().any(|n| n.contains("Pull them")), "{:?}", f.notices);
    f.run(GitAction::Pull);
    assert_eq!(f.state.dialog_title(), Some("History Has Diverged"), "{:?}", f.notices);
    f.accept();
    assert_eq!(f.read("d.txt"), "四\n", "{:?}", f.notices);
    f.run(GitAction::Push);
    assert_eq!((f.snapshot().head.ahead, f.snapshot().head.behind), (0, 0), "{:?}", f.notices);
    assert!(plain(&remote, &["log", "--format=%s", "main"]).contains("手元"));
}

#[test]
fn a_commit_from_the_history_lists_its_files_and_shows_their_changes() {
    let mut f = Fixture::new("commit-view");
    f.write("古い 名前.txt", "一\n二\n三\n四\n五\n");
    f.commit_all("最初");
    f.git(&["mv", "古い 名前.txt", "新しい 名前.txt"]);
    f.write("新しい 名前.txt", "一\n二\n三\n四\n五\n六\n");
    f.write("追加.txt", "x\n");
    f.commit_all("二回目");
    f.open(&f.dir.clone());

    let ids: Vec<String> = f.snapshot().history.iter().map(|c| c.id.clone()).collect();
    let ctx = f.ctx.clone();
    f.state.toggle_commit(&ctx, &ids[0]);
    f.settle();
    let files = f.state.commit_files[&ids[0]].clone().unwrap().unwrap();
    let got: Vec<_> = files.iter().map(|x| (x.rel.as_str(), x.status, x.orig.as_deref())).collect();
    assert_eq!(
        got,
        [("新しい 名前.txt", FileStatus::Renamed, Some("古い 名前.txt")), ("追加.txt", FileStatus::Added, None)]
    );
    // 最初のコミットには親がない。
    f.state.toggle_commit(&ctx, &ids[1]);
    f.settle();
    assert_eq!(f.state.commit_files[&ids[1]].clone().unwrap().unwrap().len(), 1);

    let source = Source::Commit { id: ids[0].clone(), orig: files[0].orig.clone() };
    let mut view = f.state.diff_view(&f.path("新しい 名前.txt"), source);
    assert!(view.title().contains(&ids[0][..7]));
    let theme = crate::theme::Theme::dark();
    let mut texts = String::new();
    for _ in 0..200 {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 600.0))),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            view.ui(ui, &theme, &f.state, 14.0);
        });
        output.textures_delta.clear();
        texts = output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_owned()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        if texts.contains('六') {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(texts.contains('六') && texts.contains("Parent Commit"), "{texts}");

    // ソース管理の画面で、開いたコミットの下にファイルが並ぶ。
    f.state.toggle_commit(&ctx, &ids[1]);
    f.state.toggle_commit(&ctx, &ids[0]);
    let mut shown = Vec::new();
    for _ in 0..3 {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(320.0, 700.0))),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            f.state.sidebar_ui(ui, &theme);
        });
        output.textures_delta.clear();
        shown = output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_owned()),
                _ => None,
            })
            .collect();
    }
    assert!(shown.iter().any(|t| t.starts_with("追加.txt")), "{shown:?}");
    assert!(shown.iter().any(|t| t.starts_with("新しい 名前.txt")), "{shown:?}");
}

#[test]
fn hook_folders_that_checkout_can_fill_and_disguised_hook_names_need_confirmation() {
    let f = Fixture::new("hook-later");
    f.write("a.txt", "一\n");
    f.commit_all("最初");
    let programs = |f: &Fixture| exec::repo_programs(&f.dir).unwrap();
    assert!(programs(&f).is_empty(), "{:?}", programs(&f));
    // 今はフォルダーがなくても、切り替えや取り込みで現れる。
    f.git(&["config", "core.hooksPath", ".githooks"]);
    assert_eq!(programs(&f), ["core.hooksPath = .githooks"]);
    f.git(&["config", "core.hooksPath", "/dev/null"]);
    assert!(programs(&f).is_empty());
    // Windows では大文字のフック名も実行される。
    f.git(&["config", "--unset", "core.hooksPath"]);
    f.write(".git/hooks/Pre-Commit.EXE", "x");
    assert_eq!(programs(&f).len(), 1, "{:?}", programs(&f));
}

#[test]
fn crafted_branch_names_are_not_read_as_push_options() {
    let f = Fixture::new("push-inject");
    f.write("a.txt", "一\n");
    f.commit_all("最初");
    f.git(&["init", "-q", "--bare", "../remote.git"]);
    f.git(&["remote", "add", "origin", "../remote.git"]);
    f.git(&["push", "-q", "origin", "main", "main:+main"]);

    // "+" 始まりのブランチの公開は、main の強制の送信にならない。
    f.git(&["switch", "-q", "-c", "+main"]);
    f.git(&["commit", "-q", "--amend", "-m", "書き換え"]);
    let before = f.git(&["ls-remote", "origin", "refs/heads/main"]);
    let Err(Failure::Publish(target)) = ops::run(&f.dir, &Op::Push, fake_trash) else { panic!("expected publish confirmation") };
    let _ = ops::run(&f.dir, &Op::Publish(target.clone()), fake_trash);
    assert_eq!(f.git(&["ls-remote", "origin", "refs/heads/main"]), before);

    f.write(".git/HEAD", "ref: refs/heads/--receive-pack=evil\n");
    let result = ops::run(&f.dir, &Op::Publish(target), fake_trash);
    assert!(matches!(&result, Err(Failure::Other(e)) if e.contains("not valid")), "{result:?}");
}

#[test]
fn publish_confirmation_is_bound_to_branch_head_and_remote() {
    let f = Fixture::new("publish-review");
    f.write("note.txt", "first");
    f.commit_all("first");
    f.git(&["remote", "add", "origin", "../one.git"]);
    let review = || match ops::run(&f.dir, &Op::Push, fake_trash) {
        Err(Failure::Publish(target)) => target,
        other => panic!("expected confirmation, got {other:?}"),
    };
    let cancelled = |target| {
        assert!(matches!(ops::run(&f.dir, &Op::Publish(target), fake_trash),
            Err(Failure::Other(reason)) if reason == t("Operation cancelled")));
    };
    let first = review();
    f.git(&["switch", "-q", "-c", "topic"]);
    cancelled(first);
    let second = review();
    f.write("note.txt", "second");
    f.commit_all("second");
    cancelled(second);
    let third = review();
    f.git(&["remote", "set-url", "--push", "origin", "../two.git"]);
    cancelled(third);
}

#[test]
fn pulling_does_not_abort_a_rebase_started_elsewhere() {
    let f = Fixture::new("rebasing");
    f.write("a.txt", "一\n");
    f.commit_all("最初");
    f.git(&["init", "-q", "--bare", "../remote.git"]);
    f.git(&["remote", "add", "origin", "../remote.git"]);
    f.git(&["push", "-q", "-u", "origin", "main"]);
    // 送信先と手元の両方を進める。
    f.git(&["switch", "-q", "-c", "other"]);
    f.write("b.txt", "相手\n");
    f.commit_all("相手");
    f.git(&["push", "-q", "origin", "other:main"]);
    f.git(&["switch", "-q", "main"]);
    f.write("c.txt", "手元\n");
    f.commit_all("手元");
    f.git(&["config", "pull.rebase", "true"]);
    f.write(".git/rebase-merge/head-name", "refs/heads/other\n");

    let result = ops::run(&f.dir, &Op::Pull { merge: false }, fake_trash);
    assert!(matches!(&result, Err(Failure::Other(e)) if e.contains("already in progress")), "{result:?}");
    assert!(f.path(".git/rebase-merge/head-name").exists());
}

#[test]
fn selected_git_entries_prefer_exact_spelling_even_when_filtered() {
    let entry = |rel: &str, work| Entry { rel: rel.into(), orig: None, index: None, work, submodule: false };
    let entries = [entry("File.rs", None), entry("file.rs", Some(FileStatus::Modified)), entry("folder/", Some(FileStatus::Added))];
    let select = |names: &[&str]| {
        let wanted = names.iter().map(|p| p.to_string()).collect();
        chosen_entries(Path::new("."), &entries, &wanted, |e| e.work.is_some()).into_iter().map(|e| e.rel.as_str()).collect::<Vec<_>>()
    };
    assert_eq!(select(&["File.rs", "folder"]), vec!["folder/"]);
    assert_eq!(select(&["file.rs", "file.rs"]), vec!["file.rs"]);
    if cfg!(windows) {
        assert!(select(&["FILE.RS"]).is_empty(), "unknown/ambiguous alias must not select another entry");
    }
}

#[test]
fn diff_blob_budget_preserves_missing_empty_and_exact_limit() {
    let f = Fixture::new("diff-blob-budget");
    f.write("full.txt", b"12345");
    f.write("empty.txt", b"");
    f.commit_all("sizes");
    let specs = [":missing.txt", ":empty.txt", "HEAD:full.txt", "HEAD^{tree}"].map(str::to_owned);
    assert!(matches!(exec::bounded_blobs(&f.dir, &specs, 4).unwrap(), exec::BlobBatch::TooLarge));
    let exec::BlobBatch::Ready(blobs) = exec::bounded_blobs(&f.dir, &specs, 5).unwrap() else { panic!("exact limit refused") };
    assert_eq!(blobs, vec![None, Some(vec![]), Some(b"12345".to_vec()), None]);
}

#[test]
fn partial_stage_and_unstage_preserve_the_bom_on_leading_hunks() {
    let f = Fixture::new("hunk-bom");
    for (before, after, old, new, seen) in [
        ("one\r\ntwo\r\n", "zero\r\none\r\ntwo\r\n", 0..0, 0..1, ("", "zero")),
        ("zero\r\none\r\ntwo\r\n", "one\r\ntwo\r\n", 0..1, 0..0, ("zero", "")),
        ("", "zero", 0..0, 0..1, ("", "zero")),
        ("zero", "", 0..1, 0..0, ("zero", "")),
    ] {
        let (before, after) = (format!("\u{feff}{before}"), format!("\u{feff}{after}"));
        f.write("bom.txt", &before);
        f.commit_all("before");
        f.write("bom.txt", &after);
        for (stage, expected) in [(true, &after), (false, &before)] {
            let op = Op::Hunk {
                rel: "bom.txt".into(), orig: None, old: old.clone(), new: new.clone(),
                seen: (seen.0.into(), seen.1.into()), stage,
            };
            ops::run(&f.dir, &op, fake_trash).unwrap();
            assert_eq!(exec::read(&f.dir, &["show", ":bom.txt"]).unwrap(), expected.as_bytes());
            assert_eq!(std::fs::read(f.path("bom.txt")).unwrap(), after.as_bytes());
        }
    }
}

#[test]
fn hunks_are_not_spliced_across_encodings() {
    let f = Fixture::new("hunk-encoding");
    let text = "一\n二\n三\n四\n五\n六\n七\n八\n";
    let sjis = encoding_rs::SHIFT_JIS.encode(text).0.into_owned();
    f.write("a.txt", &sjis);
    f.commit_all("最初");
    f.write("a.txt", text.replace("二", "弐"));
    let op = Op::Hunk {
        rel: "a.txt".into(),
        orig: None,
        old: 1..2,
        new: 1..2,
        seen: ("二".into(), "弐".into()),
        stage: true,
    };
    let result = ops::run(&f.dir, &op, fake_trash);
    assert!(matches!(&result, Err(Failure::Other(e)) if e.contains("encoding differs")), "{result:?}");
    assert!(f.git(&["diff", "--cached", "--name-only"]).is_empty());

    let compatible = |a: &[u8], b: &[u8]| ops::decode_diff(a, b).is_some_and(|pair| pair.compatible);
    assert!(compatible(b"a\n", "あ\n".as_bytes()));
    assert!(compatible(b"a\n", &sjis));
    assert!(!compatible(b"a\n", "\u{feff}a\n".as_bytes()));
    assert!(!compatible(b"a\0", b"a\n"));
}

#[test]
fn rebasing_pull_does_not_overwrite_ignored_files() {
    let f = Fixture::new("rebase-ignored");
    f.write(".gitignore", "secret.env\n");
    f.commit_all("最初");
    f.git(&["init", "-q", "--bare", "../remote.git"]);
    f.git(&["remote", "add", "origin", "../remote.git"]);
    f.git(&["push", "-q", "-u", "origin", "main"]);
    f.git(&["switch", "-q", "-c", "other"]);
    f.write("secret.env", "相手\n");
    f.git(&["add", "-f", "secret.env"]);
    f.git(&["commit", "-q", "-m", "相手"]);
    f.git(&["push", "-q", "origin", "other:main"]);
    f.git(&["switch", "-q", "main"]);
    f.write("c.txt", "手元\n");
    f.commit_all("手元");
    f.git(&["config", "pull.rebase", "TRUE"]);
    f.write("secret.env", "手元の秘密\n");

    let result = ops::run(&f.dir, &Op::Pull { merge: false }, fake_trash);
    assert!(matches!(&result, Err(Failure::UntrackedCollision(Some(path))) if path == "secret.env"), "{result:?}");
    assert_eq!(f.read("secret.env"), "手元の秘密\n");
    // 重ならなければ、そのまま載せ替える。
    std::fs::remove_file(f.path("secret.env")).unwrap();
    ops::run(&f.dir, &Op::Pull { merge: false }, fake_trash).unwrap();
    assert_eq!(f.read("secret.env"), "相手\n");
}

#[test]
fn a_linked_work_tree_has_its_own_git_folder() {
    let f = Fixture::new("linked");
    // git の版によってパスの書き方が違うので、`.git` ファイルは自分で書く。
    f.write("../linked/.git", "gitdir: ../main/.git/worktrees/linked\n");
    let linked = f.base.join("linked");
    assert_eq!(super::exec::own_git_dir(&linked), Some(linked.join("../main/.git/worktrees/linked")));
    assert_eq!(super::exec::own_git_dir(&f.dir), Some(f.dir.join(".git")));
}

#[test]
fn divergent_merge_pull_keeps_ignored_files() {
    let f = Fixture::new("merge-ignored");
    f.write(".gitignore", "secret.env\n");
    f.commit_all("initial");
    f.git(&["init", "-q", "--bare", "../remote.git"]);
    f.git(&["remote", "add", "origin", "../remote.git"]);
    f.git(&["push", "-q", "-u", "origin", "main"]);
    f.git(&["switch", "-q", "-c", "other"]);
    f.write("secret.env", "remote secret\n");
    f.git(&["add", "-f", "secret.env"]);
    f.git(&["commit", "-q", "-m", "remote"]);
    f.git(&["push", "-q", "origin", "other:main"]);
    f.git(&["switch", "-q", "main"]);
    f.write("local.txt", "local\n");
    f.commit_all("local");
    f.write("secret.env", "private\n");
    f.git(&["config", "pull.rebase", "false"]);
    let head = f.git(&["rev-parse", "HEAD"]);
    assert!(matches!(ops::run(&f.dir, &Op::Pull { merge: false }, fake_trash), Err(Failure::Diverged)));
    let result = ops::run(&f.dir, &Op::Pull { merge: true }, fake_trash);
    assert!(matches!(&result, Err(Failure::UntrackedCollision(Some(path))) if path == "secret.env"), "{result:?}");
    assert_eq!(f.read("secret.env"), "private\n");
    assert_eq!(f.read("local.txt"), "local\n");
    assert_eq!(f.git(&["rev-parse", "HEAD"]), head);
    assert!(!f.path(".git/MERGE_HEAD").exists());
    assert!(f.git(&["diff", "--cached", "--name-only"]).is_empty());
    // When no private file would be overwritten, the merge works normally.
    std::fs::remove_file(f.path("secret.env")).unwrap();
    ops::run(&f.dir, &Op::Pull { merge: true }, fake_trash).unwrap();
    assert_eq!(f.read("secret.env"), "remote secret\n");
    assert_eq!(f.read("local.txt"), "local\n");
}

#[cfg(target_os = "macos")]
#[test]
fn diverged_rebase_allows_case_only_tracked_rename_without_overwrite() {
    let f = Fixture::new("rebase-case");
    f.write("Foo.txt", "same\n");
    f.commit_all("initial");
    // The reported issue concerns case-insensitive filesystems; do not
    // assume all APFS volumes use this policy.
    if !f.path("foo.txt").exists() { return; }
    f.git(&["init", "-q", "--bare", "../remote.git"]);
    f.git(&["remote", "add", "origin", "../remote.git"]);
    f.git(&["push", "-q", "-u", "origin", "main"]);
    f.git(&["switch", "-q", "-c", "other"]);
    f.git(&["mv", "Foo.txt", "temp.txt"]);
    f.git(&["mv", "temp.txt", "foo.txt"]);
    f.git(&["commit", "-q", "-m", "case-only rename"]);
    f.git(&["push", "-q", "origin", "other:main"]);
    f.git(&["switch", "-q", "main"]);
    // Restore the exact old entry name if Git kept the case-insensitive alias.
    if std::fs::read_dir(&f.dir).unwrap().flatten().any(|e| e.file_name() == "foo.txt") {
        std::fs::rename(f.path("foo.txt"), f.path("temp.txt")).unwrap();
        std::fs::rename(f.path("temp.txt"), f.path("Foo.txt")).unwrap();
    }
    f.write("local.txt", "local\n");
    f.commit_all("local");
    f.git(&["config", "pull.rebase", "true"]);
    ops::run(&f.dir, &Op::Pull { merge: false }, fake_trash).unwrap();
    assert!(f.git(&["ls-files"]).lines().any(|p| p == "foo.txt"));
    assert_eq!(f.read("local.txt"), "local\n");
    assert_eq!(f.read("foo.txt"), "same\n");
}

#[test]
fn undo_commit_keeps_an_existing_draft() {
    let mut f = Fixture::new("undo-draft");
    f.write("a.txt", "a\n");
    f.commit_all("initial");
    f.write("a.txt", "b\n");
    f.commit_all("previous");
    f.open(&f.dir.clone());
    f.state.panel.message = "new draft".into();
    f.run(GitAction::UndoCommit);
    f.accept();
    assert_eq!(f.state.panel.message, "new draft");
    assert_eq!(f.snapshot().history.len(), 1);
    assert_eq!(f.entry("a.txt"), pair("M", "-"));
}

#[test]
fn history_and_undo_use_utf8_despite_log_encoding_config() {
    let mut f = Fixture::new("history-encoding");
    f.write("a.txt", "a\n");
    f.commit_all("最初");
    f.git(&["config", "i18n.logOutputEncoding", "CP932"]);
    f.git(&["config", "i18n.commitEncoding", "CP932"]);
    f.open(&f.dir.clone());
    assert_eq!(f.snapshot().history[0].subject, "最初");
    f.write("a.txt", "b\n");
    f.reload();
    f.state.panel.message = "日本語のコミット".into();
    f.run(GitAction::CommitAll);
    assert_eq!(f.snapshot().history[0].subject, "日本語のコミット");
    assert_eq!(f.git(&["log", "-1", "--encoding=UTF-8", "--format=%B"]).trim(), "日本語のコミット");
    f.run(GitAction::UndoCommit);
    f.accept();
    assert_eq!(f.state.panel.message, "日本語のコミット");
}

#[test]
fn watcher_failure_falls_back_to_periodic_status_refresh() {
    let mut f = Fixture::new("watch-fallback");
    f.write("a.txt", "a\n");
    f.commit_all("first");
    f.open(&f.dir.clone());
    // Model a failed subscription (e.g. inaccessible descendant or watch
    // limit) without requiring privileged changes to the host.
    f.state.watch = None;
    f.state.watch_tried = true;
    f.state.last_read = Some(Instant::now() - WATCH_FALLBACK_INTERVAL);
    f.write("a.txt", "b\n");
    f.commit_all("second");
    let ctx = f.ctx.clone();
    f.state.poll_watch(&ctx);
    f.settle();
    assert_eq!(f.snapshot().history[0].subject, "second");
}

#[test]
fn inferred_directory_rename_does_not_overwrite_private_destination() {
    let f = Fixture::new("merge-dir-ignored");
    f.write(".gitignore", "new/secret.env\nlocal-cache\n");
    f.write("old/a.txt", "one\n");
    f.commit_all("initial");
    f.git(&["init", "-q", "--bare", "../remote.git"]);
    f.git(&["remote", "add", "origin", "../remote.git"]);
    f.git(&["push", "-q", "-u", "origin", "main"]);
    f.git(&["switch", "-q", "-c", "other"]);
    f.write("old/secret.env", "remote\n");
    f.commit_all("new upstream file");
    f.git(&["push", "-q", "origin", "other:main"]);
    f.git(&["switch", "-q", "main"]);
    std::fs::create_dir_all(f.path("new")).unwrap();
    f.git(&["mv", "old/a.txt", "new/a.txt"]);
    f.commit_all("rename directory");
    f.git(&["config", "merge.directoryRenames", "true"]);
    f.write("new/secret.env", "private\n");
    f.write("local-cache", "untouched\n");
    let head = f.git(&["rev-parse", "HEAD"]);
    let result = ops::run(&f.dir, &Op::Pull { merge: true }, fake_trash);
    assert!(matches!(&result, Err(Failure::UntrackedCollision(Some(path))) if path == "new/secret.env"), "{result:?}");
    assert_eq!(f.read("new/secret.env"), "private\n");
    assert_eq!(f.git(&["rev-parse", "HEAD"]), head);
    assert!(!f.path(".git/MERGE_HEAD").exists());
    std::fs::remove_file(f.path("new/secret.env")).unwrap();
    // An unrelated ignored file is not a collision.
    ops::run(&f.dir, &Op::Pull { merge: true }, fake_trash).unwrap();
    assert_eq!(f.read("local-cache"), "untouched\n");
    assert_eq!(f.read("new/secret.env"), "remote\n");
}

#[test]
fn rebase_checks_paths_written_by_intermediate_commits() {
    let f = Fixture::new("rebase-transient-ignored");
    f.write(".gitignore", "transient.env\n");
    f.write("base.txt", "base\n");
    f.commit_all("initial");
    f.git(&["init", "-q", "--bare", "../remote.git"]);
    f.git(&["remote", "add", "origin", "../remote.git"]);
    f.git(&["push", "-q", "-u", "origin", "main"]);
    f.git(&["switch", "-q", "-c", "other"]);
    f.write("upstream.txt", "remote\n");
    f.commit_all("upstream");
    f.git(&["push", "-q", "origin", "other:main"]);
    f.git(&["switch", "-q", "main"]);
    f.write("transient.env", "temporary tracked data\n");
    f.git(&["add", "-f", "transient.env"]);
    f.git(&["commit", "-q", "-m", "temporary file"]);
    f.git(&["rm", "transient.env"]);
    f.commit_all("remove temporary file");
    f.write("transient.env", "ignored private data\n");
    f.git(&["config", "pull.rebase", "true"]);
    let head = f.git(&["rev-parse", "HEAD"]);
    let result = ops::run(&f.dir, &Op::Pull { merge: false }, fake_trash);
    assert!(matches!(&result, Err(Failure::UntrackedCollision(Some(path))) if path == "transient.env"), "{result:?}");
    assert_eq!(f.git(&["rev-parse", "HEAD"]), head);
    assert_eq!(f.read("transient.env"), "ignored private data\n");
    std::fs::remove_file(f.path("transient.env")).unwrap();
    ops::run(&f.dir, &Op::Pull { merge: false }, fake_trash).unwrap();
    assert!(!f.path("transient.env").exists());
    assert_eq!(f.read("upstream.txt"), "remote\n");
}

#[test]
fn explorer_ignored_decoration_is_separate_from_clean_tracked_status_and_refresh() {
    let mut f = Fixture::new("explorer-ignored");
    f.write(".gitignore", "*.ignore-me\n");
    f.write("hide.ignore-me", "ignored");
    f.write("tracked.ignore-me", "tracked");
    f.git(&["add", "-f", "--", "tracked.ignore-me"]);
    f.commit_all("initial");
    f.open(&f.dir.clone());
    let hidden = f.path("hide.ignore-me");
    let tracked = f.path("tracked.ignore-me");
    let start = Instant::now();
    loop {
        let ctx = f.ctx.clone();
        f.state.poll(&ctx);
        f.state.prepare_explorer_ignores([hidden.as_path(), tracked.as_path()], &ctx);
        if f.state.explorer_ignored(&hidden) { break; }
        assert!(start.elapsed() < Duration::from_secs(10), "Explorer ignore worker did not resolve");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!f.state.explorer_ignored(&tracked));
    assert_eq!(f.state.status_of(&hidden), None);
    assert_eq!(f.state.status_of(&tracked), None);
    assert_eq!(f.state.change_count(), 0);

    f.write(".gitignore", "*.ignore-me\n!hide.ignore-me\n");
    f.state.refresh(&f.ctx);
    assert!(f.state.explorer_ignored(&hidden), "old visual mark survives same-repo refresh");
    f.settle();
    assert_eq!(f.state.status_of(&hidden), Some(FileStatus::Untracked));
    let start = Instant::now();
    loop {
        let ctx = f.ctx.clone();
        f.state.poll(&ctx);
        f.state.prepare_explorer_ignores([hidden.as_path(), tracked.as_path()], &ctx);
        if !f.state.explorer_ignored(&hidden) { break; }
        assert!(start.elapsed() < Duration::from_secs(10), "real negation did not clear cache");
        std::thread::sleep(Duration::from_millis(10));
    }
    f.state.set_root(None);
    assert!(!f.state.explorer_ignored(&hidden));
}

#[test]
fn author_retry_does_not_restage_deleted_path_or_newer_work() {
    let mut f = Fixture::new("author-retry-delete");
    f.write("deleted.txt", "old");
    f.write("other.txt", "before");
    f.commit_all("initial");
    f.git(&["config", "user.name", ""]);
    f.git(&["config", "user.email", ""]);
    std::fs::remove_file(f.path("deleted.txt")).unwrap();
    f.open(&f.dir.clone());
    f.state.panel.message = "deletion".into();
    f.run(GitAction::CommitAll);
    let Some(dialogs::Dialog::Identity { then, binding, .. }) = f.state.dialog.take() else {
        panic!("author dialog not presented");
    };
    assert!(matches!(&*then, Op::Commit { stage, .. } if stage.is_empty()));
    f.write("other.txt", "later unsaved in Git");
    f.state.start(Op::Identity { name: "Author".into(), email: "author@example.invalid".into(), then, binding }, &f.ctx);
    f.settle();
    assert_eq!(f.snapshot().history[0].subject, "deletion");
    assert!(f.git(&["ls-files", "deleted.txt"]).is_empty());
    assert_eq!(f.entry("other.txt"), pair("-", "M"));
    f.git(&["config", "user.name", ""]);
    f.git(&["config", "user.email", ""]);
    f.state.panel.message = "next".into();
    f.run(GitAction::CommitAll);
    let Some(dialogs::Dialog::Identity { then, binding, .. }) = f.state.dialog.take() else {
        panic!("second author dialog not presented");
    };
    f.git(&["switch", "-q", "-c", "other"]);
    let head = f.git(&["rev-parse", "HEAD"]);
    f.state.start(Op::Identity { name: "Author".into(), email: "author@example.invalid".into(), then, binding }, &f.ctx);
    f.settle();
    assert_eq!(f.git(&["rev-parse", "HEAD"]), head, "never commit to a different branch");
    assert!(f.notices.iter().any(|n| n.contains("Operation cancelled")));
}

#[test]
fn intent_to_add_work_rename_stages_both_paths_for_every_action() {
    for action in ["row", "all", "commit"] {
        let mut f = Fixture::new(&format!("stage-rename-{action}"));
        f.write("old.txt", "same content\n");
        f.commit_all("initial");
        std::fs::rename(f.path("old.txt"), f.path("new.txt")).unwrap();
        f.git(&["add", "-N", "new.txt"]);
        f.open(&f.dir.clone());
        assert!(f.snapshot().entries.iter().any(|e| e.work == Some(FileStatus::Renamed) && e.orig.as_deref() == Some("old.txt")));
        match action {
            "row" => f.run(GitAction::Stage(vec![f.path("new.txt")])),
            "all" => f.run(GitAction::StageAll),
            _ => {
                f.state.panel.message = "rename".to_owned();
                f.run(GitAction::CommitAll);
            }
        }
        assert_eq!(f.git(&["ls-files"]).trim(), "new.txt");
        assert!(f.snapshot().entries.iter().all(|e| e.work.is_none()));
    }
}

#[test]
fn submodule_discard_command_reports_no_applicable_changes() {
    let mut f = Fixture::new("submodule-ui");
    let dep = Fixture::new("submodule-dep");
    dep.write("file.txt", "initial");
    dep.commit_all("dep");
    f.git(&["-c", "protocol.file.allow=always", "submodule", "add", dep.dir.to_str().unwrap(), "module"]);
    f.commit_all("initial");
    f.write("module/file.txt", "changed");
    f.open(&f.dir.clone());
    assert!(f.snapshot().entries.iter().any(|e| e.rel == "module" && e.submodule && e.work.is_some()));
    let actions = f.state.command("git.discardFile", Some(&f.path("module")), &f.ctx);
    assert!(actions.iter().any(|a| matches!(a, AppAction::Notify(n) if n.contains("no applicable changes"))));
    assert_eq!(f.read("module/file.txt"), "changed");
}

#[test]
fn marker_cache_releases_closed_entries_and_rejects_old_worker_results() {
    let mut state = GitState::default();
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("file.txt");
    std::fs::write(&path, "old").unwrap();
    let key = status::key(&path);
    let marker = marker_for_key(&mut state.markers, &mut state.marker_clock, &key);
    let old_incarnation = marker.incarnation;
    marker.base = Some(Arc::from("old"));
    marker.markers = Arc::from([LineMarker { start: 1, end: 1, kind: MarkerKind::Modified }]);
    let weak_base = Arc::downgrade(marker.base.as_ref().unwrap());
    let weak_markers = Arc::downgrade(&marker.markers);
    state.forget_line_markers(&path);
    assert!(weak_base.upgrade().is_none());
    assert!(weak_markers.upgrade().is_none());
    assert!(state.markers.is_empty());
    let marker = marker_for_key(&mut state.markers, &mut state.marker_clock, &key);
    let incarnation = marker.incarnation;
    assert_ne!(incarnation, old_incarnation);
    marker.loading = true;
    marker.computing = true;
    let ctx = egui::Context::default();
    let mut actions = Vec::new();
    let generation = state.generation;
    state.receive(Msg::Base { generation, key: key.clone(), incarnation: old_incarnation, text: Some(Arc::from("stale")) }, &ctx, &mut actions);
    state.receive(Msg::Markers { generation, key: key.clone(), incarnation: old_incarnation, version: (1, 1), markers: Arc::from([LineMarker { start: 1, end: 1, kind: MarkerKind::Modified }]) }, &ctx, &mut actions);
    assert!(state.markers[&key].base.is_none());
    assert!(state.markers[&key].markers.is_empty());
    assert!(state.markers[&key].loading && state.markers[&key].computing);
    state.receive(Msg::Base { generation, key: key.clone(), incarnation, text: Some(Arc::from("fresh")) }, &ctx, &mut actions);
    state.receive(Msg::Markers { generation, key: key.clone(), incarnation, version: (2, 1), markers: Arc::from([LineMarker { start: 2, end: 2, kind: MarkerKind::Modified }]) }, &ctx, &mut actions);
    assert_eq!(state.markers[&key].base.as_deref(), Some("fresh"));
    assert_eq!(state.markers[&key].markers[0].start, 2);
    assert!(!state.markers[&key].loading && !state.markers[&key].computing);
}

#[test]
fn marker_cache_is_bounded_and_keeps_recent_entries() {
    let mut state = GitState::default();
    for i in 0..MAX_MARKER_FILES {
        marker_for_key(&mut state.markers, &mut state.marker_clock, &format!("file-{i}"));
    }
    marker_for_key(&mut state.markers, &mut state.marker_clock, "file-0");
    marker_for_key(&mut state.markers, &mut state.marker_clock, "another");
    assert_eq!(state.markers.len(), MAX_MARKER_FILES);
    assert!(state.markers.contains_key("file-0"));
    assert!(!state.markers.contains_key("file-1"));
    assert!(state.markers.contains_key("another"));
}


#[test]
fn generic_undo_refuses_a_merge_commit_and_keeps_worktree_and_index() {
    let mut f = Fixture::new("undo-merge");
    f.write("base.txt", "base\n");
    f.commit_all("base");
    f.git(&["switch", "-c", "topic"]);
    f.write("topic.txt", "topic\n");
    f.commit_all("topic");
    f.git(&["switch", "main"]);
    f.write("main.txt", "main\n");
    f.commit_all("main");
    f.git(&["merge", "--no-ff", "-m", "merge", "topic"]);
    let head = f.git(&["rev-parse", "HEAD"]);
    let index = f.git(&["ls-files", "--stage"]);
    let parents = f.git(&["rev-list", "--parents", "-n", "1", "HEAD"]);
    assert_eq!(parents.split_whitespace().count(), 3);
    f.open(&f.dir.clone());
    f.run(GitAction::UndoCommit);
    f.accept();
    assert_eq!(f.git(&["rev-parse", "HEAD"]), head);
    assert_eq!(f.git(&["ls-files", "--stage"]), index);
    assert_eq!(f.read("topic.txt"), "topic\n");
    assert_eq!(f.read("main.txt"), "main\n");
    assert_eq!(f.state.change_count(), 0);
    assert!(f.notices.iter().any(|message| message.contains("merge commit")), "{:?}", f.notices);
}

#[test]
fn failed_switch_with_no_new_stash_keeps_preexisting_stash_unapplied() {
    let mut f = Fixture::new("stash-no-new");
    f.write("file.txt", "base\n");
    f.commit_all("base");
    f.write("file.txt", "previous stash\n");
    f.git(&["stash", "push", "-m", "previous"]);
    let stash = f.git(&["rev-parse", "refs/stash"]);
    f.open(&f.dir.clone());
    let ctx = f.ctx.clone();
    f.state.start(Op::StashAndSwitch { name: "missing-branch".into(), remote: false }, &ctx);
    f.settle();
    assert_eq!(f.snapshot().head.name, "main");
    assert_eq!(f.snapshot().stashes, 1);
    assert_eq!(f.git(&["rev-parse", "refs/stash"]), stash);
    assert_eq!(f.read("file.txt"), "base\n");
    assert_eq!(f.state.change_count(), 0);
}


#[test]
fn failed_switch_restores_exact_new_stash_and_keeps_older_backup() {
    let mut f = Fixture::new("stash-failed-exact");
    f.write("file.txt", "base\n");
    f.commit_all("base");
    f.write("file.txt", "older stash\n");
    f.git(&["stash", "push", "-m", "older"]);
    let older = f.git(&["rev-parse", "refs/stash"]);
    f.write("file.txt", "new staged\n");
    f.git(&["add", "file.txt"]);
    f.write("note.txt", "new untracked\n");
    f.open(&f.dir.clone());
    let ctx = f.ctx.clone();
    f.state.start(Op::StashAndSwitch { name: "missing-branch".into(), remote: false }, &ctx);
    f.settle();
    assert_eq!(f.snapshot().head.name, "main");
    assert_eq!(f.snapshot().stashes, 2);
    assert_eq!(f.git(&["rev-parse", "stash@{1}"]), older);
    assert_eq!(f.read("file.txt"), "new staged\n");
    assert_eq!(f.read("note.txt"), "new untracked\n");
    assert_eq!(f.entry("file.txt"), pair("M", "-"));
    assert_eq!(f.entry("note.txt"), pair("-", "U"));
}
