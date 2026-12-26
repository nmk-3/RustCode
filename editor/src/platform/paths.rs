//! OS ごとの設定と配布資材の配置。
use std::path::{Path, PathBuf};

#[cfg(target_os = "linux")]
pub(crate) mod linux;
#[cfg(target_os = "macos")]
pub(crate) mod macos;

pub(crate) struct Roots {
    pub assets: PathBuf,
    pub config: PathBuf,
    pub data: PathBuf,
    pub user_plugins: PathBuf,
}

impl Roots {
    fn portable(root: PathBuf) -> Self {
        let data = root.join("data");
        Self {
            config: data.clone(),
            data,
            user_plugins: root.join("plugins"),
            assets: root,
        }
    }
}

fn portable_root() -> Option<PathBuf> {
    std::env::var_os("RUSTCODE_HOME")
        .filter(|value| !value.is_empty())
        .and_then(|path| std::path::absolute(path).ok())
}

/// No current-directory fallback when a native home cannot be determined.
fn disabled_home(home: Option<&Path>) -> &Path {
    home.filter(|path| path.is_absolute())
        .unwrap_or(Path::new("/dev/null"))
}

/// Native package locations are checked by the caller first. Otherwise,
/// use assets adjacent to the executable, or the exact existing Cargo layout.
fn sibling_or_source_assets(dir: &Path) -> PathBuf {
    if dir.join("plugins").is_dir() {
        return dir.to_path_buf();
    }
    let profile = if dir.file_name().is_some_and(|name| name == "deps") {
        dir.parent().unwrap_or(dir)
    } else {
        dir
    };
    if let Some(target) = profile
        .parent()
        .filter(|p| p.file_name().is_some_and(|name| name == "target"))
        && let Some(workspace) = target.parent()
    {
        for candidate in [Some(workspace), workspace.parent()].into_iter().flatten() {
            if candidate.join("editor/Cargo.toml").is_file() && candidate.join("plugins").is_dir() {
                return candidate.to_path_buf();
            }
        }
    }
    dir.to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::TempDir;

    #[test]
    fn common_asset_fallback_keeps_sibling_and_exact_cargo_priorities() {
        let fixture = TempDir::new("posix-assets-priority");
        fixture.file("repo/editor/Cargo.toml", "");
        fixture.file("repo/plugins/example/plugin.toml", "");
        let exe = fixture.file("repo/editor/target/debug/deps/rustcode", "");
        let dir = exe.parent().unwrap();
        assert_eq!(sibling_or_source_assets(dir), fixture.0.join("repo"));
        fixture.file(
            "repo/editor/target/debug/deps/plugins/local/plugin.toml",
            "",
        );
        assert_eq!(sibling_or_source_assets(dir), dir);
        let custom = fixture.file("repo/editor/target-custom/debug/rustcode", "");
        assert_eq!(
            sibling_or_source_assets(custom.parent().unwrap()),
            custom.parent().unwrap()
        );
    }

    #[test]
    fn missing_or_relative_home_does_not_use_working_directory() {
        assert_eq!(disabled_home(None), Path::new("/dev/null"));
        assert_eq!(
            disabled_home(Some(Path::new("relative"))),
            Path::new("/dev/null")
        );
        assert_eq!(
            disabled_home(Some(Path::new("/home/example"))),
            Path::new("/home/example")
        );
    }
}
