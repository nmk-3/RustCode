//! リポジトリを書き換える操作。専用のスレッドで 1 つずつ実行する。
//!
//! ネットワークを使う操作(取得・取り込み・送信)は、利用者が頼んだときだけ。強制の送信はしない。
use std::borrow::Cow;
use std::collections::HashSet;
use std::ops::Range;
use std::path::Path;

use super::{exec, lines};
use crate::i18n::{mark, t, tf};
use crate::trust::Trust;

/// 差分で見ていた (旧, 新) の行。
pub type Seen = (String, String);

/// ファイルをごみ箱へ移す。テストでは差し替える。
pub type Trash = fn(&Path) -> Result<(), String>;

pub fn system_trash(path: &Path) -> Result<(), String> {
    // ごみ箱に入れられない場合は、削除せずに失敗する。
    trash::delete(path).map_err(|e| e.to_string())
}

/// 変更を破棄するファイル。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub rel: String,
    /// git に中身がないので、ファイルごとごみ箱へ移す。
    pub untracked: bool,
    /// `git add -N` で名前だけ登録されている。
    pub intent: bool,
}

/// State bound to a publish confirmation. Keep raw URLs (possibly with credentials)
/// out of the dialog, Debug output, and pending operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublishTarget {
    pub remote: String,
    pub branch: String,
    git_dir: Vec<u8>,
    head: Vec<u8>,
    endpoints: [u8; 32],
}

#[derive(Clone, Debug)]
pub enum Op {
    Stage(Vec<String>),
    Unstage { paths: Vec<String>, unborn: bool },
    Discard(Vec<Target>),
    /// `amend` は修正するコミットの ID。`stage` は先にステージするファイル。
    Commit { message: String, amend: Option<String>, stage: Vec<String> },
    Init,
    Switch { name: String, remote: bool },
    StashAndSwitch { name: String, remote: bool },
    CreateBranch { name: String, from: Option<String> },
    DeleteBranch(String),
    Stash,
    StashPop,
    /// 確認を出したときの直前のコミット。変わっていたら何もしない。
    UndoCommit(String),
    /// このリポジトリの作成者を設定してから、元の操作をやり直す。
    Identity { name: String, email: String, then: Box<Op> },
    /// ファイルの中の 1 か所だけをステージする(`stage` が false なら戻す)。
    /// 範囲は差分の表示と同じ、0 始まりの行番号。
    Hunk { rel: String, orig: Option<String>, old: Range<usize>, new: Range<usize>, seen: Seen, stage: bool },
    Fetch,
    /// `merge` は、履歴が分かれていても併合してよい。
    Pull { merge: bool },
    /// `publish` は、追跡先のないブランチを公開してよい。
    Push,
    Publish(Box<PublishTarget>),
}

impl Op {
    /// 作業ツリーのファイルが書き換わる。
    pub fn changes_disk(&self) -> bool {
        match self {
            Self::Discard(_)
            | Self::Switch { .. }
            | Self::StashAndSwitch { .. }
            | Self::CreateBranch { .. }
            | Self::Stash
            | Self::StashPop
            | Self::Pull { .. } => true,
            Self::Identity { then, .. } => then.changes_disk(),
            _ => false,
        }
    }
}

#[derive(Debug, Default)]
pub struct Done {
    /// 通知する文。空なら通知しない。
    pub toast: String,
    /// コミット欄に入れる文(コミットを取り消したとき)。
    pub message: Option<String>,
}

#[derive(Debug)]
pub enum Failure {
    /// 作成者の名前とメールアドレスが未設定。
    Identity,
    /// 切り替えると作業中の変更が失われるので、git が断った。
    Blocked,
    /// 信頼していないリポジトリで、中のプログラムが動く操作をしようとした。
    Untrusted(std::path::PathBuf, Option<Vec<u8>>, Vec<String>),
    /// こちらと送信先の両方にコミットがある。
    Diverged,
    /// 追跡先がないので、公開してよいか確かめる。
    Publish(Box<PublishTarget>),
    Other(String),
}

impl From<String> for Failure {
    fn from(stderr: String) -> Self {
        Self::Other(exec::describe(&stderr))
    }
}

fn said(toast: impl Into<String>) -> Result<Done, Failure> {
    Ok(Done { toast: toast.into(), message: None })
}

