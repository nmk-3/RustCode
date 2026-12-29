//! Explicit, version-pinned managed LSP installation. No package manager, shell,
//! arbitrary archive extraction, latest-release lookup or workspace-supplied URL.
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::discover::{self, ServerKind};
use crate::update::{self, identity::lower_hex};
use flate2::read::{DeflateDecoder, GzDecoder};
use ring::digest::{Context, SHA256};

pub(crate) const PUBLISHER: &str = "rust-lang/rust-analyzer";
pub(crate) const VERSION: &str = "2026-12-28";
const RELEASE: &str = "https://github.com/rust-lang/rust-analyzer/releases";

#[derive(Clone, Copy)]
enum Codec {
    Gzip,
    // Exact deflate range of rust-analyzer.exe in the SHA-256 pinned ZIP.
    // The PDB is never extracted. No ZIP pathname, header, or mode is trusted.
    Deflate { offset: u64, bytes: u64 },
}

#[derive(Clone, Copy)]
pub(crate) struct Asset {
    pub(crate) version: &'static str,
    pub(crate) filename: &'static str,
    pub(crate) bytes: u64,
    pub(crate) sha256: &'static str,
    exe_bytes: u64,
    exe_sha256: &'static str,
    codec: Codec,
}

// Official GitHub release API asset digests, confirmed by downloading each
// asset. Executable hashes/lengths are from those exact verified archives.
// Both Apple binaries have LC_BUILD_VERSION minOS 15.0.
const ASSETS: [Asset; 6] = [
    Asset {
        version: VERSION,
        filename: "rust-analyzer-x86_64-unknown-linux-gnu.gz",
        bytes: 15817564,
        sha256: "2611c78a21cddfc3f7e8755783b1d984b81f4cf23f5cfec70a4f3a0378429578",
        exe_bytes: 44847504,
        exe_sha256: "4d456606a57ad6fd9807bf6963206fc2ad70519c2dca12ceaad90b86cedb7070",
        codec: Codec::Gzip,
    },
    Asset {
        version: VERSION,
        filename: "rust-analyzer-x86_64-pc-windows-msvc.zip",
        bytes: 18169300,
        sha256: "905b2203b3160fa88dcac0e10e69d9eb08b5827596bdd15d907f8740769c2849",
        exe_bytes: 40076800,
        exe_sha256: "4401d88fe522d135df21dcc1401374d2fec4c289354553f54c9a19ee6f7c2c9f",
        codec: Codec::Deflate {
            offset: 47,
            bytes: 14724155,
        },
    },
    Asset {
        version: VERSION,
        filename: "rust-analyzer-aarch64-apple-darwin.gz",
        bytes: 14504901,
        sha256: "556215a084e400e6deb987b8709af36ccc06813c48188e417806e617a211eb44",
        exe_bytes: 39492256,
        exe_sha256: "8fc71d0cf5495cdc5a91bee70517add937c7902f2c5d7bc511d3590712eec047",
        codec: Codec::Gzip,
    },
    Asset {
        version: VERSION,
        filename: "rust-analyzer-x86_64-apple-darwin.gz",
        bytes: 15098688,
        sha256: "5111c8b7c93dffe7e0f6243c8b20ce2991bca8eefd3f2991750be56729fb0444",
        exe_bytes: 40639992,
        exe_sha256: "878ac2484689fdc23c0d1bdc93a9ee5e6418ae98a0bfc7d136dc88f77ee2d252",
        codec: Codec::Gzip,
    },
    // Actual upstream 2026-10-05 Mach-O binaries have minimum 14.0.
    Asset {
        version: "2026-10-05",
        filename: "rust-analyzer-aarch64-apple-darwin.gz",
        bytes: 13908438,
        sha256: "64d3f6b8aacd94a93a03298d7988dfa0c747f8a4fcc539a4e59d9c9f920ca62f",
        exe_bytes: 37664512,
        exe_sha256: "6e232bb1835fee8106ee985d90702e2cef9647392b28b91dcfa2cae17a975983",
        codec: Codec::Gzip,
    },
    Asset {
        version: "2026-10-05",
        filename: "rust-analyzer-x86_64-apple-darwin.gz",
        bytes: 14676951,
        sha256: "32400dfe2b1472fff9689e063dbb80b8c90e0d4f883af49de7abbba3f2e20705",
        exe_bytes: 39201000,
        exe_sha256: "f66b050534cf26e9fafebdcc3eb953fa026ede9a72c76ca92f301f6a61eb549a",
        codec: Codec::Gzip,
    },
];

