//! リポジトリの状態の読み取り。別スレッドで呼ぶ。
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

use super::{FileStatus, exec};
use crate::i18n::t;
use crate::trust::Trust;

/// 1 つのファイルの状態。`rel` はリポジトリの先頭からの "/" 区切りのパス。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub rel: String,
    /// 名前を変えた場合の元の名前。
    pub orig: Option<String>,
    /// ステージされている変更。
    pub index: Option<FileStatus>,
    /// まだステージしていない変更。
    pub work: Option<FileStatus>,
    pub submodule: bool,
}

#[derive(Default, Debug)]
pub struct Head {
    /// ブランチ名。どのブランチにもいなければコミットの短い番号。
    pub name: String,
    pub detached: bool,
    /// まだ 1 つもコミットがない。
    pub unborn: bool,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
}

#[derive(Clone, Debug)]
pub struct Branch {
    /// "main" や "origin/main"。
    pub name: String,
    pub remote: bool,
    pub current: bool,
}

#[derive(Clone, Debug)]
pub struct Commit {
    pub short: String,
    pub id: String,
    pub author: String,
    /// UNIX 時刻(秒)。
    pub time: i64,
    /// このコミットを指すブランチやタグ。
    pub refs: Vec<String>,
    pub subject: String,
    /// 本文を含むメッセージの全体。
    pub message: String,
}

#[derive(Default, Debug)]
pub struct Snapshot {
    /// 作業ツリーの先頭。
    pub top: PathBuf,
    pub(super) opened: PathBuf,
    pub(super) canonical_opened: PathBuf,
    pub(super) git_dir: Vec<u8>,
    pub head: Head,
    pub entries: Vec<Entry>,
    /// ファイルとフォルダーの状態。キーは `key`。
    pub marks: HashMap<String, FileStatus>,
    pub branches: Vec<Branch>,
    pub history: Vec<Commit>,
    pub stashes: usize,
    /// 送受信の相手(リモート)がある。
    pub remotes: bool,
    /// マージの途中なら、用意されたコミットメッセージ。
    pub merging: Option<String>,
}

impl Snapshot {
    /// Map the selected workspace alias, not the leaf: missing files and tracked symlinks remain selectable.
    pub(super) fn mapped<'a>(&self, path: &'a Path) -> std::borrow::Cow<'a, Path> {
        if self.opened != self.canonical_opened
            && let Ok(rel) = path.strip_prefix(&self.opened)
        {
            return std::borrow::Cow::Owned(self.canonical_opened.join(rel));
        }
        std::borrow::Cow::Borrowed(path)
    }

    pub(super) fn relative(&self, path: &Path) -> Option<String> {
        super::relative(&self.top, &self.mapped(path))
    }

    /// `mapped` の逆。git の操作に使う実体の場所を、フォルダーを開いたときの名前に直す。
    /// エディターで開くときはこちらを使う。実体の名前のままだと、リンクや割り当てドライブで
    /// 開いたフォルダーでは、名前の変更や削除にタブが付いてこない。
    pub(super) fn as_opened(&self, path: PathBuf) -> PathBuf {
        if self.opened != self.canonical_opened
            && let Ok(rel) = path.strip_prefix(&self.canonical_opened)
        {
            return self.opened.join(rel);
        }
        path
    }

    /// 修正の対象を特定できないときと、マージの途中では、修正を選べない。
    pub(super) fn amendable_head(&self) -> Option<&Commit> {
        self.history.first().filter(|_| !self.head.unborn && self.merging.is_none())
    }
}

/// リポジトリでなければ None。
pub type Load = Option<Box<Snapshot>>;

/// Windows では大文字と小文字を区別せずに探す。
#[cfg(windows)]
pub(crate) use crate::lsp::resolved_path_key as key;

#[cfg(unix)]
pub(crate) use crate::platform::vcs_lsp::native_path_key as key;

/// Use the same native, canonical location for Git discovery and operation targeting.
pub(super) fn real_root(path: &Path) -> Result<PathBuf, String> {
    path.canonicalize().map(|p| crate::lsp::normalize_path(&p)).map_err(|e| e.to_string())
}

