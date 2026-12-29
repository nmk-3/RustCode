//! どのファイルをどの言語サーバーで扱うかと、実行ファイルの場所。
#[cfg(windows)]
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::process::Program;
use crate::platform::vcs_lsp;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ServerKind {
    Rust,
    Python,
    TypeScript,
    Clang,
    Go,
    Html,
    Css,
    Json,
    Java,
    CSharp,
    Php,
    Ruby,
    Swift,
    Kotlin,
    Bash,
    Lua,
}

impl ServerKind {
    pub const ALL: [Self; 16] = [
        Self::Rust, Self::Python, Self::TypeScript, Self::Clang, Self::Go, Self::Html,
        Self::Css, Self::Json, Self::Java, Self::CSharp, Self::Php, Self::Ruby, Self::Swift,
        Self::Kotlin, Self::Bash, Self::Lua,
    ];

    /// 外部サーバーの、クライアントが明示しておく初期化オプション。
    pub(super) fn initialization_options(self) -> Value {
        match self {
            Self::Html => json!({
                "provideFormatter": true,
                "embeddedLanguages": {"css": true, "javascript": true},
                "handledSchemas": ["file"],
            }),
            Self::Css => json!({"provideFormatter": true, "handledSchemas": ["file"]}),
            // JSON の $schema による自動 HTTP 取得は有効にしない。
            Self::Json => json!({"provideFormatter": true, "handledSchemaProtocols": ["file"]}),
            Self::CSharp => self.workspace_settings(),
            _ => Value::Null,
        }
    }

    /// ワークスペースの設定ファイルを実行・解釈せず、既知の設定だけを返す。
    pub(super) fn workspace_settings(self) -> Value {
        match self {
            Self::Html => json!({
                "html": {"format": {"enable": true}, "validate": {"scripts": true, "styles": true}},
                "css": {"validate": true},
                "javascript": {},
                "js/ts": {},
            }),
            Self::Css => json!({
                "css": {"validate": true},
                "scss": {"validate": true},
                "less": {"validate": true},
            }),
            Self::Json => json!({
                "json": {"validate": {"enable": true}, "format": {"enable": true}},
                "http": {"proxyStrictSSL": true},
            }),
            Self::CSharp => json!({
                "csharp": {"analyzersEnabled": false, "useMetadataUris": false, "razorSupport": false},
            }),
            _ => json!({}),
        }
    }
}

/// 拡張子から (サーバー, LSP の languageId)。
pub fn language_of(path: &Path) -> Option<(ServerKind, &'static str)> {
    // Go の管理ファイルと Ruby の拡張子のないファイルは、名前そのものを認識する。
    match path.file_name().and_then(|name| name.to_str()) {
        Some("go.mod") => return Some((ServerKind::Go, "go.mod")),
        Some("go.work") => return Some((ServerKind::Go, "go.work")),
        Some("Gemfile" | "Rakefile") => return Some((ServerKind::Ruby, "ruby")),
        _ => {}
    }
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
        "go" => (ServerKind::Go, "go"),
        "html" | "htm" => (ServerKind::Html, "html"),
        "css" => (ServerKind::Css, "css"),
        "scss" => (ServerKind::Css, "scss"),
        "less" => (ServerKind::Css, "less"),
        "json" => (ServerKind::Json, "json"),
        "jsonc" => (ServerKind::Json, "jsonc"),
        "java" => (ServerKind::Java, "java"),
        "cs" => (ServerKind::CSharp, "csharp"),
        "php" => (ServerKind::Php, "php"),
        "rb" | "rake" | "gemspec" | "ru" => (ServerKind::Ruby, "ruby"),
        "swift" => (ServerKind::Swift, "swift"),
        "kt" | "kts" => (ServerKind::Kotlin, "kotlin"),
        "sh" | "bash" => (ServerKind::Bash, "shellscript"),
        "lua" => (ServerKind::Lua, "lua"),
        _ => return None,
    })
}

/// 見つかった言語サーバー。
#[derive(Clone, Debug)]
pub struct ServerSpec {
    pub kind: ServerKind,
    pub managed: bool,
    pub name: &'static str,
    pub program: Program,
}

