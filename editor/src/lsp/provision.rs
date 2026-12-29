//! Application-managed LSP provisioning. All network destinations, package
//! manifests and launchers are compiled in; workspace contents are not inputs.
use super::discover::ServerKind;
use super::managed::{self, Failure};
use super::process::Program;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

#[derive(Clone, Copy, Debug)]
pub(crate) struct AssetInfo {
    pub name: &'static str,
    pub url: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Offer {
    pub id: &'static str,
    pub kinds: &'static [ServerKind],
    pub name: &'static str,
    pub publisher: &'static str,
    pub version: &'static str,
    pub release_page: &'static str,
    // Product/runtime names and version numbers, not a shell command.
    pub prerequisite: &'static str,
    pub assets: &'static [AssetInfo],
}

fn ra_offer() -> Option<Offer> {
    let asset = managed::asset()?;
    // Each entry mirrors the exact archive and version checked by the RA
    // installer, including the older binary solely for Sonoma compatibility.
    const LINUX: &[AssetInfo] = &[AssetInfo {
        name: "rust-analyzer-x86_64-unknown-linux-gnu.gz",
        url: "https://github.com/rust-lang/rust-analyzer/releases/download/2026-12-28/rust-analyzer-x86_64-unknown-linux-gnu.gz",
        bytes: 15817564,
        sha256: "2611c78a21cddfc3f7e8755783b1d984b81f4cf23f5cfec70a4f3a0378429578",
    }];
    const WIN: &[AssetInfo] = &[AssetInfo {
        name: "rust-analyzer-x86_64-pc-windows-msvc.zip",
        url: "https://github.com/rust-lang/rust-analyzer/releases/download/2026-12-28/rust-analyzer-x86_64-pc-windows-msvc.zip",
        bytes: 18169300,
        sha256: "905b2203b3160fa88dcac0e10e69d9eb08b5827596bdd15d907f8740769c2849",
    }];
    const MAC_ARM: &[AssetInfo] = &[AssetInfo {
        name: "rust-analyzer-aarch64-apple-darwin.gz",
        url: "https://github.com/rust-lang/rust-analyzer/releases/download/2026-12-28/rust-analyzer-aarch64-apple-darwin.gz",
        bytes: 14504901,
        sha256: "556215a084e400e6deb987b8709af36ccc06813c48188e417806e617a211eb44",
    }];
    const MAC_INTEL: &[AssetInfo] = &[AssetInfo {
        name: "rust-analyzer-x86_64-apple-darwin.gz",
        url: "https://github.com/rust-lang/rust-analyzer/releases/download/2026-12-28/rust-analyzer-x86_64-apple-darwin.gz",
        bytes: 15098688,
        sha256: "5111c8b7c93dffe7e0f6243c8b20ce2991bca8eefd3f2991750be56729fb0444",
    }];
    const SONOMA_ARM: &[AssetInfo] = &[AssetInfo {
        name: "rust-analyzer-aarch64-apple-darwin.gz",
        url: "https://github.com/rust-lang/rust-analyzer/releases/download/2026-10-05/rust-analyzer-aarch64-apple-darwin.gz",
        bytes: 13908438,
        sha256: "64d3f6b8aacd94a93a03298d7988dfa0c747f8a4fcc539a4e59d9c9f920ca62f",
    }];
    const SONOMA_INTEL: &[AssetInfo] = &[AssetInfo {
        name: "rust-analyzer-x86_64-apple-darwin.gz",
        url: "https://github.com/rust-lang/rust-analyzer/releases/download/2026-10-05/rust-analyzer-x86_64-apple-darwin.gz",
        bytes: 14676951,
        sha256: "32400dfe2b1472fff9689e063dbb80b8c90e0d4f883af49de7abbba3f2e20705",
    }];
    let assets = [LINUX, WIN, MAC_ARM, MAC_INTEL, SONOMA_ARM, SONOMA_INTEL]
        .into_iter()
        .find(|a| {
            a[0].name == asset.filename && a[0].bytes == asset.bytes && a[0].sha256 == asset.sha256
        })?;
    let release_page = if asset.version == managed::VERSION {
        "https://github.com/rust-lang/rust-analyzer/releases/tag/2026-12-28"
    } else {
        "https://github.com/rust-lang/rust-analyzer/releases/tag/2026-10-05"
    };
    Some(Offer {
        id: "rust-analyzer",
        kinds: &[ServerKind::Rust],
        name: "rust-analyzer",
        publisher: managed::PUBLISHER,
        version: asset.version,
        release_page,
        prerequisite: "Rust + rust-src",
        assets,
    })
}

// Provider modules extend this registry, without changing onboarding or
// background worker policy. Offers are determined locally; no latest queries.
pub(crate) fn offers() -> Vec<Offer> {
    if !crate::update::runtime_mutation_allowed() {
        return Vec::new();
    }
    let mut offers: Vec<_> = ra_offer().into_iter().collect();
    offers.extend(super::node_provider::offers());
    offers.extend(super::native_provider::offers());
    offers.extend(super::jvm::offers());
    offers.extend(super::provision_ruby_php::offers().into_iter().filter(|o| o.kinds == [ServerKind::Ruby]));
    offers.extend(super::phpantom_provider::offers());
    offers.extend(super::swift_provider::offers());
    offers.extend(super::go_provider::offers());
    offers
}

/// External requirements; nothing installs OS components implicitly.
pub(crate) fn prerequisite(kind: ServerKind) -> Option<&'static str> {
    if kind == ServerKind::Php { return None; }
    if kind == ServerKind::Swift { return super::swift_provider::prerequisite(kind); }
    if kind == ServerKind::Go { return super::go_provider::prerequisite(kind); }
    super::provision_ruby_php::prerequisite(kind)
        .or_else(|| super::jvm::prerequisite(kind))
}

