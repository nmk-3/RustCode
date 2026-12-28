//! 作業ツリーと `.git` の変更の監視(ターミナルでの操作などを反映する)。
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}};
use std::time::Instant;

use eframe::egui;
use notify::{EventKind, RecursiveMode, Watcher};

use super::exec;

#[derive(Default)]
struct Changes {
    at: Option<Instant>,
    ignore: bool,
}

pub struct Watch {
    _watcher: notify::RecommendedWatcher,
    /// まだ反映していない変更のうち、最初に気づいた時刻。
    changed: Arc<Mutex<Changes>>,
    degraded: Arc<AtomicBool>,
}

impl Watch {
    pub fn start(top: &Path, ctx: egui::Context) -> Option<Self> {
        let changed = Arc::new(Mutex::new(Changes::default()));
        // 作業ツリーを分けている場合、git の状態は作業ツリーの外にある。
        let dot = top.join(".git");
        let linked = (!dot.is_dir()).then(|| exec::own_git_dir(top)).flatten().map(|own| {
            let own = own.canonicalize().map_or(own, without_prefix);
            let common = std::fs::read_to_string(own.join("commondir")).ok().and_then(|text| {
                own.join(exec::native(text.trim())).canonicalize().ok().map(without_prefix)
            });
            (own, common)
        });
        let mut git_dirs = vec![dot.clone()];
        if let Some((own, common)) = &linked {
            // 専用のフォルダーは共有のフォルダーの中にあるので、先に調べる。
            git_dirs.push(own.clone());
            git_dirs.extend(common.clone());
        }
        let shared = changed.clone();
        let degraded = Arc::new(AtomicBool::new(false));
        let event_degraded = degraded.clone();
        let mut watcher = notify::RecommendedWatcher::new(move |event: notify::Result<notify::Event>| {
            if event.is_err() { event_degraded.store(true, Ordering::Release); }
            let relevant = match &event {
                Ok(event) => {
                    !matches!(event.kind, EventKind::Access(_))
                        && (event.need_rescan() || event.paths.iter().any(|p| matters(&git_dirs, p)))
                }
                Err(_) => true,
            };
            if relevant && let Ok(mut changed) = shared.lock() {
                changed.ignore |= match &event {
                    Ok(event) => event.need_rescan()
                        || event.paths.iter().any(|path| ignore_matters(&git_dirs, path, &event.kind)),
                    Err(_) => true,
                };
                if changed.at.is_none() {
                    changed.at = Some(Instant::now());
                    ctx.request_repaint();
                }
            }
        }, notify::Config::default().with_follow_symlinks(false)).ok()?;
        let mut watch = |path: &Path, mode| {
            if watcher.watch(path, mode).is_err() { degraded.store(true, Ordering::Release); }
        };
        watch(top, RecursiveMode::Recursive);
        // A failed worktree traversal need not also lose the important Git
        // metadata monitors. Periodic status refresh covers any missing paths.
        if let Some((own, common)) = linked {
            watch(&own, RecursiveMode::NonRecursive);
            if own.join("info").is_dir() { watch(&own.join("info"), RecursiveMode::NonRecursive); }
            if let Some(common) = common {
                watch(&common, RecursiveMode::NonRecursive);
                watch(&common.join("refs"), RecursiveMode::Recursive);
                if common.join("info").is_dir() { watch(&common.join("info"), RecursiveMode::NonRecursive); }
            }
        } else if degraded.load(Ordering::Acquire) && dot.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            watch(&dot, RecursiveMode::NonRecursive);
            if dot.join("refs").symlink_metadata().is_ok_and(|m| m.is_dir()) {
                watch(&dot.join("refs"), RecursiveMode::Recursive);
            }
        }
        Some(Self { _watcher: watcher, changed, degraded })
    }

    pub fn degraded(&self) -> bool {
        self.degraded.load(Ordering::Acquire)
    }

    pub fn changed_at(&self) -> Option<Instant> {
        self.changed.lock().ok().and_then(|c| c.at)
    }

    pub fn clear(&self) -> bool {
        self.changed.lock().map(|mut changed| std::mem::take(&mut *changed).ignore).unwrap_or(true)
    }
}

/// `canonicalize` が付ける `\\?\` を外す。
fn without_prefix(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let text = path.to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\").filter(|rest| rest.as_bytes().get(1) == Some(&b':')) {
            return rest.into();
        }
    }
    path
}

/// `.git` の中は、状態が変わるファイルだけを見る。
fn matters(git_dirs: &[PathBuf], path: &Path) -> bool {
    let Some(inside) = git_dirs.iter().find_map(|dir| path.strip_prefix(dir).ok()) else {
        return true;
    };
    if inside.extension().is_some_and(|e| e == "lock") {
        return false;
    }
    inside.starts_with("refs")
        || ["index", "HEAD", "MERGE_HEAD", "packed-refs", "config", "config.worktree", "commondir", "info", "info/exclude"]
            .iter().any(|name| inside == Path::new(name))
}

// Ordinary worktree file writes do not affect ignore rules. Structural
// events can replace a rule subtree/entry type, and the index affects tracking.
fn ignore_matters(git_dirs: &[PathBuf], path: &Path, kind: &EventKind) -> bool {
    if let Some(inside) = git_dirs.iter().find_map(|dir| path.strip_prefix(dir).ok()) {
        return ["index", "HEAD", "config", "config.worktree", "commondir", "info", "info/exclude"]
            .iter().any(|name| inside == Path::new(name));
    }
    path.file_name().is_some_and(|name| name == ".gitignore")
        || matches!(kind, EventKind::Create(_) | EventKind::Remove(_) | EventKind::Modify(notify::event::ModifyKind::Name(_)) | EventKind::Any | EventKind::Other)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinary_build_content_writes_do_not_invalidate_ignore_rules() {
        use notify::event::{DataChange, ModifyKind};
        let repo = Path::new("repo");
        let git = [repo.join(".git")];
        let content = EventKind::Modify(ModifyKind::Data(DataChange::Content));
        assert!(!ignore_matters(&git, &repo.join("target/build.log"), &content));
        for path in ["sub/.gitignore", ".git/index", ".git/info/exclude", ".git/config"] {
            assert!(ignore_matters(&git, &repo.join(path), &content), "{path}");
        }
    }

    #[test]
    fn only_meaningful_git_files_trigger() {
        let repo = Path::new("repo");
        let git = [repo.join(".git")];
        for (path, expected) in [
            ("a.txt", true),
            (".git/index", true),
            (".git/index.lock", false),
            (".git/HEAD", true),
            (".git/config", true),
            (".git/info/exclude", true),
            (".git/refs/heads/main", true),
            (".git/objects/ab/cd", false),
            (".git", false),
        ] {
            assert_eq!(matters(&git, &repo.join(path)), expected, "{path}");
        }
        // 分けた作業ツリー: 専用のフォルダーは共有のフォルダーの中にある。
        let repo = Path::new("main");
        let linked = [repo.join(".git/worktrees/w"), repo.join(".git")];
        for (path, expected) in [
            (".git/worktrees/w/index", true),
            (".git/worktrees/w/index.lock", false),
            (".git/refs/heads/w", true),
            (".git/objects/ab", false),
        ] {
            assert_eq!(matters(&linked, &repo.join(path)), expected, "{path}");
        }
    }
}