/// ディスクを調べるので、別スレッドから呼ぶ。
pub fn discover() -> Vec<ServerSpec> {
    let dirs = vcs_lsp::tool_path();
    #[cfg(windows)]
    let app_exe = std::env::current_exe().ok();
    ServerKind::ALL
        .iter()
        .filter_map(|&kind| {
            #[cfg(windows)]
            let spec = find(kind, &dirs, app_exe.as_deref().and_then(Path::parent));
            #[cfg(not(windows))]
            let spec = find(kind, &dirs);
            spec
        })
        .collect()
}

/// Deterministic environment construction for managed programs. Provider
/// overrides replace the corresponding base key, never create duplicate
/// or conflicting environment entries.
fn managed_environment(
    kind: ServerKind,
    dirs: &[PathBuf],
    provider: &[(String, std::ffi::OsString)],
    #[cfg(windows)] app_root: Option<&Path>,
) -> Option<Vec<(String, std::ffi::OsString)>> {
    #[cfg(not(windows))]
    let _ = kind;
    let dirs: Vec<_> = dirs.iter().filter(|dir| dir.is_absolute()).collect();
    if dirs.is_empty() { return None; }
    let mut env = vec![("PATH".to_owned(), std::env::join_paths(&dirs).ok()?)];
    #[cfg(windows)]
    if kind == ServerKind::Rust && let Some((root, bin)) = app_root.and_then(bundled_toolchain) {
        let owned: Vec<_> = dirs.iter().map(|p| (*p).clone()).collect();
        env = toolchain_env(&root, &bin, &owned)?;
    }
    let mut seen = std::collections::BTreeSet::new();
    for (key, value) in provider {
        if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') ||
            value.as_encoded_bytes().contains(&0) {
            return None;
        }
        let identity = if cfg!(windows) { key.to_ascii_uppercase() } else { key.clone() };
        if !seen.insert(identity) { return None; }
        if key.eq_ignore_ascii_case("PATH")
            && (value.is_empty() || std::env::split_paths(value).any(|p| !p.is_absolute())) {
            return None;
        }
        env.retain(|(old,_)| if cfg!(windows) { !old.eq_ignore_ascii_case(key) } else { old != key });
        env.push((key.clone(),value.clone()));
    }
    Some(env)
}