fn fail(message: &str) -> Failure {
    Failure::Other(message.to_owned())
}

/// 確認画面やキューで待つ間に、別のコミットが先頭になっていたら操作を止める。
fn check_head(dir: &Path, expected: &str) -> Result<(), Failure> {
    let head = exec::read(dir, &["rev-parse", "HEAD"])?;
    if String::from_utf8_lossy(&head).trim() != expected {
        return Err(fail(&t("Cancelled because the last commit changed after you confirmed")));
    }
    Ok(())
}

/// `dir` は作業ツリーの先頭(`Init` は開いているフォルダー)。
pub fn run(dir: &Path, op: &Op, trash: Trash) -> Result<Done, Failure> {
    match op {
        Op::Stage(paths) => {
            exec::write_paths(dir, &["add", "-A"], paths)?;
            said("")
        }
        Op::Unstage { paths, unborn } => {
            unstage(dir, paths, *unborn)?;
            said("")
        }
        Op::Discard(targets) => {
            discard(dir, targets, trash)?;
            said(tf("Discarded {count} changes", &[("count", &targets.len())]))
        }
        Op::Commit { message, amend, stage } => {
            if !stage.is_empty() && let Some(expected) = amend {
                check_head(dir, expected)?;
            }
            exec::write_paths(dir, &["add", "-A"], stage)?;
            let mut args = vec!["commit", "--quiet", "-F", "-"];
            if let Some(expected) = amend {
                check_head(dir, expected)?;
                args.push("--amend");
            }
            exec::write(dir, &args, Some(message.as_bytes())).map_err(|stderr| {
                let unknown = ["tell me who you are", "empty ident name", "unable to auto-detect email"];
                if unknown.iter().any(|s| stderr.contains(s)) { Failure::Identity } else { stderr.into() }
            })?;
            said(tf("Committed: {message}", &[("message", &message.lines().next().unwrap_or_default())]))
        }
        Op::Init => {
            exec::write(dir, &["init", "--quiet"], None)?;
            said(t("Initialized the Git repository"))
        }
        Op::Switch { name, remote } => {
            switch(dir, name, *remote)?;
            said(tf("Switched branch: {name}", &[("name", &name)]))
        }
        Op::StashAndSwitch { name, remote } => {
            let before = stash_top(dir);
            let note = format!("RustCode: changes before switching to {name}");
            exec::write(dir, &["stash", "push", "--quiet", "--include-untracked", "-m", &note], None)?;
            // 何も退避していないのに、前の退避を戻してしまわないように。
            let stashed = stash_top(dir) != before;
            if let Err(e) = switch(dir, name, *remote) {
                if stashed {
                    stash_pop(dir)?;
                }
                return Err(e);
            }
            said(tf("Stashed your changes and switched to {name}", &[("name", &name)]))
        }
        Op::CreateBranch { name, from } => {
            if name.starts_with('-') || exec::read(dir, &["check-ref-format", "--branch", name]).is_err() {
                return Err(fail(&t("The branch name contains invalid characters")));
            }
            // 起点がオプションとして読まれないように。
            if from.as_deref().is_some_and(|from| from.starts_with('-')) {
                return Err(fail(&t("The branch name contains invalid characters")));
            }
            let mut args = vec!["switch", "--quiet", NO_CLOBBER, "-c", name.as_str()];
            args.extend(from.as_deref());
            exec::write(dir, &args, None).map_err(blocked)?;
            said(tf("Created branch: {name}", &[("name", &name)]))
        }
        Op::DeleteBranch(name) => {
            if name.starts_with('-') {
                return Err(fail(&t("The branch name is not valid")));
            }
            exec::write(dir, &["branch", "--quiet", "-d", "--", name], None).map_err(|stderr| {
                if stderr.contains("not fully merged") {
                    fail(&t("Not deleted because it has commits that are not merged yet"))
                } else {
                    stderr.into()
                }
            })?;
            said(tf("Deleted branch: {name}", &[("name", &name)]))
        }
        Op::Stash => {
            exec::write(dir, &["stash", "push", "--quiet", "--include-untracked"], None)?;
            said(t("Stashed your changes"))
        }
        Op::StashPop => {
            stash_pop(dir)?;
            said(t("Restored the stashed changes"))
        }
        Op::UndoCommit(expected) => {
            check_head(dir, expected)?;
            let message = exec::read(dir, &["log", "-1", "--format=%B"])?;
            if exec::read(dir, &["rev-parse", "-q", "--verify", "HEAD~1"]).is_ok() {
                exec::write(dir, &["reset", "--quiet", "--soft", "HEAD~1"], None)?;
            } else {
                // 浅いクローンでは、親があっても取り出せない。ブランチを消してしまわないように調べる。
                let commit = exec::read(dir, &["cat-file", "commit", "HEAD"])?;
                let header = String::from_utf8_lossy(&commit);
                if header.lines().take_while(|l| !l.is_empty()).any(|l| l.starts_with("parent ")) {
                    return Err(fail(&t("Cannot undo because the previous commit is not in this clone")));
                }
                if exec::read(dir, &["symbolic-ref", "-q", "HEAD"]).is_err() {
                    return Err(fail(&t("The first commit cannot be undone while not on a branch")));
                }
                // 最初のコミットは、ブランチを空の状態に戻す。
                exec::write(dir, &["update-ref", "-d", "HEAD"], None)?;
            }
            Ok(Done {
                toast: t("Undid the last commit (its changes remain staged)").into_owned(),
                message: Some(String::from_utf8_lossy(&message).trim_end().to_owned()),
            })
        }
        Op::Identity { name, email, then } => {
            exec::write(dir, &["config", "user.name", name], None)?;
            exec::write(dir, &["config", "user.email", email], None)?;
            run(dir, then, trash)
        }
        Op::Fetch => {
            network(dir, &["fetch", "--quiet", "--all"])?;
            said(t("Fetched the latest state from the remote"))
        }
        Op::Pull { merge } => pull(dir, *merge),
        Op::Push => push(dir, None),
        Op::Publish(target) => push(dir, Some(target)),
        Op::Hunk { rel, orig, old, new, seen, stage } => {
            apply_hunk(dir, rel, orig.as_deref(), (old, new), seen, *stage)?;
            said(if *stage { t("Staged part of the changes") } else { t("Unstaged part of the changes") })
        }
    }
}

