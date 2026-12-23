//! どのファイルをどの言語サーバーで扱うかと、実行ファイルの場所。
#[cfg(windows)]
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use super::process::Program;
use crate::platform::vcs_lsp;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ServerKind {
    Rust,
    Python,
    TypeScript,
    Clang,
}

impl ServerKind {
    pub const ALL: [Self; 4] = [Self::Rust, Self::Python, Self::TypeScript, Self::Clang];
}

/// 拡張子から (サーバー, LSP の languageId)。
pub fn language_of(path: &Path) -> Option<(ServerKind, &'static str)> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match extension.as_str() {
        "rs" => (ServerKind::Rust, "rust"),
        "py" | "pyw" | "pyi" => (ServerKind::Python, "python"),
        "ts" | "mts" | "cts" => (ServerKind::TypeScript, "typescript"),
        "tsx" => (ServerKind::TypeScript, "typescriptreact"),
        "js" | "mjs" | "cjs" => (ServerKind::TypeScript, "javascript"),
        "jsx" => (ServerKind::TypeScript, "javascriptreact"),
        "c" | "h" => (ServerKind::Clang, "c"),
        "cc" | "cpp" | "cxx" | "hh" | "hpp" | "hxx" => (ServerKind::Clang, "cpp"),
        _ => return None,
    })
}

/// 見つかった言語サーバー。
#[derive(Clone, Debug)]
pub struct ServerSpec {
    pub kind: ServerKind,
    pub name: &'static str,
    pub program: Program,
}

/// ディスクを調べるので、別スレッドから呼ぶ。
pub fn discover() -> Vec<ServerSpec> {
    let dirs = vcs_lsp::tool_path();
    #[cfg(windows)]
    let app_root = crate::paths::app_root();
    ServerKind::ALL
        .iter()
        .filter_map(|&kind| {
            #[cfg(windows)]
            let spec = find(kind, &dirs, &app_root);
            #[cfg(not(windows))]
            let spec = find(kind, &dirs);
            spec
        })
        .collect()
}

fn find(kind: ServerKind, dirs: &[PathBuf], #[cfg(windows)] app_root: &Path) -> Option<ServerSpec> {
    // Finder may not put helpers such as node on PATH. Give the server exactly the
    // absolute directories used to discover it, never PATH relative to its workspace.
    #[cfg(target_os = "macos")]
    let env = vec![("PATH".to_owned(), std::env::join_paths(dirs).ok()?)];
    #[cfg(not(target_os = "macos"))]
    let env = Vec::new();
    let spec = |name, program: PathBuf, args: &[&str]| ServerSpec {
        kind,
        name,
        program: Program { program, args: args.iter().map(|&a| a.to_owned()).collect(), env: env.clone() },
    };
    match kind {
        ServerKind::Rust => {
            #[cfg(windows)]
            if let Some((root, bin)) = bundled_toolchain(app_root) {
                let mut found = spec("rust-analyzer", bin.join(exe("rust-analyzer")), &[]);
                found.program.env = toolchain_env(&root, &bin);
                return Some(found);
            }
            Some(spec("rust-analyzer", on_path("rust-analyzer", dirs)?, &[]))
        }
        ServerKind::Python => on_path("pylsp", dirs)
            .map(|p| spec("pylsp", p, &[]))
            .or_else(|| Some(spec("pyright", on_path("pyright-langserver", dirs)?, &["--stdio"]))),
        ServerKind::TypeScript => {
            Some(spec("typescript", on_path("typescript-language-server", dirs)?, &["--stdio"]))
        }
        ServerKind::Clang => Some(spec("clangd", on_path("clangd", dirs)?, &[])),
    }
}

#[cfg(windows)]
fn exe(name: &str) -> String {
    format!("{name}.exe")
}

fn on_path(name: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    // npm で入れたものは .cmd。
    vcs_lsp::executables_on_path(dirs, name, &[".exe", ".cmd", ".bat"]).next()
}