pub(super) fn current_managed_environment(kind: ServerKind, provider: &[(String, std::ffi::OsString)])
    -> Option<Vec<(String, std::ffi::OsString)>>
{
    let dirs = vcs_lsp::tool_path();
    #[cfg(windows)]
    let current = std::env::current_exe().ok();
    managed_environment(kind, &dirs, provider, #[cfg(windows)] current.as_deref().and_then(Path::parent))
}

fn find(kind: ServerKind, dirs: &[PathBuf], #[cfg(windows)] app_root: Option<&Path>) -> Option<ServerSpec> {
    // サーバーと、そのサーバーが使う Node/Java 等の探索先をそろえる。
    // 作業フォルダー相対の PATH は、どの OS でも子プロセスへ引き継がない。
    let env = vec![(
        "PATH".to_owned(),
        std::env::join_paths(dirs.iter().filter(|dir| dir.is_absolute())).ok()?,
    )];
    let spec = |name, program: PathBuf, args: &[&str]| ServerSpec {
        kind,
        managed: false,
        name,
        program: Program { program, args: args.iter().map(|&a| a.to_owned()).collect(), env: env.clone() },
    };
    let installed = |name: &'static str, args: &[&str]| Some(spec(name, on_path(name, dirs)?, args));
    if let Some(program) = super::provision::program(kind) {
        let name = match kind {
            ServerKind::Rust => "rust-analyzer", ServerKind::Python => "pyright",
            ServerKind::TypeScript => "typescript", ServerKind::Clang => "clangd",
            ServerKind::Go => "gopls", ServerKind::Html => "vscode-html-language-server",
            ServerKind::Css => "vscode-css-language-server", ServerKind::Json => "vscode-json-language-server",
            ServerKind::Java => "jdtls", ServerKind::CSharp => "csharp-ls",
            ServerKind::Php => "phpantom", ServerKind::Ruby => "ruby-lsp", ServerKind::Swift => "sourcekit-lsp",
            ServerKind::Kotlin => "kotlin-lsp", ServerKind::Bash => "bash-language-server", ServerKind::Lua => "lua-language-server",
        };
        let launch_env = managed_environment(kind, dirs, &program.env, #[cfg(windows)] app_root)?;
        return Some(ServerSpec { kind, name, managed: true,
            program: Program { env:launch_env, ..program } });
    }
    if super::provision::managed_present(kind) { return None; }
    match kind {
        ServerKind::Rust => {
            #[cfg(windows)]
            if let Some((root, bin)) = app_root.and_then(bundled_toolchain) {
                let mut found = spec("rust-analyzer", bin.join(exe("rust-analyzer")), &[]);
                found.program.env = toolchain_env(&root, &bin, dirs)?;
                return Some(found);
            }
            let path = vcs_lsp::executables_on_path(dirs, "rust-analyzer", &[".exe", ".cmd", ".bat"])
                .find(|path| !super::managed::path_is_managed(path))?;
            Some(spec("rust-analyzer", path, &[]))
        }
        ServerKind::Python => on_path("pylsp", dirs)
            .map(|p| spec("pylsp", p, &[]))
            .or_else(|| Some(spec("pyright", on_path("pyright-langserver", dirs)?, &["--stdio"]))),
        ServerKind::TypeScript => {
            Some(spec("typescript", on_path("typescript-language-server", dirs)?, &["--stdio"]))
        }
        ServerKind::Clang => installed("clangd", &[]),
        ServerKind::Go => installed("gopls", &["serve"]),
        ServerKind::Html => installed("vscode-html-language-server", &["--stdio"]),
        ServerKind::Css => installed("vscode-css-language-server", &["--stdio"]),
        ServerKind::Json => installed("vscode-json-language-server", &["--stdio"]),
        ServerKind::Java => {
            // Java にはセッションごとのパス引数を渡すため、Windows は .exe のランチャーだけ。
            let launcher = vcs_lsp::executables_on_path(dirs, "jdtls", &[".exe"]).find(|p| !super::managed::path_is_managed(p))?;
            Some(spec("jdtls", launcher, &[]))
        }
        ServerKind::CSharp => installed("csharp-ls", &["server", "--stdio"]),
        ServerKind::Php => installed("phpactor", &["language-server"]),
        ServerKind::Ruby => installed("ruby-lsp", &[]),
        ServerKind::Swift => {
            if let Some(spec) = installed("sourcekit-lsp", &[]) {
                return Some(spec);
            }
            #[cfg(target_os = "macos")]
            if let Some((path, developer)) = super::mac_sourcekit::existing() {
                let mut discovered = spec("sourcekit-lsp", path, &[]);
                let toolchain = developer.join("Toolchains/XcodeDefault.xctoolchain");
                if toolchain.is_dir() && toolchain.canonicalize().ok().as_ref() == Some(&toolchain) {
                    discovered.program.env.push(("SOURCEKIT_TOOLCHAIN_PATH".into(), toolchain.into_os_string()));
                }
                discovered.program.env.push(("DEVELOPER_DIR".into(), developer.into_os_string()));
                return Some(discovered);
            }
            None
        },
        ServerKind::Kotlin => on_path("intellij-server", dirs)
            .map(|p| spec("intellij-server", p, &["--stdio"]))
            .or_else(|| Some(spec("kotlin-lsp", on_path("kotlin-lsp", dirs)?, &["--stdio"]))),
        ServerKind::Bash => installed("bash-language-server", &["start"]),
        ServerKind::Lua => installed("lua-language-server", &[]),
    }
}

#[cfg(windows)]
fn exe(name: &str) -> String {
    format!("{name}.exe")
}

fn on_path(name: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    // npm で入れたものは .cmd。
    vcs_lsp::executables_on_path(dirs, name, &[".exe", ".cmd", ".bat"]).find(|p| !super::managed::path_is_managed(p))
}

/// アプリと同じ場所にある Rust ツールチェーン: (`rustup` を含むフォルダー, ツールチェーンの bin)。
#[cfg(windows)]
fn bundled_toolchain(app_root: &Path) -> Option<(PathBuf, PathBuf)> {
    // Only the executable's own installation directory can supply a bundled server.
    // Developer toolchains in other locations can still be selected explicitly via PATH.
    let root = app_root.canonicalize().ok()?;
    let toolchains = root.join("rustup").join("toolchains").canonicalize().ok()?;
    if !toolchains.starts_with(&root) { return None; }
    let bin = std::fs::read_dir(&toolchains).ok()?.flatten().filter_map(|entry| {
        let bin = entry.path().join("bin").canonicalize().ok()?;
        if !bin.starts_with(&toolchains) { return None; }
        let server = bin.join(exe("rust-analyzer"));
        if server.canonicalize().ok()? != server || !server.is_file() { return None; }
        Some((!entry.file_name().to_string_lossy().starts_with("stable"), bin))
    }).min()?.1;
    Some((root, bin))
}

#[cfg(windows)]
fn toolchain_env(root: &Path, bin: &Path, dirs: &[PathBuf]) -> Option<Vec<(String, OsString)>> {
    let mut path = vec![bin.to_path_buf()];
    path.extend(dirs.iter().filter(|p| p.is_absolute()).cloned());
    let mut env = vec![
        ("RUSTUP_HOME".to_owned(), root.join("rustup").into_os_string()),
        ("CARGO_HOME".to_owned(), root.join("cargo").into_os_string()),
        // 利用者の環境にある別の cargo や rustc が使われないようにする。
        ("CARGO".to_owned(), bin.join(exe("cargo")).into_os_string()),
        ("RUSTC".to_owned(), bin.join(exe("rustc")).into_os_string()),
    ];
    env.push(("PATH".to_owned(), std::env::join_paths(path).ok()?));
    Some(env)
}

fn unsafe_java_path() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::PermissionDenied, "Unsafe JDT LS temporary directory")
}