pub(crate) fn install(id: &str, stop: &AtomicBool) -> Result<(), Failure> {
    // An immutable exact offer ID, validated against this platform's registry,
    // selects a single provider. No failed install falls through to another.
    let offer = offers().into_iter().find(|o| o.id == id).ok_or(Failure::Unsupported)?;
    // The target is created only after consent, and we inspect its actual
    // volume. This conservative preflight is not a reservation: late writes
    // still fail closed if another process consumes space.
    let required = disk_bytes(&[offer]).ok_or(Failure::Storage)?;
    let base = managed::root(true)?;
    if free_space(&base).ok_or(Failure::Storage)? < required {
        return Err(Failure::DiskSpace);
    }
    match offer.kinds.first().ok_or(Failure::Unsupported)? {
        ServerKind::Rust => managed::install(stop),
        ServerKind::Python | ServerKind::TypeScript | ServerKind::Html
        | ServerKind::Css | ServerKind::Json | ServerKind::Bash => super::node_provider::install(id, stop),
        ServerKind::Clang | ServerKind::Lua => super::native_provider::install(id, stop),
        ServerKind::Java | ServerKind::CSharp | ServerKind::Kotlin => super::jvm::install(id, stop),
        ServerKind::Ruby => super::provision_ruby_php::install(id, stop),
        ServerKind::Php => super::phpantom_provider::install(id, stop),
        ServerKind::Swift => super::swift_provider::install(id, stop),
        ServerKind::Go => super::go_provider::install(id, stop),
    }
}

pub(super) fn program(kind: ServerKind) -> Option<Program> {
    match kind {
        ServerKind::Rust => Some(Program {
            program: managed::executable()?,
            args: vec![],
            env: vec![],
        }),
        ServerKind::Python | ServerKind::TypeScript | ServerKind::Html
        | ServerKind::Css | ServerKind::Json | ServerKind::Bash => super::node_provider::program(kind),
        ServerKind::Clang | ServerKind::Lua => super::native_provider::program(kind),
        ServerKind::Java | ServerKind::CSharp | ServerKind::Kotlin => super::jvm::program(kind),
        ServerKind::Ruby => super::provision_ruby_php::program(kind),
        ServerKind::Php => super::phpantom_provider::program(kind),
        ServerKind::Swift => super::swift_provider::program(kind),
        ServerKind::Go => super::go_provider::program(kind),
    }
}