fn wrong_root() -> String {
    t("The folder does not have .git at its top, so it is not handled (check the core.worktree setting)").into_owned()
}

pub(super) fn verify_top(top: &Path, expected_git_dir: &[u8]) -> Result<(), String> {
    verify_top_with(top, expected_git_dir, exec::read)
}

pub(super) fn verify_top_for_ignore(top: &Path, expected_git_dir: &[u8], deadline: std::time::Instant) -> Result<(), String> {
    verify_top_with(top, expected_git_dir, |dir, args| {
        let out = exec::bounded_read(dir, args, None, deadline)?;
        if out.ok && out.stderr.is_empty() { Ok(out.stdout) } else { Err(wrong_root()) }
    })
}

fn verify_top_with(top: &Path, expected_git_dir: &[u8], read: impl FnOnce(&Path, &[&str]) -> Result<Vec<u8>, String>) -> Result<(), String> {
    if !top.join(".git").exists() || real_root(top)? != top {
        return Err(wrong_root());
    }
    let out = read(top, &["rev-parse", "--is-inside-work-tree", "--show-cdup", "--absolute-git-dir"])?;
    let actual = out.strip_prefix(b"true\n\n").or_else(|| out.strip_prefix(b"true\r\n\r\n"));
    if actual == Some(expected_git_dir) { Ok(()) } else { Err(wrong_root()) }
}

