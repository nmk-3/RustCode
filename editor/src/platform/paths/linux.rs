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
        let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
        let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from);
        let exe = std::env::current_exe().ok();
        layout(portable, home.as_deref(), config, data, exe.as_deref())
    })
}

fn layout(
    portable: Option<PathBuf>,
    home: Option<&Path>,
    config: Option<PathBuf>,
    data: Option<PathBuf>,
    exe: Option<&Path>,
) -> Roots {
    if let Some(root) = portable {
        return Roots {
            config: root.join("data"),
            data: root.join("data"),
            user_plugins: root.join("plugins"),
            assets: root,
        };
    }
    // ホームを特定できなければ設定を保存しない。現在の作業フォルダーには書き込まない。
    let home = home.filter(|path| path.is_absolute()).unwrap_or(Path::new("/dev/null"));
    let config = config.filter(|path| path.is_absolute()).unwrap_or_else(|| home.join(".config"));
    let data_root = data.filter(|path| path.is_absolute()).unwrap_or_else(|| home.join(".local/share")).join("rustcode");
    Roots {
        assets: assets_dir(exe),
        config: config.join("rustcode"),
        user_plugins: data_root.join("plugins"),
        data: data_root.join("data"),
    }
}

fn assets_dir(exe: Option<&Path>) -> PathBuf {
    // 配布時は prefix/bin/rustcode と prefix/share/rustcode、または実行ファイルの隣。
    let Some(dir) = exe.and_then(Path::parent) else { return PathBuf::from("/usr/share/rustcode") };
    if dir.file_name().is_some_and(|name| name == "bin")
        && let Some(prefix) = dir.parent()
    {
        let share = prefix.join("share/rustcode");
        if share.is_dir() {
            return share;
        }
    }
    if dir.join("plugins").is_dir() {
        return dir.to_path_buf();
    }
    // Cargo から起動した場合だけ、実行ファイルの位置からソースツリーを探す。
    let profile = if dir.file_name().is_some_and(|name| name == "deps") {
        dir.parent().unwrap_or(dir)
    } else {
        dir
    };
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
    use crate::paths::TempDir;

    #[test]
    fn xdg_absolute_overrides_and_home_defaults_are_separate() {
        let roots = layout(
            None,
            Some(Path::new("/home/test")),
            Some("/config/override".into()),
            Some("relative-data".into()),
            None,
        );
        assert_eq!(roots.config, Path::new("/config/override/rustcode"));
        assert_eq!(roots.data, Path::new("/home/test/.local/share/rustcode/data"));
        assert_eq!(roots.user_plugins, Path::new("/home/test/.local/share/rustcode/plugins"));
        assert_eq!(roots.assets, Path::new("/usr/share/rustcode"));
        assert_ne!(roots.user_plugins, roots.assets.join("plugins"));
        let roots = layout(None, Some(Path::new("/home/test")), None, Some("/my/data".into()), None);
        assert_eq!(roots.config, Path::new("/home/test/.config/rustcode"));
        assert_eq!(roots.user_plugins, Path::new("/my/data/rustcode/plugins"));
    }

    #[test]
    fn portable_layout_wins_over_xdg() {
        let roots = layout(Some("/portable".into()), None, Some("/config".into()), Some("/data".into()), None);
        assert_eq!(roots.config, Path::new("/portable/data"));
        assert_eq!(roots.data, roots.config);
        assert_eq!(roots.user_plugins, Path::new("/portable/plugins"));
        assert_eq!(roots.assets, Path::new("/portable"));
    }

    #[test]
    fn installed_and_source_tree_assets_are_resolved_from_the_executable() {
        let dir = TempDir::new("assets");
        let exe = dir.file("bin/rustcode", "");
        let manifest = dir.file("share/rustcode/plugins/test/plugin.toml", "");
        assert_eq!(assets_dir(Some(&exe)), manifest.ancestors().nth(3).unwrap());
        dir.file("src/editor/Cargo.toml", "");
        dir.file("src/plugins/test/plugin.toml", "");
        let exe = dir.file("src/editor/target/debug/deps/rustcode", "");
        assert_eq!(assets_dir(Some(&exe)), dir.0.join("src"));
    }
}