/// 信頼されていないリポジトリで、中のプログラムが動く操作は、先に確認する。
pub fn check_trust(dir: &Path, trust: &Trust, git_dir: Option<&[u8]>) -> Result<(), Failure> {
    if trust.trusted_now(dir) { return Ok(()); }
    // The list is explanatory, never authority to write. Unknown or empty is still untrusted.
    let programs = exec::repo_programs(dir).unwrap_or_default();
    Err(Failure::Untrusted(dir.to_path_buf(), git_dir.map(<[u8]>::to_vec), programs))
}

/// ネットワークを使うコマンド。よくある失敗は、直し方が分かる文にする。
fn network(dir: &Path, args: &[&str]) -> Result<(), Failure> {
    exec::write(dir, args, None).map(|_| ()).map_err(|stderr| {
        let has = |words: &[&str]| words.iter().any(|w| stderr.contains(w));
        if has(&["[rejected]", "non-fast-forward", "fetch first"]) {
            fail(&t("The remote has new commits. Pull them before pushing"))
        } else if has(&["Authentication failed", "could not read Username", "could not read Password", "Permission denied (publickey"]) {
            fail(&t("Authentication failed. Run git fetch once in a terminal to register your credentials"))
        } else {
            stderr.into()
        }
    })
}

fn current_branch(dir: &Path) -> Result<String, Failure> {
    // 短い形は、同じ名前のタグがあると "heads/x" になるので、完全な名前から取り出す。
    let name = exec::read(dir, &["symbolic-ref", "--quiet", "HEAD"])
        .map_err(|_| fail(&t("Cannot pull or push while not on a branch")))?;
    let name = String::from_utf8_lossy(&name);
    let name = name.trim().strip_prefix("refs/heads/").ok_or_else(|| fail(&t("Cannot pull or push while not on a branch")))?;
    // HEAD を書き換えれば "-" 始まりの名前も作れる。オプションとして読ませない。
    if name.starts_with('-') {
        return Err(fail(&t("The branch name is not valid")));
    }
    Ok(name.to_owned())
}