pub fn load(root: &Path, trust: &Trust) -> Result<Load, String> {
    // 絶対パスは MSYS 版の git だと "/d/..." になるので、相対パスで受け取る。
    // 判定は、短い名前(`RUNNER~1` など)を長い名前に直した場所で行う。短い名前のままだと、git が
    // 作業ツリーとの位置関係を取り違え、上のフォルダーを指す設定を見落とす。
    let opened = root.to_path_buf();
    let root = real_root(root)?;
    let out = exec::run(&root, &["rev-parse", "--is-inside-work-tree", "--show-cdup"], None, false)?;
    if !out.ok {
        if out.stderr.contains("not a git repository") {
            return Ok(None);
        }
        return Err(out.stderr);
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut lines = text.lines();
    if lines.next() != Some("true") {
        return Ok(None);
    }
    let top = go_up(&root, lines.next().ok_or_else(wrong_root)?).ok_or_else(wrong_root)?;
    let git_dir = exec::read(&root, &["rev-parse", "--absolute-git-dir"])?;
    // 設定(core.worktree)で上のフォルダーが作業ツリーにされていると、関係のないファイルまで
    // 一覧に出て、破棄の対象になってしまう。
    if !top.join(".git").exists() { return Err(wrong_root()); }
    if top != root {
        verify_top(&top, &git_dir)?;
    }

    // 信頼されていなければ、サブモジュールの中は調べない。調べると、その中の設定のプログラムが動くことがある。
    let mut args = vec!["status", "--porcelain=v2", "-z", "--branch", "--untracked-files=all"];
    let status = if trust.trusted_now(&top) {
        exec::read_trusted(&top, &args)?
    } else {
        args.push("--ignore-submodules=dirty");
        exec::read(&top, &args)?
    };
    // Pathspecs are UTF-8 strings. Never use a lossy display name as a write target.
    std::str::from_utf8(&status).map_err(|_| t("Git operations are unavailable because the repository contains a name that is not valid UTF-8.").into_owned())?;
    let (mut head, entries) = parse_status(&status);
    let marks = marks(&top, &entries);

    let refs = ["for-each-ref", "--sort=-committerdate", "--format=%(refname)%00%(HEAD)", "refs/heads", "refs/remotes"];
    let branches = parse_branches(&exec::read(&top, &refs).unwrap_or_default());
    let mut history = Vec::new();
    if !head.unborn {
        let log = ["log", "-n", "30", "-z", "--encoding=UTF-8", "--decorate=short", "--format=%h%x1f%H%x1f%an%x1f%at%x1f%D%x1f%s%x1f%B"];
        history = parse_log(&exec::read(&top, &log).unwrap_or_default());
        if head.detached
            && let Some(commit) = history.first()
        {
            head.name.clone_from(&commit.short);
        }
    }
    let stashes = exec::read(&top, &["rev-list", "--walk-reflogs", "--count", "refs/stash"])
        .ok()
        .and_then(|b| String::from_utf8_lossy(&b).trim().parse().ok())
        .unwrap_or(0);
    let merging = exec::read(&top, &["rev-parse", "-q", "--verify", "MERGE_HEAD"]).is_ok().then(|| {
        if verify_top(&top, &git_dir).is_err() { return String::new(); }
        merge_message(&top, trust.trusted_now(&top)).unwrap_or_default()
    });

    let remotes = exec::read(&top, &["remote"]).is_ok_and(|names| !names.is_empty());

    Ok(Some(Box::new(Snapshot { top, opened, canonical_opened: root, git_dir, head, entries, marks, branches, history, stashes, remotes, merging })))
}

/// Keep merge mode even if Git's suggested message is unavailable. Use the fixed
/// per-worktree file, not a second independently resolved, arbitrary filename.
fn merge_message(top: &Path, trusted: bool) -> Option<String> {
    const MAX_MESSAGE_BYTES: u64 = 256 * 1024;
    // Git for MSYS can report paths through its own mount table (e.g. /tmp).
    // Resolve .git as a directory or a bounded gitdir pointer, using native paths.
    let dir = real_root(&exec::own_git_dir(top)?).ok()?;
    // External admin dirs (linked worktrees / separate Git dirs) are legitimate,
    // but don't import their text without trust in the selected repository.
    if !trusted && !dir.starts_with(top) { return None; }
    let message = exec::read_metadata_text(&dir.join("MERGE_MSG"), MAX_MESSAGE_BYTES).ok()?;
    Some(message.lines().filter(|l| !l.starts_with('#')).collect::<Vec<_>>().join("\n").trim().to_owned())
}

/// `cdup`("../../" の形)の分だけ上のフォルダー。
fn go_up(root: &Path, cdup: &str) -> Option<PathBuf> {
    let mut top = root.to_path_buf();
    for part in Path::new(cdup).components() {
        if part != Component::ParentDir || !top.pop() { return None; }
    }
    Some(top)
}

fn status_letter(c: u8) -> Option<FileStatus> {
    Some(match c {
        b'M' | b'T' => FileStatus::Modified,
        b'A' | b'C' => FileStatus::Added,
        b'D' => FileStatus::Deleted,
        b'R' => FileStatus::Renamed,
        _ => return None,
    })
}

/// `git status --porcelain=v2 -z --branch` の出力。
pub fn parse_status(bytes: &[u8]) -> (Head, Vec<Entry>) {
    let mut head = Head::default();
    let mut entries = Vec::new();
    let mut records = bytes.split(|&b| b == 0).map(String::from_utf8_lossy);
    while let Some(record) = records.next() {
        let (kind, rest) = record.split_once(' ').unwrap_or((&record, ""));
        match kind {
            "#" => {
                let (name, value) = rest.split_once(' ').unwrap_or((rest, ""));
                match name {
                    "branch.oid" => head.unborn = value == "(initial)",
                    "branch.head" => {
                        head.detached = value == "(detached)";
                        head.name = value.to_owned();
                    }
                    "branch.upstream" => head.upstream = Some(value.to_owned()),
                    "branch.ab" => {
                        let mut counts = value.split(' ').map(|n| n.trim_start_matches(['+', '-']).parse());
                        head.ahead = counts.next().and_then(Result::ok).unwrap_or(0);
                        head.behind = counts.next().and_then(Result::ok).unwrap_or(0);
                    }
                    _ => {}
                }
            }
            // 1: 通常の変更、2: 名前の変更(元の名前が次に続く)、u: 競合。
            "1" | "2" | "u" => {
                let fields = match kind {
                    "1" => 8,
                    "2" => 9,
                    _ => 10,
                };
                let parts: Vec<&str> = rest.splitn(fields, ' ').collect();
                if parts.len() < fields {
                    continue;
                }
                let xy = parts[0].as_bytes();
                let (index, work) = if kind == "u" {
                    (None, Some(FileStatus::Conflicted))
                } else {
                    (xy.first().and_then(|&c| status_letter(c)), xy.get(1).and_then(|&c| status_letter(c)))
                };
                entries.push(Entry {
                    rel: parts[fields - 1].to_owned(),
                    orig: (kind == "2").then(|| records.next().unwrap_or_default().into_owned()),
                    index,
                    work,
                    submodule: parts[1].starts_with('S'),
                });
            }
            "?" => entries.push(Entry {
                rel: rest.to_owned(),
                orig: None,
                index: None,
                work: Some(FileStatus::Untracked),
                submodule: false,
            }),
            _ => {}
        }
    }
    (head, entries)
}

fn marks(top: &Path, entries: &[Entry]) -> HashMap<String, FileStatus> {
    // フォルダーには、中で一番目立たせたい状態を出す。
    let rank = |s: FileStatus| match s {
        FileStatus::Conflicted => 3,
        FileStatus::Modified | FileStatus::Renamed | FileStatus::Deleted => 2,
        FileStatus::Added => 1,
        FileStatus::Untracked => 0,
    };
    let mut marks = HashMap::new();
    for entry in entries {
        let Some(status) = entry.work.or(entry.index) else { continue };
        let path = top.join(entry.rel.trim_end_matches('/'));
        let folder = if status == FileStatus::Deleted { FileStatus::Modified } else { status };
        for dir in path.ancestors().skip(1).take_while(|dir| *dir != top && dir.starts_with(top)) {
            let mark = marks.entry(key(dir)).or_insert(folder);
            if rank(folder) > rank(*mark) { *mark = folder; }
        }
        marks.insert(key(&path), status);
    }
    marks
}

fn parse_branches(bytes: &[u8]) -> Vec<Branch> {
    String::from_utf8_lossy(bytes)
        .lines()
        .filter_map(|line| {
            let (full, head) = line.split_once('\0')?;
            let (name, remote) = match full.strip_prefix("refs/heads/") {
                Some(name) => (name, false),
                None => (full.strip_prefix("refs/remotes/")?, true),
            };
            // "origin/HEAD" は別名なので出さない。
            if remote && name.ends_with("/HEAD") {
                return None;
            }
            Some(Branch { name: name.to_owned(), remote, current: head == "*" })
        })
        .collect()
}

fn parse_log(bytes: &[u8]) -> Vec<Commit> {
    bytes
        .split(|&b| b == 0)
        .filter_map(|record| {
            let text = String::from_utf8_lossy(record);
            let mut fields = text.trim_start_matches('\n').splitn(7, '\u{1f}');
            Some(Commit {
                short: fields.next()?.to_owned(),
                id: fields.next()?.to_owned(),
                author: fields.next()?.to_owned(),
                time: fields.next()?.parse().ok()?,
                refs: fields.next()?.split(", ").filter(|r| !r.is_empty()).map(str::to_owned).collect(),
                subject: fields.next()?.to_owned(),
                message: fields.next()?.trim_end().to_owned(),
            })
        })
        .collect()
}

/// コミットで変わったファイル。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitFile {
    pub status: FileStatus,
    pub rel: String,
    /// 名前を変えた場合の元の名前。
    pub orig: Option<String>,
}

