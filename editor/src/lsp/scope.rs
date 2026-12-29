//! A grant belongs to this server's workspace, not to every currently open tab.
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct DocumentScope {
    root: Option<PathBuf>,
    selected: Option<PathBuf>,
    // Presentation checks run every frame. Actual document transfers never trust this cache.
    recent: RefCell<HashMap<PathBuf, (Instant, bool)>>,
}

impl DocumentScope {
    pub fn reset(&mut self, root: Option<&Path>) {
        self.selected = root.map(Path::to_owned);
        self.root = root.and_then(|p| p.canonicalize().ok());
        self.recent.get_mut().clear();
    }

    pub fn same_root(&self, path: &Path) -> bool {
        self.root.as_ref().is_some_and(|root| path.canonicalize().is_ok_and(|actual| actual == *root))
    }

    pub fn contains_recorded(&self, canonical_source: &Path) -> bool {
        self.root.as_ref().is_some_and(|root| canonical_source.starts_with(root))
    }

    pub fn contains_cached(&self, path: &Path) -> bool {
        const TTL: Duration = Duration::from_secs(1);
        let mut recent = self.recent.borrow_mut();
        if let Some(&(at, inside)) = recent.get(path)
            && at.elapsed() < TTL
        {
            return inside;
        }
        let inside = self.contains_now(path);
        if recent.len() >= 1024 {
            recent.retain(|_, (at, _)| at.elapsed() < TTL);
        }
        if recent.len() < 1024 {
            recent.insert(path.to_owned(), (Instant::now(), inside));
        }
        inside
    }

    pub fn contains_now(&self, path: &Path) -> bool {
        let Some(root) = &self.root else { return false };
        if !path.is_absolute()
            || !(self.selected.as_deref().is_some_and(|dir| path.starts_with(dir))
                || crate::plugin::probe_is_safe(path, Some(root)))
        {
            return false;
        }
        let real = match path.canonicalize() {
            Ok(real) => real,
            // A deleted tab may still be open. Only allow a genuinely missing leaf of a
            // resolvable parent, never a dangling link or an inaccessible directory.
            Err(e) if e.kind() == ErrorKind::NotFound
                && path.symlink_metadata().is_err_and(|e| e.kind() == ErrorKind::NotFound) => {
                let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else { return false };
                let Ok(parent) = parent.canonicalize() else { return false };
                parent.join(name)
            }
            Err(_) => return false,
        };
        // rx-lsp indexes physical paths. An alternative symlink/case spelling
        // cannot be sent as a second document identity; reject rather than
        // merge unrelated URI entries or let a re-pointed path reuse a buffer.
        if super::text::normalize(&real) != super::text::normalize(path) { return false; }
        // On macOS, also recognize case/normalization aliases by actual directory identity.
        #[cfg(target_os = "macos")]
        { crate::plugin::inside(&real, root) }
        #[cfg(not(target_os = "macos"))]
        { real.starts_with(root) }
    }
}
