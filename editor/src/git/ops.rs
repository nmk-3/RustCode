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

/// The attempted commit's exact branch, HEAD and staged change set.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(test, derive(Default))]
pub struct CommitBinding {
    branch: Option<Vec<u8>>,
    head: Option<String>,
    index: [u8; 32],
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
    Identity { name: String, email: String, then: Box<Op>, binding: CommitBinding },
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
    Identity(CommitBinding),
    /// 切り替えると作業中の変更が失われるので、git が断った。
    Blocked,
    /// Pull's conservative preflight detected an ignored/untracked collision.
    /// Large ambiguous directory relocation predictions may lack one exact name.
    UntrackedCollision(Option<String>),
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
            let binding = commit_binding(dir)?;
            exec::write(dir, &args, Some(message.as_bytes())).map_err(|stderr| {
                let unknown = ["tell me who you are", "empty ident name", "unable to auto-detect email"];
                if unknown.iter().any(|s| stderr.contains(s)) { Failure::Identity(binding) } else { stderr.into() }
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
            let origin = switch_origin(dir)?;
            let before = stash_top(dir)?;
            let note = stash_switch_note(name)?;
            exec::write(dir, &["stash", "push", "--quiet", "--include-untracked", "-m", &note], None)
                .map_err(stash_push_failed)?;
            let after = stash_top(dir).map_err(|_| stash_kept("Could not verify the new stash."))?;
            let created = if after == before {
                None // Nothing stashed: never restore a pre-existing stash.
            } else {
                let created = after.ok_or_else(|| stash_kept("Could not identify the new stash."))?;
                if !is_our_stash(dir, &created, &origin, &note).unwrap_or(false) {
                    return Err(stash_kept("Could not identify the new stash."));
                }
                Some(created)
            };
            if switch_origin(dir).as_ref().ok() != Some(&origin) {
                return Err(stash_kept("The original branch or HEAD changed before switching."));
            }
            if created.as_ref().is_some_and(|created| stash_top(dir).ok().flatten().as_ref() != Some(created)) {
                return Err(stash_kept("The stash changed before switching."));
            }
            if let Err(error) = switch(dir, name, *remote) {
                let Some(created) = created else { return Err(error) };
                let current_origin = switch_origin(dir).ok();
                let current_top = stash_top(dir).ok().flatten();
                let clean = exec::read(dir, &["status", "--porcelain=v2", "-z", "--untracked-files=all", "--ignore-submodules=dirty"])
                    .is_ok_and(|status| status.is_empty());
                if !rollback_matches(&origin, current_origin.as_ref(), &created, current_top.as_deref(), clean) {
                    return Err(stash_kept("Branch, HEAD, working tree or stash changed; not restored automatically."));
                }
                // Apply the exact object, never pop a mutable stash slot. Even
                // after success the backup stays in the stash list: deleting
                // stash@{0} can race with another Git client moving that slot.
                if exec::write(dir, &["stash", "apply", "--quiet", "--index", &created], None).is_err() {
                    return Err(stash_kept("Automatic restoration failed; inspect the working tree before retrying."));
                }
                return Err(stash_kept("Branch switch failed. Your changes were restored; the stash is kept as a backup."));
            }
            if created.is_some() {
                said(tf("Stashed your changes and switched to {name}", &[("name", &name)]))
            } else {
                said(tf("Switched branch: {name}", &[("name", &name)]))
            }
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
            // Read the commit object, not only HEAD~1: a merge also has a
            // first parent, and shallow boundaries may hide real parents.
            let commit = exec::read(dir, &["--no-replace-objects", "cat-file", "commit", expected])?;
            let parents = commit_parents(&commit)?;
            if parents.len() > 1 {
                return Err(fail(&format!("{}: Cannot undo a merge commit with multiple parents.", t("Operation cancelled"))));
            }
            let message = exec::read(dir, &["log", "-1", "--encoding=UTF-8", "--format=%B", expected])?;
            let message = std::str::from_utf8(&message).map_err(|_| Failure::Blocked)?;
            if let Some(parent) = parents.first() {
                let resolved = exec::read(dir, &["rev-parse", "-q", "--verify", "HEAD~1"]);
                if resolved.ok().and_then(|raw| oid(&raw).ok()).as_ref() != Some(parent) {
                    return Err(fail(&t("Cannot undo because the previous commit is not in this clone")));
                }
                check_head(dir, expected)?;
                exec::write(dir, &["reset", "--quiet", "--soft", parent], None)?;
            } else {
                if exec::read(dir, &["symbolic-ref", "-q", "HEAD"]).is_err() {
                    return Err(fail(&t("The first commit cannot be undone while not on a branch")));
                }
                check_head(dir, expected)?;
                // Compare the old object when clearing the first ref.
                exec::write(dir, &["update-ref", "-d", "HEAD", expected], None)?;
            }
            Ok(Done {
                toast: t("Undid the last commit (its changes remain staged)").into_owned(),
                message: Some(message.trim_end().to_owned()),
            })
        }
        Op::Identity { name, email, then, binding } => {
            // The author dialog approves the previously attempted commit,
            // not whichever branch or staged changes may now be selected.
            verify_commit_binding(dir, binding)?;
            exec::write(dir, &["config", "user.name", name], None)?;
            exec::write(dir, &["config", "user.email", email], None)?;
            verify_commit_binding(dir, binding)?;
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

fn oid(raw: &[u8]) -> Result<String, Failure> {
    let value = std::str::from_utf8(raw).map_err(|_| Failure::Blocked)?.trim();
    if !matches!(value.len(), 40 | 64) || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Failure::Blocked);
    }
    Ok(value.to_owned())
}

fn commit_oid(dir: &Path, reference: &str) -> Result<String, Failure> {
    oid(&exec::read(dir, &["rev-parse", "--verify", reference])?)
}

fn commit_binding(dir: &Path) -> Result<CommitBinding, Failure> {
    // Git reports a detached HEAD or unborn branch using exit status 1.
    // Any other problem is not evidence of a meaningful identity.
    let branch = exec::run(dir, &["symbolic-ref", "-q", "HEAD"], None, false)?;
    let branch = if branch.ok && !branch.stdout.is_empty() { Some(branch.stdout) }
        else if branch.exit_code == Some(1) && branch.stdout.is_empty() && branch.stderr.is_empty() { None }
        else { return Err(fail(&t("Operation cancelled"))); };
    let head = exec::run(dir, &["rev-parse", "-q", "--verify", "HEAD^{commit}"], None, false)?;
    let head = if head.ok { Some(oid(&head.stdout)?) }
        else if head.exit_code == Some(1) && head.stdout.is_empty() && head.stderr.is_empty() { None }
        else { return Err(fail(&t("Operation cancelled"))); };
    if branch.is_none() && head.is_none() { return Err(fail(&t("Operation cancelled"))); }
    // Raw diff contains exact object IDs/modes and native path bytes. No
    // worktree reads, rename detection, external diff, or whole-index copy.
    let raw = exec::read(dir, &["diff", "--cached", "--raw", "-z", "--no-abbrev", "--no-renames", "--no-ext-diff"])?;
    let index = ring::digest::digest(&ring::digest::SHA256, &raw).as_ref().try_into()
        .map_err(|_| fail(&t("Operation cancelled")))?;
    Ok(CommitBinding { branch, head, index })
}

fn verify_commit_binding(dir: &Path, binding: &CommitBinding) -> Result<(), Failure> {
    if commit_binding(dir)? == *binding { Ok(()) } else { Err(fail(&t("Operation cancelled"))) }
}

fn verify_pull_refs(dir: &Path, branch: &str, head: &str, upstream: &str) -> Result<(), Failure> {
    if current_branch(dir)? != branch
        || commit_oid(dir, "HEAD^{commit}")? != head
        || commit_oid(dir, "@{upstream}^{commit}")? != upstream
    {
        return Err(fail(&t("Operation cancelled")));
    }
    Ok(())
}

/// 取得してから、取り込む。無視しているファイルは上書きしない。
fn pull(dir: &Path, merge: bool) -> Result<Done, Failure> {
    let branch = current_branch(dir)?;
    if !has_upstream(dir) {
        return Err(fail(&t("This branch has no upstream. Push (publish) it first")));
    }
    network(dir, &["fetch", "--quiet"])?;
    // Never preflight one remote ref and merge a different tip. Pin concrete
    // immutable commits and recheck the current branch immediately before use.
    let head = commit_oid(dir, "HEAD^{commit}")?;
    let upstream = commit_oid(dir, "@{upstream}^{commit}")?;
    let range = format!("{head}...{upstream}");
    let counts = exec::read(dir, &["rev-list", "--left-right", "--count", &range])?;
    let counts = std::str::from_utf8(&counts).map_err(|_| Failure::Blocked)?;
    let mut counts = counts.split_whitespace().map(str::parse::<u32>);
    let (Some(Ok(ahead)), Some(Ok(behind)), None) = (counts.next(), counts.next(), counts.next()) else {
        return Err(Failure::Blocked);
    };
    if behind == 0 {
        return said(t("There are no commits to pull"));
    }
    if ahead == 0 {
        if let Some(path) = overwrites_ignored(dir, &head, &upstream, false, false)? { return Err(Failure::UntrackedCollision(Some(path))); }
        verify_pull_refs(dir, &branch, &head, &upstream)?;
        exec::write(dir, &["merge", "--quiet", "--ff-only", NO_CLOBBER, &upstream], None).map_err(blocked)?;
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
        if let Some(path) = overwrites_ignored(dir, &head, &upstream, true, true)? {
            return Err(Failure::UntrackedCollision(Some(path)));
        }
        verify_pull_refs(dir, &branch, &head, &upstream)?;
        if let Err(stderr) = exec::write(dir, &["rebase", "--quiet", &upstream], None) {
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
    // Some merge strategies do not honor --no-overwrite-ignore for a divergent
    // history. Use the same conservative preflight as rebase before merging.
    if let Some(path) = overwrites_ignored(dir, &head, &upstream, true, false)? { return Err(Failure::UntrackedCollision(Some(path))); }
    verify_pull_refs(dir, &branch, &head, &upstream)?;
    match exec::write(dir, &["merge", "--quiet", "--no-edit", NO_CLOBBER, &upstream], None) {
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

#[derive(Default)]
struct TreeChanges {
    added: HashSet<String>,
    removed: HashSet<String>,
    written: HashSet<String>,
}

fn changes(raw: &[u8]) -> Result<TreeChanges, Failure> {
    // A lossy path could miss the actual file being protected.
    let out = std::str::from_utf8(raw).map_err(|_| Failure::Blocked)?;
    let mut fields = out.split_terminator('\0');
    let mut changed = TreeChanges::default();
    while let Some(status) = fields.next() {
        if status.is_empty() { continue; }
        let path = fields.next().ok_or(Failure::Blocked)?;
        if path.is_empty() || (cfg!(windows) && path.contains('\\'))
            || !Path::new(path).components().all(|part| matches!(part, std::path::Component::Normal(_)))
        {
            return Err(Failure::Blocked);
        }
        match status {
            "A" => { changed.added.insert(path.to_owned()); }
            "D" => { changed.removed.insert(path.to_owned()); continue; }
            "M" | "T" => {}
            _ => return Err(Failure::Blocked),
        }
        changed.written.insert(path.to_owned());
    }
    Ok(changed)
}

fn tree_changes(dir: &Path, from: &str, to: &str) -> Result<TreeChanges, Failure> {
    changes(&exec::read(dir, &["diff", "--name-status", "-z", "--no-renames", "--no-ext-diff", "--no-textconv", from, to])?)
}

fn history_changes(dir: &Path, head: &str, upstream: &str) -> Result<TreeChanges, Failure> {
    // Rebase may add an ignored path in an intermediate commit and remove it
    // before the final HEAD tree. Include every replay candidate, along all
    // parents of merge commits. No working tree, hooks or merge drivers run.
    changes(&exec::read(dir, &["log", "--format=", "--name-status", "-m", "-z", "--no-renames",
        "--no-ext-diff", "--no-textconv", head, "--not", upstream])?)
}

fn parents(path: &str) -> impl Iterator<Item = (&str, &str)> {
    path.match_indices('/').map(move |(i, _)| (&path[..i], &path[i + 1..]))
}

/// Git ort can infer directory renames from file renames, and move a file
/// added on the opposite side into the inferred directory (even on conflict).
/// Do not run a speculative merge-tree: repository custom merge drivers and
/// normalization filters can have side effects. Overapproximate potential
/// mappings by pairing parent prefixes of removed and added filenames.
/// Only existing untracked obstructions at a possible destination block.
fn relocation_candidates(dir: &Path, source: &TreeChanges, other: &TreeChanges, candidates: &mut HashSet<String>) -> Result<bool, Failure> {
    if source.removed.is_empty() || source.added.is_empty() { return Ok(true); }
    let removed: HashSet<_> = source.removed.iter().flat_map(|p| parents(p).map(|(dir, _)| dir)).collect();
    let mut destinations: HashSet<_> = source.added.iter().flat_map(|p| parents(p).map(|(dir, _)| dir)).collect();
    // A renamed directory may also be merged into the repository root.
    destinations.insert("");
    let mut suffixes = HashSet::new();
    for path in &other.written {
        for (dir, suffix) in parents(path) {
            if removed.contains(dir) { suffixes.insert(suffix); }
        }
    }
    const MAX_PREDICTION: usize = 100_000;
    if suffixes.len().saturating_mul(destinations.len()).saturating_add(candidates.len()) > MAX_PREDICTION {
        return Ok(!ambiguous_relocation_collision(dir, &destinations, &suffixes)?);
    }
    for suffix in suffixes {
        for dest in &destinations {
            let path = if dest.is_empty() { suffix.to_owned() } else { format!("{dest}/{suffix}") };
            candidates.insert(path);
        }
    }
    Ok(true)
}

/// A huge potential Cartesian product must not force us to visit every path.
/// Ask Git for collapsed untracked directories (including ignored entries).
/// Compare the possible prefix/suffix sets instead; unrelated ignored data
/// outside the candidate destinations/suffixes does not block a pull.
fn ambiguous_relocation_collision(dir: &Path, destinations: &HashSet<&str>, suffixes: &HashSet<&str>) -> Result<bool, Failure> {
    let raw = exec::read(dir, &["ls-files", "--others", "--directory", "--no-empty-directory", "-z"])?;
    if raw.is_empty() || suffixes.is_empty() { return Ok(false); }
    let untracked = std::str::from_utf8(&raw).map_err(|_| Failure::Blocked)?;
    let aliases = cfg!(any(windows, target_os = "macos"));
    // Never claim ASCII folding resolves arbitrary Unicode filesystem
    // collation. This unusual, oversized prediction remains conservative.
    if aliases && (!untracked.is_ascii() || destinations.iter().chain(suffixes.iter()).any(|p| !p.is_ascii())) {
        return Ok(true);
    }
    let spelling = |p: &str| if aliases { p.to_ascii_lowercase() } else { p.to_owned() };
    let dests: HashSet<String> = destinations.iter().map(|p| spelling(p)).collect();
    let tails: HashSet<String> = suffixes.iter().map(|p| spelling(p)).collect();
    let dest_parents: HashSet<_> = dests.iter().flat_map(|p| parents(p).map(|(parent, _)| parent)).collect();
    let tail_parents: HashSet<_> = tails.iter().flat_map(|p| parents(p).map(|(parent, _)| parent)).collect();
    let tail_collision = |path: &str| {
        tails.contains(path) || tail_parents.contains(path)
            || parents(path).any(|(parent, _)| tails.contains(parent))
    };
    for raw in untracked.split_terminator('\0') {
        let path = spelling(raw.trim_end_matches('/'));
        let path = path.as_str();
        if dests.contains(path) || dest_parents.contains(path)
            || dests.contains("") && tail_collision(path)
            || parents(path).any(|(parent, tail)| dests.contains(parent) && tail_collision(tail))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 取り込み先で増えるファイルの場所に、git が管理していないファイルがあるか。
fn overwrites_ignored(dir: &Path, head: &str, upstream: &str, divergent: bool, rebase: bool) -> Result<Option<String>, Failure> {
    let direct = tree_changes(dir, head, upstream)?;
    let mut candidates = direct.written;
    if divergent {
        let bases = exec::read(dir, &["merge-base", "--all", head, upstream])?;
        let history = if rebase { Some(history_changes(dir, head, upstream)?) } else { None };
        if let Some(history) = &history { candidates.extend(history.written.iter().cloned()); }
        for base in std::str::from_utf8(&bases).map_err(|_| Failure::Blocked)?.lines() {
            let base = oid(base.as_bytes())?;
            let local = tree_changes(dir, &base, head)?;
            let remote = tree_changes(dir, &base, upstream)?;
            if !relocation_candidates(dir, &local, &remote, &mut candidates)?
                || !relocation_candidates(dir, &remote, &local, &mut candidates)?
                || if let Some(history) = &history {
                    !relocation_candidates(dir, &remote, history, &mut candidates)?
                        || !relocation_candidates(dir, history, &remote, &mut candidates)?
                } else { false }
            {
                return Err(Failure::UntrackedCollision(None));
            }
        }
        if bases.is_empty() { return Err(Failure::Blocked); }
    }

    if candidates.is_empty() { return Ok(None); }
    // Use exact index entries; a directory pathspec matching its descendants
    // is not evidence that an obstructing file or symlink is tracked.
    let index = exec::read(dir, &["ls-files", "-z"])?;
    let index: HashSet<&[u8]> = index.split(|byte| *byte == 0).collect();
    let tracked = |path: &str| index.contains(path.as_bytes());
    let mut deleted = HashSet::new();
    for path in direct.removed.iter().filter(|path| tracked(path)) {
        if let Some(key) = rename_alias(dir, path)? { deleted.insert(key); }
    }
    for path in candidates {
        let path = path.as_str();
        if let Some(parent) = blocker(dir, path)? {
            let parent = parent.strip_prefix(dir).map_or(Cow::Borrowed(path), |p| p.to_string_lossy());
            #[cfg(windows)]
            let parent = parent.replace('\\', "/");
            if !tracked(&parent) { return Ok(Some(parent.to_string())); }
            continue;
        }
        if tracked(path) { continue; }
        // A case-only name change on a case-insensitive filesystem can resolve
        // to a tracked entry being deleted. Distinct entries must not be exempt.
        if rename_alias(dir, path)?.is_some_and(|key| deleted.contains(&key)) {
            continue;
        }
        match std::fs::symlink_metadata(dir.join(path)) {
            // フォルダーがファイルに変わる場合は、中に管理していないファイルがなければよい。
            Ok(meta) if plain_directory(&meta) => {
                let others = exec::read(dir, &["ls-files", "--others", "-z", "--", path])?;
                if !others.is_empty() {
                    let first = others.split(|b| *b == 0).next().and_then(|b| std::str::from_utf8(b).ok()).filter(|p| !p.is_empty());
                    return Ok(Some(first.unwrap_or(path).to_owned()));
                }
            }
            Ok(_) => return Ok(Some(path.to_owned())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(Failure::Other(tf("Cannot read {path}: {error}", &[("path", &path), ("error", &e)]))),
        }
    }
    Ok(None)
}

#[cfg(windows)]
type WinEntryKey = ((u64, [u8; 16]), (u64, [u8; 16]), std::ffi::OsString);

#[cfg(windows)]
fn rename_alias(dir: &Path, rel: &str) -> Result<Option<WinEntryKey>, Failure> {
    use std::os::windows::{ffi::OsStringExt, fs::{MetadataExt, OpenOptionsExt}, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_ID_INFO, FILE_NAME_NORMALIZED, FILE_READ_ATTRIBUTES, FileIdInfo,
        GetFileInformationByHandleEx, GetFinalPathNameByHandleW, VOLUME_NAME_DOS,
    };
    if blocker(dir, rel)?.is_some() { return Ok(None); }
    fn open(path: &Path) -> Option<std::fs::File> {
        let file = std::fs::OpenOptions::new().access_mode(FILE_READ_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).open(path).ok()?;
        if file.metadata().ok()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 { return None; }
        Some(file)
    }
    fn id(file: &std::fs::File) -> Option<(u64, [u8; 16])> {
        let mut info = FILE_ID_INFO::default();
        // SAFETY: live handle and exact native output buffer.
        let ok = unsafe { GetFileInformationByHandleEx(file.as_raw_handle(), FileIdInfo,
            (&raw mut info).cast(), std::mem::size_of_val(&info) as u32) };
        if ok == 0 || info.FileId.Identifier == [0; 16] { return None; }
        Some((info.VolumeSerialNumber, info.FileId.Identifier))
    }
    fn stored_name(file: &std::fs::File) -> Option<std::ffi::OsString> {
        let mut buf = vec![0u16; 512];
        loop {
            // SAFETY: live handle and buffer; only use the returned length.
            let length = unsafe { GetFinalPathNameByHandleW(file.as_raw_handle(), buf.as_mut_ptr(),
                buf.len() as u32, FILE_NAME_NORMALIZED | VOLUME_NAME_DOS) } as usize;
            if length == 0 || length > 32768 { return None; }
            if length < buf.len() {
                return std::path::PathBuf::from(std::ffi::OsString::from_wide(&buf[..length]))
                    .file_name().map(std::ffi::OsStr::to_owned);
            }
            buf.resize(length + 1, 0);
        }
    }
    let path = dir.join(rel);
    Ok((|| {
        let parent = open(path.parent()?)?;
        if !parent.metadata().ok()?.is_dir() { return None; }
        let file = open(&path)?;
        // No cached path key; verify both real object identity and actual
        // basename from the very same open descriptor. Sibling hardlinks
        // and case-sensitive sibling names never share this key.
        Some((id(&parent)?, id(&file)?, stored_name(&file)?))
    })())
}

#[cfg(target_os = "macos")]
type MacEntryKey = (u64, u64, u64, u64, std::ffi::OsString);

#[cfg(target_os = "macos")]
fn rename_alias(dir: &Path, rel: &str) -> Result<Option<MacEntryKey>, Failure> {
    use std::os::unix::fs::MetadataExt;
    if blocker(dir, rel)?.is_some() { return Ok(None); }
    let path = dir.join(rel);
    let Some((meta, parent, name)) = (|| {
        let meta = path.symlink_metadata().ok()?;
        let parent = path.parent()?.symlink_metadata().ok()?;
        if !parent.is_dir() { return None; }
        let name = crate::paths::mac_entry_name(&path, &meta)?;
        Some((meta, parent, name))
    })() else { return Ok(None) };
    // Include the stored basename and parent identity; hard links with
    // different names are not the same directory entry.
    Ok(Some((parent.dev(), parent.ino(), meta.dev(), meta.ino(), name)))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn rename_alias(_: &Path, _: &str) -> Result<Option<String>, Failure> { Ok(None) }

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

#[derive(Debug, PartialEq, Eq)]
struct SwitchOrigin {
    branch: Option<Vec<u8>>,
    head: String,
}

fn switch_origin(dir: &Path) -> Result<SwitchOrigin, Failure> {
    let branch = exec::run(dir, &["symbolic-ref", "-q", "HEAD"], None, false)?;
    let branch = if branch.ok && branch.stdout.starts_with(b"refs/heads/") {
        Some(branch.stdout)
    } else if branch.exit_code == Some(1) && branch.stdout.is_empty() && branch.stderr.is_empty() {
        None // detached HEAD, distinct from any named branch at the same commit
    } else {
        return Err(fail(&t("Operation cancelled")));
    };
    let head = commit_oid(dir, "HEAD^{commit}")?;
    Ok(SwitchOrigin { branch, head })
}

fn stash_top(dir: &Path) -> Result<Option<String>, Failure> {
    let output = exec::run(dir, &["rev-parse", "-q", "--verify", "refs/stash"], None, false)?;
    if output.ok {
        Ok(Some(oid(&output.stdout)?))
    } else if output.exit_code == Some(1) && output.stdout.is_empty() && output.stderr.is_empty() {
        Ok(None)
    } else {
        Err(fail(&t("Operation cancelled")))
    }
}

fn stash_switch_note(name: &str) -> Result<String, Failure> {
    use ring::rand::{SecureRandom, SystemRandom};
    let mut nonce = [0u8; 16];
    SystemRandom::new().fill(&mut nonce).map_err(|_| fail(&t("Operation cancelled")))?;
    let nonce: String = nonce.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(format!("RustCode: changes before switching to {name} [{nonce}]"))
}

fn commit_parents(raw: &[u8]) -> Result<Vec<String>, Failure> {
    let end = raw.windows(2).position(|part| part == b"\n\n")
        .ok_or_else(|| fail(&t("Operation cancelled")))?;
    raw[..end].split(|&byte| byte == b'\n')
        .filter_map(|line| line.strip_prefix(b"parent "))
        .map(oid).collect()
}

fn is_our_stash(dir: &Path, created: &str, origin: &SwitchOrigin, note: &str) -> Result<bool, Failure> {
    let object = exec::read(dir, &["--no-replace-objects", "cat-file", "commit", created])?;
    let parents = commit_parents(&object)?;
    if parents.len() < 2 || parents.first() != Some(&origin.head) {
        return Ok(false);
    }
    let subject = exec::read(dir, &["log", "-1", "--encoding=UTF-8", "--format=%s", created])?;
    let subject = std::str::from_utf8(&subject).map_err(|_| fail(&t("Operation cancelled")))?;
    Ok(subject.trim_end().ends_with(&format!(": {note}")))
}

fn rollback_matches(origin: &SwitchOrigin, current: Option<&SwitchOrigin>, created: &str, top: Option<&str>, clean: bool) -> bool {
    current == Some(origin) && top == Some(created) && clean
}

fn stash_push_failed(stderr: String) -> Failure {
    fail(&format!(
        "{}: {}. Stash creation may have partially completed. Review the stash and working tree before retrying; no stash was restored or removed automatically.",
        t("Operation cancelled"), exec::describe(&stderr),
    ))
}

fn stash_kept(detail: &str) -> Failure {
    fail(&format!("{}: {detail} No stash was removed automatically; review Source Control.", t("Operation cancelled")))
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

fn plain_directory(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return false;
        }
    }
    meta.is_dir()
}

/// 親がファイルやリンクに置き換わった場合は、最初の一つを返す。その先は調べない。
fn blocker(dir: &Path, rel: &str) -> Result<Option<std::path::PathBuf>, Failure> {
    let mut path = dir.to_path_buf();
    let Some((parents, _)) = rel.rsplit_once('/') else { return Ok(None) };
    for part in parents.split('/') {
        path.push(part);
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if !plain_directory(&meta) => return Ok(Some(path)),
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
    // These are the actual Git blobs, after its clean conversion for Stage.
    // The UI compares raw working-tree text, so checking its EOLs would
    // wrongly reject ordinary CRLF worktrees with an LF-normalizing filter.
    if !compatible_line_endings(&index, &other) {
        let whole = if stage { t("Stage File") } else { t("Unstage File") };
        return Err(fail(&format!("{} · {}", t("Unsupported encoding or mixed line endings."), whole)));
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum LineEndings {
    None,
    Lf,
    CrLf,
    Mixed,
}

/// A partial splice preserves raw line bytes. A bare CR or either mixed EOL
/// format cannot be spliced without guessing which format the index should use.
fn line_endings(bytes: &[u8]) -> LineEndings {
    let mut style = LineEndings::None;
    for (i, &byte) in bytes.iter().enumerate() {
        if byte == b'\r' && bytes.get(i + 1) != Some(&b'\n') {
            return LineEndings::Mixed;
        }
        if byte == b'\n' {
            let current = if i > 0 && bytes[i - 1] == b'\r' {
                LineEndings::CrLf
            } else {
                LineEndings::Lf
            };
            if style != LineEndings::None && style != current {
                return LineEndings::Mixed;
            }
            style = current;
        }
    }
    style
}

fn compatible_line_endings(a: &[u8], b: &[u8]) -> bool {
    let (a, b) = (line_endings(a), line_endings(b));
    a != LineEndings::Mixed && b != LineEndings::Mixed
        && (a == b || a == LineEndings::None || b == LineEndings::None)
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
    fn partial_splice_requires_compatible_uniform_line_endings() {
        assert!(compatible_line_endings(b"a\nb\n", b"x\ny"));
        assert!(compatible_line_endings(b"a\r\nb\r\n", b"x\r\ny"));
        assert!(compatible_line_endings(b"a", b"x\r\ny"));
        assert!(compatible_line_endings(b"a\n", b"x"));
        assert!(compatible_line_endings(b"a", b"x"));
        assert!(!compatible_line_endings(b"a\r\n", b"x\n"));
        assert!(!compatible_line_endings(b"a\r\nb\n", b"x\n"));
        assert!(!compatible_line_endings(b"a\n", b"x\r\ny\n"));
        assert!(!compatible_line_endings(b"a\rb", b"x"));
    }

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


#[cfg(test)]
mod rollback_tests {
    use super::*;

    #[test]
    fn stash_creation_failure_preserves_git_reason_and_warns_to_review_state() {
        let Failure::Other(reason) = stash_push_failed("fixture error".into()) else {
            panic!("expected a descriptive error");
        };
        assert!(reason.contains("fixture error"));
        assert!(reason.contains("stash and working tree"));
        assert!(reason.contains("no stash was restored or removed automatically"));
    }

    #[test]
    fn raw_commit_header_distinguishes_zero_one_and_multiple_parents() {
        let tree = "a".repeat(40);
        let first = "b".repeat(40);
        let second = "c".repeat(40);
        let root = format!("tree {tree}\n\nparent {first} is only a message\n");
        let normal = format!("tree {tree}\nparent {first}\n\nmessage\n");
        let merge = format!("tree {tree}\nparent {first}\nparent {second}\n\nmessage\n");
        assert!(commit_parents(root.as_bytes()).unwrap().is_empty());
        assert_eq!(commit_parents(normal.as_bytes()).unwrap().as_slice(), std::slice::from_ref(&first));
        assert_eq!(commit_parents(merge.as_bytes()).unwrap(), [first, second]);
        assert!(commit_parents(b"tree incomplete").is_err());
    }

    #[test]
    fn automatic_stash_rollback_requires_exact_known_state() {
        let orig = SwitchOrigin { branch: Some(b"refs/heads/main\n".to_vec()), head: "a".repeat(40) };
        let switched = SwitchOrigin { branch: Some(b"refs/heads/other\n".to_vec()), head: orig.head.clone() };
        let new_head = SwitchOrigin { branch: orig.branch.clone(), head: "b".repeat(40) };
        let detached = SwitchOrigin { branch: None, head: orig.head.clone() };
        let created = "c".repeat(40);
        let other_stash = "d".repeat(40);
        let allowed = |current, top, clean| rollback_matches(&orig, current, &created, top, clean);
        assert!(allowed(Some(&orig), Some(&created), true));
        assert!(!allowed(Some(&switched), Some(&created), true));
        assert!(!allowed(Some(&new_head), Some(&created), true));
        assert!(!allowed(Some(&detached), Some(&created), true));
        assert!(!allowed(None, Some(&created), true));
        assert!(!allowed(Some(&orig), Some(&other_stash), true));
        assert!(!allowed(Some(&orig), None, true));
        assert!(!allowed(Some(&orig), Some(&created), false));
    }
}