#[cfg(target_os = "macos")]
fn macos_major() -> Option<u32> {
    let mut value = [0u8; 64];
    let mut size = value.len();
    // SAFETY: the fixed name and bounded writable buffer remain valid for
    // this synchronous query; unknown/truncated versions fail closed.
    let rc = unsafe {
        libc::sysctlbyname(
            c"kern.osproductversion".as_ptr(),
            value.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    (rc == 0 && size > 1 && size <= value.len())
        .then(|| {
            std::str::from_utf8(&value[..size - 1])
                .ok()
                .and_then(|s| s.split('.').next())
                .and_then(|s| s.parse::<u32>().ok())
        })
        .flatten()
}

pub(crate) fn asset() -> Option<Asset> {
    if !update::runtime_mutation_allowed() {
        return None;
    }
    #[cfg(target_os = "macos")]
    {
        let major = macos_major()?;
        if major < 14 {
            return None;
        }
        if major == 14 {
            return match std::env::consts::ARCH {
                "aarch64" => Some(ASSETS[4]),
                "x86_64" => Some(ASSETS[5]),
                _ => None,
            };
        }
    }
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") if cfg!(target_env = "gnu") => Some(ASSETS[0]),
        ("windows", "x86_64") if cfg!(target_env = "msvc") => Some(ASSETS[1]),
        ("macos", "aarch64") => Some(ASSETS[2]),
        ("macos", "x86_64") => Some(ASSETS[3]),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Failure {
    Network,
    Integrity,
    Storage,
    DiskSpace,
    Cancelled,
    Unsupported,
    #[allow(dead_code)] // Used by providers with optional or external runtimes.
    Prerequisite,
}

pub(super) fn bad(_: io::Error) -> Failure {
    Failure::Storage
}
pub(super) fn running(cancel: &AtomicBool) -> Result<(), Failure> {
    if cancel.load(Ordering::Acquire) {
        Err(Failure::Cancelled)
    } else {
        Ok(())
    }
}

pub(super) fn plain_dir(path: &Path) -> bool {
    let Ok(m) = fs::symlink_metadata(path) else {
        return false;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        m.is_dir() && !m.is_symlink() && m.file_attributes() & 0x400 == 0
    }
    #[cfg(not(windows))]
    {
        m.is_dir() && !m.is_symlink()
    }
}

/// Only app-owned data under the native user profile; no elevated install.
/// Validate every existing component before looking below it. Existing
/// directories' ownership and permissions are never changed by the installer.
pub(super) fn root(create: bool) -> Result<PathBuf, Failure> {
    if !update::runtime_mutation_allowed() {
        return Err(Failure::Unsupported);
    }
    let home = std::env::home_dir().ok_or(Failure::Storage)?;
    #[cfg(windows)]
    if !matches!(home.components().next(), Some(Component::Prefix(p))
        if matches!(p.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)))
    {
        return Err(Failure::Storage);
    }
    if !home.is_absolute()
        || home.components().any(|c| matches!(c, Component::ParentDir))
        || !home.ancestors().all(plain_dir)
    {
        return Err(Failure::Storage);
    }
    let home = home.canonicalize().map_err(bad)?;
    let base = user_data(&home);
    let rel = base.strip_prefix(&home).map_err(|_| Failure::Storage)?;
    if rel.as_os_str().is_empty() || rel.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(Failure::Storage);
    }
    if !update::trusted_data_ancestor(&home) {
        return Err(Failure::Storage);
    }
    #[cfg(unix)]
    if !home.ancestors().all(update::trusted_data_ancestor) {
        return Err(Failure::Storage);
    }
    let mut at = home;
    for part in rel
        .components()
        .chain(Path::new("language-servers").components())
    {
        at.push(part.as_os_str());
        if create && fs::symlink_metadata(&at).is_err_and(|e| e.kind() == io::ErrorKind::NotFound) {
            update::ensure_managed_directory(&at).map_err(bad)?;
        }
        if !plain_dir(&at) || !update::trusted_data_ancestor(&at) {
            return Err(Failure::Storage);
        }
    }
    if !update::private_data_member(&at) {
        return Err(Failure::Storage);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if at.symlink_metadata().map_err(bad)?.mode() & 0o077 != 0 {
            return Err(Failure::Storage);
        }
    }
    Ok(at)
}

fn user_data(home: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        home.join("AppData").join("Local").join("RustCode")
    }
    #[cfg(not(windows))]
    {
        let _ = home;
        crate::paths::data_dir()
    }
}