fn local_java_path(path: &Path) -> bool {
    use std::path::Component;
    let local = path.is_absolute() && !path.components().any(|c| matches!(c, Component::ParentDir));
    #[cfg(windows)]
    let local = local && {
        use std::path::Prefix;
        matches!(path.components().next(), Some(Component::Prefix(p))
            if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
    };
    local
}

/// USERPROFILE 環境変数を信用せず、実行中の Windows トークンに対応する
/// プロファイルを取得する。取得できなければプロファイル特例を使わない。
#[cfg(windows)]
fn native_java_profile() -> Option<PathBuf> {
    use std::os::windows::{
        ffi::OsStringExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    };
    use windows_sys::Win32::{
        Foundation::{ERROR_INSUFFICIENT_BUFFER, GetLastError, HANDLE},
        Security::TOKEN_QUERY,
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };

    #[link(name = "userenv")]
    unsafe extern "system" {
        #[link_name = "GetUserProfileDirectoryW"]
        fn get_user_profile_directory(token: HANDLE, profile: *mut u16, size: *mut u32) -> i32;
    }

    let mut raw: HANDLE = std::ptr::null_mut();
    // SAFETY: raw is a valid output pointer; a successful call gives an owned
    // process-token handle, immediately wrapped below for CloseHandle on drop.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) } == 0
        || raw.is_null()
    {
        return None;
    }
    let token = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut units = 0u32;
    // SAFETY: a null buffer with size zero requests the UTF-16 length including
    // its NUL terminator. The token and output length remain live.
    let queried = unsafe {
        get_user_profile_directory(token.as_raw_handle(), std::ptr::null_mut(), &mut units)
    };
    if queried != 0
        || unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER
        || !(2..=32_768).contains(&units)
    {
        return None;
    }
    let mut buffer = vec![0u16; units as usize];
    // SAFETY: units is the number of writable UTF-16 elements in buffer.
    if unsafe { get_user_profile_directory(token.as_raw_handle(), buffer.as_mut_ptr(), &mut units) }
        == 0
    {
        return None;
    }
    let path = buffer.get(..units as usize)?.strip_suffix(&[0])?;
    if path.is_empty() || path.contains(&0) {
        return None;
    }
    let profile = PathBuf::from(OsString::from_wide(path));
    local_java_path(&profile).then_some(profile)
}

/// 上から順に確認し、リンクや reparse point の先をたどらない。
fn plain_java_ancestors(path: &Path) -> std::io::Result<Vec<&Path>> {
    if !local_java_path(path) {
        return Err(unsafe_java_path());
    }
    let mut ancestors: Vec<_> = path.ancestors().collect();
    ancestors.reverse();
    for dir in &ancestors {
        let meta = dir.symlink_metadata()?;
        if !meta.is_dir() || meta.is_symlink() {
            return Err(unsafe_java_path());
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 {
                return Err(unsafe_java_path());
            }
        }
    }
    Ok(ancestors)
}

fn java_temp_parent(path: &Path) -> std::io::Result<PathBuf> {
    if !local_java_path(path) {
        return Err(unsafe_java_path());
    }
    // macOS の標準 TMPDIR は /var/folders/...。ルート直下の既知の
    // システムリンクだけ、現在の行き先を確かめて物理パスに置き換える。
    #[cfg(target_os = "macos")]
    let physical = [("/var", "/private/var"), ("/tmp", "/private/tmp")]
        .into_iter()
        .find_map(|(short, target)| {
            let rest = path.strip_prefix(short).ok()?;
            let resolved = std::fs::read_link(short).ok()?;
            (Path::new("/").join(resolved) == Path::new(target))
                .then(|| Path::new(target).join(rest))
        });
    #[cfg(target_os = "macos")]
    let path = physical.as_deref().unwrap_or(path);

    plain_java_ancestors(path)?;
    let canonical = path.canonicalize()?;
    let ancestors = plain_java_ancestors(&canonical)?;

    // Volume roots may legitimately allow directory creation on Windows. As
    // with official plugin storage, check every component for links, but
    // start DACL/owner checks at the canonical OS profile for a path within it.
    #[cfg(windows)]
    let first = native_java_profile()
        .and_then(|home| {
            plain_java_ancestors(&home).ok()?;
            home.canonicalize().ok()
        })
        .and_then(|home| ancestors.iter().position(|dir| *dir == home.as_path()))
        .unwrap_or(0);
    #[cfg(unix)]
    let first = 0;
    if ancestors[first..]
        .iter()
        .any(|dir| !crate::update::trusted_data_ancestor(dir))
    {
        return Err(unsafe_java_path());
    }

    // Java に Windows の拡張パスプレフィックスを渡さず、普通の
    // パスに戻しても同じ場所を指すことを確認する。
    let normalized = super::text::normalize(&canonical);
    plain_java_ancestors(&normalized)?;
    if normalized.canonicalize()? != canonical {
        return Err(unsafe_java_path());
    }
    Ok(normalized)
}

fn java_session_parent(temp: &Path) -> std::io::Result<PathBuf> {
    let parent = java_temp_parent(temp);
    // 一部の Windows 環境では TEMP が別のユーザーやサンドボックスに
    // 書き込み可能。検査を緩めず、検査済みの OS ユーザープロファイル
    // 直下にそのセッションだけの一時フォルダーを予約する。
    #[cfg(windows)]
    if parent.is_err()
        && let Some(home) = native_java_profile()
    {
        return java_temp_parent(&home);
    }
    parent
}

fn checked_java_member(path: &Path) -> bool {
    java_temp_parent(path).is_ok_and(|actual| actual == path)
        && crate::update::private_data_member(path)
}

/// JDT LS の作業領域は同名プロジェクト・同時起動の間でも共有しない。
/// 起動スレッドで呼び、子プロセスの終了まで戻り値を保持する。
pub(super) fn prepare_java(program: &mut Program) -> std::io::Result<tempfile::TempDir> {
    use std::io::{Error, ErrorKind};

    #[cfg(windows)]
    if !program.program.extension().and_then(|s| s.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case("exe")) {
        return Err(Error::new(ErrorKind::InvalidInput, "JDT LS requires a native executable launcher on Windows"));
    }
    // 標準の一時領域を使い、ワークスペースのファイル名から引数を作らない。
    let parent = java_session_parent(&std::env::temp_dir())?;
    let mut builder = tempfile::Builder::new();
    builder.prefix("rustcode-jdtls-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let cache = builder.tempdir_in(parent)?;
    if !checked_java_member(cache.path()) {
        // 予約した場所の保護を確認できない場合は、中身を勝手に削除しない。
        let _ = cache.keep();
        return Err(unsafe_java_path());
    }
    let configuration = cache.path().join("config");
    let workspace = cache.path().join("workspace");
    let utf8 = |path: &Path| {
        path.to_str()
            .filter(|_| path.is_absolute())
            .map(str::to_owned)
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "Non-Unicode JDT LS cache path"))
    };
    let configuration_arg = utf8(&configuration)?;
    let workspace_arg = utf8(&workspace)?;
    let builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = builder;
        builder.mode(0o700);
        builder
    };
    for child in [&configuration, &workspace] {
        if let Err(error) = builder.create(child) {
            let _ = cache.keep();
            return Err(error);
        }
        if !checked_java_member(child) {
            let _ = cache.keep();
            return Err(unsafe_java_path());
        }
    }
    program.args.extend([
        "-configuration".to_owned(), configuration_arg, "-data".to_owned(), workspace_arg,
    ]);
    Ok(cache)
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

