//! プラグインの権限と、利用者の承認の保存。
//!
//! 承認はプラグインのフォルダーの外(データフォルダー)に保存する。権限の集合、実行形式、
//! 起動するコマンドのどれかが変わったら、もう一度たずねる。自動で許可することはない。
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::manifest::RuntimeKind;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Permission {
    #[serde(rename = "workspace.read")]
    WorkspaceRead,
    #[serde(rename = "workspace.write")]
    WorkspaceWrite,
    #[serde(rename = "fs")]
    Fs,
    #[serde(rename = "process")]
    Process,
    #[serde(rename = "network")]
    Network,
    #[serde(rename = "clipboard")]
    Clipboard,
}

impl Permission {
    /// plugin.toml に書く名前。
    pub fn name(self) -> &'static str {
        match self {
            Self::WorkspaceRead => "workspace.read",
            Self::WorkspaceWrite => "workspace.write",
            Self::Fs => "fs",
            Self::Process => "process",
            Self::Network => "network",
            Self::Clipboard => "clipboard",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::WorkspaceRead => crate::i18n::mark("Read files in the folder"),
            Self::WorkspaceWrite => crate::i18n::mark("Change files in the folder"),
            Self::Fs => crate::i18n::mark("Access all files on this PC"),
            Self::Process => crate::i18n::mark("Run external programs (can do anything)"),
            Self::Network => crate::i18n::mark("Network access"),
            Self::Clipboard => crate::i18n::mark("Clipboard"),
        }
    }

    /// 許可すると何ができるようになるか。
    pub fn description(self) -> &'static str {
        match self {
            Self::WorkspaceRead => crate::i18n::mark("Can read the contents of every file in the open folder."),
            Self::WorkspaceWrite => {
                crate::i18n::mark("Can create, change and delete files in the open folder. This includes files that other tools run later, such as build scripts.")
            }
            Self::Fs => {
                crate::i18n::mark("Can read, change and delete every file on this PC that you can access. For example, by registering a program to start automatically, it can do the same as running a program.")
            }
            Self::Process => {
                crate::i18n::mark("Can run external programs, and can do anything you can do on this PC. Limits on other permissions and the protection of RustCode's settings become meaningless. Approve only if you fully trust the author.")
            }
            Self::Network => {
                crate::i18n::mark("Can connect to the internet and internal networks to send and receive data. It can also send the contents of open files elsewhere.")
            }
            Self::Clipboard => {
                crate::i18n::mark("Can read and change the clipboard. Copied passwords and similar data could be read.")
            }
        }
    }

    pub fn high_risk(self) -> bool {
        matches!(self, Self::Process | Self::Fs)
    }
}

/// 承認の対象。これが変わったら、承認し直す。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Grant {
    pub folder: String,
    pub runtime: RuntimeKind,
    #[serde(default)]
    pub command: Vec<String>,
    pub permissions: BTreeSet<Permission>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Approval {
    /// 権限を求めていないので、承認は要らない。
    NotRequired,
    Granted,
    /// Stopped locally, but removing the saved grant still needs to be retried.
    RevokePending,
    /// まだ承認されていない。
    Needed,
    /// 以前の承認から、権限か起動コマンドが変わった。
    Changed,
}

impl Approval {
    /// コードを実行してよい。
    pub fn allows_running(self) -> bool {
        matches!(self, Self::NotRequired | Self::Granted)
    }
}

type Grants = BTreeMap<String, Grant>;
const MAX_STORE_BYTES: usize = 4 * 1024 * 1024;

fn read_store(path: &Path) -> io::Result<Grants> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Grants::new()),
        Err(e) => return Err(e),
    };
    let mut bytes = Vec::new();
    file.take(MAX_STORE_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_STORE_BYTES {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "permission store too large"));
    }
    Ok(serde_json::from_slice(&bytes)?)
}

/// Holds the permission transaction lock for the entire read/edit/write scope.
struct PermissionWriteLock {
    _file: std::fs::File,
}

impl PermissionWriteLock {
    fn acquire(file: &Path) -> io::Result<Self> {
        // Never unlink this sidecar: all instances must lock the same object
        // even when the JSON file itself is atomically replaced.
        let lock = std::fs::File::options().read(true).write(true).create(true).truncate(false)
            .open(file.with_extension("json.lock"))?;
        lock.try_lock().map_err(io::Error::other)?;
        Ok(Self { _file: lock })
    }
}

