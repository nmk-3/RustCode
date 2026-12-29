//! Detect an already installed, selected Apple SourceKit-LSP without requesting
//! Command Line Tools or SDK installation. The caller retains external PATH
//! discovery and labels this an external/system tool, never managed.
use std::{
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub(super) fn existing() -> Option<(PathBuf, PathBuf)> {
    fn fixed(path: &str) -> Option<Command> {
        let m = fs::symlink_metadata(path).ok()?;
        if !m.is_file()
            || m.is_symlink()
            || m.uid() != 0
            || m.mode() & 0o022 != 0
            || m.mode() & 0o111 == 0
        {
            return None;
        }
        let mut c = Command::new(path);
        c.env_clear()
            .env("PATH", "/usr/bin:/bin")
            .current_dir("/")
            .stdin(Stdio::null());
        Some(c)
    }
    fn output(c: &mut Command) -> Option<PathBuf> {
        let o = c.output().ok()?;
        if !o.status.success() || o.stdout.len() > 4096 {
            return None;
        }
        let t = std::str::from_utf8(&o.stdout).ok()?;
        let t = t.strip_suffix('\n').unwrap_or(t);
        if t.is_empty() || t.chars().any(char::is_control) {
            return None;
        }
        let p = PathBuf::from(t);
        p.is_absolute().then_some(p)
    }
    fn trusted(base: &Path, path: &Path) -> bool {
        let Ok(m) = fs::symlink_metadata(base) else {
            return false;
        };
        if !m.is_dir()
            || m.is_symlink()
            || m.uid() != 0
            || m.mode() & 0o002 != 0
            || (m.mode() & 0o020 != 0 && m.gid() != 80)
        {
            return false;
        }
        let Ok(rel) = path.strip_prefix(base) else {
            return false;
        };
        // SAFETY: geteuid returns the effective user ID without arguments.
        let uid = unsafe { libc::geteuid() };
        let mut cur = base.to_path_buf();
        let mut parts = rel.components().peekable();
        while let Some(part) = parts.next() {
            let std::path::Component::Normal(part) = part else {
                return false;
            };
            cur.push(part);
            let Ok(m) = fs::symlink_metadata(&cur) else {
                return false;
            };
            if m.is_symlink()
                || (m.uid() != 0 && m.uid() != uid)
                || m.mode() & 0o022 != 0
                || (parts.peek().is_some() && !m.is_dir())
            {
                return false;
            }
        }
        true
    }

    let developer = output(fixed("/usr/bin/xcode-select")?.arg("-p"))?;
    if developer.canonicalize().ok()? != developer {
        return None;
    }
    let (base, candidate, sdk) = if developer == Path::new("/Library/Developer/CommandLineTools") {
        (
            Path::new("/Library"),
            developer.join("usr/bin/sourcekit-lsp"),
            developer.join("SDKs/MacOSX.sdk"),
        )
    } else {
        let app = developer.parent()?.parent()?;
        if developer != app.join("Contents/Developer")
            || app.parent() != Some(Path::new("/Applications"))
            || !app.file_name()?.to_str()?.starts_with("Xcode")
            || !app.file_name()?.to_str()?.ends_with(".app")
        {
            return None;
        }
        (
            Path::new("/Applications"),
            developer.join("Toolchains/XcodeDefault.xctoolchain/usr/bin/sourcekit-lsp"),
            developer.join("Platforms/MacOSX.platform/Developer/SDKs/MacOSX.sdk"),
        )
    };
    // Preflight the executable and installed SDK before xcrun, so missing
    // tools never cause an operating-system installation dialog.
    let sdk_root = sdk.canonicalize().ok()?;
    if !sdk_root.starts_with(&developer)
        || !sdk_root.is_dir()
        || !trusted(base, &developer)
        || !trusted(base, &sdk_root)
        || !trusted(base, &candidate)
        || candidate.canonicalize().ok()? != candidate
    {
        return None;
    }
    let before = fs::symlink_metadata(&candidate).ok()?;
    if !before.is_file() || before.mode() & 0o111 == 0 {
        return None;
    }
    let actual = output(
        fixed("/usr/bin/xcrun")?
            .env("DEVELOPER_DIR", &developer)
            .args(["--no-cache", "--find", "sourcekit-lsp"]),
    )?;
    if actual != candidate || actual.canonicalize().ok()? != candidate {
        return None;
    }
    let ok = fixed("/usr/bin/codesign")?
        .args(["--verify", "--strict", "-R=anchor apple"])
        .arg(&candidate)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .ok()?
        .success();
    if !ok || !trusted(base, &candidate) {
        return None;
    }
    let after = fs::symlink_metadata(&candidate).ok()?;
    if after.dev() != before.dev()
        || after.ino() != before.ino()
        || after.len() != before.len()
        || after.mtime() != before.mtime()
        || after.mtime_nsec() != before.mtime_nsec()
    {
        return None;
    }
    Some((candidate, developer))
}
