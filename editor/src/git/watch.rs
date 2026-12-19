//! 作業ツリーと `.git` の変更の監視(ターミナルでの操作などを反映する)。
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use eframe::egui;
use notify::{EventKind, RecursiveMode, Watcher};

pub struct Watch {
    _watcher: notify::RecommendedWatcher,
    /// まだ反映していない変更のうち、最初に気づいた時刻。
    changed: Arc<Mutex<Option<Instant>>>,
}

impl Watch {
    pub fn start(top: &Path, ctx: egui::Context) -> Option<Self> {
        let changed = Arc::new(Mutex::new(None));
        let (shared, git_dir) = (changed.clone(), top.join(".git"));
        let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            let relevant = match &event {
                Ok(event) => {
                    !matches!(event.kind, EventKind::Access(_))
                        && (event.need_rescan() || event.paths.iter().any(|p| matters(&git_dir, p)))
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

/// `.git` の中は、状態が変わるファイルだけを見る。
fn matters(git_dir: &Path, path: &Path) -> bool {
    let Ok(inside) = path.strip_prefix(git_dir) else {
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
        let git = Path::new("C:\\repo\\.git");
        for (path, expected) in [
            ("C:\\repo\\a.txt", true),
            ("C:\\repo\\.git\\index", true),
            ("C:\\repo\\.git\\index.lock", false),
            ("C:\\repo\\.git\\HEAD", true),
            ("C:\\repo\\.git\\refs\\heads\\main", true),
            ("C:\\repo\\.git\\objects\\ab\\cd", false),
            ("C:\\repo\\.git", false),
        ] {
            assert_eq!(matters(git, Path::new(path)), expected, "{path}");
        }
    }
}
