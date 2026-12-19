//! プラグインの権限と、利用者の承認の保存。
//!
//! 承認はプラグインのフォルダーの外(データフォルダー)に保存する。権限の集合、実行形式、
//! 起動するコマンドのどれかが変わったら、もう一度たずねる。自動で許可することはない。
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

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

#[derive(Default)]
pub struct PermissionStore {
    /// None なら保存しない(テストなど)。
    file: Option<PathBuf>,
    grants: BTreeMap<String, Grant>,
}

impl PermissionStore {
    pub fn load(file: PathBuf) -> Self {
        // 読めなければ、何も承認していないことにする。
        let grants = std::fs::read(&file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self { file: Some(file), grants }
    }

    pub fn approval(&self, id: &str, request: &Grant) -> Approval {
        if request.permissions.is_empty() {
            return Approval::NotRequired;
        }
        match self.grants.get(id) {
            Some(grant) if grant == request => Approval::Granted,
            Some(_) => Approval::Changed,
            None => Approval::Needed,
        }
    }

    /// 利用者が確認画面で許可したときだけ呼ぶ。
    pub fn grant(&mut self, id: &str, grant: Grant) -> Result<(), String> {
        self.grants.insert(id.to_owned(), grant);
        self.save()
    }

    /// フォルダーがもう存在しない承認を捨てる(`folders` は、いまあるフォルダーの名前を小文字にしたもの)。
    /// 消したプラグインの承認が残っていると、あとで同じ名前・同じ宣言の別のものが、確認なしで動いてしまう。
    pub fn retain_folders(&mut self, folders: &BTreeSet<String>) -> Result<(), String> {
        let before = self.grants.len();
        self.grants.retain(|_, grant| folders.contains(&grant.folder.to_lowercase()));
        if self.grants.len() == before { Ok(()) } else { self.save() }
    }

    pub fn revoke(&mut self, id: &str) -> Result<(), String> {
        if self.grants.remove(id).is_none() {
            return Ok(());
        }
        self.save()
    }

    fn save(&self) -> Result<(), String> {
        let Some(file) = &self.file else { return Ok(()) };
        let write = || -> std::io::Result<()> {
            if let Some(dir) = file.parent() {
                std::fs::create_dir_all(dir)?;
            }
            // 途中で失敗しても、壊れたファイルを残さない。
            let temporary = file.with_extension("json.tmp");
            std::fs::write(&temporary, serde_json::to_vec_pretty(&self.grants)?)?;
            std::fs::rename(&temporary, file)
        };
        write().map_err(|e| crate::tr!("Cannot save the permission approval: {error}", error = e))
    }
}