#[cfg(unix)]
impl Drop for PermissionWriteLock {
    fn drop(&mut self) {
        // A simultaneous fork can briefly keep the file description alive
        // despite CLOEXEC. End the exclusive lock with the transaction scope.
        let _ = self._file.unlock();
    }
}

#[derive(Default)]
pub struct PermissionStore {
    /// None is the intentionally nonpersistent store used by tests.
    file: Option<PathBuf>,
    grants: Grants,
    pending_revocations: BTreeSet<String>,
}

impl PermissionStore {
    pub fn load(file: PathBuf) -> Self {
        let grants = read_store(&file).unwrap_or_default();
        Self { file: Some(file), grants, pending_revocations: BTreeSet::new() }
    }

    pub fn refresh(&mut self) {
        if let Some(file) = &self.file {
            self.grants = read_store(file).unwrap_or_default();
        }
    }

    pub fn persistent(&self) -> bool {
        self.file.is_some()
    }

    pub fn approval(&self, id: &str, request: &Grant) -> Approval {
        if request.permissions.is_empty() {
            return Approval::NotRequired;
        }
        if self.pending_revocations.contains(id) {
            return Approval::RevokePending;
        }
        match self.grants.get(id) {
            Some(grant) if grant == request => Approval::Granted,
            Some(_) => Approval::Changed,
            None => Approval::Needed,
        }
    }

    pub fn grant(&mut self, id: &str, grant: Grant) -> Result<(), String> {
        self.change(|grants| grants.insert(id.to_owned(), grant.clone()).as_ref() != Some(&grant))
    }

    pub fn retain_folders(&mut self, folders: &BTreeSet<String>) -> Result<(), String> {
        // Prune only records seen before the directory scan. A grant newly
        // approved or replaced by another instance isn't part of that scan.
        let gone: Grants = self.grants.iter()
            .filter(|(_, grant)| !folders.contains(&super::normalize_folder(&grant.folder)))
            .map(|(id, grant)| (id.clone(), grant.clone())).collect();
        if gone.is_empty() { return Ok(()); }
        self.change(|grants| {
            let before = grants.len();
            grants.retain(|id, grant| gone.get(id) != Some(grant));
            grants.len() != before
        })
    }

    pub fn revoke(&mut self, id: &str) -> Result<(), String> {
        let result = self.change(|grants| grants.remove(id).is_some());
        if result.is_err() {
            self.pending_revocations.insert(id.to_owned());
        } else {
            self.pending_revocations.remove(id);
        }
        result
    }

    fn change(&mut self, edit: impl FnOnce(&mut Grants) -> bool) -> Result<(), String> {
        let Some(file) = &self.file else {
            edit(&mut self.grants);
            return Ok(());
        };
        let result = (|| -> io::Result<Grants> {
            if let Some(dir) = file.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let _lock = PermissionWriteLock::acquire(file)?;
            let mut grants = read_store(file)?;
            if edit(&mut grants) {
                let bytes = serde_json::to_vec_pretty(&grants)?;
                if bytes.len() > MAX_STORE_BYTES {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "permission store too large"));
                }
                crate::document::write_encoded_file(file, &bytes, crate::document::Encoding::Utf8)?;
            }
            Ok(grants)
        })();
        match result {
            Ok(grants) => { self.grants = grants; Ok(()) }
            Err(e) => { self.refresh(); Err(crate::tr!("Cannot save the permission approval: {error}", error = e)) }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn permission_write_lock_releases_at_end_of_scope_even_with_inherited_descriptor() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("permissions.json");
        let first = PermissionWriteLock::acquire(&path).unwrap();
        let inherited = first._file.try_clone().unwrap();
        assert!(PermissionWriteLock::acquire(&path).is_err());
        drop(first);
        let second = PermissionWriteLock::acquire(&path).expect("completed permission write retained its lock");
        assert!(PermissionWriteLock::acquire(&path).is_err());
        drop(inherited);
        assert!(PermissionWriteLock::acquire(&path).is_err());
        drop(second);
        assert!(PermissionWriteLock::acquire(&path).is_ok());
    }
}