/// アプリと同じ場所にある Rust ツールチェーン: (`rustup` を含むフォルダー, ツールチェーンの bin)。
#[cfg(windows)]
fn bundled_toolchain(app_root: &Path) -> Option<(PathBuf, PathBuf)> {
    app_root.ancestors().find_map(|root| {
        let toolchains = std::fs::read_dir(root.join("rustup").join("toolchains")).ok()?;
        let mut bins: Vec<PathBuf> = toolchains
            .flatten()
            .map(|entry| entry.path().join("bin"))
            .filter(|bin| bin.join(exe("rust-analyzer")).is_file())
            .collect();
        // stable を優先する。
        bins.sort_by_key(|p| (!p.to_string_lossy().contains("stable"), p.clone()));
        Some((root.to_path_buf(), bins.into_iter().next()?))
    })
}

#[cfg(windows)]
fn toolchain_env(root: &Path, bin: &Path) -> Vec<(String, OsString)> {
    let mut path = vec![bin.to_path_buf()];
    path.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()));
    let mut env = vec![
        ("RUSTUP_HOME".to_owned(), root.join("rustup").into_os_string()),
        ("CARGO_HOME".to_owned(), root.join("cargo").into_os_string()),
        // 利用者の環境にある別の cargo や rustc が使われないようにする。
        ("CARGO".to_owned(), bin.join(exe("cargo")).into_os_string()),
        ("RUSTC".to_owned(), bin.join(exe("rustc")).into_os_string()),
    ];
    if let Ok(joined) = std::env::join_paths(path) {
        env.push(("PATH".to_owned(), joined));
    }
    env
}

/// ワークスペースごとのビルド先。利用者のビルドとロックを取り合わないようにする。
pub fn cargo_target_dir(root: &Path) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    super::text::key(root).hash(&mut hasher);
    let name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let name: String =
        name.chars().filter(|c| c.is_ascii_alphanumeric() || "-_".contains(*c)).take(32).collect();
    crate::paths::data_dir().join("lsp-target").join(format!("{name}-{:016x}", hasher.finish()))
}

/// ワークスペースの直下と 1 つ下に Cargo.toml がないときに、`file` を含むクレートを探す。
pub fn detached_cargo_project(root: &Path, file: &Path) -> Option<PathBuf> {
    let has_manifest = |dir: &Path| dir.join("Cargo.toml").is_file();
    let near_root = has_manifest(root)
        || std::fs::read_dir(root)
            .is_ok_and(|entries| entries.flatten().take(200).any(|e| has_manifest(&e.path())));
    if near_root {
        return None;
    }
    let manifest_dir = file.ancestors().skip(1).find(|d| has_manifest(d))?;
    // ワークスペースの外にあるファイルのために、別のプロジェクトは読まない。
    manifest_dir.starts_with(root).then(|| manifest_dir.join("Cargo.toml"))
}

#[cfg(all(test, target_os = "macos"))]
mod macos_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn server_and_its_env_shebang_use_the_same_search_path() {
        let temp = tempfile::tempdir().unwrap();
        let servers = temp.path().join("servers");
        let helpers = temp.path().join("runtime");
        for dir in [&servers, &helpers] {
            std::fs::create_dir(dir).unwrap();
        }
        let server = servers.join("typescript-language-server");
        let helper = helpers.join("rustcode-test-interpreter");
        for (path, contents) in [
            (&server, "#!/usr/bin/env rustcode-test-interpreter\n"),
            (&helper, "#!/bin/sh\nprintf 'found helper'\n"),
        ] {
            std::fs::write(path, contents).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let dirs = [servers, helpers];
        let program = find(ServerKind::TypeScript, &dirs).unwrap().program;
        assert_eq!(program.program, server);
        assert_eq!(program.env, [("PATH".to_owned(), std::env::join_paths(dirs.iter()).unwrap())]);
        let output = std::process::Command::new(program.program)
            .current_dir(temp.path())
            .env_remove("PATH")
            .envs(program.env)
            .args(program.args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}", output.stderr);
        assert_eq!(output.stdout, b"found helper");
    }
}
