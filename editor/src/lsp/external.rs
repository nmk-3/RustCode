//! Explicit user-global local executable approvals, never workspace discovery.
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use serde::{Deserialize, Serialize};
use super::discover::ServerKind;

const MAX_IMAGE: u64 = 512 * 1024 * 1024;
const MAX_ARGS: usize = 32;
const MAX_ARG_BYTES: usize = 4096;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct ExternalServer {
    pub path: String,
    pub args: Vec<String>,
    approval: String,
}

pub(crate) type ExternalServers = std::collections::BTreeMap<String, ExternalServer>;

pub(crate) const PROVIDERS: &[(&str, &str, ServerKind)] = &[
    ("rust", "Rust", ServerKind::Rust), ("python", "Python", ServerKind::Python),
    ("typescript", "JavaScript / TypeScript", ServerKind::TypeScript),
    ("clang", "C / C++", ServerKind::Clang), ("go", "Go", ServerKind::Go),
    ("java", "Java", ServerKind::Java), ("csharp", "C#", ServerKind::CSharp),
    ("swift", "Swift", ServerKind::Swift), ("kotlin", "Kotlin", ServerKind::Kotlin),
    ("php", "PHP", ServerKind::Php), ("ruby", "Ruby", ServerKind::Ruby),
    ("bash", "Bash", ServerKind::Bash), ("lua", "Lua", ServerKind::Lua),
    ("html", "HTML", ServerKind::Html), ("css", "CSS", ServerKind::Css),
    ("json", "JSON", ServerKind::Json),
];

pub(super) fn key(kind: ServerKind) -> Option<&'static str> {
    PROVIDERS.iter().find(|(_, _, candidate)| *candidate == kind).map(|(id, _, _)| *id)
}
pub(super) fn name(kind: ServerKind) -> &'static str {
    PROVIDERS.iter().find(|(_, _, candidate)| *candidate == kind).map_or("rx-lsp", |(_, name, _)| *name)
}

fn invalid() -> io::Error { io::Error::new(io::ErrorKind::InvalidInput, "invalid external language server path or arguments") }

fn validate_args(args: &[String]) -> io::Result<()> {
    if args.len() > MAX_ARGS || args.iter().any(|s| s.len() > MAX_ARG_BYTES
        || s.contains(['\0', '\r', '\n'])) { return Err(invalid()); }
    Ok(())
}

fn executable(path: &Path) -> io::Result<PathBuf> {
    if !path.is_absolute() || path.to_str().is_none_or(|p| p.len() > MAX_ARG_BYTES || p.contains(['\0', '\r', '\n'])) {
        return Err(invalid());
    }
    #[cfg(windows)]
    if !matches!(path.components().next(), Some(std::path::Component::Prefix(prefix))
        if matches!(prefix.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_))) {
        return Err(invalid());
    }
    let canonical = path.canonicalize()?;
    #[cfg(windows)]
    if !matches!(canonical.components().next(), Some(std::path::Component::Prefix(prefix))
        if matches!(prefix.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_))) {
        return Err(invalid());
    }
    // Windows command scripts are not executable images and may invoke a shell.
    #[cfg(windows)]
    if canonical.extension().and_then(|s| s.to_str()).is_none_or(|s| !s.eq_ignore_ascii_case("exe")) {
        return Err(invalid());
    }
    let meta = canonical.metadata()?;
    if !meta.is_file() || meta.len() > MAX_IMAGE { return Err(invalid()); }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 == 0 { return Err(invalid()); }
    }
    Ok(canonical)
}

fn fingerprint(path: &Path, args: &[String]) -> io::Result<String> {
    validate_args(args)?;
    let mut input = std::fs::File::open(path)?;
    let before = input.metadata()?;
    if !before.is_file() || before.len() > MAX_IMAGE { return Err(invalid()); }
    let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
    let mut field = |data: &[u8]| {
        digest.update(&(data.len() as u64).to_le_bytes());
        digest.update(data);
    };
    field(path.to_str().ok_or_else(invalid)?.as_bytes());
    field(&(args.len() as u64).to_le_bytes());
    for arg in args { field(arg.as_bytes()); }
    // Bounded streaming; callers run outside the UI thread.
    let mut buffer = [0u8; 64 * 1024];
    let mut total = 0;
    loop {
        let n = input.read(&mut buffer)?;
        if n == 0 { break; }
        total += n as u64;
        if total > MAX_IMAGE { return Err(invalid()); }
        digest.update(&buffer[..n]);
    }
    let after = input.metadata()?;
    let current = std::fs::metadata(path)?;
    if total != before.len() || before.len() != after.len() || before.modified()? != after.modified()?
        || current.len() != after.len() || current.modified()? != after.modified()? { return Err(invalid()); }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (before.dev(),before.ino()) != (current.dev(),current.ino()) { return Err(invalid()); }
    }
    Ok(digest.finish().as_ref().iter().map(|byte| format!("{byte:02x}")).collect())
}