fn has_upstream(dir: &Path) -> bool {
    exec::read(dir, &["rev-parse", "-q", "--verify", "@{upstream}"]).is_ok()
}

/// 取得してから、取り込む。無視しているファイルは上書きしない。
fn pull(dir: &Path, merge: bool) -> Result<Done, Failure> {
    current_branch(dir)?;
    if !has_upstream(dir) {
        return Err(fail(&t("This branch has no upstream. Push (publish) it first")));
    }
    network(dir, &["fetch", "--quiet"])?;
    let counts = exec::read(dir, &["rev-list", "--left-right", "--count", "HEAD...@{upstream}"])?;
    let counts = String::from_utf8_lossy(&counts);
    let mut counts = counts.split_whitespace().map(|n| n.parse::<u32>().unwrap_or(0));
    let (ahead, behind) = (counts.next().unwrap_or(0), counts.next().unwrap_or(0));
    if behind == 0 {
        return said(t("There are no commits to pull"));
    }
    if ahead == 0 {
        exec::write(dir, &["merge", "--quiet", "--ff-only", NO_CLOBBER, "@{upstream}"], None).map_err(blocked)?;
        return said(tf("Pulled {count} commits", &[("count", &behind)]));
    }
    let rebase = exec::read(dir, &["config", "--get", "pull.rebase"])
        .is_ok_and(|v| {
            let v = String::from_utf8_lossy(&v).trim().to_ascii_lowercase();
            !matches!(v.as_str(), "" | "false" | "no" | "off" | "0")
        });
    if rebase && !merge {
        // ターミナルで始めたリベースは、中止すると作業が失われるので、触らない。
        if rebasing(dir)? {
            return Err(fail(&t("A rebase is already in progress. Finish or abort it in a terminal")));
        }
        // リベースには `--no-overwrite-ignore` がないので、先に調べる。
        if overwrites_ignored(dir)? {
            return Err(Failure::Blocked);
        }
        if let Err(stderr) = exec::write(dir, &["rebase", "--quiet", "@{upstream}"], None) {
            // 途中の状態は扱えないので、元に戻す。ここで残っていれば、今の操作が作ったもの。
            // (`REBASE_HEAD` は終わった後にも残ることがあるので、見ない。)
            let cancelled = stderr == exec::cancelled();
            if rebasing(dir)? {
                exec::write(dir, &["rebase", "--abort"], None)?;
                if !cancelled {
                    return Err(fail(&t("Rebase was aborted because of conflicts. Run it in a terminal")));
                }
            }
            if cancelled {
                return Err(Failure::Other(stderr));
            }
            return Err(blocked(stderr));
        }
        return said(tf("Rebased {ahead} commits onto {behind} new commits", &[("ahead", &ahead), ("behind", &behind)]));
    }
    if !merge {
        return Err(Failure::Diverged);
    }
    match exec::write(dir, &["merge", "--quiet", "--no-edit", NO_CLOBBER, "@{upstream}"], None) {
        Ok(_) => said(tf("Merged {count} commits", &[("count", &behind)])),
        Err(stderr)
            if stderr != exec::cancelled()
                && exec::read(dir, &["rev-parse", "-q", "--verify", "MERGE_HEAD"]).is_ok() =>
        {
            said(t("There are conflicts. Fix them, click \"Mark as Resolved\", then commit"))
        }
        Err(stderr) => Err(blocked(stderr)),
    }
}

/// 取り込み先で増えるファイルの場所に、git が管理していないファイルがあるか。
fn overwrites_ignored(dir: &Path) -> Result<bool, Failure> {
    let out = exec::read(dir, &["diff", "--name-status", "-z", "--no-renames", "HEAD", "@{upstream}"])?;
    let out = String::from_utf8_lossy(&out);
    let mut fields = out.split('\0');
    let (mut added, mut deleted) = (Vec::new(), HashSet::new());
    while let (Some(status), Some(path)) = (fields.next(), fields.next()) {
        match status {
            "A" => added.push(path),
            "D" => {
                deleted.insert(super::status::key(&dir.join(path)));
            }
            _ => {}
        }
    }
    let tracked = |path: &str| exec::read(dir, &["ls-files", "--error-unmatch", "--", path]).is_ok();
    for path in added {
        // 大文字と小文字だけの名前の変更は、同じファイル。
        if cfg!(windows) && deleted.contains(&super::status::key(&dir.join(path))) {
            continue;
        }
        if let Some(parent) = blocker(dir, path)? {
            let parent = parent.strip_prefix(dir).unwrap_or(&parent).to_string_lossy();
            #[cfg(windows)]
            let parent = parent.replace('\\', "/");
            if !tracked(&parent) {
                return Ok(true);
            }
            continue;
        }
        match std::fs::symlink_metadata(dir.join(path)) {
            // フォルダーがファイルに変わる場合は、中に管理していないファイルがなければよい。
            Ok(meta) if meta.is_dir() => {
                if !exec::read(dir, &["ls-files", "--others", "-z", "--", path])?.is_empty() {
                    return Ok(true);
                }
            }
            Ok(_) => return Ok(true),
            Err(_) => {}
        }
    }
    Ok(false)
}