pub(super) fn path_is_managed(path: &Path) -> bool {
    let Some(home) = std::env::home_dir() else {
        return false;
    };
    let managed = user_data(&home).join("language-servers");
    path.starts_with(&managed)
        || root(false).ok().is_some_and(|base| {
            path.canonicalize()
                .is_ok_and(|actual| actual.starts_with(&base))
        })
}

fn binary_name() -> &'static str {
    if cfg!(windows) {
        "rust-analyzer.exe"
    } else {
        "rust-analyzer"
    }
}

fn version_dir(base: &Path, asset: Asset) -> PathBuf {
    base.join(format!("rust-analyzer-{}", asset.version))
}

pub(super) fn verified_copy(
    mut input: impl Read,
    mut output: impl Write,
    len: u64,
    hash: &str,
    stop: &AtomicBool,
    read_error: Failure,
) -> Result<(), Failure> {
    let mut digest = Context::new(&SHA256);
    let mut total = 0u64;
    let mut buf = [0u8; 32 * 1024];
    loop {
        running(stop)?;
        let n = input.read(&mut buf).map_err(|_| read_error)?;
        if n == 0 {
            break;
        }
        total = total
            .checked_add(n as u64)
            .filter(|n| *n <= len)
            .ok_or(Failure::Integrity)?;
        digest.update(&buf[..n]);
        output.write_all(&buf[..n]).map_err(bad)?;
    }
    if total != len
        || Some(digest.finish().as_ref()) != lower_hex(hash).as_ref().map(|h| h.as_slice())
    {
        return Err(Failure::Integrity);
    }
    output.flush().map_err(bad)?;
    running(stop)
}

pub(super) fn open_private(path: &Path) -> Result<File, Failure> {
    if !update::private_data_member(path) {
        return Err(Failure::Storage);
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000).share_mode(1);
    }
    let f = options.open(path).map_err(bad)?;
    let m = f.metadata().map_err(bad)?;
    if !m.is_file() || m.is_symlink() {
        return Err(Failure::Storage);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return Err(Failure::Storage);
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if m.nlink() != 1 {
            return Err(Failure::Storage);
        }
    }
    Ok(f)
}

fn verify_installed(path: &Path, asset: Asset) -> Result<(), Failure> {
    if !plain_dir(path.parent().ok_or(Failure::Storage)?)
        || !update::private_data_member(path.parent().ok_or(Failure::Storage)?)
    {
        return Err(Failure::Storage);
    }
    let identity = crate::plugin::entry_id(path).map_err(bad)?;
    let f = open_private(path)?;
    let m = f.metadata().map_err(bad)?;
    if m.len() != asset.exe_bytes {
        return Err(Failure::Integrity);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if m.mode() & 0o7777 != 0o700 {
            return Err(Failure::Storage);
        }
    }
    verified_copy(
        f,
        io::sink(),
        asset.exe_bytes,
        asset.exe_sha256,
        &AtomicBool::new(false),
        Failure::Integrity,
    )?;
    if crate::plugin::entry_id(path).map_err(bad)? != identity {
        return Err(Failure::Storage);
    }
    Ok(())
}

pub(super) fn has_candidate() -> bool {
    asset()
        .zip(root(false).ok())
        .is_some_and(|(asset, base)| fs::symlink_metadata(version_dir(&base, asset)).is_ok())
}

pub(super) fn executable() -> Option<PathBuf> {
    let asset = asset()?;
    let path = version_dir(&root(false).ok()?, asset).join(binary_name());
    verify_installed(&path, asset).ok()?;
    Some(path)
}

/// Called in the existing LSP launch worker, not on the UI thread.
pub(super) fn validate_launch(path: &Path) -> bool {
    executable().as_deref() == Some(path)
}

fn download(asset: Asset, output: &mut File, stop: &AtomicBool) -> Result<(), Failure> {
    running(stop)?;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .user_agent(concat!("RustCode/", env!("CARGO_PKG_VERSION")))
        .https_only(true)
        .max_redirects(0)
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(Duration::from_secs(180)))
        .timeout_recv_body(Some(Duration::from_secs(180)))
        .build()
        .into();
    let url = format!("{RELEASE}/download/{}/{}", asset.version, asset.filename);
    let mut response = agent.get(&url).call().map_err(|_| Failure::Network)?;
    if matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
        let next = response
            .headers()
            .get("location")
            .and_then(|h| h.to_str().ok())
            .filter(|next| update::official_asset_redirect(next))
            .ok_or(Failure::Integrity)?;
        running(stop)?;
        response = agent.get(next).call().map_err(|_| Failure::Network)?;
    }
    if response.status() != 200 {
        return Err(Failure::Network);
    }
    verified_copy(
        response.body_mut().as_reader(),
        output,
        asset.bytes,
        asset.sha256,
        stop,
        Failure::Network,
    )
}