impl ExternalServer {
    /// Prepare the exact image+arguments for explicit approval in the global UI.
    pub(crate) fn review(path: &str, args: Vec<String>) -> io::Result<Self> {
        validate_args(&args)?;
        let path = executable(Path::new(path))?;
        let approval = fingerprint(&path, &args)?;
        Ok(Self { path: path.to_str().ok_or_else(invalid)?.to_owned(), args, approval })
    }

    pub(super) fn validate(&self, root: &Path, program: &super::process::Program) -> io::Result<()> {
        let path = Path::new(&self.path);
        // Never execute a currently workspace-contained image, even if the
        // user previously approved it while editing a different project.
        let canonical = executable(path)?;
        if canonical != path || canonical.starts_with(root) || program.program != canonical
            || program.args != self.args || !program.env.is_empty()
            || self.approval.len() != 64 || fingerprint(&canonical, &self.args)? != self.approval
            || executable(path)? != canonical {
            return Err(invalid());
        }
        Ok(())
    }

    // UI arguments are one literal argv per line. Blank lines are ignored.
    pub(crate) fn args_from_lines(text: &str) -> io::Result<Vec<String>> {
        let args: Vec<_> = text.lines().filter(|s| !s.is_empty()).map(ToOwned::to_owned).collect();
        validate_args(&args)?;
        Ok(args)
    }
}

/// Give development tools a deliberately small normal runtime environment.
/// No workspace-relative PATH component, inherited project connection port,
/// arbitrary loader variable or unrelated secret from the parent environment.
pub(super) fn environment(root: &Path) -> Vec<(String, std::ffi::OsString)> {
    let dirs = crate::platform::vcs_lsp::tool_path().into_iter().filter(|p| {
        p.canonicalize().is_ok_and(|actual| actual.is_absolute() && !actual.starts_with(root))
    });
    let mut out = Vec::new();
    if let Ok(path) = std::env::join_paths(dirs) { out.push(("PATH".into(), path)); }
    for key in ["HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "SystemRoot", "WINDIR",
        "TEMP", "TMP", "TMPDIR", "LANG", "LC_ALL", "LC_CTYPE", "CARGO_HOME", "RUSTUP_HOME",
        "GOPATH", "GOROOT", "JAVA_HOME", "XDG_CACHE_HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME"] {
        if let Some(value) = std::env::var_os(key) { out.push((key.into(), value)); }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arguments_are_literal_and_bounded() {
        assert_eq!(ExternalServer::args_from_lines("--stdio\nargument with spaces\n$literal").unwrap(),
            ["--stdio", "argument with spaces", "$literal"]);
        assert!(ExternalServer::args_from_lines(&"x\n".repeat(33)).is_err());
        assert!(ExternalServer::review("relative/lsp", vec![]).is_err());
        assert!(ExternalServer::review("/no-such-rustcode-language-server", vec![]).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn approval_binds_image_path_and_exact_arguments() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let root = base.join("workspace");
        std::fs::create_dir(&root).unwrap();
        let path = base.join("server");
        std::fs::write(&path, b"ordinary fixture image").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        let approved = ExternalServer::review(path.to_str().unwrap(), vec!["--stdio".into()]).unwrap();
        let mut program = crate::lsp::process::Program { program:path.clone(), args:approved.args.clone(), env:Vec::new() };
        assert!(program.program.starts_with(&base));
        assert!(approved.validate(&root,&program).is_ok());
        assert!(approved.validate(&base,&program).is_err());
        program.args.push("extra".into());
        assert!(approved.validate(&root,&program).is_err());
        program.args.pop();
        let mut edited = approved.clone();
        edited.args = vec!["changed".into()];
        program.args = edited.args.clone();
        assert!(edited.validate(&root,&program).is_err());
        program.args = approved.args.clone();
        std::fs::write(&path,b"changed").unwrap();
        assert!(approved.validate(&root,&program).is_err());
        std::fs::remove_file(&path).unwrap();
        assert!(approved.validate(&root,&program).is_err());
    }
}