/// リベースの途中か。
fn rebasing(dir: &Path) -> Result<bool, Failure> {
    let args = ["rev-parse", "--git-path", "rebase-merge", "--git-path", "rebase-apply"];
    let paths = exec::read(dir, &args)?;
    Ok(String::from_utf8_lossy(&paths).lines().any(|p| dir.join(exec::native(p)).is_dir()))
}

fn push(dir: &Path, confirmed: Option<&PublishTarget>) -> Result<Done, Failure> {
    let branch = current_branch(dir)?;
    if has_upstream(dir) {
        // An approval to publish an untracked branch is not an approval for
        // whichever upstream may have appeared in the meantime.
        if confirmed.is_some() { return Err(fail(&t("Operation cancelled"))); }
        network(dir, &["push", "--quiet"])?;
        return said(t("Pushed"));
    }
    let remotes = exec::read(dir, &["remote"])?;
    let remotes = std::str::from_utf8(&remotes).map_err(|_| fail(&t("Operation cancelled")))?;
    let remote = remotes.lines().find(|r| *r == "origin").or_else(|| remotes.lines().next());
    let Some(remote) = remote.filter(|r| !r.starts_with('-')) else {
        return Err(fail(&t("No remote is configured. Run git remote add in a terminal")));
    };
    let urls = exec::read(dir, &["remote", "get-url", "--push", "--all", "--", remote])?;
    let target = PublishTarget {
        remote: remote.to_owned(),
        branch: branch.clone(),
        git_dir: exec::read(dir, &["rev-parse", "--absolute-git-dir"])?,
        head: exec::read(dir, &["rev-parse", "--verify", "HEAD"])?,
        endpoints: ring::digest::digest(&ring::digest::SHA256, &urls)
            .as_ref().try_into().expect("SHA-256 is 32 bytes"),
    };
    let Some(confirmed) = confirmed else { return Err(Failure::Publish(Box::new(target))); };
    if *confirmed != target { return Err(fail(&t("Operation cancelled"))); }
    // 名前だけだと、"+" 始まりのブランチが強制の送信になる。
    let refspec = format!("refs/heads/{branch}:refs/heads/{branch}");
    network(dir, &["push", "--quiet", "--set-upstream", "--", remote, &refspec])?;
    said(tf("Published branch {branch} to {remote}", &[("branch", &branch), ("remote", &remote)]))
}

fn unstage(dir: &Path, paths: &[String], unborn: bool) -> Result<(), String> {
    if unborn {
        exec::write_paths(dir, &["rm", "--cached", "-r", "-f", "--quiet", "--ignore-unmatch"], paths)
    } else {
        exec::write_paths(dir, &["reset", "--quiet"], paths)
    }
}

fn blocked(stderr: String) -> Failure {
    if stderr.contains("would be overwritten") || stderr.contains("commit your changes or stash") {
        Failure::Blocked
    } else {
        stderr.into()
    }
}

/// git は標準では、無視しているファイル(`.env` など)を黙って上書きするので、止める。
const NO_CLOBBER: &str = "--no-overwrite-ignore";

fn switch(dir: &Path, name: &str, remote: bool) -> Result<(), Failure> {
    if name.starts_with('-') {
        return Err(fail(&t("The branch name is not valid")));
    }
    let mut args = vec!["switch", "--quiet", NO_CLOBBER];
    if remote {
        args.push("--track");
    }
    args.push(name);
    exec::write(dir, &args, None).map(|_| ()).map_err(blocked)
}