fn unpack(
    asset: Asset,
    mut archive: &File,
    output: &mut File,
    stop: &AtomicBool,
) -> Result<(), Failure> {
    archive.seek(SeekFrom::Start(0)).map_err(bad)?;
    // Even the downloaded staging bytes are rechecked before decompression.
    verified_copy(
        &mut archive,
        io::sink(),
        asset.bytes,
        asset.sha256,
        stop,
        Failure::Integrity,
    )?;
    archive.seek(SeekFrom::Start(0)).map_err(bad)?;
    match asset.codec {
        Codec::Gzip => verified_copy(
            GzDecoder::new(archive),
            output,
            asset.exe_bytes,
            asset.exe_sha256,
            stop,
            Failure::Integrity,
        ),
        Codec::Deflate { offset, bytes } => {
            if offset
                .checked_add(bytes)
                .is_none_or(|end| end > asset.bytes)
            {
                return Err(Failure::Integrity);
            }
            archive.seek(SeekFrom::Start(offset)).map_err(bad)?;
            verified_copy(
                DeflateDecoder::new(archive.take(bytes)),
                output,
                asset.exe_bytes,
                asset.exe_sha256,
                stop,
                Failure::Integrity,
            )
        }
    }
}

fn install_in(
    base: &Path,
    asset: Asset,
    stop: &AtomicBool,
    fetch: impl FnOnce(&mut File) -> Result<(), Failure>,
    validate_root: impl FnOnce() -> Result<(), Failure>,
) -> Result<(), Failure> {
    let base_id = crate::plugin::entry_id(base).map_err(bad)?;
    let destination = version_dir(base, asset);
    let executable = destination.join(binary_name());
    // An existing valid version is idempotent. Never overwrite even an invalid
    // destination; other instances may be using it, or it may be a malicious link.
    match fs::symlink_metadata(&destination) {
        Ok(_) => return verify_installed(&executable, asset),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(_) => return Err(Failure::Storage),
    }
    running(stop)?;
    let mut builder = tempfile::Builder::new();
    builder.prefix(".lsp-stage-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    let stage = builder.tempdir_in(base).map_err(bad)?;
    let stage_id = crate::plugin::entry_id(stage.path()).map_err(bad)?;
    if !update::private_data_member(stage.path()) {
        return Err(Failure::Storage);
    }
    let archive = tempfile::tempfile_in(base).map_err(bad)?;
    let mut archive = archive;
    fetch(&mut archive)?;
    running(stop)?;
    let target = stage.path().join(binary_name());
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut output = opts.open(&target).map_err(bad)?;
    unpack(asset, &archive, &mut output, stop)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        output
            .set_permissions(fs::Permissions::from_mode(0o700))
            .map_err(bad)?;
    }
    output.sync_all().map_err(bad)?;
    drop(output);
    verify_installed(&target, asset)?;
    running(stop)?;
    // Do not publish if the original checked parent has disappeared or
    // become unsafe. Atomic no-replace also protects concurrent installers.
    validate_root()?;
    if !plain_dir(base)
        || !update::private_data_member(base)
        || crate::plugin::entry_id(base).map_err(bad)? != base_id
        || crate::plugin::entry_id(stage.path()).map_err(bad)? != stage_id
    {
        return Err(Failure::Storage);
    }
    running(stop)?;
    if !update::move_directory_no_replace(stage.path(), &destination) {
        return verify_installed(&executable, asset);
    }
    // TempDir drop does not touch the renamed destination.
    Ok(())
}

pub(crate) fn install(stop: &AtomicBool) -> Result<(), Failure> {
    let asset = asset().ok_or(Failure::Unsupported)?;
    let base = root(true)?;
    let lock_path = base.join(".install.lock");
    let lease = crate::plugin::private_write_lock(&lock_path).map_err(bad)?;
    install_in(
        &base,
        asset,
        stop,
        |file| download(asset, file, stop),
        || {
            lease.verify(&lock_path).map_err(bad)?;
            if root(false)? != base {
                return Err(Failure::Storage);
            }
            Ok(())
        },
    )
}