/// If an explicitly managed version exists but does not validate, never
/// silently launch a different PATH candidate in its place.
pub(super) fn managed_present(kind: ServerKind) -> bool {
    match kind {
        ServerKind::Rust => managed::has_candidate(),
        ServerKind::Python | ServerKind::TypeScript | ServerKind::Html
        | ServerKind::Css | ServerKind::Json | ServerKind::Bash => super::node_provider::present(kind),
        ServerKind::Clang | ServerKind::Lua => native_present(kind),
        ServerKind::Java | ServerKind::CSharp | ServerKind::Kotlin => super::jvm::present(kind),
        ServerKind::Ruby => super::provision_ruby_php::present(kind),
        ServerKind::Php => super::phpantom_provider::present(kind),
        ServerKind::Swift => super::swift_provider::present(kind),
        ServerKind::Go => super::go_provider::present(kind),
    }
}

fn native_present(kind: ServerKind) -> bool {
    // Fixed native package directories are tied to reviewed releases.
    let name = match kind {
        ServerKind::Clang => "clangd-23.1.0",
        ServerKind::Lua => "lua-language-server-3.19.4",
        _ => return false,
    };
    managed::root(false).ok().is_some_and(|base| {
        !fs::symlink_metadata(base.join(name))
            .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
    })
}

fn validate_provider(kind: ServerKind, p: &Program) -> bool {
    match kind {
        ServerKind::Rust => p.args.is_empty() && managed::validate_launch(&p.program),
        ServerKind::Python | ServerKind::TypeScript | ServerKind::Html
        | ServerKind::Css | ServerKind::Json | ServerKind::Bash => super::node_provider::validate_launch(kind, p),
        ServerKind::Clang | ServerKind::Lua => super::native_provider::validate_launch(kind, p),
        ServerKind::Java | ServerKind::CSharp | ServerKind::Kotlin => super::jvm::validate_launch(kind, p),
        ServerKind::Ruby => super::provision_ruby_php::validate_launch(kind, p),
        ServerKind::Php => super::phpantom_provider::validate_launch(kind, p),
        ServerKind::Swift => super::swift_provider::validate_launch(kind, p),
        ServerKind::Go => super::go_provider::validate_launch(kind, p),
    }
}

// Provider-specific validators receive the exact unmerged Program they created.
// The shared layer independently reconstructs and checks all app-added env.
fn validate_program(kind: ServerKind, actual: &Program, cwd: Option<&Path>) -> bool {
    let Some(expected) = program(kind) else {
        return false;
    };
    if actual.program != expected.program || actual.args != expected.args {
        return false;
    }
    let Some(mut env) = super::discover::current_managed_environment(kind, &expected.env) else {
        return false;
    };
    if kind == ServerKind::Rust
        && let Some(root) = cwd
    {
        env.push((
            "CARGO_TARGET_DIR".into(),
            super::discover::cargo_target_dir(root).into_os_string(),
        ));
    }
    actual.env == env && validate_provider(kind, &expected)
}

pub(super) fn validate_discovered(kind: ServerKind, actual: &Program) -> bool {
    validate_program(kind, actual, None)
}

pub(super) fn validate_launch(kind: ServerKind, actual: &Program, cwd: &Path) -> bool {
    validate_program(kind, actual, Some(cwd))
}

/// The total is a download upper estimate, shared URLs counted only once.
pub(crate) fn download_bytes(offers: &[Offer]) -> Option<u64> {
    let mut known = BTreeMap::new();
    for offer in offers {
        for a in offer.assets {
            if let Some(previous) = known.insert(a.url, (a.bytes, a.sha256))
                && previous != (a.bytes, a.sha256)
            {
                return None;
            }
        }
    }
    known
        .values()
        .try_fold(0u64, |sum, (size, _)| sum.checked_add(*size))
}

