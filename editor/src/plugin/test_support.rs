//! プラグインのテストで使う一時フォルダーとホスト。
use std::path::{Path, PathBuf};

use super::PluginHost;
use crate::paths::TempDir;

impl TempDir {
    pub(super) fn with_plugins() -> Self {
        let mut dir = Self::new("plugins");
        // パスの保護を検証するときに、8.3 形式や大文字小文字の違いが残らないようにする。
        let real = dir.0.canonicalize().unwrap();
        dir.0 = real.to_string_lossy().strip_prefix(r"\\?\").map(PathBuf::from).unwrap_or(real);
        std::fs::create_dir_all(dir.plugins()).unwrap();
        std::fs::create_dir_all(dir.data()).unwrap();
        dir
    }

    pub(super) fn plugins(&self) -> PathBuf {
        self.0.join("plugins")
    }

    pub(super) fn data(&self) -> PathBuf {
        self.0.join("data")
    }

    pub(super) fn plugin(&self, id: &str, extra: &str, script: &str) -> PathBuf {
        // mklink に渡せるようにパスの区切りは OS に合わせる。
        self.write_plugin(Path::new("plugins").join(id), &format!("id='{id}'\nname='{id}'\n{extra}"), script)
    }

    pub(super) fn write_plugin(&self, folder: impl AsRef<Path>, manifest: &str, script: &str) -> PathBuf {
        let dir = self.0.join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("plugin.toml"), manifest).unwrap();
        std::fs::write(dir.join("main.rhai"), script).unwrap();
        dir
    }

    pub(super) fn host(&self) -> PluginHost {
        let mut host = PluginHost::default();
        host.set_data_dir(&self.data());
        host.load(&self.plugins(), &Default::default());
        host
    }
}
