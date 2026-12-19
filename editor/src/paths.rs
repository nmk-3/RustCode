use std::path::PathBuf;

/// アプリのルート。`RUSTCODE_HOME`、なければ exe から親をたどって `plugins` を持つフォルダー。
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

pub fn plugins_dir() -> PathBuf {
    app_root().join("plugins")
}

pub fn data_dir() -> PathBuf {
    app_root().join("data")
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