/// Conservative space estimate, MiB rounded up across supported assets:
/// installed packages, the largest simultaneous anonymous compressed archive,
/// and metadata/cluster safety margin. Shared Node runtime counted once; this
/// assumes selected packages are not already present. No IO or manifest
/// parsing on UI frames. Keep these caps reviewed when changing provider pins.
pub(crate) fn disk_bytes(offers: &[Offer]) -> Option<u64> {
    if offers.is_empty() {
        return Some(0);
    }
    let mut packages = BTreeMap::new();
    let mut peak_archive = 0;
    for offer in offers {
        let items: &[(&str, u64)] = match offer.kinds.first()? {
            ServerKind::Rust => &[("rust-analyzer", 64)],
            ServerKind::Python => &[("node-runtime", 160), ("pyright", 64)],
            ServerKind::TypeScript => &[("node-runtime", 160), ("typescript", 48)],
            ServerKind::Html | ServerKind::Css | ServerKind::Json => &[("node-runtime", 160), ("web", 144)],
            ServerKind::Bash => &[("node-runtime", 160), ("bash", 48)],
            ServerKind::Clang => &[("clangd", 416)],
            ServerKind::Lua => &[("lua-ls", 40)],
            ServerKind::Java => &[("java", 512)],
            ServerKind::CSharp => &[("dotnet", 1024)],
            ServerKind::Kotlin => &[("kotlin", 1280)],
            ServerKind::Ruby => &[("ruby", 512)],
            ServerKind::Php => &[("phpantom", 96)],
            ServerKind::Go => &[("go", 384)],
            ServerKind::Swift => &[("swift", 4096)],
        };
        for (name, mib) in items {
            if let Some(previous) = packages.insert(*name, *mib)
                && previous != *mib {
                return None;
            }
        }
        peak_archive = peak_archive.max(offer.assets.iter().map(|a| a.bytes).max()?);
    }
    let mib = packages.values().try_fold(64u64, |sum, n| sum.checked_add(*n))?;
    mib.checked_mul(1024 * 1024)?.checked_add(peak_archive)
}