/// Local discovery only. No network checks until the user confirms installation.
pub(crate) fn installed() -> Vec<(ServerKind, bool)> {
    // Explicit manager scan verifies each package group once. Ordinary LSP
    // discovery does not hash a large Node/JDK tree repeatedly.
    let offers = super::provision::offers();
    let mut verified = std::collections::BTreeMap::new();
    discover::discover()
        .into_iter()
        .filter_map(|spec| {
            if !spec.managed {
                return Some((spec.kind, false));
            }
            let ok = if let Some(offer) = offers.iter().find(|o| o.kinds.contains(&spec.kind)) {
                *verified.entry(offer.id).or_insert_with(|| {
                    super::provision::validate_discovered(spec.kind, &spec.program)
                })
            } else {
                // An existing independently verified provider can launch even
                // if this offline build cannot offer a new download.
                super::provision::validate_discovered(spec.kind, &spec.program)
            };
            ok.then_some((spec.kind, true))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bad_length_hash_and_cancel_never_accept() {
        let cancel = AtomicBool::new(false);
        let hash = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(
            verified_copy(
                &b"abc"[..],
                io::sink(),
                3,
                hash,
                &cancel,
                Failure::Integrity
            ),
            Ok(())
        );
        for bytes in [&b"ab"[..], &b"abcd"[..], &b"abd"[..]] {
            assert_eq!(
                verified_copy(bytes, io::sink(), 3, hash, &cancel, Failure::Integrity),
                Err(Failure::Integrity)
            );
        }
        cancel.store(true, Ordering::Release);
        assert_eq!(
            verified_copy(
                &b"abc"[..],
                io::sink(),
                3,
                hash,
                &cancel,
                Failure::Integrity
            ),
            Err(Failure::Cancelled)
        );
    }

    #[test]
    fn failed_install_preserves_existing_target_and_cleans_stage() {
        let base = tempfile::tempdir().unwrap();
        let cancel = AtomicBool::new(false);
        assert_eq!(
            install_in(
                base.path(),
                ASSETS[0],
                &cancel,
                |out| { out.write_all(b"bad").map_err(bad) },
                || Ok(())
            ),
            Err(Failure::Integrity)
        );
        assert_eq!(fs::read_dir(base.path()).unwrap().count(), 0);
        let existing = version_dir(base.path(), ASSETS[0]);
        fs::create_dir(&existing).unwrap();
        fs::write(existing.join(binary_name()), b"keep").unwrap();
        assert!(
            install_in(
                base.path(),
                ASSETS[0],
                &cancel,
                |_| panic!("must not fetch"),
                || Ok(())
            )
            .is_err()
        );
        assert_eq!(fs::read(existing.join(binary_name())).unwrap(), b"keep");
    }

    #[cfg(unix)]
    #[test]
    fn linked_destination_is_rejected_without_following() {
        use std::os::unix::fs::symlink;
        let base = tempfile::tempdir().unwrap();
        let external = tempfile::tempdir().unwrap();
        let target = external.path().join(binary_name());
        fs::write(&target, b"preserve").unwrap();
        symlink(external.path(), version_dir(base.path(), ASSETS[0])).unwrap();
        assert!(
            install_in(
                base.path(),
                ASSETS[0],
                &AtomicBool::new(false),
                |_| panic!("must not fetch"),
                || Ok(())
            )
            .is_err()
        );
        assert_eq!(fs::read(target).unwrap(), b"preserve");
    }

    #[test]
    fn redirect_allowlist() {
        assert!(update::official_asset_redirect(
            "https://release-assets.githubusercontent.com/github-production-release-asset/123/a"
        ));
        for url in [
            "http://release-assets.githubusercontent.com/github-production-release-asset/123/a",
            "https://release-assets.githubusercontent.com.evil/github-production-release-asset/123/a",
            "https://release-assets.githubusercontent.com@evil/github-production-release-asset/123/a",
            "https://release-assets.githubusercontent.com/elsewhere",
        ] {
            assert!(!update::official_asset_redirect(url));
        }
    }

    // Optional real all-platform payload check used in isolated review only.
    #[test]
    #[ignore = "requires the exact official downloaded release assets"]
    fn all_official_asset_payloads() {
        let assets = PathBuf::from(std::env::var_os("RUSTCODE_TEST_LSP_ASSETS").unwrap());
        for asset in ASSETS {
            let archive_path = if asset.version == VERSION {
                assets.join(asset.filename)
            } else {
                assets
                    .join(format!("mac-{}", asset.version))
                    .join(asset.filename)
            };
            let archive = File::open(archive_path).unwrap();
            let mut output = tempfile::tempfile().unwrap();
            unpack(asset, &archive, &mut output, &AtomicBool::new(false)).unwrap();
            assert_eq!(output.metadata().unwrap().len(), asset.exe_bytes);
        }
    }
}