fn stash_top(dir: &Path) -> Option<Vec<u8>> {
    exec::read(dir, &["rev-parse", "-q", "--verify", "refs/stash"]).ok()
}

fn stash_pop(dir: &Path) -> Result<(), Failure> {
    match exec::write(dir, &["stash", "pop", "--quiet", "--index"], None) {
        Ok(_) => Ok(()),
        // ステージの状態までは戻せないときは、変更の中身だけを戻す。
        Err(e) if e.contains("without --index") => {
            exec::write(dir, &["stash", "pop", "--quiet"], None)?;
            Ok(())
        }
        Err(e) => Err(e.into()),
    }
}

const MAX_BACKUP_BYTES: u64 = 64 * 1024 * 1024;

/// 変更を破棄する。消える内容は、先にごみ箱へ入れる。
fn discard(dir: &Path, targets: &[Target], trash: Trash) -> Result<(), Failure> {
    let mut backups = Vec::new();
    let result = discard_files(dir, targets, trash, &mut backups);
    if result.is_err() {
        // 途中で失敗したら、戻せなかったファイルは元の内容を書き直す。
        let mut errors = Vec::new();
        for backup in backups {
            if std::fs::symlink_metadata(&backup.path).is_ok() { continue; }
            if let Err(error) = backup.restore(dir) {
                errors.push(format!("{}: {error}", backup.path.display()));
            }
        }
        if !errors.is_empty() {
            let detail = errors.join("; ");
            return Err(match result {
                Err(Failure::Other(reason)) => Failure::Other(format!("{reason}: {detail}")),
                _ => Failure::Other(detail),
            });
        }
    }
    result
}

struct Backup {
    path: std::path::PathBuf,
    rel: String,
    bytes: Vec<u8>,
    permissions: std::fs::Permissions,
}

impl Backup {
    fn restore(&self, dir: &Path) -> std::io::Result<()> {
        use std::io::Write;
        if !matches!(blocker(dir, &self.rel), Ok(None)) {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        let parent = self.path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        temp.write_all(&self.bytes)?;
        #[cfg(unix)]
        let permissions = {
            use std::os::unix::fs::PermissionsExt;
            std::fs::Permissions::from_mode(self.permissions.mode() & 0o777)
        };
        #[cfg(not(unix))]
        let permissions = self.permissions.clone();
        temp.as_file().set_permissions(permissions)?;
        temp.as_file().sync_all()?;
        temp.persist_noclobber(&self.path).map_err(|e| e.error)?;
        Ok(())
    }
}

#[cfg(unix)]
#[test]
fn recovery_preserves_ordinary_mode_and_never_overwrites() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("original");
    let backup = Backup {
        path: path.clone(), rel: "original".into(), bytes: b"before".to_vec(),
        permissions: std::fs::Permissions::from_mode(0o750),
    };
    backup.restore(root.path()).unwrap();
    assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o750);
    std::fs::write(&path, b"concurrent").unwrap();
    assert!(backup.restore(root.path()).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"concurrent");
}

