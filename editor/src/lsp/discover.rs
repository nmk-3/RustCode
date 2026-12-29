//! Bundled rx-lsp endpoint and supported source language IDs.
use std::path::Path;
use super::process::Program;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ServerKind {
    Rx,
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

/// 拡張子から (サーバー, LSP の languageId)。
pub fn language_of(path: &Path) -> Option<(ServerKind, &'static str)> {
    // Ruby files with conventional extensionless names.
    if let Some("Gemfile" | "Rakefile") = path.file_name().and_then(|name| name.to_str()) {
        return Some((ServerKind::Ruby, "ruby"));
    }
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match extension.as_str() {
        "rs" => (ServerKind::Rust, "rust"),
        "py" | "pyw" | "pyi" => (ServerKind::Python, "python"),
        "ts" | "mts" | "cts" => (ServerKind::TypeScript, "typescript"),
        "tsx" => (ServerKind::TypeScript, "typescriptreact"),
        "js" | "mjs" | "cjs" => (ServerKind::TypeScript, "javascript"),
        "jsx" => (ServerKind::TypeScript, "javascriptreact"),
        "c" => (ServerKind::Clang, "c"),
        "h" | "cc" | "cpp" | "cxx" | "hh" | "hpp" | "hxx" => (ServerKind::Clang, "cpp"),
        "go" => (ServerKind::Go, "go"),
        "html" | "htm" => (ServerKind::Html, "html"),
        "css" => (ServerKind::Css, "css"),
        "scss" => (ServerKind::Css, "css"),
        "json" => (ServerKind::Json, "json"),
        "jsonc" => (ServerKind::Json, "jsonc"),
        "json5" => (ServerKind::Json, "json5"),
        "regex" | "regexp" => (ServerKind::Rx, "regex"),
        "java" => (ServerKind::Java, "java"),
        "cs" => (ServerKind::CSharp, "csharp"),
        "php" => (ServerKind::Php, "php"),
        "rb" | "rake" | "gemspec" => (ServerKind::Ruby, "ruby"),
        "swift" => (ServerKind::Swift, "swift"),
        "kt" | "kts" => (ServerKind::Kotlin, "kotlin"),
        "sh" | "bash" => (ServerKind::Bash, "shellscript"),
        "lua" => (ServerKind::Lua, "lua"),
        _ => return None,
    })
}

#[derive(Clone, Debug)]
pub struct ServerSpec {
    pub kind: ServerKind,
    pub managed: bool,
    pub name: &'static str,
    pub program: Program,
}

/// Only the actual running RustCode executable, never PATH or a project file.
pub fn discover() -> Vec<ServerSpec> {
    let Some(program) = bundled_program() else { return Vec::new() };
    vec![ServerSpec { kind: ServerKind::Rx, managed: true, name: "rx-lsp", program }]
}

fn bundled_program() -> Option<Program> {
    let path = std::env::current_exe().ok()?.canonicalize().ok()?;
    if !path.is_absolute() || !path.is_file() { return None; }
    Some(Program { program: path, args: vec!["--rx-lsp".into()], env: Vec::new() })
}

pub(super) fn validate_bundled(program: &Program) -> bool {
    bundled_program().is_some_and(|expected| expected.program == program.program
        && expected.args == program.args && expected.env == program.env)
}

/// rx-lsp accepts local UTF-8 file URIs with a bounded byte length. Avoid
/// collapsing an unrepresentable filename onto a different document.
pub(super) fn rx_path(path: &Path) -> bool {
    let Some(encoded) = path.to_str() else { return false };
    #[cfg(not(windows))]
    if encoded.contains('\\') { return false; }
    let _ = encoded;
    if !path.is_absolute() { return false; }
    let uri = super::text::path_to_uri(path);
    super::features::strict_local_uri(&uri).is_some()
}

/// The root/source URI must describe the actual file, not another symlink spelling.
pub(super) fn rx_identity(path: &Path) -> bool {
    if !rx_path(path) { return false; }
    let actual = path.canonicalize().ok().or_else(|| {
        if path.symlink_metadata().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
            Some(path.parent()?.canonicalize().ok()?.join(path.file_name()?))
        } else { None }
    });
    actual.is_some_and(|actual| super::text::normalize(&actual) == super::text::normalize(path))
}
