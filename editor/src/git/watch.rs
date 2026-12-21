//! 作業ツリーと `.git` の変更の監視(ターミナルでの操作などを反映する)。
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use eframe::egui;
use notify::{EventKind, RecursiveMode, Watcher};

use super::exec;

pub struct Watch {
    _watcher: notify::RecommendedWatcher,
    /// まだ反映していない変更のうち、最初に気づいた時刻。
    changed: Arc<Mutex<Option<Instant>>>,
}

impl Watch {
    pub fn start(top: &Path, ctx: egui::Context) -> Option<Self> {
        let changed = Arc::new(Mutex::new(None));
        // 作業ツリーを分けている場合、git の状態は作業ツリーの外にある。
        let dot = top.join(".git");
        let linked = (!dot.is_dir()).then(|| exec::own_git_dir(top)).flatten().map(|own| {
            let own = own.canonicalize().map_or(own, without_prefix);
            let common = std::fs::read_to_string(own.join("commondir")).ok().and_then(|text| {
                own.join(exec::native(text.trim())).canonicalize().ok().map(without_prefix)
            });
            (own, common)
        });
        let mut git_dirs = vec![dot];
        if let Some((own, common)) = &linked {
            // 専用のフォルダーは共有のフォルダーの中にあるので、先に調べる。
            git_dirs.push(own.clone());
            git_dirs.extend(common.clone());
        }
        let shared = changed.clone();
        let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            let relevant = match &event {
                Ok(event) => {
                    !matches!(event.kind, EventKind::Access(_))
                        && (event.need_rescan() || event.paths.iter().any(|p| matters(&git_dirs, p)))
                }
                Err(_) => true,
            };
            if relevant
                && let Ok(mut changed) = shared.lock()
                && changed.is_none()
            {
                *changed = Some(Instant::now());
                ctx.request_repaint();
            }
        })
        .ok()?;
        watcher.watch(top, RecursiveMode::Recursive).ok()?;
        // 監視できなくても、作業ツリーの監視は使う。
        if let Some((own, common)) = linked {
            let _ = watcher.watch(&own, RecursiveMode::NonRecursive);
            if let Some(common) = common {
                let _ = watcher.watch(&common, RecursiveMode::NonRecursive);
                let _ = watcher.watch(&common.join("refs"), RecursiveMode::Recursive);
            }
        }
        Some(Self { _watcher: watcher, changed })
    }

    pub fn changed_at(&self) -> Option<Instant> {
        self.changed.lock().ok().and_then(|c| *c)
    }

    pub fn clear(&self) {
        if let Ok(mut changed) = self.changed.lock() {
            *changed = None;
        }
    }
}

/// `canonicalize` が付ける `\\?\` を外す。
fn without_prefix(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\").filter(|rest| rest.as_bytes().get(1) == Some(&b':')) {
        Some(rest) => rest.into(),
        None => path,
    }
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
        || ["index", "HEAD", "MERGE_HEAD", "packed-refs"].iter().any(|name| inside == Path::new(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_meaningful_git_files_trigger() {
        let git = [PathBuf::from("C:\\repo\\.git")];
        for (path, expected) in [
            ("C:\\repo\\a.txt", true),
            ("C:\\repo\\.git\\index", true),
            ("C:\\repo\\.git\\index.lock", false),
            ("C:\\repo\\.git\\HEAD", true),
            ("C:\\repo\\.git\\refs\\heads\\main", true),
            ("C:\\repo\\.git\\objects\\ab\\cd", false),
            ("C:\\repo\\.git", false),
        ] {
            assert_eq!(matters(&git, Path::new(path)), expected, "{path}");
        }
        // 分けた作業ツリー: 専用のフォルダーは共有のフォルダーの中にある。
        let linked = [PathBuf::from("C:\\m\\.git\\worktrees\\w"), PathBuf::from("C:\\m\\.git")];
        for (path, expected) in [
            ("C:\\m\\.git\\worktrees\\w\\index", true),
            ("C:\\m\\.git\\worktrees\\w\\index.lock", false),
            ("C:\\m\\.git\\refs\\heads\\w", true),
            ("C:\\m\\.git\\objects\\ab", false),
        ] {
            assert_eq!(matters(&linked, Path::new(path)), expected, "{path}");
        }
    }
}