fn discard_files(
    dir: &Path,
    targets: &[Target],
    trash: Trash,
    backups: &mut Vec<Backup>,
) -> Result<(), Failure> {
    let to_trash = |path: &Path| {
        trash(path).map_err(|e| Failure::Other(tf("Cancelled because it could not be moved to the Recycle Bin: {error}", &[("error", &e)])))
    };
    let mut restore = Vec::new();
    let mut forget = Vec::new();
    for target in targets {
        let rel = target.rel.trim_end_matches('/');
        let path = dir.join(rel);
        // Git for Windows はジャンクションの先を「変更」、MSYS 版は「削除」と報告することがある。
        // 表示時の状態に頼らず、破棄の直前に親を調べる。リンクの先のファイルはごみ箱へ移さない。
        let obstacle = blocker(dir, rel)?;
        if target.untracked {
            // 未追跡の子を消す依頼で、別のものに入れ替わった親まで消してはいけない。
            if obstacle.is_some() {
                return Err(fail(&t("Links and junctions cannot be deleted or renamed")));
            }
            if std::fs::symlink_metadata(&path).is_ok() {
                to_trash(&path)?;
            }
            if target.intent {
                forget.push(target.rel.clone());
            }
            continue;
        }
        // 途中のフォルダーがファイルやリンクに置き換わっていると、戻すときに git がそれを消す。
        // リンクの先にある外のファイルに触れないように、置き換わっているもの自体を先にごみ箱へ入れる。
        if let Some(blocker) = obstacle {
            to_trash(&blocker)?;
        }
        let meta = std::fs::symlink_metadata(&path);
        // ファイルがフォルダーに置き換わっていると、git は中身ごと消すので、先にごみ箱へ入れる。
        if meta.as_ref().is_ok_and(std::fs::Metadata::is_dir) {
            to_trash(&path)?;
        } else if let Ok(meta) = meta
            && meta.is_file()
        {
            // 戻せなかったときの書き直し用。とても大きいものは、ごみ箱にあれば足りる。
            let bytes = (meta.len() <= MAX_BACKUP_BYTES)
                .then(|| std::fs::read(&path))
                .transpose()
                .map_err(|e| Failure::Other(tf("Cannot read {path}: {error}", &[("path", &target.rel), ("error", &e)])))?;
            to_trash(&path)?;
            backups.extend(bytes.map(|bytes| Backup { path, rel: rel.to_owned(), bytes, permissions: meta.permissions() }));
        }
        restore.push(target.rel.clone());
    }
    exec::write_paths(dir, &["restore", "--worktree"], &restore)?;
    exec::write_paths(dir, &["rm", "--cached", "-f", "--quiet", "--ignore-unmatch"], &forget)?;
    Ok(())
}

/// 親がファイルやリンクに置き換わった場合は、最初の一つを返す。その先は調べない。
fn blocker(dir: &Path, rel: &str) -> Result<Option<std::path::PathBuf>, Failure> {
    let mut path = dir.to_path_buf();
    let Some((parents, _)) = rel.rsplit_once('/') else { return Ok(None) };
    for part in parents.split('/') {
        path.push(part);
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if !meta.is_dir() => return Ok(Some(path)),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(e) => return Err(Failure::Other(tf("Cannot read {path}: {error}", &[("path", &rel), ("error", &e)]))),
        }
    }
    Ok(None)
}

/// インデックスの中身の一部だけを差し替える。作業ツリーのファイルには触れない。
fn apply_hunk(
    dir: &Path,
    rel: &str,
    orig: Option<&str>,
    (old, new): (&Range<usize>, &Range<usize>),
    seen: &Seen,
    stage: bool,
) -> Result<(), Failure> {
    let listing = exec::read(dir, &["ls-files", "-s", "-z", "--", rel])?;
    let listing = String::from_utf8_lossy(&listing);
    let mode = listing.split(' ').next().filter(|m| !m.is_empty()).ok_or_else(|| fail(&t("The file is not staged")))?;
    let index_spec = format!(":{rel}");
    let changed = || fail(&t("The content has changed. Reopen the diff"));
    // リンクは一部だけを差し替えられない。読むと行き先の中身になる。
    if mode == "120000" || stage && std::fs::symlink_metadata(dir.join(rel)).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(changed());
    }

    // ステージするときの相手は、作業ツリーを git に入る形(改行コードなどを変換後)にしたもの。
    let other = if stage {
        let path_arg = format!("--path={rel}");
        let bytes = std::fs::read(dir.join(rel)).map_err(|e| Failure::Other(tf("Cannot read {path}: {error}", &[("path", &rel), ("error", &e)])))?;
        let id = exec::write(dir, &["hash-object", "-w", &path_arg, "--stdin"], Some(&bytes))?;
        String::from_utf8_lossy(&id).trim().to_owned()
    } else {
        format!("HEAD:{}", orig.unwrap_or(rel))
    };
    let mut blobs = exec::blobs(dir, &[index_spec, other])?.into_iter();
    let index = blobs.next().flatten().ok_or_else(changed)?;
    let other = blobs.next().flatten().unwrap_or_default();

    // 表示と同じ向きで比較する。行をバイト列のまま継ぎ合わせられる場合に限る。
    let (before, after) = if stage { (&index, &other) } else { (&other, &index) };
    let pair = decode_diff(before, after).filter(|p| p.compatible).ok_or_else(|| fail(&t(ENCODING_DIFFERS)))?;
    let (before_lines, after_lines) = (lines::display_lines(&pair.before), lines::display_lines(&pair.after));
    let same = |all: &[&str], range: &Range<usize>, seen: &str| all.get(range.clone()).is_some_and(|l| l.join("\n") == seen);
    // 行の位置だけでなく、中身も見ていたものと同じであること。
    let found = lines::diff_lines(&before_lines, &after_lines).into_iter().any(|h| h.old == *old && h.new == *new)
        && same(&before_lines, old, &seen.0)
        && same(&after_lines, new, &seen.1);
    if !found {
        return Err(changed());
    }
    let result = if stage { splice(&index, old, &other, new) } else { splice(&index, new, &other, old) };
    let id = exec::write(dir, &["hash-object", "-w", "--stdin", "--no-filters"], Some(&result))?;
    let entry = format!("{mode} {}\t{rel}\0", String::from_utf8_lossy(&id).trim());
    exec::write(dir, &["update-index", "-z", "--index-info"], Some(entry.as_bytes()))?;
    Ok(())
}

