//! Native macOS user state and read-only application bundle resources.
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub(crate) struct Roots {
    pub assets: PathBuf,
    pub config: PathBuf,
    pub data: PathBuf,
    pub user_plugins: PathBuf,
}

pub(crate) fn roots() -> &'static Roots {
    static ROOTS: OnceLock<Roots> = OnceLock::new();
    ROOTS.get_or_init(|| {
        let portable = std::env::var_os("RUSTCODE_HOME")
            .filter(|value| !value.is_empty())
            .and_then(|path| std::path::absolute(path).ok());
        let home = std::env::home_dir();
        let exe = std::env::current_exe().ok();
        layout(portable, home.as_deref(), exe.as_deref())
    })
}

fn layout(portable: Option<PathBuf>, home: Option<&Path>, exe: Option<&Path>) -> Roots {
    if let Some(root) = portable {
        return Roots {
            config: root.join("data"), data: root.join("data"),
            user_plugins: root.join("plugins"), assets: root,
        };
    }
    // Never use the current directory or the application bundle for mutable state.
    let home = home.filter(|p| p.is_absolute()).unwrap_or(Path::new("/dev/null"));
    let root = home.join("Library/Application Support/RustCode");
    Roots {
        assets: assets_dir(exe),
        config: root.join("config"), data: root.join("data"), user_plugins: root.join("plugins"),
    }
}

pub(crate) fn bundle_root(exe: &Path) -> Option<&Path> {
    let dir = exe.parent().filter(|p| p.file_name().is_some_and(|name| name == "MacOS"))?;
    let contents = dir.parent().filter(|p| p.file_name().is_some_and(|name| name == "Contents"))?;
    contents.parent().filter(|bundle| bundle.extension().is_some_and(|ext| ext == "app"))
}

fn assets_dir(exe: Option<&Path>) -> PathBuf {
    if let Some(bundle) = exe.and_then(bundle_root) {
        return bundle.join("Contents/Resources");
    }
    let Some(dir) = exe.and_then(Path::parent) else { return PathBuf::from("/dev/null") };
    if dir.join("plugins").is_dir() {
        return dir.to_path_buf();
    }
    let profile = if dir.file_name().is_some_and(|name| name == "deps") {
        dir.parent().unwrap_or(dir)
    } else { dir };
    if let Some(target) = profile.parent().filter(|p| p.file_name().is_some_and(|name| name == "target"))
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

    #[test]
    fn bundle_resources_are_separate_from_application_support() {
        let roots = layout(None, Some(Path::new("/Users/test")), Some(Path::new("/Applications/RustCode.app/Contents/MacOS/rustcode")));
        assert_eq!(roots.assets, Path::new("/Applications/RustCode.app/Contents/Resources"));
        assert_eq!(roots.config, Path::new("/Users/test/Library/Application Support/RustCode/config"));
        assert_eq!(roots.user_plugins, roots.config.parent().unwrap().join("plugins"));
        assert_eq!(roots.data, roots.config.parent().unwrap().join("data"));
    }

    #[test]
    fn portable_mode_and_missing_home() {
        let roots = layout(Some("/portable".into()), None, None);
        assert_eq!(roots.assets, Path::new("/portable"));
        assert_eq!(roots.data, roots.config);
        assert_eq!(roots.user_plugins, roots.assets.join("plugins"));
        let roots = layout(None, None, None);
        assert!(roots.config.starts_with("/dev/null"));
        assert!(roots.assets.is_absolute());
    }
}