#[cfg(test)]
mod registry_tests {
    use super::*;

    fn spec_in(kind: ServerKind, dirs: &[PathBuf]) -> Option<ServerSpec> {
        #[cfg(windows)]
        return find(kind, dirs, None);
        #[cfg(not(windows))]
        return find(kind, dirs);
    }

    fn fixture_tool(dir: &Path, name: &str) -> PathBuf {
        let path = dir.join(if cfg!(windows) { format!("{name}.exe") } else { name.to_owned() });
        std::fs::write(&path, b"").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        path
    }

    #[test]
    fn mainstream_language_ids_match_their_servers() {
        use ServerKind::*;
        for (name, kind, id) in [
            ("main.GO", Go, "go"), ("go.mod", Go, "go.mod"), ("go.work", Go, "go.work"),
            ("index.html", Html, "html"), ("index.HTM", Html, "html"),
            ("style.css", Css, "css"), ("style.scss", Css, "scss"), ("style.less", Css, "less"),
            ("data.json", Json, "json"), ("data.JSONC", Json, "jsonc"),
            ("Main.java", Java, "java"), ("Program.cs", CSharp, "csharp"),
            ("index.php", Php, "php"), ("Gemfile", Ruby, "ruby"), ("Rakefile", Ruby, "ruby"),
            ("main.rb", Ruby, "ruby"), ("build.rake", Ruby, "ruby"), ("x.gemspec", Ruby, "ruby"),
            ("config.ru", Ruby, "ruby"), ("Main.swift", Swift, "swift"),
            ("Main.kt", Kotlin, "kotlin"), ("build.gradle.kts", Kotlin, "kotlin"),
            ("test.sh", Bash, "shellscript"), ("test.bash", Bash, "shellscript"), ("main.lua", Lua, "lua"),
        ] {
            assert_eq!(language_of(Path::new(name)), Some((kind, id)), "{name}");
        }
        for name in ["config.mod", "x.work", "test.ps1", "test.zsh", "test.fish", "x.cshtml", "FILE.GEMFILE"] {
            assert_eq!(language_of(Path::new(name)), None, "{name}");
        }
    }