pub const ENCODING_DIFFERS: &str = mark("The encoding differs, so only the whole file can be staged or unstaged.");

pub(super) struct DiffText<'a> {
    pub before: Cow<'a, str>,
    pub after: Cow<'a, str>,
    pub compatible: bool,
}

/// 表示と部分ステージで同じ判定を使い、文字コードの確認のために読み直さない。
pub(super) fn decode_diff<'a>(a: &'a [u8], b: &'a [u8]) -> Option<DiffText<'a>> {
    use crate::document::{Encoding, decode};
    let (before, x) = decode(a)?;
    let (after, y) = decode(b)?;
    // ASCII だけの側は、BOM がなければ UTF-8 とも Shift_JIS とも混ぜられる。
    let compatible = x == y || x != Encoding::Utf8Bom && y != Encoding::Utf8Bom && (a.is_ascii() || b.is_ascii());
    Some(DiffText { before, after, compatible })
}

/// `base` の `range` 行を、`from` の `source` 行に置き換える。改行コードなどのバイト列はそのまま。
fn splice(base: &[u8], range: &Range<usize>, from: &[u8], source: &Range<usize>) -> Vec<u8> {
    fn split(bytes: &[u8]) -> Vec<&[u8]> {
        bytes.split_inclusive(|&c| c == b'\n').collect()
    }
    // 改行を補うときは、元の改行コードに合わせる。
    // Diff ranges are for decoded text. Keep the shared UTF-8 signature outside of the line list.
    let bom = b"\xef\xbb\xbf";
    let (base, from, prefix): (&[u8], &[u8], &[u8]) = match (base.strip_prefix(bom), from.strip_prefix(bom)) {
        (Some(base), Some(from)) => (base, from, bom),
        _ => (base, from, &[]),
    };
    let styled = if base.contains(&b'\n') { base } else { from };
    let eol: &[u8] = if styled.windows(2).any(|w| w == b"\r\n") { b"\r\n" } else { b"\n" };
    let mut lines = split(base);
    let from = split(from);
    let end = range.end.min(lines.len());
    lines.splice(range.start.min(end)..end, from.get(source.clone()).unwrap_or_default().iter().copied());
    let mut out = prefix.to_vec();
    for line in lines {
        // 最後の行だった(改行のない)行の後ろに続くときは、改行を補う。
        if out.len() > prefix.len() && out.last() != Some(&b'\n') {
            out.extend_from_slice(eol);
        }
        out.extend(line);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splice_keeps_bytes_and_line_breaks() {
        assert_eq!(splice(b"a\r\nb\r\nc\r\n", &(1..2), b"x\nB\n", &(1..2)), b"a\r\nB\nc\r\n");
        // 改行のない最後の行の後ろに足す。
        assert_eq!(splice(b"a\nb", &(2..2), b"a\nb\nc", &(2..3)), b"a\nb\nc");
        assert_eq!(splice(b"a\nb\n", &(0..1), b"", &(0..0)), b"b\n");
        // CRLF のファイルには CRLF を補う。
        assert_eq!(splice(b"a\r\nb", &(2..2), b"a\r\nb\r\nc", &(2..3)), b"a\r\nb\r\nc");
    }
}