/// `id` のコミットで(併合なら最初の親から)変わったファイル。
pub fn commit_files(top: &Path, id: &str) -> Result<Vec<CommitFile>, String> {
    let show = ["show", "--format=", "--name-status", "-z", "-M", "--diff-merges=first-parent", "--end-of-options", id, "--"];
    Ok(parse_name_status(&exec::read(top, &show)?))
}

fn parse_name_status(bytes: &[u8]) -> Vec<CommitFile> {
    let mut fields = bytes.split(|&b| b == 0).map(String::from_utf8_lossy);
    let mut files = Vec::new();
    while let Some(code) = fields.next() {
        let Some(status) = code.trim_start().bytes().next().and_then(status_letter) else { continue };
        let Some(first) = fields.next() else { break };
        let renamed = code.trim_start().starts_with(['R', 'C']);
        let (rel, orig) = match renamed.then(|| fields.next()).flatten() {
            Some(new) => (new.into_owned(), Some(first.into_owned())),
            None => (first.into_owned(), None),
        };
        files.push(CommitFile { status, rel, orig });
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_prefill_is_bounded_and_external_worktree_metadata_requires_trust() {
        let temp = tempfile::tempdir().unwrap();
        let top = real_root(temp.path()).unwrap();
        let external = tempfile::tempdir().unwrap();
        let admin = real_root(external.path()).unwrap();
        std::fs::write(top.join(".git"), format!("gitdir: {}\n", admin.display())).unwrap();
        let message = admin.join("MERGE_MSG");
        std::fs::write(&message, "Merge notes\n# context\n").unwrap();
        assert_eq!(merge_message(&top, false), None);
        assert_eq!(merge_message(&top, true).as_deref(), Some("Merge notes"));
        std::fs::OpenOptions::new().write(true).open(&message).unwrap().set_len(256 * 1024 + 1).unwrap();
        assert_eq!(merge_message(&top, true), None);
    }

    #[test]
    fn name_status_with_renames_and_japanese_names() {
        let files = parse_name_status("M\0日本語.txt\0R087\0旧 名.rs\0新 名.rs\0A\0a\0".as_bytes());
        let got: Vec<_> = files.iter().map(|f| (f.status, f.rel.as_str(), f.orig.as_deref())).collect();
        use FileStatus::*;
        assert_eq!(got, [(Modified, "日本語.txt", None), (Renamed, "新 名.rs", Some("旧 名.rs")), (Added, "a", None)]);
    }

    #[test]
    fn porcelain_v2_with_japanese_names_and_spaces() {
        let records = [
            "# branch.oid 0123",
            "# branch.head 作業/新機能",
            "# branch.upstream origin/main",
            "# branch.ab +2 -1",
            "1 M. N... 100644 100644 100644 aaa bbb 日本語 の ファイル.txt",
            "1 .D N... 100644 100644 000000 aaa aaa 削除.rs",
            "2 RM N... 100644 100644 100644 aaa bbb R90 新しい 名前.md",
            "古い 名前.md",
            "u UU N... 100644 100644 100644 100644 a b c 競合.txt",
            "? 未追跡/メモ.txt",
        ];
        let (head, entries) = parse_status((records.join("\0") + "\0").as_bytes());
        assert_eq!((head.name.as_str(), head.ahead, head.behind, head.unborn), ("作業/新機能", 2, 1, false));
        use FileStatus::*;
        let got: Vec<_> = entries.iter().map(|e| (e.rel.as_str(), e.index, e.work)).collect();
        assert_eq!(
            got,
            [
                ("日本語 の ファイル.txt", Some(Modified), None),
                ("削除.rs", None, Some(Deleted)),
                ("新しい 名前.md", Some(Renamed), Some(Modified)),
                ("競合.txt", None, Some(Conflicted)),
                ("未追跡/メモ.txt", None, Some(Untracked)),
            ]
        );
        assert_eq!(entries[2].orig.as_deref(), Some("古い 名前.md"));
    }

    #[test]
    fn folders_are_marked_up_to_the_top() {
        let entry = |rel: &str, work| Entry { rel: rel.into(), orig: None, index: None, work: Some(work), submodule: false };
        let top = PathBuf::from("C:\\リポ");
        let marks = marks(&top, &[entry("あ/い/新.txt", FileStatus::Untracked), entry("あ/旧.txt", FileStatus::Deleted)]);
        let at = |p: &str| marks.get(&key(&top.join(p))).copied();
        assert_eq!(at("あ/い/新.txt"), Some(FileStatus::Untracked));
        assert_eq!(at("あ/い"), Some(FileStatus::Untracked));
        #[cfg(windows)]
        assert_eq!(at("あ\\い"), Some(FileStatus::Untracked));
        #[cfg(unix)]
        assert_ne!(key(&top.join("あ\\い")), key(&top.join("あ/い")));
        assert_eq!(at("あ"), Some(FileStatus::Modified));
        assert_eq!(marks.get(&key(&top)), None);
    }
}