    #[test]
    fn managed_environment_replaces_path_and_rejects_ambiguous_values() {
        let temp = crate::paths::TempDir::new("managed-env");
        let dirs = vec![temp.0.clone()];
        let explicit = vec![("PATH".into(), temp.0.join("private-bin").into_os_string()), ("JAVA_HOME".into(), temp.0.join("jdk").into_os_string())];
        let env = managed_environment(ServerKind::Java, &dirs, &explicit, #[cfg(windows)] None).unwrap();
        assert_eq!(env, explicit);
        assert!(managed_environment(ServerKind::Java,&dirs,&[("PATH".into(),"relative".into())],#[cfg(windows)]None).is_none());
        assert!(managed_environment(ServerKind::Java,&dirs,&[("JAVA_HOME".into(),"a".into()),("JAVA_HOME".into(),"b".into())],#[cfg(windows)]None).is_none());
        assert!(managed_environment(ServerKind::Java,&dirs,&[("BAD=NAME".into(),"a".into())],#[cfg(windows)]None).is_none());
    }

    #[test]
    fn installed_servers_use_fixed_commands_and_absolute_search_paths() {
        use ServerKind::*;
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().canonicalize().unwrap();
        let dirs = [PathBuf::from("."), PathBuf::from("tools"), dir.clone()];
        let cases: [(ServerKind, &str, &[&str]); 16] = [
            (Rust, "rust-analyzer", &[]), (Python, "pylsp", &[]),
            (TypeScript, "typescript-language-server", &["--stdio"]),
            (Clang, "clangd", &[]), (Go, "gopls", &["serve"]),
            (Html, "vscode-html-language-server", &["--stdio"]),
            (Css, "vscode-css-language-server", &["--stdio"]),
            (Json, "vscode-json-language-server", &["--stdio"]),
            (Java, "jdtls", &[]), (CSharp, "csharp-ls", &["server", "--stdio"]),
            (Php, "phpactor", &["language-server"]), (Ruby, "ruby-lsp", &[]),
            (Swift, "sourcekit-lsp", &[]), (Kotlin, "intellij-server", &["--stdio"]),
            (Bash, "bash-language-server", &["start"]), (Lua, "lua-language-server", &[]),
        ];
        assert_eq!(ServerKind::ALL, cases.map(|(kind, _, _)| kind));
        for (kind, name, args) in cases {
            let absent = spec_in(kind, &dirs);
            // On macOS, no explicit PATH fixture does not mean Swift is
            // absent: a trusted, already-installed Apple SDK may supply it.
            // Keep deterministic PATH-absence coverage and check the actual
            // fallback contract when this particular host has one.
            if cfg!(target_os = "macos") && kind == Swift {
                assert!(on_path(name, &dirs).is_none(), "{name} absent from fixture PATH");
                if let Some(system) = absent {
                    assert_eq!(system.kind, Swift);
                    assert_eq!(system.name, name);
                    assert!(!system.managed);
                    assert!(system.program.args.is_empty());
                    let developer = system.program.env.iter().find_map(|(key, value)|
                        (key == "DEVELOPER_DIR").then_some(Path::new(value))).expect("verified Apple developer directory");
                    assert!(developer.is_absolute());
                    let toolchain = developer.join("Toolchains/XcodeDefault.xctoolchain");
                    assert!(system.program.program == developer.join("usr/bin/sourcekit-lsp")
                        || system.program.program == toolchain.join("usr/bin/sourcekit-lsp"));
                    assert_eq!(system.program.env.iter().find(|(key, _)| key == "PATH").map(|(_, value)| value),
                        Some(&std::env::join_paths([&dir]).unwrap()));
                    if let Some((_, value)) = system.program.env.iter().find(|(key, _)| key == "SOURCEKIT_TOOLCHAIN_PATH") {
                        assert_eq!(Path::new(value), toolchain);
                    }
                }
            } else {
                assert!(absent.is_none(), "{name} absent");
            }
            let expected = fixture_tool(&dir, name);
            let found = spec_in(kind, &dirs).unwrap();
            assert_eq!(found.kind, kind);
            assert_eq!(found.program.program, expected);
            assert!(found.program.args.iter().map(String::as_str).eq(args.iter().copied()));
            assert_eq!(found.program.env, [("PATH".to_owned(), std::env::join_paths([&dir]).unwrap())]);
        }
    }

    #[test]
    fn kotlin_prefers_the_new_native_launcher_but_accepts_the_installed_alias() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().canonicalize().unwrap();
        let dirs = [dir.clone()];
        let shim = fixture_tool(&dir, "kotlin-lsp");
        assert_eq!(spec_in(ServerKind::Kotlin, &dirs).unwrap().program.program, shim);
        let native = fixture_tool(&dir, "intellij-server");
        assert_eq!(spec_in(ServerKind::Kotlin, &dirs).unwrap().program.program, native);
    }

    #[test]
    fn web_server_options_enable_formatters_without_remote_schema_fetches() {
        for kind in [ServerKind::Html, ServerKind::Css, ServerKind::Json] {
            assert_eq!(kind.initialization_options()["provideFormatter"], true);
        }
        assert_eq!(ServerKind::Json.initialization_options()["handledSchemaProtocols"], json!(["file"]));
        assert_eq!(ServerKind::Json.workspace_settings()["json"]["validate"]["enable"], true);
        assert_eq!(ServerKind::Css.workspace_settings()["scss"]["validate"], true);
        assert_eq!(ServerKind::CSharp.workspace_settings()["csharp"]["useMetadataUris"], false);
    }

    #[cfg(windows)]
    #[test]
    fn java_does_not_accept_batch_launchers_with_dynamic_arguments() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().canonicalize().unwrap();
        for ext in ["cmd", "bat"] {
            let path = dir.join(format!("jdtls.{ext}"));
            std::fs::write(&path, b"").unwrap();
            assert!(spec_in(ServerKind::Java, std::slice::from_ref(&dir)).is_none());
            let mut program = Program { program: path, args: vec![], env: vec![] };
            assert!(prepare_java(&mut program).is_err());
            assert!(program.args.is_empty());
        }
    }

    #[test]
    fn java_temporary_parent_is_local_and_has_no_parent_components() {
        assert!(!local_java_path(Path::new("relative")));
        #[cfg(windows)]
        {
            assert!(!local_java_path(Path::new(r"C:\temp\..\other")));
            assert!(!local_java_path(Path::new(r"\\server\share\temp")));
            assert!(!local_java_path(Path::new(r"\\?\UNC\server\share\temp")));
        }
        #[cfg(unix)]
        assert!(!local_java_path(Path::new("/tmp/../other")));
    }

    #[cfg(unix)]
    #[test]
    fn java_temporary_parent_checks_writable_ancestors_and_links() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o700)).unwrap();
        let outer = base.join("outer");
        let inner = outer.join("inner");
        std::fs::create_dir(&outer).unwrap();
        std::fs::create_dir(&inner).unwrap();
        std::fs::set_permissions(&inner, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::set_permissions(&outer, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(crate::update::trusted_data_ancestor(&inner));
        assert!(java_temp_parent(&inner).is_err(), "the writable ancestor must be rejected");
        std::fs::set_permissions(&outer, std::fs::Permissions::from_mode(0o700)).unwrap();
        if java_temp_parent(&base).is_ok() {
            assert_eq!(java_temp_parent(&inner).unwrap(), inner);
            std::fs::set_permissions(&outer, std::fs::Permissions::from_mode(0o1777)).unwrap();
            assert_eq!(java_temp_parent(&inner).unwrap(), inner, "sticky temporary parent");
            std::fs::set_permissions(&outer, std::fs::Permissions::from_mode(0o700)).unwrap();
        }

        let alias = base.join("alias");
        symlink(&outer, &alias).unwrap();
        assert!(java_temp_parent(&alias.join("inner")).is_err(), "arbitrary aliases are not temp roots");
    }

    #[cfg(windows)]
    #[test]
    fn java_parent_fallback_is_only_the_checked_native_profile() {
        let unusable = Path::new("relative-temp");
        let actual = java_session_parent(unusable);
        match native_java_profile().and_then(|home| java_temp_parent(&home).ok()) {
            Some(expected) => {
                assert_eq!(actual.unwrap(), expected);
                assert_eq!(java_session_parent(&expected).unwrap(), expected);
            }
            None => assert!(actual.is_err()),
        }
    }

    #[test]
    fn java_cache_paths_are_distinct_and_kept_for_the_session() {
        let program = || Program {
            program: PathBuf::from(if cfg!(windows) { "jdtls.exe" } else { "jdtls" }),
            args: vec![],
            env: vec![],
        };
        // An OS temp folder with an unexpected owner/ACL is legitimately unsupported.
        // Do not change the ambient system temp permissions just to run the test.
        let mut first = program();
        let a = match prepare_java(&mut first) {
            Ok(cache) => cache,
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                assert!(first.args.is_empty());
                eprintln!("JDT LS cache fixture unavailable: {e}");
                return;
            }
            Err(e) => panic!("JDT LS cache fixture: {e}"),
        };
        let mut second = program();
        let b = prepare_java(&mut second).unwrap();
        assert_ne!(a.path(), b.path());
        for (guard, spec) in [(&a, &first), (&b, &second)] {
            assert_eq!(spec.args[0], "-configuration");
            assert_eq!(spec.args[2], "-data");
            assert_eq!(Path::new(&spec.args[1]), guard.path().join("config"));
            assert_eq!(Path::new(&spec.args[3]), guard.path().join("workspace"));
            assert!(Path::new(&spec.args[1]).is_dir());
            assert!(Path::new(&spec.args[3]).is_dir());
        }
    }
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

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    #[test]
    fn bundled_server_only_comes_from_its_own_installation() {
        let temp = tempfile::tempdir().unwrap();
        let install = temp.path().join("RustCode");
        std::fs::create_dir(&install).unwrap();
        let add = |root: &Path, version: &str| {
            let bin = root.join("rustup").join("toolchains").join(version).join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::write(bin.join("rust-analyzer.exe"), []).unwrap();
            bin.canonicalize().unwrap()
        };
        add(temp.path(), "stable");
        assert!(bundled_toolchain(&install).is_none());
        add(&install, "nightly");
        let stable = add(&install, "stable-test");
        assert_eq!(bundled_toolchain(&install), Some((install.canonicalize().unwrap(), stable)));
    }
}