#[cfg(unix)]
fn free_space(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let name = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: checked CString and writable output live for this synchronous call.
    if unsafe { libc::statvfs(name.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: statvfs returned success and initialized the result.
    let stat = unsafe { stat.assume_init() };
    u64::try_from(u128::from(stat.f_bavail).checked_mul(u128::from(stat.f_frsize))?).ok()
}

#[cfg(windows)]
fn free_space(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let mut name: Vec<u16> = path.as_os_str().encode_wide().collect();
    if name.contains(&0) { return None; }
    name.push(0);
    let mut available = 0u64;
    // SAFETY: NUL-terminated path and writable available-bytes output.
    let ok = unsafe { GetDiskFreeSpaceExW(name.as_ptr(), &mut available, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(available)
}

// Multi-file providers use these shared, reviewed primitives. They are
// intentionally independent of the Rust-specific single-binary adapter.
// No shell/package-manager calls are allowed by this staging pipeline.
#[derive(Clone, Copy, Debug)]
pub(super) struct FilePin {
    pub relative: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
    pub executable: bool,
}
const MAX_ASSET: u64 = 512 * 1024 * 1024;
const MAX_TREE: u64 = 1024 * 1024 * 1024;
const MAX_FILES: usize = 40_000;

fn safe_component(s: &str) -> bool {
    if s.is_empty()
        || s.len() > 160
        || s == "."
        || s == ".."
        || s.ends_with(['.', ' '])
        || s.chars().any(|c| {
            c.is_control() || matches!(c, '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*' | '/')
        })
    {
        return false;
    }
    let stem = s.split('.').next().unwrap_or("").to_ascii_uppercase();
    if let Some(suffix) = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        && matches!(suffix, "¹" | "²" | "³")
    {
        return false;
    }
    !matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) && !(stem.len() == 4
        && (stem.starts_with("COM") || stem.starts_with("LPT"))
        && stem.as_bytes()[3].is_ascii_digit())
}
fn safe_relative(s: &str) -> bool {
    s.len() <= 1024 && s.split('/').all(safe_component)
}
fn checked_name(name: &str) -> Result<(), Failure> {
    if !safe_component(name)
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        || name.starts_with('.')
    {
        return Err(Failure::Integrity);
    }
    Ok(())
}

#[allow(dead_code)] // Provider registry is extended independently; also covered by tests.
pub(super) fn private_dir(name: &str) -> Option<PathBuf> {
    checked_name(name).ok()?;
    let dir = managed::root(false).ok()?.join(name);
    (managed::plain_dir(&dir) && crate::update::private_data_member(&dir)).then_some(dir)
}

#[allow(dead_code)]
pub(super) fn private_state_dir(name: &str) -> Result<PathBuf, Failure> {
    checked_name(name)?;
    let base = managed::root(true)?;
    let state = base.join("state");
    let dir = state.join(name);
    for path in [&state, &dir] {
        if fs::symlink_metadata(path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound) {
            crate::update::ensure_managed_directory(path).map_err(managed::bad)?;
        }
        if !checked_dir(path) {
            return Err(Failure::Storage);
        }
    }
    Ok(dir)
}

#[allow(dead_code)]
pub(super) fn install_private(
    name: &str,
    stop: &AtomicBool,
    verify: impl Fn(&Path) -> Result<(), Failure>,
    build: impl FnOnce(&Path) -> Result<(), Failure>,
) -> Result<(), Failure> {
    checked_name(name)?;
    managed::running(stop)?;
    let base = managed::root(true)?;
    let lock_path = base.join(".install.lock");
    let lease = crate::plugin::private_write_lock(&lock_path).map_err(managed::bad)?;
    let base_id = crate::plugin::entry_id(&base).map_err(managed::bad)?;
    let destination = base.join(name);
    match fs::symlink_metadata(&destination) {
        Ok(_) => {
            if !managed::plain_dir(&destination)
                || !crate::update::private_data_member(&destination)
            {
                return Err(Failure::Storage);
            }
            return verify(&destination);
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(_) => return Err(Failure::Storage),
    }
    let mut builder = tempfile::Builder::new();
    builder.prefix(".lsp-stage-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    let stage = builder.tempdir_in(&base).map_err(managed::bad)?;
    let stage_id = crate::plugin::entry_id(stage.path()).map_err(managed::bad)?;
    if !crate::update::private_data_member(stage.path()) {
        return Err(Failure::Storage);
    }
    build(stage.path())?;
    verify(stage.path())?;
    managed::running(stop)?;
    lease.verify(&lock_path).map_err(managed::bad)?;
    if managed::root(false)? != base
        || crate::plugin::entry_id(&base).map_err(managed::bad)? != base_id
        || crate::plugin::entry_id(stage.path()).map_err(managed::bad)? != stage_id
    {
        return Err(Failure::Storage);
    }
    managed::running(stop)?;
    if !crate::update::move_directory_no_replace(stage.path(), &destination) {
        return Err(Failure::Storage);
    }
    Ok(())
}

fn approved_url(url: &str) -> bool {
    url.parse::<ureq::http::Uri>().is_ok_and(|uri| {
        uri.scheme_str() == Some("https")
            && uri.authority().is_some_and(|a| {
                matches!(
                    a.as_str(),
                    "github.com"
                        | "nodejs.org"
                        | "registry.npmjs.org"
                        | "download.eclipse.org"
                        | "go.dev"
                        | "dl.google.com"
                        | "api.nuget.org"
                        | "globalcdn.nuget.org"
                        | "files.pythonhosted.org"
                        | "rubygems.org"
                        | "download.swift.org"
                        | "download.jetbrains.com"
                        | "download-cdn.jetbrains.com"
                        | "corretto.aws"
                        | "builds.dotnet.microsoft.com"
                )
            })
            && uri.query().is_none()
            && uri.path().starts_with('/')
    })
}

fn approved_redirect(from: &str, to: &str) -> bool {
    if let Some(name) = from.strip_prefix("https://go.dev/dl/") {
        if name.is_empty() || name.contains('/') || !name.starts_with("go1.") {
            return false;
        }
        return to == format!("https://dl.google.com/go/{name}");
    }

    if from.starts_with("https://github.com/") {
        return crate::update::official_asset_redirect(to);
    }
    let Ok(uri) = to.parse::<ureq::http::Uri>() else {
        return false;
    };
    if uri.scheme_str() != Some("https") || !uri.path().starts_with('/') {
        return false;
    }
    let host = uri.authority().map(|a| a.as_str()).unwrap_or("");
    (from.starts_with("https://corretto.aws/downloads/resources/")
        && matches!(host, "corretto.aws" | "downloads.corretto.aws")
        && uri.path().starts_with("/downloads/resources/"))
        || (from.starts_with("https://download.jetbrains.com/")
            && host == "download-cdn.jetbrains.com"
            && uri.path()
                == from
                    .strip_prefix("https://download.jetbrains.com")
                    .unwrap_or(""))
}
#[allow(dead_code)]
pub(super) fn download_verified(
    asset: &AssetInfo,
    output: &mut File,
    stop: &AtomicBool,
) -> Result<(), Failure> {
    if !approved_url(asset.url)
        || !(1..=MAX_ASSET).contains(&asset.bytes)
        || crate::update::identity::lower_hex(asset.sha256).is_none()
    {
        return Err(Failure::Integrity);
    }
    managed::running(stop)?;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .user_agent(concat!("RustCode/", env!("CARGO_PKG_VERSION")))
        .https_only(true)
        .max_redirects(0)
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(Duration::from_secs(300)))
        .timeout_recv_body(Some(Duration::from_secs(300)))
        .build()
        .into();
    let mut response = agent.get(asset.url).call().map_err(|_| Failure::Network)?;
    if matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
        // Current verified GitHub release assets use one signed storage redirect.
        // Other official destinations must be pinned directly, not follow redirects.
        let next = response
            .headers()
            .get("location")
            .and_then(|h| h.to_str().ok())
            .filter(|next| approved_redirect(asset.url, next))
            .ok_or(Failure::Integrity)?;
        managed::running(stop)?;
        response = agent.get(next).call().map_err(|_| Failure::Network)?;
    }
    if response.status() != 200 {
        return Err(Failure::Network);
    }
    managed::verified_copy(
        response.body_mut().as_reader(),
        output,
        asset.bytes,
        asset.sha256,
        stop,
        Failure::Network,
    )
}

fn pin_valid(pin: &FilePin) -> bool {
    safe_relative(pin.relative)
        && pin.bytes <= MAX_ASSET
        && crate::update::identity::lower_hex(pin.sha256).is_some()
}
fn checked_dir(path: &Path) -> bool {
    managed::plain_dir(path) && crate::update::private_data_member(path)
}
fn path_for(root: &Path, relative: &str, create: bool) -> Result<PathBuf, Failure> {
    if !safe_relative(relative) || !checked_dir(root) {
        return Err(Failure::Storage);
    }
    let mut current = root.to_path_buf();
    let mut parts = relative.split('/').peekable();
    while let Some(part) = parts.next() {
        current.push(part);
        if parts.peek().is_some() {
            if create
                && fs::symlink_metadata(&current)
                    .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
            {
                crate::update::ensure_managed_directory(&current).map_err(managed::bad)?;
            }
            if !checked_dir(&current) {
                return Err(Failure::Storage);
            }
        }
    }
    Ok(current)
}

/// Cheap fixed-path discovery only; no content digest. Every ancestor is
/// checked without following links, and the final file is opened privately.
/// Provider launch validation still verifies the entire immutable tree.
pub(super) fn fixed_file(root: &Path, relative: &str) -> Option<PathBuf> {
    let path = path_for(root, relative, false).ok()?;
    managed::open_private(&path).ok()?;
    Some(path)
}

#[allow(dead_code)]
pub(super) fn write_pinned_file(
    root: &Path,
    pin: &FilePin,
    reader: impl Read,
    stop: &AtomicBool,
) -> Result<(), Failure> {
    if !pin_valid(pin) {
        return Err(Failure::Integrity);
    }
    managed::running(stop)?;
    let output = path_for(root, pin.relative, true)?;
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut out = opts.open(&output).map_err(managed::bad)?;
    managed::verified_copy(
        reader,
        &mut out,
        pin.bytes,
        pin.sha256,
        stop,
        Failure::Integrity,
    )?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        out.set_permissions(fs::Permissions::from_mode(if pin.executable {
            0o700
        } else {
            0o600
        }))
        .map_err(managed::bad)?;
    }
    out.sync_all().map_err(managed::bad)?;
    Ok(())
}

#[allow(dead_code)]
pub(super) fn verify_pinned_file(root: &Path, pin: &FilePin) -> Result<(), Failure> {
    if !pin_valid(pin) {
        return Err(Failure::Integrity);
    }
    let path = path_for(root, pin.relative, false)?;
    let identity = crate::plugin::entry_id(&path).map_err(managed::bad)?;
    let file = managed::open_private(&path)?;
    let meta = file.metadata().map_err(managed::bad)?;
    if meta.len() != pin.bytes {
        return Err(Failure::Integrity);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.mode() & 0o7777 != if pin.executable { 0o700 } else { 0o600 } {
            return Err(Failure::Storage);
        }
    }
    managed::verified_copy(
        file,
        io::sink(),
        pin.bytes,
        pin.sha256,
        &AtomicBool::new(false),
        Failure::Integrity,
    )?;
    if crate::plugin::entry_id(&path).map_err(managed::bad)? != identity {
        return Err(Failure::Storage);
    }
    Ok(())
}

#[allow(dead_code)]
pub(super) fn verify_tree(root: &Path, files: &[FilePin]) -> Result<(), Failure> {
    verify_tree_limit(root, files, MAX_TREE)
}

/// Kotlin standalone's reviewed pinned bundle is larger than the ordinary
/// cap. Keep the exception local and hard-bounded; other providers retain 1 GiB.
#[allow(dead_code)]
pub(super) fn verify_kotlin_tree(root: &Path, files: &[FilePin]) -> Result<(), Failure> {
    verify_tree_limit(root, files, 1536 * 1024 * 1024)
}
fn verify_tree_limit(root: &Path, files: &[FilePin], max_bytes: u64) -> Result<(), Failure> {
    if files.is_empty() || files.len() > MAX_FILES || !checked_dir(root) {
        return Err(Failure::Storage);
    }
    let mut expected_files = BTreeMap::new();
    let mut expected_dirs = BTreeSet::new();
    let mut seen_case = BTreeSet::new();
    let mut bytes = 0u64;
    for pin in files {
        if !pin_valid(pin)
            || !seen_case.insert(pin.relative.to_lowercase())
            || expected_files.insert(pin.relative, pin).is_some()
        {
            return Err(Failure::Integrity);
        }
        bytes = bytes
            .checked_add(pin.bytes)
            .filter(|n| *n <= max_bytes)
            .ok_or(Failure::Integrity)?;
        for (i, _) in pin.relative.match_indices('/') {
            expected_dirs.insert(&pin.relative[..i]);
        }
    }
    // All directory names are also disjoint, including case-insensitive aliases.
    for name in &expected_dirs {
        if !seen_case.insert(name.to_lowercase()) || expected_files.contains_key(name) {
            return Err(Failure::Integrity);
        }
    }
    let mut pending = vec![String::new()];
    let mut seen = 0;
    while let Some(dir) = pending.pop() {
        let abs = root.join(&dir);
        if !checked_dir(&abs) {
            return Err(Failure::Storage);
        }
        for e in fs::read_dir(&abs).map_err(managed::bad)? {
            let e = e.map_err(managed::bad)?;
            let name = e
                .file_name()
                .into_string()
                .map_err(|_| Failure::Integrity)?;
            if !safe_component(&name) {
                return Err(Failure::Integrity);
            }
            let rel = if dir.is_empty() {
                name
            } else {
                format!("{dir}/{name}")
            };
            if expected_dirs.contains(rel.as_str()) {
                if !checked_dir(&e.path()) {
                    return Err(Failure::Storage);
                }
                pending.push(rel);
                continue;
            }
            let pin = expected_files
                .remove(rel.as_str())
                .ok_or(Failure::Integrity)?;
            verify_pinned_file(root, pin)?;
            seen += 1;
        }
    }
    if seen != files.len() || !expected_files.is_empty() {
        return Err(Failure::Integrity);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pinned_tree_rejects_traversal_case_collision_and_extra_payload() {
        for p in [
            "../outside",
            "/absolute",
            "dir/..",
            "dir//file",
            "dir\\file",
            "aux.txt",
            "a:b",
            "dir/con",
        ] {
            assert!(!safe_relative(p), "{p}");
        }
        let base = tempfile::tempdir().unwrap();
        let pin = FilePin {
            relative: "bin/tool",
            bytes: 3,
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            executable: true,
        };
        write_pinned_file(base.path(), &pin, &b"abc"[..], &AtomicBool::new(false)).unwrap();
        verify_tree(base.path(), &[pin]).unwrap();
        assert!(
            verify_tree(
                base.path(),
                &[
                    pin,
                    FilePin {
                        relative: "BIN/tool",
                        ..pin
                    }
                ]
            )
            .is_err()
        );
        fs::write(base.path().join("surprise"), "unlisted").unwrap();
        assert!(verify_tree(base.path(), &[pin]).is_err());
    }
    #[test]
    fn cheap_fixed_file_lookup_never_replaces_full_digest_gate() {
        let base = tempfile::tempdir().unwrap();
        let pin = FilePin {
            relative: "bin/tool", bytes: 3,
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            executable: true,
        };
        write_pinned_file(base.path(), &pin, &b"abc"[..], &AtomicBool::new(false)).unwrap();
        let path = fixed_file(base.path(), pin.relative).unwrap();
        verify_tree(base.path(), &[pin]).unwrap();
        fs::write(&path, b"abd").unwrap();
        // Discovery is deliberately not a digest proof. Launch is.
        assert_eq!(fixed_file(base.path(), pin.relative), Some(path.clone()));
        assert!(verify_tree(base.path(), &[pin]).is_err());
        #[cfg(unix)]
        {
            fs::remove_file(&path).unwrap();
            let other = base.path().join("elsewhere");
            fs::write(&other, b"abc").unwrap();
            std::os::unix::fs::symlink(&other, &path).unwrap();
            assert!(fixed_file(base.path(), pin.relative).is_none());
            assert!(verify_tree(base.path(), &[pin]).is_err());
        }
    }

    #[test]
    fn disk_estimate_counts_shared_runtime_once_and_peak_archive() {
        let node_offers = super::super::node_provider::offers();
        if node_offers.is_empty() { return; }
        let a = *node_offers.iter().find(|o| o.kinds == [ServerKind::Python]).unwrap();
        let b = *node_offers.iter().find(|o| o.kinds == [ServerKind::TypeScript]).unwrap();
        let each = disk_bytes(&[a]).unwrap() + disk_bytes(&[b]).unwrap();
        let both = disk_bytes(&[a,b]).unwrap();
        assert!(both < each);
        assert_eq!(disk_bytes(&[a,a]), disk_bytes(&[a]));
        assert!(both > download_bytes(&[a,b]).unwrap());
        assert_eq!(disk_bytes(&[]), Some(0));
        let tmp = tempfile::tempdir().unwrap();
        assert!(free_space(tmp.path()).is_some());
    }

    #[test]
    fn eligible_offer_matches_actual_rust_asset() {
        if let Some(o) = ra_offer() {
            let a = managed::asset().unwrap();
            assert_eq!(o.assets[0].sha256, a.sha256);
            assert_eq!(download_bytes(&[o, o]), Some(a.bytes));
        }
    }
}
