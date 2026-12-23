use std::path::PathBuf;

/// 読み取り用の配布資材の場所。
#[cfg(target_os = "linux")]
pub fn app_root() -> PathBuf {
    crate::platform::paths::linux::roots().assets.clone()
}

#[cfg(target_os = "macos")]
pub fn app_root() -> PathBuf {
    crate::platform::paths::macos::roots().assets.clone()
}

/// アプリのルート。`RUSTCODE_HOME`、なければ exe から親をたどって `plugins` を持つフォルダー。
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn app_root() -> PathBuf {
    if let Some(home) = std::env::var_os("RUSTCODE_HOME") {
        return home.into();
    }
    let exe = std::env::current_exe().unwrap_or_default();
    exe.ancestors()
        .skip(1)
        .find(|dir| dir.join("plugins").is_dir())
        .or_else(|| exe.parent())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// ユーザーがプラグインを入れる場所。
pub fn plugins_dir() -> PathBuf {
    #[cfg(target_os = "linux")]
    return crate::platform::paths::linux::roots().user_plugins.clone();
    #[cfg(target_os = "macos")]
    return crate::platform::paths::macos::roots().user_plugins.clone();
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    app_root().join("plugins")
}

/// 同梱されたプラグインの読み取り場所。
pub fn bundled_plugins_dir() -> PathBuf {
    app_root().join("plugins")
}

/// 設定ファイルを保存する場所。Windows の既存の場所は変えない。
pub fn config_dir() -> PathBuf {
    #[cfg(target_os = "linux")]
    return crate::platform::paths::linux::roots().config.clone();
    #[cfg(target_os = "macos")]
    return crate::platform::paths::macos::roots().config.clone();
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    data_dir()
}

pub fn data_dir() -> PathBuf {
    #[cfg(target_os = "linux")]
    return crate::platform::paths::linux::roots().data.clone();
    #[cfg(target_os = "macos")]
    return crate::platform::paths::macos::roots().data.clone();
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    app_root().join("data")
}

/// テストごとに新しい場所を確保し、失敗で途中から抜けた場合も後片付けする。
#[cfg(test)]
pub struct TempDir(pub PathBuf);

#[cfg(test)]
impl TempDir {
    pub fn new(tag: &str) -> Self {
        let dir = tempfile::Builder::new().prefix(&format!("rustcode-{tag}-")).tempdir().unwrap();
        // Windows では一時的にロックされることがあるので、下の Drop で削除を再試行する。
        Self(dir.keep())
    }

    pub fn file(&self, relative: &str, text: &str) -> PathBuf {
        let path = self.0.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }
}

#[cfg(test)]
impl Drop for TempDir {
    fn drop(&mut self) {
        remove_dir_retrying(&self.0);
    }
}

/// テストの一時フォルダーを消す。ウイルス対策ソフトなどが一瞬つかんでいて消せないことがあるので、
/// 少し待って何度かやり直す(消し残しが %TEMP% に増えないように)。
#[cfg(test)]
pub fn remove_dir_retrying(dir: &std::path::Path) {
    for _ in 0..100 {
        if std::fs::remove_dir_all(dir).is_ok() || !dir.exists() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}
