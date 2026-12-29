//! Apply an approved archive only inside its verified user-owned installation.
//! Stage beside the install, retain the previous generation, and never auto-launch it.
use crate::update::identity::parse_version as semver;
use ring::digest::Context;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::Read;
#[cfg(windows)]
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use ring::digest::{SHA256, digest};
use serde::{Deserialize, Serialize};

use super::archive_release::{ArchiveKind, ArchiveRelease, Failure};

const CURRENT: &str = env!("CARGO_PKG_VERSION");
const MARKER: &str = "rustcode-archive.json";

type Result<T> = std::result::Result<T, Failure>;

fn lock_failure(error: fs::TryLockError) -> Failure {
    if matches!(error, fs::TryLockError::WouldBlock) { Failure::Busy } else { Failure::Disk }
}

pub(super) fn startup_error_message(error: Failure) -> String {
    let detail = if error == Failure::Busy {
        "Another RustCode instance or updater is using this installation. Close other windows or wait for the update to finish, then reopen RustCode."
    } else {
        "RustCode could not safely verify or recover its update state. Keep the original installation, backups, and update recovery folder intact. Check ownership and permissions or contact RustCode support before attempting manual recovery."
    };
    match candidate().and_then(|candidate| candidate.map(|(root, _)| cache_path(&root)).transpose()) {
        Ok(Some(cache)) => format!("{detail}\n\nRecovery folder: {}", super::archive::display_path(&cache)),
        _ => detail.into(),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Marker {
    version: String,
    kind: String,
}

pub(super) struct Ready {
    pub(super) release: ArchiveRelease,
    // Own the private extraction directory until publish or cancellation.
    pub(super) staging: tempfile::TempDir,
    pub(super) package_root: PathBuf,
}

pub(super) struct Installation {
    pub(super) root: PathBuf,
    pub(super) cache: PathBuf,
    pub(super) kind: ArchiveKind,
    lease: File,
}

fn host_kind() -> Option<ArchiveKind> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Some(ArchiveKind::WindowsZip),
        ("linux", "x86_64") => Some(ArchiveKind::LinuxX64),
        ("macos", "aarch64") => Some(ArchiveKind::MacArm64),
        ("macos", "x86_64") => Some(ArchiveKind::MacX64),
        _ => None,
    }
}

fn payload_file(root: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        root.join("Contents/MacOS/rustcode")
    } else if cfg!(windows) {
        root.join("rustcode.exe")
    } else {
        root.join("rustcode")
    }
}

fn label(kind: ArchiveKind) -> &'static str {
    match kind {
        ArchiveKind::WindowsZip => "windows-x64-zip",
        ArchiveKind::LinuxX64 => "linux-x86_64",
        ArchiveKind::MacArm64 => "macos-arm64",
        ArchiveKind::MacX64 => "macos-x86_64",
    }
}

fn marker_dir(root: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        root.join("Contents/Resources")
    } else {
        root.into()
    }
}

pub(super) fn marker_matches(root: &Path, kind: ArchiveKind, version: &str) -> Result<()> {
    let dir = marker_dir(root);
    plain_chain(&dir)?;
    let path = dir.join(MARKER);
    let metadata = checked(&path, false)?;
    if metadata.len() > 1024 {
        return Err(Failure::Invalid);
    }
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(|_| Failure::Disk)?
        .take(1025)
        .read_to_end(&mut bytes)
        .map_err(|_| Failure::Disk)?;
    let marker: Marker = serde_json::from_slice(&bytes).map_err(|_| Failure::Invalid)?;
    if marker.version != version || marker.kind != label(kind) {
        return Err(Failure::Invalid);
    }
    Ok(())
}

pub(super) fn checked(path: &Path, directory: bool) -> Result<fs::Metadata> {
    let metadata = fs::symlink_metadata(path).map_err(|_| Failure::Disk)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return Err(Failure::Invalid);
        }
    }
    if metadata.is_symlink()
        || (directory && !metadata.is_dir())
        || (!directory && !metadata.is_file())
    {
        return Err(Failure::Invalid);
    }
    Ok(metadata)
}

pub(super) fn plain_chain(dir: &Path) -> Result<()> {
    if !dir.is_absolute() || dir.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(Failure::Invalid);
    }
    for item in dir.ancestors() {
        checked(item, true)?;
    }
    Ok(())
}

fn package(kind: ArchiveKind, version: &str) -> String {
    match kind {
        ArchiveKind::WindowsZip => format!("RustCode-v{version}-windows-x64"),
        ArchiveKind::LinuxX64 => format!("RustCode-v{version}-linux-x86_64"),
        ArchiveKind::MacArm64 | ArchiveKind::MacX64 => format!("RustCode-v{version}.app"),
    }
}

fn recovery_path(path: &Path) -> bool {
    const PREFIX: &str = ".rustcode-updates-";
    path.ancestors()
        .filter_map(|p| p.file_name()?.to_str())
        .any(|name| {
            name.len() == PREFIX.len() + 32
                && name.as_bytes()[..PREFIX.len()].eq_ignore_ascii_case(PREFIX.as_bytes())
                && name.as_bytes()[PREFIX.len()..]
                    .iter()
                    .all(|b| b.is_ascii_hexdigit())
        })
}

fn candidate() -> Result<Option<(PathBuf, ArchiveKind)>> {
    let Some(kind) = host_kind() else {
        return Ok(None);
    };
    let exe = std::env::current_exe().map_err(|_| Failure::Disk)?;
    candidate_for_exe(&exe, kind)
}

fn candidate_for_exe(exe: &Path, kind: ArchiveKind) -> Result<Option<(PathBuf, ArchiveKind)>> {
    // A process mapped just before an exchange may now live in the old backup.
    if recovery_path(exe) {
        return Err(Failure::Disk);
    }
    let expected = if cfg!(windows) {
        "rustcode.exe"
    } else {
        "rustcode"
    };
    let Some(name) = exe.file_name().and_then(|x| x.to_str()) else {
        return Ok(None);
    };
    // Case folding here identifies only a candidate executable, never an
    // installation identity. The Windows branch below proves the stored name.
    if !(if cfg!(windows) { name.eq_ignore_ascii_case(expected) } else { name == expected }) {
        return Ok(None);
    }
    let dir = exe.parent().ok_or(Failure::Invalid)?;
    let root = if cfg!(target_os = "macos") {
        if !dir.ends_with("Contents/MacOS") {
            return Ok(None);
        }
        let bundle = dir.ancestors().nth(2).ok_or(Failure::Invalid)?;
        if bundle.extension().is_none_or(|s| s != "app") {
            return Ok(None);
        }
        bundle
    } else {
        dir
    };
    // A binary at a volume/share root has no enclosing installation to swap.
    // It is a valid manual-update layout, never an exchange target.
    let (Some(parent), Some(root_name)) = (root.parent(), root.file_name()) else {
        return Ok(None);
    };
    // Canonicalize the parent only: the live root itself may be in transit.
    if plain_chain(parent).is_err() {
        return Ok(None);
    }
    let parent = fs::canonicalize(parent).map_err(|_| Failure::Disk)?;
    if recovery_path(&parent) {
        return Err(Failure::Disk);
    }
    let root = parent.join(root_name);
    #[cfg(windows)]
    let Some(root) = windows_candidate_root(&root, exe)? else {
        return Ok(None);
    };
    Ok(Some((root, kind)))
}
#[cfg(windows)]
fn windows_entry_identity(path: &Path, directory: bool) -> Result<(File, [u32; 5])> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::*;
    checked(path, directory)?;
    // Pin the actual plain entry against rename/deletion while checking its
    // final spelling; use only attribute access, not mutation privileges.
    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .map_err(|_| Failure::Disk)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: live handle and writable, correctly sized output structure.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0
        || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) != directory
        || (info.nFileIndexHigh == 0 && info.nFileIndexLow == 0)
        || (!directory && info.nNumberOfLinks != 1)
    {
        return Err(Failure::Invalid);
    }
    Ok((file, [
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
        info.ftCreationTime.dwHighDateTime,
        info.ftCreationTime.dwLowDateTime,
    ]))
}

#[cfg(windows)]
fn windows_in_transit(root: &Path) -> Result<PathBuf> {
    // A cache alone cannot prove an exchange is in progress: older builds
    // could have created an empty cache with a different spelling. Only
    // the precise journal path permits the original recovery entry point.
    // That entry point still validates all journal contents and its lease,
    // root/owner/ACL/metadata before recovering anything.
    if !exists(&cache_path(root)?.join("swap.json"))? {
        return Err(Failure::Busy);
    }
    Ok(root.to_owned())
}

#[cfg(windows)]
fn windows_candidate_root(root: &Path, exe: &Path) -> Result<Option<PathBuf>> {
    // Keep the original exact cache-based recovery path when the live root
    // is absent. Without a live entry, no alternate case spelling can be
    // established safely (especially in case-sensitive NTFS directories).
    if !exists(root)? {
        return windows_in_transit(root).map(Some);
    }
    let exact_image_name = exe.file_name().is_some_and(|name| name == "rustcode.exe");
    // Keep the legacy ordinary/manual path when canonicalization is not
    // available. It still performs the original root, ACL and marker checks.
    // A differently spelled image is not an installation without proof.
    let stored_root = match fs::canonicalize(root) {
        Ok(path) => path,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return windows_in_transit(root).map(Some);
        }
        Err(_) if !exists(root)? => return windows_in_transit(root).map(Some),
        Err(_) if exact_image_name => {
            return if exists(exe)? {
                Ok(Some(root.to_owned()))
            } else {
                windows_in_transit(root).map(Some)
            };
        }
        Err(_) => return Err(Failure::Invalid),
    };
    if stored_root == root && exact_image_name {
        return if exists(exe)? {
            Ok(Some(root.to_owned()))
        } else {
            windows_in_transit(root).map(Some)
        };
    }
    if stored_root.parent() != root.parent() || recovery_path(&stored_root) {
        return if exact_image_name { Ok(Some(root.to_owned())) } else { Ok(None) };
    }
    // Ordinary source builds and non-eligible locations must retain manual
    // startup. Never bypass a known genuine cache merely because its
    // spelling differs; verify the original security boundary before
    // acquiring additional handles on a candidate.
    if verify_parent(&stored_root).is_err() {
        return Ok(None);
    }
    match windows_resolve_case(root, exe, &stored_root) {
        Ok(resolved) => {
            if root != stored_root {
                // Older builds could create a cache from the launch alias.
                // Ignore an empty legacy cache, never move or delete it, and
                // refuse any known alternate recovery/approval state.
                let alias_cache = cache_path(root)?;
                if exists(&alias_cache.join("swap.json"))?
                    || exists(&alias_cache.join("pending-windows-update-v1"))?
                {
                    return Err(Failure::Busy);
                }
            }
            Ok(Some(resolved))
        }
        Err(Failure::Busy) => Err(Failure::Busy),
        Err(error) => {
            // A deliberately renamed image, hard link, or otherwise
            // ineligible copy may still run in manual mode. But never ignore
            // an existing recovery folder under either exact spelling.
            if exists(&cache_path(root)?)?
                || exists(&cache_path(&stored_root)?)?
                || exists(&marker_dir(&stored_root).join(MARKER))?
            {
                Err(error)
            } else {
                Ok(None)
            }
        }
    }
}

#[cfg(windows)]
fn windows_resolve_case(root: &Path, exe: &Path, stored_root: &Path) -> Result<PathBuf> {
    plain_chain(exe.parent().ok_or(Failure::Invalid)?)?;
    plain_chain(root)?;
    let (_root_pin, root_id) = windows_entry_identity(root, true)?;
    plain_chain(stored_root)?;
    let (_stored_root_pin, stored_root_id) = windows_entry_identity(stored_root, true)?;
    if root_id != stored_root_id
        || fs::canonicalize(root).map_err(|_| Failure::Disk)? != stored_root
        || stored_root.parent() != root.parent()
        || recovery_path(stored_root)
    {
        return Err(Failure::Invalid);
    }
    // The image may have disappeared during an existing transaction. Use
    // its proven root spelling only to recover a preexisting exact cache.
    if !exists(exe)? {
        return windows_in_transit(stored_root);
    }
    let (_image_pin, image_id) = windows_entry_identity(exe, false)?;
    let stored_exe = fs::canonicalize(exe).map_err(|_| Failure::Disk)?;
    if stored_exe != stored_root.join("rustcode.exe") || recovery_path(&stored_exe) {
        return Err(Failure::Invalid);
    }
    let (_stored_image_pin, stored_image_id) = windows_entry_identity(&stored_exe, false)?;
    if image_id != stored_image_id {
        return Err(Failure::Invalid);
    }
    Ok(stored_root.to_owned())
}

fn location() -> Result<(PathBuf, ArchiveKind)> {
    let (root, kind) = candidate()?.ok_or(Failure::Invalid)?;
    verify_root(&root, kind)?;
    Ok((root, kind))
}

pub(super) fn verify_root(root: &Path, kind: ArchiveKind) -> Result<()> {
    if std::env::var_os("RUSTCODE_HOME").is_some() {
        return Err(Failure::Invalid);
    }
    verify_root_base(root, kind)
}
fn verify_root_base(root: &Path, kind: ArchiveKind) -> Result<()> {
    #[cfg(unix)]
    if unsafe { libc::geteuid() } == 0 {
        return Err(Failure::Invalid);
    }
    plain_chain(root)?;
    if root.ancestors().any(|p| {
        p.file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|n| n.starts_with(".rustcode-updates-"))
    }) {
        return Err(Failure::Invalid);
    }
    #[cfg(windows)]
    if windows_setup_at(root)? {
        return Err(Failure::Invalid);
    }
    verify_parent(root)?;
    protected(root)?;
    if checked(root, true)?.permissions().readonly() {
        return Err(Failure::Invalid);
    }
    let payload = payload_file(root);
    plain_chain(payload.parent().ok_or(Failure::Invalid)?)?;
    checked(&payload, false)?;
    protected(&payload)?;
    protected(&marker_dir(root).join(MARKER))?;
    marker_matches(root, kind, CURRENT)
}

/// Establish the home/path boundary even if the live installation is temporarily absent.
pub(super) fn verify_parent(root: &Path) -> Result<()> {
    #[cfg(windows)]
    require_non_elevated()?;
    #[cfg(unix)]
    if unsafe { libc::geteuid() } == 0 {
        return Err(Failure::Invalid);
    }
    let home = std::env::home_dir().ok_or(Failure::Invalid)?;
    plain_chain(&home)?;
    let home = fs::canonicalize(home).map_err(|_| Failure::Disk)?;
    // Explicitly exclude /usr, /Applications, Program Files, App Translocation, shared
    // directories and the home directory itself. Plain extracted copies in ~/Downloads,
    // ~/Applications etc. are eligible. Do not infer portable mode from a file name.
    let parent = root.parent().ok_or(Failure::Invalid)?;
    if !parent.starts_with(&home) {
        return Err(Failure::Invalid);
    }
    plain_chain(parent)?;
    for dir in parent.ancestors().take_while(|p| p.starts_with(&home)) {
        #[cfg(windows)]
        acl_check(dir, false, true)?; // OS-created profile ancestors may be Administrator-owned
        #[cfg(unix)]
        protected(dir)?;
    }
    Ok(())
}

pub(super) fn ensure_dir(path: &Path) -> Result<()> {
    #[cfg(windows)]
    create_private_windows_dir(path)?;
    #[cfg(unix)]
    {
        let mut builder = fs::DirBuilder::new();
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
        if let Err(e) = builder.create(path)
            && e.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(Failure::Disk);
        }
    }
    checked(path, true)?;
    #[cfg(windows)]
    return acl_check(path, true, false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if checked(path, true)?.mode() & 0o077 != 0 {
            return Err(Failure::Invalid);
        }
        protected(path)
    }
}

pub(super) fn cache_path(root: &Path) -> Result<PathBuf> {
    let name = root.file_name().ok_or(Failure::Invalid)?;
    let sum = digest(&SHA256, name.as_encoded_bytes());
    let mut key = String::from(".rustcode-updates-");
    use std::fmt::Write;
    for byte in &sum.as_ref()[..16] {
        write!(key, "{byte:02x}").expect("writing to String");
    }
    Ok(root.parent().ok_or(Failure::Invalid)?.join(key))
}

fn cache_for(root: &Path) -> Result<PathBuf> {
    let cache = cache_path(root)?;
    ensure_dir(&cache)?;
    Ok(cache)
}

#[cfg(unix)]
fn lease(cache: &Path) -> Result<File> {
    posix_lease(cache, c"windows.lock", true)
}

// Bind the lease to an opened directory and inode, not merely a checked path.
// Legacy 0664 was produced by RustCode's own default creation mode under
// umask 0002. Repair only its empty, unlinked, owner-controlled lock, never
// a permission-bearing file or a shared installation.
#[cfg(unix)]
pub(super) fn posix_lease(cache: &Path, name: &std::ffi::CStr, shared: bool) -> Result<File> {
    use std::os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{MetadataExt, PermissionsExt},
    };
    let path = cache.join(name.to_str().map_err(|_| Failure::Invalid)?);
    let dir = open_lease_dir(cache)?;

    let open = |create| {
        let flags = libc::O_RDWR | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;
        let flags = flags | if create { libc::O_CREAT | libc::O_EXCL } else { 0 };
        // SAFETY: dir is an open directory, name is a fixed NUL-terminated
        // basename supplied by the caller, and the creation mode is explicit.
        let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags, 0o600 as libc::c_int) };
        if fd < 0 {
            Err(std::io::Error::last_os_error())
        } else {
            // SAFETY: openat returned a fresh descriptor owned by this call.
            Ok(unsafe { File::from_raw_fd(fd) })
        }
    };
    let (file, created) = match open(true) {
        Ok(file) => (file, true),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            checked(&path, false)?;
            (open(false).map_err(|_| Failure::Disk)?, false)
        }
        Err(_) => return Err(Failure::Disk),
    };
    let (_, before) = lease_metadata(cache, &dir, &path, &file)?;
    if before.mode() & 0o022 != 0 {
        // Only the known legacy empty lock mode is repairable. Cooperating
        // old processes can still hold shared locks from their first run.
        if created || before.mode() & 0o7777 != 0o664 {
            return Err(Failure::Invalid);
        }
        file.try_lock().map_err(lock_failure)?;
        let (parent, locked) = lease_metadata(cache, &dir, &path, &file)?;
        if parent.mode() & 0o077 != 0 || locked.mode() & 0o7777 != 0o664 {
            return Err(Failure::Invalid);
        }
        no_lease_attributes(&dir)?;
        no_lease_attributes(&file)?;
        file.set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(|_| Failure::Disk)?;
        let (parent, repaired) = lease_metadata(cache, &dir, &path, &file)?;
        if repaired.mode() & 0o7777 != 0o600 || parent.mode() & 0o077 != 0 {
            return Err(Failure::Invalid);
        }
        no_lease_attributes(&dir)?;
        no_lease_attributes(&file)?;
        if shared {
            // Keep the inode in place. If another updater wins the conversion
            // gap, fail safely and let normal preflight retry the same lease.
            file.unlock().map_err(|_| Failure::Disk)?;
            file.try_lock_shared().map_err(lock_failure)?;
        }
    } else if shared {
        file.try_lock_shared().map_err(lock_failure)?;
    } else {
        file.try_lock().map_err(lock_failure)?;
    }
    let (_, locked) = lease_metadata(cache, &dir, &path, &file)?;
    if locked.mode() & 0o022 != 0 {
        return Err(Failure::Invalid);
    }
    #[cfg(target_os = "macos")]
    safe_mac_acl_file(&file, false)?;
    Ok(file)
}

#[cfg(unix)]
fn open_lease_dir(cache: &Path) -> Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    plain_chain(cache)?;
    protected(cache)?;
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(cache)
        .map_err(|_| Failure::Disk)
}

// Before mutating data with a long-lived lease, establish again that
// cooperating new instances will lock the very same named inode.
#[cfg(unix)]
pub(super) fn revalidate_posix_lease(
    cache: &Path,
    name: &std::ffi::CStr,
    file: &File,
    owner_only_parent: bool,
) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    let dir = open_lease_dir(cache)?;
    let path = cache.join(name.to_str().map_err(|_| Failure::Invalid)?);
    let (parent, locked) = lease_metadata(cache, &dir, &path, file)?;
    if locked.mode() & 0o022 != 0 || (owner_only_parent && parent.mode() & 0o077 != 0) {
        return Err(Failure::Invalid);
    }
    #[cfg(target_os = "macos")]
    safe_mac_acl_file(file, false)?;
    Ok(())
}

#[cfg(unix)]
fn lease_metadata(cache: &Path, dir: &File, path: &Path, file: &File) -> Result<(fs::Metadata, fs::Metadata)> {
    use std::os::unix::fs::MetadataExt;
    // An owner/private directory protects the cached pathname; also reject a
    // substituted ancestor or a different directory/file than the open FD.
    plain_chain(cache)?;
    let parent = dir.metadata().map_err(|_| Failure::Disk)?;
    let current_parent = checked(cache, true)?;
    let opened = file.metadata().map_err(|_| Failure::Disk)?;
    let current = checked(path, false)?;
    let same = |a: &fs::Metadata, b: &fs::Metadata| {
        a.dev() == b.dev() && a.ino() == b.ino() && a.mode() == b.mode()
    };
    let uid = unsafe { libc::getuid() };
    if unsafe { libc::geteuid() } != uid
        || !parent.is_dir()
        || parent.uid() != uid
        || current_parent.uid() != uid
        || parent.mode() & 0o022 != 0
        || !same(&parent, &current_parent)
        || !same(&opened, &current)
        || [&opened, &current].iter().any(|m| {
            !m.is_file() || m.uid() != uid || m.nlink() != 1 || m.len() != 0 || m.mode() & 0o7000 != 0
        })
    {
        return Err(Failure::Invalid);
    }
    #[cfg(target_os = "macos")]
    safe_mac_acl_file(dir, false)?;
    Ok((parent, opened))
}

#[cfg(target_os = "macos")]
const LEASE_PROVENANCE: &[u8] = b"com.apple.provenance\0";

#[cfg(target_os = "macos")]
fn safe_lease_xattr_names(names: &[u8]) -> bool {
    names.is_empty() || names == LEASE_PROVENANCE
}

#[cfg(unix)]
fn no_lease_attributes(file: &File) -> Result<()> {
    use std::os::fd::AsRawFd;
    // Check the open, locked descriptor. Other metadata makes legacy recovery
    // ambiguous; never remove or rewrite it. macOS can attach its own
    // provenance marker to every fresh private directory and lock.
    #[cfg(target_os = "linux")]
    {
        let n = unsafe { libc::flistxattr(file.as_raw_fd(), std::ptr::null_mut(), 0) };
        if n != 0 && !(n < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ENOTSUP)) {
            return Err(Failure::Invalid);
        }
    }
    #[cfg(target_os = "macos")]
    {
        // A fixed buffer accepts no attributes or exactly the single NUL-
        // terminated OS marker. ERANGE, mixed, unknown, and malformed names
        // are refused. The stricter 0600 chmod leaves provenance intact.
        let mut names = [0u8; LEASE_PROVENANCE.len()];
        // SAFETY: valid open FD and a writable buffer of the specified length.
        let n = unsafe { libc::flistxattr(file.as_raw_fd(), names.as_mut_ptr().cast(), names.len(), 0) };
        let allowed = if n < 0 {
            std::io::Error::last_os_error().raw_os_error() == Some(libc::ENOTSUP)
        } else {
            names.get(..n as usize).is_some_and(safe_lease_xattr_names)
        };
        if !allowed { return Err(Failure::Invalid); }
        safe_mac_acl_file(file, true)?;
    }
    Ok(())
}

#[cfg(windows)]
fn lease(cache: &Path) -> Result<File> {
    let path = cache.join("windows.lock");
    // Only the current user's private cache can be populated; refuse even preexisting links.
    let file = match OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
    {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            checked(&path, false)?;
            protected(&path)?;
            OpenOptions::new()
                .read(true)
                .write(true)
                .open(&path)
                .map_err(|_| Failure::Disk)?
        }
        Err(_) => return Err(Failure::Disk),
    };
    file.try_lock_shared().map_err(lock_failure)?;
    Ok(file)
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ApplyOutcome {
    #[cfg(not(windows))]
    Installed,
    #[cfg(windows)]
    Deferred,
}

pub(super) fn enabled_now() -> Result<()> {
    let settings = crate::paths::config_dir().join("settings.json");
    match settings.symlink_metadata() {
        Ok(_) => {
            let m = checked(&settings, false)?;
            if m.len() > 16 * 1024 * 1024
                || !crate::settings::Settings::read(&settings).is_some_and(|s| s.auto_update)
            {
                return Err(Failure::Cancelled);
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(Failure::Disk),
    }
    Ok(())
}

impl Installation {
    pub(super) fn worker_lease(&self) -> Result<File> {
        // Separate shared lease for the background worker. Closing the app
        // drops its own lease, but an in-flight cancelled worker still owns
        // the staging directory until the worker actually stops.
        lease(&self.cache)
    }

    pub(super) fn detect_startup() -> Result<Option<Self>> {
        let Some((root, kind)) = candidate()? else {
            return Ok(None);
        };
        Self::detect_candidate(root, kind)
    }

    fn detect_candidate(root: PathBuf, kind: ArchiveKind) -> Result<Option<Self>> {
        static MANUAL_LEASE: std::sync::OnceLock<File> = std::sync::OnceLock::new();
        let path = cache_path(&root)?;
        let mut preexisting = exists(&path)?;
        if !preexisting && !marker_dir(&root).join(MARKER).is_file() {
            // A missing marker during exchange is not a source build if another
            // process managed to create its cache after our first lookup.
            preexisting = exists(&path)?;
            if !preexisting {
                return Ok(None);
            }
        }
        if verify_parent(&root).is_err() {
            return Ok(None);
        }
        if !preexisting && verify_root_base(&root, kind).is_err() {
            preexisting = exists(&path)?;
            if !preexisting {
                return Ok(None);
            }
        }
        if preexisting && (plain_chain(&path).is_err() || protected(&path).is_err()) {
            return Ok(None); // an insecure cache is never eligible
        }
        let cache = match cache_for(&root) {
            Ok(c) => c,
            Err(_) if !preexisting => return Ok(None),
            #[cfg(unix)]
            Err(Failure::Invalid) => {
                // An existing cache whose permissions were widened to permit
                // reading (but not writing) by others cannot safely host updates.
                // Do not chmod it or ignore a pending swap. Hold the original
                // shared lease even in manual mode; old instances still use it.
                let lease = lease(&path)?;
                #[cfg(unix)]
                revalidate_posix_lease(&path, c"windows.lock", &lease, false)?;
                if exists(&path.join("swap.json"))? || !exists(&marker_dir(&root).join(MARKER))? {
                    return Err(Failure::Invalid);
                }
                verify_root_base(&root, kind)?;
                super::startup_notice(format!(
                    "Automatic archive updates are disabled because the recovery folder is not private. Keep its contents intact and review the permissions: {}",
                    super::archive::display_path(&path)
                ));
                let _ = MANUAL_LEASE.set(lease);
                return Ok(None);
            }
            Err(e) => return Err(e),
        };
        let lease = lease(&cache)?; // before mutable-root access on every subsequent start
        let install = Self {
            root,
            kind,
            cache,
            lease,
        };
        if exists(&install.cache.join("swap.json"))? {
            install.lease.unlock().map_err(|_| Failure::Disk)?;
            install.lease.try_lock().map_err(lock_failure)?;
            #[cfg(unix)]
            revalidate_posix_lease(&install.cache, c"windows.lock", &install.lease, true)?;
            let result = recover(&install.root, &install.cache);
            if result.is_err() && exists(&install.cache.join("swap.json"))? {
                result?;
            }
            // A cleanup-only receipt never prevents the current valid app from opening.
            install.lease.unlock().map_err(|_| Failure::Disk)?;
            install.lease.try_lock_shared().map_err(lock_failure)?;
            #[cfg(unix)]
            revalidate_posix_lease(&install.cache, c"windows.lock", &install.lease, true)?;
        } else if exists(&install.cache.join("cleanup.json"))? {
            // A hard stop during backup rotation is retried opportunistically;
            // personal/unknown contents in that slot never block ordinary editing.
            install.lease.unlock().map_err(|_| Failure::Disk)?;
            if install.lease.try_lock().is_ok() {
                #[cfg(unix)]
                revalidate_posix_lease(&install.cache, c"windows.lock", &install.lease, true)?;
                let _ = finish_cleanup(&install.cache, kind);
                install.lease.unlock().map_err(|_| Failure::Disk)?;
            }
            install.lease.try_lock_shared().map_err(lock_failure)?;
            #[cfg(unix)]
            revalidate_posix_lease(&install.cache, c"windows.lock", &install.lease, true)?;
        }
        // A prepared download may have been abandoned by a process exit.
        // Nobody may download/apply while this exclusive lease is held.
        // Windows helpers can be between the approving parent's exit and
        // acquiring a lease themselves, so a pending ticket always blocks cleanup.
        if !exists(&install.cache.join("swap.json"))?
            && !exists(&install.cache.join("pending-windows-update-v1"))?
        {
            install.lease.unlock().map_err(|_| Failure::Disk)?;
            if install.lease.try_lock().is_ok() {
                #[cfg(unix)]
                revalidate_posix_lease(&install.cache, c"windows.lock", &install.lease, true)?;
                if !exists(&install.cache.join("swap.json"))?
                    && !exists(&install.cache.join("pending-windows-update-v1"))?
                {
                    super::archive::cleanup_stages(&install.cache, kind);
                }
                install.lease.unlock().map_err(|_| Failure::Disk)?;
            }
            install.lease.try_lock_shared().map_err(lock_failure)?;
            #[cfg(unix)]
            revalidate_posix_lease(&install.cache, c"windows.lock", &install.lease, true)?;
        }
        let marker = marker_dir(&install.root).join(MARKER);
        if exists(&marker)? {
            marker_matches(&install.root, kind, CURRENT)?;
        } // version race
        if !exists(&marker)? || verify_root(&install.root, kind).is_err() {
            let _ = MANUAL_LEASE.set(install.lease); // also guard RUSTCODE_HOME/disabled instances
            return Ok(None);
        }
        Ok(Some(install))
    }

    pub(super) fn apply(self, ready: Ready) -> Result<ApplyOutcome> {
        let (root, kind) = location()?;
        if root != self.root
            || kind != self.kind
            || kind != ready.release.kind
            || self.cache != cache_for(&root)?
            || semver(&ready.release.version).ok_or(Failure::Invalid)?
                <= semver(CURRENT).ok_or(Failure::Invalid)?
        {
            return Err(Failure::Invalid);
        }
        self.lease.unlock().map_err(|_| Failure::Disk)?;
        self.lease.try_lock().map_err(lock_failure)?;
        enabled_now()?;
        validate_stage(
            &self.cache,
            &ready.package_root,
            &ready.release,
            ready.staging.path(),
        )?;
        #[cfg(windows)]
        {
            super::archive_helper::defer(&self, ready)?;
            Ok(ApplyOutcome::Deferred)
        }
        #[cfg(not(windows))]
        {
            revalidate_posix_lease(&self.cache, c"windows.lock", &self.lease, true)?;
            apply_package(&root, &self.cache, &ready.package_root, &ready.release)?;
            Ok(ApplyOutcome::Installed)
        }
    }
}

fn validate_stage(
    cache: &Path,
    product: &Path,
    release: &ArchiveRelease,
    staging: &Path,
) -> Result<()> {
    if staging.parent() != Some(cache) || product.parent() != Some(staging) {
        return Err(Failure::Invalid);
    }
    let expected = if cfg!(target_os = "macos") {
        "RustCode.app".into()
    } else {
        package(release.kind, &release.version)
    };
    if product.file_name().and_then(|s| s.to_str()) != Some(&expected) {
        return Err(Failure::Invalid);
    }
    plain_chain(product)?;
    protected(staging)?;
    protected(product)?;
    marker_matches(product, release.kind, &release.version)
}

#[cfg(windows)]
pub(super) fn apply_windows_after_exit(
    root: &Path,
    cache: &Path,
    product: &Path,
    release: &ArchiveRelease,
) -> Result<()> {
    let kind = host_kind().ok_or(Failure::Invalid)?;
    verify_root(root, kind)?;
    if release.kind != kind
        || semver(&release.version).ok_or(Failure::Invalid)?
            <= semver(CURRENT).ok_or(Failure::Invalid)?
        || cache_for(root)? != cache
    {
        return Err(Failure::Invalid);
    }
    validate_stage(
        cache,
        product,
        release,
        product.parent().ok_or(Failure::Invalid)?,
    )?;
    // The helper runs in a private copy, not the installed application; resolve
    // portable settings against the bound, original installation explicitly.
    enabled_at_root(root)?;
    apply_package(root, cache, product, release)
}
#[cfg(windows)]
pub(super) fn enabled_at_root(root: &Path) -> Result<()> {
    let dir = root.join("data");
    if exists(&dir)? {
        plain_chain(&dir)?;
        checked(&dir, true)?;
        protected(&dir)?;
    }
    let settings = dir.join("settings.json");
    if exists(&settings)?
        && (checked(&settings, false)?.len() > 16 * 1024 * 1024
            || !crate::settings::Settings::read(&settings).is_some_and(|s| s.auto_update))
    {
        return Err(Failure::Cancelled);
    }
    Ok(())
}

// Only a non-elevated, user-owned, non-shared location is eligible. On POSIX a
// writable named group/ACL also sets the group write mask; Darwin ACLs need a separate check.
#[cfg(unix)]
pub(super) fn protected(path: &Path) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    let m = path.symlink_metadata().map_err(|_| Failure::Disk)?;
    // SAFETY: get[e]uid take no arguments.
    let uid = unsafe { libc::getuid() };
    if unsafe { libc::geteuid() } != uid
        || m.uid() != uid
        || m.mode() & 0o022 != 0
        || m.is_symlink()
    {
        return Err(Failure::Invalid);
    }
    #[cfg(target_os = "macos")]
    safe_mac_acl(path, false)?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn safe_mac_acl(path: &Path, reject_entries: bool) -> Result<()> {
    let file = File::open(path).map_err(|_| Failure::Disk)?;
    safe_mac_acl_file(&file, reject_entries)
}

#[cfg(target_os = "macos")]
fn safe_mac_acl_file(file: &File, reject_entries: bool) -> Result<()> {
    use std::{ffi::c_void, os::fd::AsRawFd};
    unsafe extern "C" {
        fn acl_get_fd_np(fd: i32, ty: i32) -> *mut c_void;
        fn acl_get_entry(acl: *mut c_void, which: i32, entry: *mut *mut c_void) -> i32;
        fn acl_get_tag_type(entry: *mut c_void, tag: *mut i32) -> i32;
        fn acl_free(acl: *mut c_void) -> i32;
    }
    // SAFETY: the descriptor is open and each ACL/entry pointer stays live until acl_free.
    unsafe {
        let acl = acl_get_fd_np(file.as_raw_fd(), 0x100);
        if acl.is_null() {
            return if std::io::Error::last_os_error().raw_os_error() == Some(libc::ENOENT) {
                Ok(())
            } else {
                Err(Failure::Invalid)
            };
        }
        let mut which = 0; // ACL_FIRST_ENTRY
        let mut result = Ok(());
        loop {
            let mut entry = std::ptr::null_mut();
            // On Darwin, success is 0; end of entries is -1 with EINVAL.
            if acl_get_entry(acl, which, &mut entry) != 0 {
                if std::io::Error::last_os_error().raw_os_error() != Some(libc::EINVAL) {
                    result = Err(Failure::Invalid);
                }
                break;
            }
            let mut tag = 0;
            if reject_entries
                || entry.is_null()
                || acl_get_tag_type(entry, &mut tag) != 0
                || tag != 2
            {
                // ACL_EXTENDED_DENY
                result = Err(Failure::Invalid);
                break;
            }
            which = -1; // ACL_NEXT_ENTRY (Darwin)
        }
        acl_free(acl);
        result
    }
}

#[cfg(windows)]
pub(super) fn protected(path: &Path) -> Result<()> {
    acl_check(path, false, false)
}
#[cfg(windows)]
pub(super) fn acl_safe(path: &Path, private: bool) -> Result<()> {
    // The helper's public preflight queries this before any mutating entry.
    require_non_elevated()?;
    acl_check(path, private, false)
}

#[cfg(windows)]
fn require_non_elevated() -> Result<()> {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };
    let mut elevation = TOKEN_ELEVATION::default();
    let mut length = 0;
    // SAFETY: token, result buffer, and return length remain live through each call.
    unsafe {
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(Failure::Invalid);
        }
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            (&raw mut elevation).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut length,
        ) != 0;
        CloseHandle(token);
        if ok && elevation.TokenIsElevated == 0 {
            Ok(())
        } else {
            Err(Failure::Invalid)
        }
    }
}

// Only verified ancestors of a managed install may be owned by the OS's
// trusted principals. The installation, cache, and every managed file/receipt
// still require ownership by the actual non-elevated process user.
#[cfg(windows)]
fn owner_allowed(owner_is_user: bool, owner_is_trusted: bool, ancestor: bool) -> bool {
    owner_is_user || (ancestor && owner_is_trusted)
}

#[cfg(windows)]
fn acl_check(path: &Path, private: bool, ancestor: bool) -> Result<()> {
    use std::{
        ffi::c_void,
        os::windows::ffi::OsStrExt,
        ptr::{addr_of_mut, null_mut},
    };
    use windows_sys::Win32::{
        Foundation::*,
        Security::{Authorization::*, *},
        System::Threading::*,
    };
    let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: all calls use bounded, aligned outputs; the token and security
    // descriptor are owned until the closure finishes and freed on every path.
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(Failure::Invalid);
        }
        let mut sd = null_mut();
        let allowed = (|| {
            let mut got = 0;
            // TOKEN_USER plus one SID (SECURITY_MAX_SID_SIZE is 68).
            let mut buf = [0usize; 32];
            if GetTokenInformation(
                token,
                TokenUser,
                buf.as_mut_ptr().cast(),
                size_of_val(&buf) as u32,
                &mut got,
            ) == 0
            {
                return false;
            }
            let user = (*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid;
            let (mut owner, mut dacl) = (null_mut(), null_mut());
            if GetNamedSecurityInfoW(
                name.as_ptr(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &mut owner,
                null_mut(),
                &mut dacl,
                null_mut(),
                &mut sd,
            ) != 0
                || owner.is_null()
                || dacl.is_null()
                || !owner_allowed(
                    EqualSid(user, owner) != 0,
                    IsWellKnownSid(owner, WinLocalSystemSid) != 0
                        || IsWellKnownSid(owner, WinBuiltinAdministratorsSid) != 0,
                    ancestor,
                )
            {
                return false;
            }
            for i in 0..(*dacl).AceCount {
                let mut ptr: *mut c_void = null_mut();
                if GetAce(dacl, u32::from(i), &mut ptr) == 0 || ptr.is_null() {
                    return false;
                }
                let header = &*ptr.cast::<ACE_HEADER>();
                if header.AceType == 1 {
                    continue;
                } // ACCESS_DENIED_ACE
                if header.AceType != 0
                    || usize::from(header.AceSize) < size_of::<ACCESS_ALLOWED_ACE>()
                {
                    return false;
                }
                let ace = ptr.cast::<ACCESS_ALLOWED_ACE>();
                // Write/append, EA, delete-child, write attributes, delete, write DAC/
                // owner or generic write/all. Include inheritance-only ACEs for staging.
                if !private && (*ace).Mask & 0x500d_0156 == 0 {
                    continue;
                }
                let sid = addr_of_mut!((*ace).SidStart).cast();
                if EqualSid(user, sid) == 0
                    && IsWellKnownSid(sid, WinLocalSystemSid) == 0
                    && IsWellKnownSid(sid, WinBuiltinAdministratorsSid) == 0
                    && IsWellKnownSid(sid, WinCreatorOwnerRightsSid) == 0
                    && !(u32::from(header.AceFlags) & INHERIT_ONLY_ACE != 0
                        && IsWellKnownSid(sid, WinCreatorOwnerSid) != 0)
                {
                    return false;
                }
            }
            true
        })();
        if !sd.is_null() {
            LocalFree(sd);
        }
        CloseHandle(token);
        if allowed {
            Ok(())
        } else {
            Err(Failure::Invalid)
        }
    }
}

// Inert official-plugin receipts are trusted only within a non-shared path.
// Reuse the same ACL interpretation as archive updates rather than inventing
// a more permissive provenance policy. These are checks, never chmod/chown.
pub(super) fn trusted_data_ancestor(path: &Path) -> Result<()> {
    let m = checked(path, true)?;
    #[cfg(windows)]
    {
        let _ = m;
        acl_check(path, false, true)
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // Root-owned system directories are normal. A sticky system temp
        // directory also protects already-created child names from other UIDs.
        let uid = unsafe { libc::getuid() };
        if unsafe { libc::geteuid() } != uid
            || (m.uid() != 0 && m.uid() != uid)
            || (m.mode() & 0o022 != 0 && m.mode() & 0o1000 == 0)
        {
            return Err(Failure::Invalid);
        }
        #[cfg(target_os = "macos")]
        safe_mac_acl(path, false)?;
        Ok(())
    }
}

/// Runtime plugin replacement, unlike inert language data, is not allowed
/// to use an elevated process. Do not affect ordinary plugin discovery.
pub(super) fn runtime_mutation_allowed() -> bool {
    #[cfg(windows)]
    {
        require_non_elevated().is_ok()
    }
    #[cfg(unix)]
    {
        let uid = unsafe { libc::getuid() };
        uid != 0 && unsafe { libc::geteuid() } == uid
    }
}
pub(super) fn private_data_member(path: &Path) -> Result<()> {
    let m = fs::symlink_metadata(path).map_err(|_| Failure::Disk)?;
    if !m.is_file() && !m.is_dir() {
        return Err(Failure::Invalid);
    }
    checked(path, m.is_dir())?;
    protected(path)
}

/// Do not use std::fs::rename here: on Unix it can replace an existing empty directory.
#[cfg(unix)]
pub(super) fn publish(from: &Path, to: &Path) -> Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let from = CString::new(from.as_os_str().as_bytes()).map_err(|_| Failure::Invalid)?;
    let to = CString::new(to.as_os_str().as_bytes()).map_err(|_| Failure::Invalid)?;
    // SAFETY: both C strings live through the synchronous atomic rename.
    #[cfg(target_os = "linux")]
    let status = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    #[cfg(target_os = "macos")]
    let status = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
    if status == 0 {
        Ok(())
    } else {
        Err(Failure::Disk)
    }
}
#[cfg(windows)]
pub(super) fn publish(from: &Path, to: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileW;
    let from = from
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect::<Vec<_>>();
    let to = to.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    // SAFETY: both NUL-terminated buffers live through the call. A directory move
    // must stay on this volume, and MoveFileW does not replace an existing destination.
    if unsafe { MoveFileW(from.as_ptr(), to.as_ptr()) } != 0 {
        Ok(())
    } else {
        Err(Failure::Disk)
    }
}

#[cfg(target_os = "macos")]
fn quarantine(bundle: &Path) -> Result<()> {
    use std::os::fd::AsRawFd;
    use std::time::{SystemTime, UNIX_EPOCH};
    // A network-fetched application must be evaluated by Gatekeeper when its owner
    // opens it. Do not transplant an old user's approved/cleared quarantine value.
    // codesign verification by the extractor is *not* notarization or first launch.
    let f = File::open(bundle).map_err(|_| Failure::Disk)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Failure::Disk)?
        .as_secs();
    let quarantine = format!("0083;{now:x};RustCode;");
    let key = c"com.apple.quarantine";
    // SAFETY: f is our privately staged bundle and the value slice is valid.
    let n = unsafe {
        libc::fsetxattr(
            f.as_raw_fd(),
            key.as_ptr(),
            quarantine.as_ptr().cast(),
            quarantine.len(),
            0,
            libc::XATTR_CREATE,
        )
    };
    if n != 0 {
        return Err(Failure::Disk);
    }
    let mut readback = [0u8; 128];
    let len = unsafe {
        libc::fgetxattr(
            f.as_raw_fd(),
            key.as_ptr(),
            readback.as_mut_ptr().cast(),
            readback.len(),
            0,
            0,
        )
    };
    if usize::try_from(len).ok().and_then(|n| readback.get(..n)) != Some(quarantine.as_bytes()) {
        return Err(Failure::Invalid);
    }
    Ok(())
}

#[cfg(windows)]
fn windows_setup_at(root: &Path) -> Result<bool> {
    use winreg::{
        RegKey,
        enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WOW64_64KEY},
    };
    const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{FF7ABEB1-9F9B-46F7-8469-BEF3A53259AA}_is1";
    let key = match RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(UNINSTALL, KEY_READ | KEY_WOW64_64KEY)
    {
        Ok(key) => key,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err(Failure::Invalid),
    };
    let dir: std::ffi::OsString = key
        .get_value("InstallLocation")
        .map_err(|_| Failure::Invalid)?;
    let registered = PathBuf::from(dir);
    if !registered.is_absolute() {
        return Err(Failure::Invalid);
    }
    match fs::canonicalize(registered) {
        Ok(other) => Ok(other == root),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(Failure::Invalid),
    }
}

#[cfg(windows)]
fn create_private_windows_dir(dir: &Path) -> Result<()> {
    use std::{os::windows::ffi::OsStrExt, ptr::null_mut};
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::{Authorization::*, SECURITY_ATTRIBUTES},
        Storage::FileSystem::CreateDirectoryW,
    };
    let path: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    // Protected from broader inherited read ACLs before we stage any personal data.
    // OW is the owner-rights SID, not "everyone".
    let acl: Vec<u16> = "D:P(A;OICI;FA;;;OW)(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"
        .encode_utf16()
        .chain([0])
        .collect();
    unsafe {
        let mut sd = null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            acl.as_ptr(),
            SDDL_REVISION_1,
            &mut sd,
            null_mut(),
        ) == 0
        {
            return Err(Failure::Disk);
        }
        let attrs = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd,
            bInheritHandle: 0,
        };
        let ok = CreateDirectoryW(path.as_ptr(), &attrs);
        let error = std::io::Error::last_os_error();
        LocalFree(sd);
        if ok != 0 || error.kind() == std::io::ErrorKind::AlreadyExists {
            Ok(())
        } else {
            Err(Failure::Disk)
        }
    }
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Stamp {
    version: String,
    hash: [u8; 32],
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Swap {
    old: Stamp,
    new: Stamp,
    expired: Option<Stamp>,
    personal: Vec<String>,
}

fn slot(cache: &Path, name: &str) -> PathBuf {
    if cfg!(target_os = "macos") {
        cache.join(format!("{name}.app"))
    } else {
        cache.join(name)
    }
}

fn exists(p: &Path) -> Result<bool> {
    match p.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(Failure::Disk),
    }
}
fn read_record<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    if checked(path, false)?.len() > 256 * 1024 {
        return Err(Failure::Invalid);
    }
    protected(path)?;
    let file = File::open(path).map_err(|_| Failure::Disk)?;
    serde_json::from_reader(file.take(256 * 1024 + 1)).map_err(|_| Failure::Invalid)
}
fn record<T: Serialize>(cache: &Path, name: &str, value: &T, replace: bool) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(cache).map_err(|_| Failure::Disk)?;
    serde_json::to_writer(file.as_file_mut(), value).map_err(|_| Failure::Disk)?;
    file.as_file().sync_all().map_err(|_| Failure::Disk)?;
    let path = cache.join(name);
    if replace {
        if exists(&path)? {
            checked(&path, false)?;
            protected(&path)?;
        }
        file.persist(&path).map_err(|_| Failure::Disk)?;
    } else {
        file.persist_noclobber(&path).map_err(|_| Failure::Disk)?;
    }
    sync_dir(cache)
}
fn sync_dir(dir: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        File::open(dir)
            .and_then(|f| f.sync_all())
            .map_err(|_| Failure::Disk)
    }
    #[cfg(windows)]
    {
        let _ = dir;
        Ok(())
    }
}

type Files = BTreeMap<String, Option<[u8; 32]>>;
fn expected(root: &Path, kind: ArchiveKind, version: &str) -> Result<Files> {
    if semver(version).is_none() {
        return Err(Failure::Invalid);
    }
    marker_matches(root, kind, version)?;
    #[cfg(target_os = "macos")]
    {
        Ok(super::archive_unpack::mac_managed_files(kind, version)?
            .into_iter()
            .map(|name| (name, None))
            .collect())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let mut files: Files = super::archive_unpack::payload_manifest(root, kind, version)?
            .into_iter()
            .map(|(name, h)| (name, Some(h)))
            .collect();
        files.insert(MARKER.into(), None);
        files.insert("rustcode-payload.sha256".into(), None);
        Ok(files)
    }
}
fn dirs_for(files: &Files) -> BTreeSet<String> {
    let mut dirs = BTreeSet::new();
    for file in files.keys() {
        for (i, _) in file.match_indices('/') {
            dirs.insert(file[..i].to_owned());
        }
    }
    dirs
}
fn filehash(path: &Path, budget: &mut u64) -> Result<[u8; 32]> {
    let meta = checked(path, false)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 {
            return Err(Failure::Invalid);
        }
    }
    if meta.len() > 160 * 1024 * 1024 || meta.len() > *budget {
        return Err(Failure::Invalid);
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1).custom_flags(0x0020_0000);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut file = options.open(path).map_err(|_| Failure::Disk)?;
    let mut hash = Context::new(&SHA256);
    let mut buf = [0; 32 * 1024];
    let mut left = meta.len();
    loop {
        let n = file.read(&mut buf).map_err(|_| Failure::Disk)?;
        if n == 0 {
            break;
        }
        left = left.checked_sub(n as u64).ok_or(Failure::Invalid)?;
        hash.update(&buf[..n]);
    }
    if left != 0 {
        return Err(Failure::Invalid);
    }
    *budget -= meta.len();
    Ok(hash
        .finish()
        .as_ref()
        .try_into()
        .expect("SHA-256 is 32 bytes"))
}

fn safe_personal(name: &str) -> bool {
    if !cfg!(windows) {
        return false;
    }
    // Official runtime recovery is an opaque user-owned directory. The
    // archive updater moves it intact, never traverses, rotates, or erases it.
    if name == "data" || name == "plugins/.rustcode-official-runtime" {
        return true;
    }
    let Some(p) = name.strip_prefix("plugins/") else {
        return false;
    };
    // Never take a pathname, ADS, device name, trailing dot/space or a nested
    // component from the recovery journal. Unknown names stop automatic repair.
    !p.is_empty()
        && p.len() <= 255
        && !p.ends_with(['.', ' '])
        && p.chars().all(|c| {
            !c.is_control() && !matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        })
        && !matches!(
            p.split('.')
                .next()
                .unwrap_or("")
                .to_ascii_uppercase()
                .as_str(),
            "" | "CON"
                | "PRN"
                | "NUL"
                | "AUX"
                | "COM1"
                | "COM2"
                | "COM3"
                | "COM4"
                | "COM5"
                | "COM6"
                | "COM7"
                | "COM8"
                | "COM9"
                | "LPT1"
                | "LPT2"
                | "LPT3"
                | "LPT4"
                | "LPT5"
                | "LPT6"
                | "LPT7"
                | "LPT8"
                | "LPT9"
        )
}

struct Tree {
    stamp: Stamp,
    personal: Vec<String>,
    files: Files,
}
/// Verify an *entire* bounded distribution, including absence of undocumented
/// entries and that all immutable bytes match their original release manifest.
/// Portable personal directories are recognized only as whole roots; never
/// follow, copy, erase, or enumerate their contents.
#[cfg(windows)]
pub(super) fn verify_current_stock(root: &Path, kind: ArchiveKind) -> Result<()> {
    verify_root(root, kind)?;
    stock(root, kind, CURRENT, true).map(|_| ())
}

fn stock(root: &Path, kind: ArchiveKind, version: &str, allow_personal: bool) -> Result<Tree> {
    plain_chain(root)?;
    protected(root)?;
    stock_metadata(root, true)?;
    let mut files = expected(root, kind, version)?;
    let dirs = dirs_for(&files);
    let mut seen = BTreeSet::new();
    let mut personal = Vec::new();
    let mut queue = vec![String::new()];
    while let Some(base) = queue.pop() {
        for entry in fs::read_dir(root.join(&base)).map_err(|_| Failure::Disk)? {
            let entry = entry.map_err(|_| Failure::Disk)?;
            let leaf = entry
                .file_name()
                .into_string()
                .map_err(|_| Failure::Invalid)?;
            let key = if base.is_empty() {
                leaf
            } else {
                format!("{base}/{leaf}")
            };
            if dirs.contains(&key) {
                checked(&entry.path(), true)?;
                protected(&entry.path())?;
                stock_metadata(&entry.path(), true)?;
                queue.push(key);
            } else if files.contains_key(&key) {
                checked(&entry.path(), false)?;
                protected(&entry.path())?;
                stock_metadata(&entry.path(), false)?;
                seen.insert(key);
            } else if allow_personal && safe_personal(&key) && personal.len() < 1024 {
                checked(&entry.path(), true)?;
                protected(&entry.path())?;
                personal.push(key);
            } else {
                return Err(Failure::Invalid);
            }
        }
    }
    if seen.len() != files.len() {
        return Err(Failure::Invalid);
    }
    personal.sort();
    let mut sum = Context::new(&SHA256);
    let mut budget = 384 * 1024 * 1024;
    for (name, baseline) in &mut files {
        let actual = filehash(&root.join(name), &mut budget)?;
        if baseline.is_some_and(|v| v != actual) {
            return Err(Failure::Invalid);
        }
        *baseline = Some(actual);
        sum.update(&(name.len() as u64).to_be_bytes());
        sum.update(name.as_bytes());
        sum.update(&actual);
    }
    #[cfg(target_os = "macos")]
    {
        let ok = std::process::Command::new("/usr/bin/codesign")
            .args(["--verify", "--strict"])
            .arg(root)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map_err(|_| Failure::Disk)?
            .success();
        if !ok {
            return Err(Failure::Invalid);
        }
    }
    let stamp = Stamp {
        version: version.into(),
        hash: sum
            .finish()
            .as_ref()
            .try_into()
            .expect("SHA-256 is 32 bytes"),
    };
    Ok(Tree {
        stamp,
        personal,
        files,
    })
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
enum CleanupSlot {
    Retiring,
    Replacement,
}
impl CleanupSlot {
    fn path(self, cache: &Path) -> PathBuf {
        slot(
            cache,
            match self {
                Self::Retiring => "retiring",
                Self::Replacement => "replacement",
            },
        )
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cleanup {
    slot: CleanupSlot,
    stamp: Stamp,
    files: Option<BTreeMap<String, [u8; 32]>>,
}

fn arm_cleanup(cache: &Path, which: CleanupSlot, _: ArchiveKind, stamp: &Stamp) -> Result<()> {
    let path = cache.join("cleanup.json");
    if exists(&path)? {
        let saved: Cleanup = read_record(&path)?;
        if saved.slot != which || saved.stamp != *stamp {
            return Err(Failure::Invalid);
        }
        Ok(())
    } else {
        record(
            cache,
            "cleanup.json",
            &Cleanup {
                slot: which,
                stamp: stamp.clone(),
                files: None,
            },
            false,
        )
    }
}

/// A durable allowlisted inventory makes an interrupted removal retryable. First
/// verify every remaining file, then delete by exact name, never remove_dir_all.
fn finish_cleanup(cache: &Path, kind: ArchiveKind) -> Result<()> {
    let receipt = cache.join("cleanup.json");
    if !exists(&receipt)? {
        return Ok(());
    }
    let mut saved: Cleanup = read_record(&receipt)?;
    let root = saved.slot.path(cache);
    if exists(&root)? {
        plain_chain(&root)?;
        protected(&root)?;
        stock_metadata(&root, true)?;
        if saved.files.is_none() {
            let prior = stock(&root, kind, &saved.stamp.version, false)?;
            if prior.stamp != saved.stamp {
                return Err(Failure::Invalid);
            }
            saved.files = Some(
                prior
                    .files
                    .into_iter()
                    .map(|(k, h)| (k, h.expect("stock hashes all entries")))
                    .collect(),
            );
            record(cache, "cleanup.json", &saved, true)?;
        }
        let files = saved.files.as_ref().ok_or(Failure::Invalid)?;
        let names = super::archive_unpack::managed_names(kind, &saved.stamp.version)?;
        if files.keys().ne(names.iter()) {
            return Err(Failure::Invalid);
        }
        let mut sum = Context::new(&SHA256);
        let mut dirs = BTreeSet::new();
        for (name, hash) in files {
            sum.update(&(name.len() as u64).to_be_bytes());
            sum.update(name.as_bytes());
            sum.update(hash);
            for (i, _) in name.match_indices('/') {
                dirs.insert(&name[..i]);
            }
        }
        if sum.finish().as_ref() != saved.stamp.hash {
            return Err(Failure::Invalid);
        }
        let mut budget = 384 * 1024 * 1024;
        let (mut queue, mut remaining, mut subdirs) =
            (vec![String::new()], Vec::new(), BTreeSet::new());
        while let Some(base) = queue.pop() {
            for item in fs::read_dir(root.join(&base)).map_err(|_| Failure::Disk)? {
                let item = item.map_err(|_| Failure::Disk)?;
                let leaf = item
                    .file_name()
                    .into_string()
                    .map_err(|_| Failure::Invalid)?;
                let key = if base.is_empty() {
                    leaf
                } else {
                    format!("{base}/{leaf}")
                };
                if dirs.contains(key.as_str()) {
                    checked(&item.path(), true)?;
                    protected(&item.path())?;
                    stock_metadata(&item.path(), true)?;
                    subdirs.insert(key.clone());
                    queue.push(key);
                } else {
                    let expected = files.get(&key).ok_or(Failure::Invalid)?;
                    protected(&item.path())?;
                    stock_metadata(&item.path(), false)?;
                    if &filehash(&item.path(), &mut budget)? != expected {
                        return Err(Failure::Invalid);
                    }
                    remaining.push(key);
                }
            }
        }
        // If content appears concurrently in a directory, removing that directory
        // simply fails. Leave the receipt; a future update will refuse unknown data.
        for key in remaining {
            let file = root.join(key);
            plain_chain(file.parent().ok_or(Failure::Invalid)?)?;
            checked(&file, false)?;
            stock_metadata(&file, false)?;
            fs::remove_file(file).map_err(|_| Failure::Disk)?;
        }
        for dir in subdirs.iter().rev() {
            let dir = root.join(dir);
            stock_metadata(&dir, true)?;
            fs::remove_dir(dir).map_err(|_| Failure::Disk)?;
        }
        stock_metadata(&root, true)?;
        fs::remove_dir(root).map_err(|_| Failure::Disk)?;
    }
    fs::remove_file(receipt).map_err(|_| Failure::Disk)?;
    sync_dir(cache)
}

#[cfg(unix)]
pub(super) fn exchange(a: &Path, b: &Path) -> Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let a = CString::new(a.as_os_str().as_bytes()).map_err(|_| Failure::Invalid)?;
    let b = CString::new(b.as_os_str().as_bytes()).map_err(|_| Failure::Invalid)?;
    #[cfg(target_os = "linux")]
    let result = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            a.as_ptr(),
            libc::AT_FDCWD,
            b.as_ptr(),
            libc::RENAME_EXCHANGE,
        )
    };
    #[cfg(target_os = "macos")]
    let result = unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) };
    if result == 0 {
        Ok(())
    } else {
        Err(Failure::Disk)
    }
}

#[cfg(windows)]
fn move_personal(from: &Path, to: &Path, names: &[String]) -> Result<()> {
    for name in names {
        if !safe_personal(name) {
            return Err(Failure::Invalid);
        }
        let a = from.join(name);
        let b = to.join(name);
        plain_chain(a.parent().ok_or(Failure::Invalid)?)?;
        plain_chain(b.parent().ok_or(Failure::Invalid)?)?;
        match (exists(&a)?, exists(&b)?) {
            (true, false) => {
                checked(&a, true)?;
                protected(&a)?;
                publish(&a, &b)?;
            }
            (false, true) => {
                checked(&b, true)?;
                protected(&b)?;
            } // previous interrupted move
            _ => return Err(Failure::Invalid),
        }
    }
    Ok(())
}

fn apply_package(
    root: &Path,
    cache: &Path,
    product: &Path,
    release: &ArchiveRelease,
) -> Result<()> {
    apply_package_from(root, cache, product, release, CURRENT)
}
fn apply_package_from(
    root: &Path,
    cache: &Path,
    product: &Path,
    release: &ArchiveRelease,
    current: &str,
) -> Result<()> {
    recover_transaction(root, cache)?;
    let kind = release.kind;
    let prev = slot(cache, "previous");
    let expired = slot(cache, "retiring");
    let next = slot(cache, "replacement");
    if exists(&next)? || exists(&expired)? {
        return Err(Failure::Invalid);
    }
    let old = stock(root, kind, current, true)?;
    #[cfg(unix)]
    preserve_restrictions(root, product, &old)?;
    let new = stock(product, kind, &release.version, false)?;
    #[cfg(target_os = "linux")]
    {
        // All stock entries must have exactly their parent's label (or no
        // label on either). Moves retain labels, never relabel a package.
        // Ensure old/start-stage/cache contexts agree across the exchange.
        same_linux_label(root, product)?;
        same_linux_label(root, cache)?;
    }
    for name in &old.personal {
        if exists(&product.join(name))? {
            return Err(Failure::Invalid);
        }
    }
    let receipt = cache.join("previous.json");
    let prior = match (exists(&prev)?, exists(&receipt)?) {
        (false, false) => None,
        (true, true) => {
            let s: Stamp = read_record(&receipt)?;
            if stock(&prev, kind, &s.version, false)?.stamp != s {
                return Err(Failure::Invalid);
            }
            Some(s)
        }
        _ => return Err(Failure::Invalid),
    };
    #[cfg(target_os = "macos")]
    quarantine(product)?;
    #[cfg(windows)]
    {
        let mut zone = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(product.join("rustcode.exe:Zone.Identifier"))
            .map_err(|_| Failure::Disk)?;
        zone.write_all(b"[ZoneTransfer]\r\nZoneId=3\r\n")
            .and_then(|_| zone.sync_all())
            .map_err(|_| Failure::Disk)?;
    }
    record(
        cache,
        "swap.json",
        &Swap {
            old: old.stamp.clone(),
            new: new.stamp.clone(),
            expired: prior.clone(),
            personal: old.personal.clone(),
        },
        false,
    )?;
    let change = (|| {
        publish(product, &next)?;
        if prior.is_some() {
            publish(&prev, &expired)?;
        }
        #[cfg(unix)]
        {
            exchange(root, &next)?;
            publish(&next, &prev)?;
        }
        #[cfg(windows)]
        {
            publish(root, &prev)?;
            move_personal(&prev, &next, &old.personal)?;
            publish(&next, root)?;
        }
        sync_dir(cache)?;
        sync_dir(root.parent().ok_or(Failure::Invalid)?)?;
        Ok(())
    })();
    // If the new root never appeared, recover restores the old directory and all its
    // personal subdirectories. Otherwise it finalizes the receipt/rotates verified stock.
    let recovery = recover_transaction(root, cache);
    change.and(recovery)
}

pub(super) fn recover(root: &Path, cache: &Path) -> Result<()> {
    verify_parent(root)?;
    if cache_path(root)? != cache {
        return Err(Failure::Invalid);
    }
    plain_chain(cache)?;
    #[cfg(windows)]
    acl_safe(cache, true)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if checked(cache, true)?.mode() & 0o077 != 0 {
            return Err(Failure::Invalid);
        }
        protected(cache)?;
    }
    recover_transaction(root, cache)
}

fn recover_transaction(root: &Path, cache: &Path) -> Result<()> {
    if cache_path(root)? != cache {
        return Err(Failure::Invalid);
    }
    let journal = cache.join("swap.json");
    if !exists(&journal)? {
        return finish_cleanup(cache, host_kind().ok_or(Failure::Invalid)?);
    }
    let swap: Swap = read_record(&journal)?;
    let kind = host_kind().ok_or(Failure::Invalid)?;
    if semver(&swap.new.version).ok_or(Failure::Invalid)?
        <= semver(&swap.old.version).ok_or(Failure::Invalid)?
        || swap.personal.len() > 1024
        || swap.personal.iter().any(|p| !safe_personal(p))
        || swap.personal.windows(2).any(|p| p[0] >= p[1])
    {
        return Err(Failure::Invalid);
    }
    let prev = slot(cache, "previous");
    let retired = slot(cache, "retiring");
    let next = slot(cache, "replacement");
    let new_active = exists(root)? && marker_matches(root, kind, &swap.new.version).is_ok();
    if new_active {
        let installed = stock(root, kind, &swap.new.version, true)?;
        if installed.stamp != swap.new || installed.personal != swap.personal {
            return Err(Failure::Invalid);
        }
        #[cfg(unix)]
        if exists(&next)? && !exists(&prev)? {
            if stock(&next, kind, &swap.old.version, false)?.stamp != swap.old {
                return Err(Failure::Invalid);
            }
            publish(&next, &prev)?;
        }
        if stock(&prev, kind, &swap.old.version, false)?.stamp != swap.old {
            return Err(Failure::Invalid);
        }
        record(cache, "previous.json", &swap.old, true)?;
    } else {
        #[cfg(windows)]
        if !exists(root)? {
            // If an abrupt shutdown left the root between the two moves, restore the
            // original, never complete an unapproved install from journal bytes.
            let orig = stock(&prev, kind, &swap.old.version, true)?;
            let staged = stock(&next, kind, &swap.new.version, true)?;
            let mut locations = orig.personal;
            locations.extend(staged.personal);
            locations.sort();
            if orig.stamp != swap.old || staged.stamp != swap.new || locations != swap.personal {
                return Err(Failure::Invalid);
            }
            move_personal(&next, &prev, &swap.personal)?;
            publish(&prev, root)?;
        }
        let orig = stock(root, kind, &swap.old.version, true)?;
        if orig.stamp != swap.old || orig.personal != swap.personal {
            return Err(Failure::Invalid);
        }
        if exists(&retired)? {
            let prior = swap.expired.as_ref().ok_or(Failure::Invalid)?;
            if stock(&retired, kind, &prior.version, false)?.stamp != *prior {
                return Err(Failure::Invalid);
            }
            publish(&retired, &prev)?;
        }
    }
    // Once active content, personal data, and backup are consistent, ordinary
    // startup need not block on cleaning an obsolete snapshot somebody modified.
    if new_active && exists(&retired)? {
        arm_cleanup(
            cache,
            CleanupSlot::Retiring,
            kind,
            swap.expired.as_ref().ok_or(Failure::Invalid)?,
        )?;
    }
    if !new_active && exists(&next)? {
        arm_cleanup(cache, CleanupSlot::Replacement, kind, &swap.new)?;
    }
    fs::remove_file(journal).map_err(|_| Failure::Disk)?;
    sync_dir(cache)?;
    finish_cleanup(cache, kind)
}

#[cfg(unix)]
fn preserve_restrictions(old: &Path, staged: &Path, original: &Tree) -> Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    // Never replace a private installation or file with a more accessible one.
    // Do not create permissions the incoming release did not grant either.
    let dirs = dirs_for(&original.files);
    for rel in std::iter::once("")
        .chain(dirs.iter().map(String::as_str))
        .chain(original.files.keys().map(String::as_str))
    {
        let dst = staged.join(rel);
        if !exists(&dst)? {
            continue;
        }
        let saved = fs::symlink_metadata(old.join(rel)).map_err(|_| Failure::Disk)?;
        let m = fs::symlink_metadata(&dst).map_err(|_| Failure::Disk)?;
        if m.is_symlink()
            || saved.is_symlink()
            || m.is_dir() != saved.is_dir()
            || saved.uid() != m.uid()
            || (m.mode() & saved.mode() & 0o070 != 0 && saved.gid() != m.gid())
        {
            return Err(Failure::Invalid);
        }
        let mode = (m.mode() & saved.mode()) & 0o777;
        if mode != (m.mode() & 0o777) {
            fs::set_permissions(dst, fs::Permissions::from_mode(mode))
                .map_err(|_| Failure::Disk)?;
        }
    }
    Ok(())
}

/// Read the actual security label on a non-link inode. An unsupported xattr
/// interface or absent label is distinguishable from an unreadable label.
/// No security label or ACL is ever changed.
#[cfg(target_os = "linux")]
fn linux_label(path: &Path) -> Result<Option<Vec<u8>>> {
    use std::os::{fd::AsRawFd, unix::fs::{MetadataExt, OpenOptionsExt}};
    let file = OpenOptions::new().read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path).map_err(|_| Failure::Disk)?;
    let opened = file.metadata().map_err(|_| Failure::Disk)?;
    if !opened.is_file() && !opened.is_dir() { return Err(Failure::Invalid); }
    let mut value = [0u8; 4096];
    let n = unsafe {
        libc::fgetxattr(file.as_raw_fd(), c"security.selinux".as_ptr(), value.as_mut_ptr().cast(), value.len())
    };
    let label = if n < 0 {
        match std::io::Error::last_os_error().raw_os_error() {
            Some(libc::ENODATA | libc::ENOTSUP) => None,
            _ => return Err(Failure::Invalid),
        }
    } else if n == 0 || n as usize > value.len() {
        return Err(Failure::Invalid);
    } else {
        Some(value[..n as usize].to_vec())
    };
    let named = path.symlink_metadata().map_err(|_| Failure::Disk)?;
    if opened.dev() != named.dev() || opened.ino() != named.ino() || named.is_symlink() {
        return Err(Failure::Invalid);
    }
    Ok(label)
}

#[cfg(target_os = "linux")]
pub(super) fn same_linux_label(a: &Path, b: &Path) -> Result<()> {
    if linux_label(a)? == linux_label(b)? { Ok(()) } else { Err(Failure::Invalid) }
}

#[cfg(target_os = "linux")]
fn ordinary_linux_attrs(attrs: &[u8]) -> bool {
    matches!(attrs, b"" | b"security.selinux\0")
}

#[cfg(unix)]
pub(super) fn stock_metadata(path: &Path, _: bool) -> Result<()> {
    use std::{
        ffi::CString,
        os::unix::{ffi::OsStrExt, fs::MetadataExt},
    };
    let m = path.symlink_metadata().map_err(|_| Failure::Disk)?;
    if m.mode() & 0o7000 != 0 || (!m.is_dir() && m.nlink() != 1) {
        return Err(Failure::Invalid);
    }
    #[cfg(target_os = "macos")]
    {
        safe_mac_acl(path, true)?;
    }
    let path_name = CString::new(path.as_os_str().as_bytes()).map_err(|_| Failure::Invalid)?;
    let mut attrs = [0u8; 8192];
    #[cfg(target_os = "linux")]
    let n = unsafe { libc::llistxattr(path_name.as_ptr(), attrs.as_mut_ptr().cast(), attrs.len()) };
    #[cfg(target_os = "macos")]
    let n = unsafe {
        libc::listxattr(
            path_name.as_ptr(),
            attrs.as_mut_ptr().cast(),
            attrs.len(),
            libc::XATTR_NOFOLLOW,
        )
    };
    if n < 0 {
        let e = std::io::Error::last_os_error().raw_os_error();
        if e != Some(libc::ENOTSUP) { return Err(Failure::Invalid); }
    }
    #[cfg(target_os = "linux")]
    {
        // The only permitted nonempty attribute list is the single kernel
        // SELinux context, and its value must equal its actual parent label.
        // Reject custom/transition labels rather than accepting or changing
        // them merely by name. Reject all ACLs and other xattrs as before.
        let attrs = &attrs[..n.max(0) as usize];
        if !ordinary_linux_attrs(attrs) { return Err(Failure::Invalid); }
        same_linux_label(path, path.parent().ok_or(Failure::Invalid)?)?;
    }
    #[cfg(target_os = "macos")]
    if attrs[..n.max(0) as usize]
        .split(|b| *b == 0)
        .filter(|a| !a.is_empty())
        .any(|a| {
            !matches!(
                a,
                b"com.apple.quarantine" | b"com.apple.provenance" | b"com.apple.lastuseddate#PS"
            )
        })
    {
        return Err(Failure::Invalid);
    }
    Ok(())
}

#[cfg(windows)]
pub(super) fn stock_metadata(path: &Path, directory: bool) -> Result<()> {
    use std::os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::{
        Foundation::{ERROR_HANDLE_EOF, INVALID_HANDLE_VALUE},
        Storage::FileSystem::*,
    };
    if !directory {
        let file = OpenOptions::new()
            .read(true)
            .share_mode(1)
            .custom_flags(0x0020_0000)
            .open(path)
            .map_err(|_| Failure::Disk)?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0
            || info.nNumberOfLinks != 1
        {
            return Err(Failure::Invalid);
        }
    }
    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut data = WIN32_FIND_STREAM_DATA::default();
    unsafe {
        let stream = FindFirstStreamW(
            path.as_ptr(),
            FindStreamInfoStandard,
            (&raw mut data).cast(),
            0,
        );
        if stream == INVALID_HANDLE_VALUE {
            return if directory
                && std::io::Error::last_os_error().raw_os_error() == Some(ERROR_HANDLE_EOF as i32)
            {
                Ok(())
            } else {
                Err(Failure::Invalid)
            };
        }
        let result = loop {
            let len = data
                .cStreamName
                .iter()
                .position(|v| *v == 0)
                .unwrap_or(data.cStreamName.len());
            let name = String::from_utf16_lossy(&data.cStreamName[..len]);
            if name != "::$DATA" && !name.eq_ignore_ascii_case(":Zone.Identifier:$DATA") {
                break Err(Failure::Invalid);
            }
            if FindNextStreamW(stream, (&raw mut data).cast()) == 0 {
                break if std::io::Error::last_os_error().raw_os_error()
                    == Some(ERROR_HANDLE_EOF as i32)
                {
                    Ok(())
                } else {
                    Err(Failure::Disk)
                };
            }
        };
        FindClose(stream);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The host temp directory may intentionally have broad inherited ACLs
    // (e.g. onboarding/CI sandbox users). Do not weaken production checks:
    // create a genuinely owner-only isolated fixture subdirectory instead.
    struct FixtureDir {
        _container: tempfile::TempDir,
        root: PathBuf,
    }
    impl FixtureDir {
        fn path(&self) -> &Path {
            &self.root
        }
    }
    fn fixture_dir() -> Option<FixtureDir> {
        #[cfg(windows)]
        if elevated_admin_default_owner() {
            // A Windows hosted runner may assign the Administrators group as
            // the owner of every new file. There is no non-elevated portable
            // installation fixture in that process token. Exercise the entry
            // denial and leave the genuine transaction test to normal-user CI.
            assert!(require_non_elevated().is_err());
            eprintln!(
                "Skipping transaction fixture: elevated Windows token with a different default owner"
            );
            return None;
        }
        let mut builder = tempfile::Builder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        #[cfg(windows)]
        builder.prefix("rustcode-archive-test-");
        let container = builder.tempdir().unwrap();
        let root = container.path().join("owner-only");
        ensure_dir(&root).expect("fixture private directory");
        Some(FixtureDir {
            _container: container,
            root,
        })
    }

    #[cfg(windows)]
    fn elevated_admin_default_owner() -> bool {
        use windows_sys::Win32::{
            Foundation::CloseHandle,
            Security::*,
            System::Threading::{GetCurrentProcess, OpenProcessToken},
        };
        unsafe {
            let mut token = std::ptr::null_mut();
            assert_ne!(
                OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token),
                0
            );
            let mut elevation = TOKEN_ELEVATION::default();
            let mut length = 0;
            let (mut user, mut owner) = ([0usize; 32], [0usize; 32]);
            let result = {
                assert_ne!(
                    GetTokenInformation(
                        token,
                        TokenElevation,
                        (&raw mut elevation).cast(),
                        size_of::<TOKEN_ELEVATION>() as u32,
                        &mut length
                    ),
                    0
                );
                assert_ne!(
                    GetTokenInformation(
                        token,
                        TokenUser,
                        user.as_mut_ptr().cast(),
                        size_of_val(&user) as u32,
                        &mut length
                    ),
                    0
                );
                assert_ne!(
                    GetTokenInformation(
                        token,
                        TokenOwner,
                        owner.as_mut_ptr().cast(),
                        size_of_val(&owner) as u32,
                        &mut length
                    ),
                    0
                );
                elevation.TokenIsElevated != 0
                    && EqualSid(
                        (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid,
                        (*owner.as_ptr().cast::<TOKEN_OWNER>()).Owner,
                    ) == 0
            };
            CloseHandle(token);
            result
        }
    }
    fn write_stock_fixture(path: &Path, bytes: &[u8]) {
        use std::io::Write as _;
        super::super::archive_unpack::create_stock_file(path)
            .unwrap()
            .write_all(bytes)
            .unwrap();
    }

    fn fixture(root: &Path, version: &str) -> ArchiveRelease {
        let kind = host_kind().expect("tests run on a supported desktop");
        let assets = marker_dir(root);
        super::super::archive_unpack::create_stock_dir(&assets, true).unwrap();
        let files = super::super::archive_unpack::fixture_paths(kind, version);
        let mut manifest = String::new();
        for rel in files {
            let path = root.join(&rel);
            super::super::archive_unpack::create_stock_dir(path.parent().unwrap(), true).unwrap();
            if path == assets.join(MARKER) {
                write_stock_fixture(
                    &path,
                    format!(r#"{{"version":"{version}","kind":"{}"}}"#, label(kind)).as_bytes(),
                );
                continue;
            }
            if rel == "rustcode-payload.sha256" {
                continue;
            }
            let bytes = if cfg!(target_os = "linux") && path == payload_file(root) {
                // Minimal header for the actual native unpack decoder. It is
                // never executable machine code and is not launched in tests.
                let mut bytes = vec![0; 128];
                bytes[..6].copy_from_slice(b"\x7fELF\x02\x01");
                bytes[18..20].copy_from_slice(&62u16.to_le_bytes());
                bytes
            } else {
                format!("fixture: {rel} {version}").into_bytes()
            };
            write_stock_fixture(&path, &bytes);
            use std::fmt::Write;
            for b in digest(&SHA256, &bytes).as_ref() {
                write!(manifest, "{b:02x}").unwrap();
            }
            writeln!(manifest, "  {rel}").unwrap();
        }
        #[cfg(not(target_os = "macos"))]
        write_stock_fixture(&root.join("rustcode-payload.sha256"), manifest.as_bytes());
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(payload_file(root), fs::Permissions::from_mode(0o755)).unwrap();
        }
        #[cfg(target_os = "macos")]
        {
            use std::process::Command;
            fs::copy("/usr/bin/true", payload_file(root)).unwrap();
            fs::write(root.join("Contents/Info.plist"), format!("<plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>org.rustcode.updatefixture</string><key>CFBundleExecutable</key><string>rustcode</string><key>CFBundlePackageType</key><string>APPL</string><key>CFBundleVersion</key><string>{version}</string></dict></plist>")).unwrap();
            assert!(
                Command::new("/usr/bin/codesign")
                    .args(["--force", "--sign", "-", "--timestamp=none"])
                    .arg(root)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        ArchiveRelease {
            version: version.into(),
            kind,
            size: 1,
            sha256: [0; 32],
        }
    }
    #[test]
    fn busy_lock_is_not_a_disk_failure() {
        assert_eq!(lock_failure(fs::TryLockError::WouldBlock), Failure::Busy);
        assert_eq!(lock_failure(fs::TryLockError::Error(std::io::ErrorKind::PermissionDenied.into())), Failure::Disk);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_stock_attributes_only_allow_a_single_inherited_label() {
        assert!(ordinary_linux_attrs(b""));
        assert!(ordinary_linux_attrs(b"security.selinux\0"));
        for invalid in [
            b"security.selinux".as_slice(),
            b"security.selinux\0user.note\0",
            b"security.capability\0",
            b"system.posix_acl_access\0",
            b"user.security.selinux\0",
        ] {
            assert!(!ordinary_linux_attrs(invalid));
        }
        let dir = tempfile::tempdir().unwrap();
        let child = dir.path().join("stock");
        fs::write(&child, b"stock").unwrap();
        let a = linux_label(dir.path()).unwrap();
        let b = linux_label(&child).unwrap();
        assert_eq!(same_linux_label(dir.path(), &child).is_ok(), a == b);
        assert_eq!(stock_metadata(&child, false).is_ok(), a == b);
    }

    #[cfg(windows)]
    #[test]
    fn windows_archive_alias_uses_stored_spelling_and_cache_key() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let actual = base.join("RustCode");
        fs::create_dir(&actual).unwrap();
        fs::write(actual.join("rustcode.exe"), b"fixture").unwrap();
        let expected_cache = cache_path(&actual).unwrap();
        for (directory, image) in [
            ("RustCode", "rustcode.exe"),
            ("rustcode", "rustcode.exe"),
            ("RUSTCODE", "rustcode.exe"),
            ("RustCode", "RUSTCODE.EXE"),
            ("rustcode", "RustCode.exe"),
        ] {
            let alias = base.join(directory);
            let exe = alias.join(image);
            if !exe.exists() {
                // A case-sensitive filesystem cannot resolve absent aliases.
                assert!(windows_resolve_case(&alias, &exe, &actual).is_err());
                continue;
            }
            let result = windows_resolve_case(&alias, &exe, &actual).unwrap();
            assert_eq!(result, actual);
            assert_eq!(cache_path(&result).unwrap(), expected_cache);
            assert_eq!(exe.canonicalize().unwrap().parent(), Some(result.as_path()));
        }
        let unrelated = base.join("Other");
        fs::create_dir(&unrelated).unwrap();
        fs::write(unrelated.join("rustcode.exe"), b"fixture").unwrap();
        assert!(windows_resolve_case(&unrelated, &unrelated.join("rustcode.exe"), &actual).is_err());
        let hard_link = base.join("Alias");
        fs::create_dir(&hard_link).unwrap();
        fs::hard_link(actual.join("rustcode.exe"), hard_link.join("rustcode.exe")).unwrap();
        assert!(windows_resolve_case(&hard_link, &hard_link.join("rustcode.exe"), &hard_link).is_err());
    }


    #[cfg(windows)]
    #[test]
    fn night_review_windows_volume_root_is_manual_not_startup_error() {
        assert!(matches!(candidate_for_exe(Path::new(r"E:\rustcode.exe"), ArchiveKind::WindowsZip), Ok(None)));
        assert!(matches!(candidate_for_exe(Path::new(r"\\server\share\rustcode.exe"), ArchiveKind::WindowsZip), Ok(None)));
    }

    #[cfg(windows)]
    #[test]
    fn windows_archive_candidate_real_entry_and_manual_rename() {
        let home = std::env::home_dir().unwrap().canonicalize().unwrap();
        let tmp = tempfile::tempdir_in(&home).unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let actual = base.join("RustCode");
        fs::create_dir(&actual).unwrap();
        fs::write(actual.join("rustcode.exe"), b"fixture").unwrap();
        let kind = ArchiveKind::WindowsZip;
        if verify_parent(&actual).is_err() {
            // Hosted elevated test accounts are intentionally ineligible.
            return;
        }
        for (dir, exe) in [
            ("RustCode", "rustcode.exe"),
            ("rustcode", "rustcode.exe"),
            ("RUSTCODE", "rustcode.exe"),
            ("RustCode", "RUSTCODE.EXE"),
            ("rustcode", "RustCode.exe"),
        ] {
            let path = base.join(dir).join(exe);
            if !path.exists() {
                continue;
            }
            let (root, _) = candidate_for_exe(&path, kind).unwrap().unwrap();
            assert_eq!(root, actual);
            assert_eq!(cache_path(&root).unwrap(), cache_path(&actual).unwrap());
        }
        let alias = base.join("rustcode");
        if alias.join("rustcode.exe").exists() {
            let stale = cache_path(&alias).unwrap();
            assert_ne!(stale, cache_path(&actual).unwrap());
            fs::create_dir(&stale).unwrap();
            let alias_exe = alias.join("rustcode.exe");
            assert!(matches!(
                candidate_for_exe(&alias_exe, kind),
                Ok(Some((root, _))) if root == actual
            ));
            for name in ["swap.json", "pending-windows-update-v1"] {
                let record = stale.join(name);
                fs::write(&record, b"fixture only").unwrap();
                assert!(matches!(
                    candidate_for_exe(&alias_exe, kind),
                    Err(Failure::Busy)
                ));
                assert_eq!(fs::read(&record).unwrap(), b"fixture only");
                fs::remove_file(&record).unwrap();
            }
            assert!(stale.is_dir());
        }
        let renamed = base.join("Renamed");
        fs::create_dir(&renamed).unwrap();
        let image = renamed.join("RUSTCODE.EXE");
        fs::write(&image, b"fixture").unwrap();
        assert!(candidate_for_exe(&image, kind).unwrap().is_none());
        let marker = renamed.join(MARKER);
        fs::write(&marker, b"fixture only").unwrap();
        assert!(candidate_for_exe(&image, kind).is_err());
        fs::remove_file(&marker).unwrap();
        fs::create_dir(cache_path(&renamed).unwrap()).unwrap();
        assert!(candidate_for_exe(&image, kind).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn windows_archive_absent_root_does_not_guess_recovery_case() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let stored = base.join("RustCode");
        let alias = base.join("rustcode");
        let recovery = cache_path(&stored).unwrap();
        assert_ne!(recovery, cache_path(&alias).unwrap());
        fs::create_dir(&recovery).unwrap();
        fs::create_dir(cache_path(&alias).unwrap()).unwrap();
        assert!(matches!(
            windows_candidate_root(&stored, &stored.join("rustcode.exe")),
            Err(Failure::Busy)
        ));
        // Journal presence selects recovery only; its contents are validated
        // later by the existing recovery entry point, under the exact lease.
        fs::write(recovery.join("swap.json"), b"fixture only").unwrap();
        assert!(matches!(
            windows_candidate_root(&stored, &stored.join("rustcode.exe")),
            Ok(Some(root)) if root == stored
        ));
        assert!(matches!(
            windows_candidate_root(&alias, &alias.join("rustcode.exe")),
            Err(Failure::Busy)
        ));
        // Root exists but its payload is temporarily absent, so the same
        // journal requirement applies after proving the stored directory name.
        fs::create_dir(&stored).unwrap();
        assert_eq!(windows_resolve_case(&stored, &stored.join("rustcode.exe"), &stored).unwrap(), stored);
        assert!(matches!(
            windows_candidate_root(&stored, &stored.join("rustcode.exe")),
            Ok(Some(root)) if root == stored
        ));
        fs::remove_file(recovery.join("swap.json")).unwrap();
        assert!(matches!(
            windows_resolve_case(&stored, &stored.join("rustcode.exe"), &stored),
            Err(Failure::Busy)
        ));
        assert!(matches!(
            windows_candidate_root(&stored, &stored.join("rustcode.exe")),
            Err(Failure::Busy)
        ));
    }

    #[cfg(windows)]
    #[test]
    fn trusted_os_owner_is_accepted_only_for_profile_ancestors() {
        assert!(owner_allowed(true, false, false));
        assert!(owner_allowed(true, false, true));
        assert!(owner_allowed(false, true, true));
        assert!(!owner_allowed(false, true, false));
        assert!(!owner_allowed(false, false, true));
        assert!(!owner_allowed(false, false, false));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_legacy_lease_xattr_names_allow_only_os_provenance() {
        assert!(safe_lease_xattr_names(b""));
        assert!(safe_lease_xattr_names(b"com.apple.provenance\0"));
        for invalid in [
            b"com.apple.provenance".as_slice(),
            b"com.apple.provenance-extra\0",
            b"com.apple.quarantine\0",
            b"com.apple.provenance\0com.apple.quarantine\0",
            b"com.rustcode.test\0",
            b"\0",
        ] {
            assert!(!safe_lease_xattr_names(invalid));
        }
    }

    #[cfg(unix)]
    #[test]
    fn posix_archive_lease_umask_and_legacy_repair() {
        if !crate::update::isolated_umasks("update::archive_apply::tests::posix_archive_lease_umask_and_legacy_repair") {
            return;
        }
        use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
        let tmp = fixture_dir().unwrap();
        let cache = tmp.path().canonicalize().unwrap();
        let path = cache.join("windows.lock");
        let mode = || fs::symlink_metadata(&path).unwrap().mode() & 0o7777;
        let first = lease(&cache).unwrap();
        assert_eq!(mode(), 0o600);
        let second = lease(&cache).unwrap();
        drop((first, second));
        assert_eq!(mode(), 0o600);

        // Reproduce an existing empty 0664 lock left by the old version.
        fs::set_permissions(&path, fs::Permissions::from_mode(0o664)).unwrap();
        let old = OpenOptions::new().read(true).write(true).open(&path).unwrap();
        let inode = old.metadata().unwrap().ino();
        #[cfg(target_os = "macos")]
        let provenance = |file: &File| -> Option<Vec<u8>> {
            use std::os::fd::AsRawFd;
            // Read only the OS marker on the disposable test fixture. If
            // the host denies reading it, don't invent a value.
            let mut bytes = [0u8; 256];
            // SAFETY: valid FD, NUL-terminated name and writable bounded buffer.
            let n = unsafe { libc::fgetxattr(file.as_raw_fd(), c"com.apple.provenance".as_ptr(),
                bytes.as_mut_ptr().cast(), bytes.len(), 0, 0) };
            (n >= 0).then(|| bytes[..n as usize].to_vec())
        };
        #[cfg(target_os = "macos")]
        let parent = File::open(&cache).unwrap();
        #[cfg(target_os = "macos")]
        let before_provenance = (provenance(&parent), provenance(&old));
        old.try_lock_shared().unwrap();
        assert!(lease(&cache).is_err()); // do not take an active old lease
        assert_eq!(mode(), 0o664);
        old.unlock().unwrap();
        drop(old);
        let repaired = lease(&cache).unwrap();
        assert_eq!(repaired.metadata().unwrap().ino(), inode);
        assert_eq!(mode(), 0o600);
        #[cfg(target_os = "macos")]
        {
            assert_eq!((provenance(&parent), provenance(&repaired)), before_provenance);
            eprintln!("Mac lease provenance preserved: directory={}, lock={}",
                before_provenance.0.is_some(), before_provenance.1.is_some());
        }
        drop(repaired);
        assert!(lease(&cache).is_ok());

        // An unexpected payload, hard link, symlink, public parent or xattr
        // is not an original empty private legacy lock. Preserve untouched.
        fs::set_permissions(&path, fs::Permissions::from_mode(0o664)).unwrap();
        fs::write(&path, b"not an empty lock").unwrap();
        assert!(lease(&cache).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"not an empty lock");
        assert_eq!(mode(), 0o664);
        fs::write(&path, b"").unwrap();
        let alias = cache.join("hardlink");
        fs::hard_link(&path, &alias).unwrap();
        assert!(lease(&cache).is_err());
        assert_eq!(mode(), 0o664);
        fs::remove_file(&alias).unwrap();
        fs::set_permissions(&cache, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(lease(&cache).is_err());
        assert_eq!(mode(), 0o664);
        fs::set_permissions(&cache, fs::Permissions::from_mode(0o700)).unwrap();

        #[cfg(target_os = "linux")]
        {
            use std::os::fd::AsRawFd;
            let file = File::open(&path).unwrap();
            let value = b"fixture";
            // SAFETY: valid open FD, NUL-terminated name and value buffer.
            let rc = unsafe { libc::fsetxattr(file.as_raw_fd(), c"user.rustcode-test".as_ptr(), value.as_ptr().cast(), value.len(), 0) };
            if rc == 0 {
                assert!(lease(&cache).is_err());
                assert_eq!(mode(), 0o664);
                // SAFETY: remove only the test-created attribute.
                assert_eq!(unsafe { libc::fremovexattr(file.as_raw_fd(), c"user.rustcode-test".as_ptr()) }, 0);
            } else {
                assert_eq!(std::io::Error::last_os_error().raw_os_error(), Some(libc::ENOTSUP));
            }
        }
        #[cfg(target_os = "macos")]
        {
            use std::os::fd::AsRawFd;
            let file = OpenOptions::new().read(true).write(true).open(&path).unwrap();
            for marked in [&parent, &file] {
                let value = b"fixture";
                let name = c"com.rustcode.lease-fixture";
                // SAFETY: valid FD and bounded value, only this disposable fixture.
                let rc = unsafe { libc::fsetxattr(marked.as_raw_fd(), name.as_ptr(),
                    value.as_ptr().cast(), value.len(), 0, 0) };
                if rc == 0 {
                    assert!(lease(&cache).is_err());
                    assert_eq!(mode(), 0o664);
                    let mut read = [0u8; 7];
                    // SAFETY: valid FD/name and writable buffer.
                    let n = unsafe { libc::fgetxattr(marked.as_raw_fd(), name.as_ptr(),
                        read.as_mut_ptr().cast(), read.len(), 0, 0) };
                    assert_eq!(n, value.len() as isize);
                    assert_eq!(&read, value);
                    // Remove only the attribute that this disposable fixture added.
                    assert_eq!(unsafe { libc::fremovexattr(marked.as_raw_fd(), name.as_ptr(), 0) }, 0);
                } else {
                    assert_eq!(std::io::Error::last_os_error().raw_os_error(), Some(libc::ENOTSUP));
                }
            }
        }
        fs::rename(&path, &alias).unwrap();
        symlink(&alias, &path).unwrap();
        assert!(lease(&cache).is_err());
        assert_eq!(fs::metadata(&alias).unwrap().mode() & 0o7777, 0o664);
        fs::remove_file(&path).unwrap();

        // FD mismatch is refused even when both named files look like locks.
        fs::write(&path, b"").unwrap();
        let named = File::open(&path).unwrap();
        let anchor = File::open(&cache).unwrap();
        assert!(lease_metadata(&cache, &anchor, &alias, &named).is_err());
        assert!(revalidate_posix_lease(&cache, c"hardlink", &named, true).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn posix_archive_startup_and_unpack_apply_under_umask() {
        if !crate::update::isolated_umasks("update::archive_apply::tests::posix_archive_startup_and_unpack_apply_under_umask") {
            return;
        }
        use std::{os::unix::fs::{MetadataExt, PermissionsExt}, sync::atomic::AtomicBool};
        // Detect through the same startup path after candidate resolution.
        // Root is intentionally unsupported for archive installation; still
        // exercise unpack/apply below when testing as an elevated user.
        if unsafe { libc::geteuid() } != 0 {
            let home = std::env::home_dir().unwrap().canonicalize().unwrap();
            if protected(&home).is_ok() && plain_chain(&home).is_ok() {
                let parent = tempfile::Builder::new().prefix("rustcode-relaunch-test-")
                    .permissions(fs::Permissions::from_mode(0o700))
                    .tempdir_in(home).unwrap();
                let app = parent.path().join("RustCode");
                let release = fixture(&app, CURRENT);
                let first = Installation::detect_candidate(app.clone(), release.kind).unwrap().unwrap();
                let lock = first.cache.join("windows.lock");
                assert_eq!(fs::metadata(&lock).unwrap().mode() & 0o777, 0o600);
                drop(first);
                fs::set_permissions(&lock, fs::Permissions::from_mode(0o664)).unwrap();
                drop(Installation::detect_candidate(app.clone(), release.kind).unwrap().unwrap());
                assert_eq!(fs::metadata(&lock).unwrap().mode() & 0o777, 0o600);
                drop(Installation::detect_candidate(app, release.kind).unwrap().unwrap());
            } else {
                eprintln!("Home is not an eligible owner-controlled archive location; startup fixture unavailable");
            }
        }

        let tmp = fixture_dir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let app = base.join("RustCode");
        let original = fixture(&app, "1.0.0");
        let cache = cache_for(&app).unwrap();
        let lease = lease(&cache).unwrap();
        lease.unlock().unwrap();
        lease.try_lock().unwrap();
        let stage = super::super::archive::create_stage(&cache).unwrap();
        assert_eq!(fs::metadata(stage.path()).unwrap().mode() & 0o777, 0o700);
        let source = base.join(package(original.kind, "1.1.0"));
        let mut release = fixture(&source, "1.1.0");
        let archive = stage.path().join("fixture.tar.xz");
        assert!(std::process::Command::new("/usr/bin/tar")
            .args(["-cJf"]).arg(&archive).arg("-C").arg(&base)
            .arg(source.file_name().unwrap()).status().unwrap().success());
        let bytes = fs::read(&archive).unwrap();
        release.size = bytes.len() as u64;
        release.sha256 = digest(&SHA256, &bytes).as_ref().try_into().unwrap();
        let product = super::super::archive_unpack::unpack(
            &archive, stage.path(), &release, &AtomicBool::new(false)
        ).unwrap();
        validate_stage(&cache, &product, &release, stage.path()).unwrap();
        for (relative, expected) in [("", 0o755), ("plugins", 0o755), ("README.md", 0o644), ("rustcode", 0o755)] {
            assert_eq!(fs::metadata(product.join(relative)).unwrap().mode() & 0o777, expected);
        }
        apply_package_from(&app, &cache, &product, &release, "1.0.0").unwrap();
        marker_matches(&app, release.kind, "1.1.0").unwrap();
        marker_matches(&slot(&cache, "previous"), release.kind, "1.0.0").unwrap();
        assert_eq!(fs::metadata(payload_file(&app)).unwrap().mode() & 0o777, 0o755);
        assert!(!exists(&slot(&cache, "replacement")).unwrap());
        drop(lease);
        // Existing second-update and unknown-file preservation tests also use
        // the true masked stock modes under each isolated umask.
        two_updates_keep_same_path_only_immediate_previous_and_never_rotate_edits();
    }

    #[test]
    fn two_updates_keep_same_path_only_immediate_previous_and_never_rotate_edits() {
        let Some(tmp) = fixture_dir() else { return };
        let base = tmp.path().canonicalize().unwrap();
        let app = base.join("RustCode.app");
        fixture(&app, "1.0.0");
        let cache = cache_for(&app).unwrap();
        #[cfg(windows)]
        {
            fs::create_dir(app.join("data")).unwrap();
            fs::write(app.join("data/personal.txt"), "keep").unwrap();
            fs::create_dir(app.join("plugins/個人用")).unwrap();
            fs::write(app.join("plugins/個人用/my.txt"), "mine").unwrap();
            fs::create_dir_all(app.join("plugins/.rustcode-official-runtime/my-plugin/previous"))
                .unwrap();
            fs::write(
                app.join("plugins/.rustcode-official-runtime/my-plugin/previous/sample"),
                b"opaque runtime backup",
            )
            .unwrap();
            assert!(!safe_personal("plugins/.other-hidden-folder"));
        }
        for (before, after) in [("1.0.0", "1.1.0"), ("1.1.0", "1.2.0")] {
            let incoming = base.join("Incoming.app");
            let release = fixture(&incoming, after);
            apply_package_from(&app, &cache, &incoming, &release, before).unwrap();
            marker_matches(&app, release.kind, after).unwrap();
            marker_matches(&slot(&cache, "previous"), release.kind, before).unwrap();
            assert!(
                !exists(&slot(&cache, "retiring")).unwrap()
                    && !exists(&slot(&cache, "replacement")).unwrap()
            );
            assert!(!slot(&cache, "previous").join("data").exists());
            #[cfg(windows)]
            {
                assert_eq!(fs::read(app.join("data/personal.txt")).unwrap(), b"keep");
                assert_eq!(
                    fs::read(app.join("plugins/個人用/my.txt")).unwrap(),
                    b"mine"
                );
                assert_eq!(
                    fs::read(
                        app.join("plugins/.rustcode-official-runtime/my-plugin/previous/sample")
                    )
                    .unwrap(),
                    b"opaque runtime backup"
                );
                assert!(
                    !slot(&cache, "previous")
                        .join("plugins/.rustcode-official-runtime")
                        .exists()
                );
            }
        }
        let previous = slot(&cache, "previous");
        fs::write(previous.join("owner-note.txt"), b"never delete this").unwrap();
        let incoming = base.join("Incoming.app");
        let release = fixture(&incoming, "1.3.0");
        assert!(apply_package_from(&app, &cache, &incoming, &release, "1.2.0").is_err());
        assert_eq!(
            fs::read(previous.join("owner-note.txt")).unwrap(),
            b"never delete this"
        );
        marker_matches(&app, release.kind, "1.2.0").unwrap();
    }

    #[test]
    fn interrupted_cleanup_rechecks_every_survivor_and_never_removes_unknowns() {
        let Some(tmp) = fixture_dir() else { return };
        let cache = tmp.path().canonicalize().unwrap();
        let root = slot(&cache, "retiring");
        let release = fixture(&root, "1.0.0");
        let tree = stock(&root, release.kind, "1.0.0", false).unwrap();
        let files: BTreeMap<_, _> = tree
            .files
            .into_iter()
            .map(|(k, h)| (k, h.unwrap()))
            .collect();
        record(
            &cache,
            "cleanup.json",
            &Cleanup {
                slot: CleanupSlot::Retiring,
                stamp: tree.stamp,
                files: Some(files),
            },
            false,
        )
        .unwrap();
        // A prior clean-up already deleted one managed file, then the owner
        // placed a new note here. A retry cannot delete either it or survivors.
        let assets = marker_dir(&root);
        fs::remove_file(assets.join("README.md")).unwrap();
        fs::write(root.join("owner-note.txt"), b"preserve").unwrap();
        assert!(finish_cleanup(&cache, release.kind).is_err());
        assert_eq!(fs::read(root.join("owner-note.txt")).unwrap(), b"preserve");
        assert!(assets.join("LICENSE").is_file() && cache.join("cleanup.json").is_file());
        fs::remove_file(root.join("owner-note.txt")).unwrap(); // owner removes test note
        finish_cleanup(&cache, release.kind).unwrap();
        assert!(!root.exists() && !cache.join("cleanup.json").exists());
    }

    #[cfg(unix)]
    #[test]
    fn interrupted_atomic_exchange_finalizes_stock_backup_and_keeps_path() {
        let Some(tmp) = fixture_dir() else { return };
        let root = tmp.path().canonicalize().unwrap().join("RustCode.app");
        let old = fixture(&root, "1.0.0");
        let cache = cache_for(&root).unwrap();
        let next = slot(&cache, "replacement");
        fixture(&next, "1.1.0");
        let a = stock(&root, old.kind, "1.0.0", false).unwrap();
        let b = stock(&next, old.kind, "1.1.0", false).unwrap();
        record(
            &cache,
            "swap.json",
            &Swap {
                old: a.stamp,
                new: b.stamp,
                expired: None,
                personal: vec![],
            },
            false,
        )
        .unwrap();
        exchange(&root, &next).unwrap();
        recover_transaction(&root, &cache).unwrap();
        marker_matches(&root, old.kind, "1.1.0").unwrap();
        marker_matches(&slot(&cache, "previous"), old.kind, "1.0.0").unwrap();
        assert!(!next.exists() && !cache.join("swap.json").exists());
    }

    #[test]
    fn changed_bundled_file_stops_before_replacement() {
        let Some(tmp) = fixture_dir() else { return };
        let base = tmp.path().canonicalize().unwrap();
        let app = base.join("RustCode.app");
        fixture(&app, "1.0.0");
        let cache = cache_for(&app).unwrap();
        let edited = marker_dir(&app).join("plugins/japanese-language-pack/README.md");
        fs::write(&edited, b"local pack customization").unwrap();
        let incoming = base.join("New.app");
        let release = fixture(&incoming, "1.0.1");
        assert!(apply_package_from(&app, &cache, &incoming, &release, "1.0.0").is_err());
        assert_eq!(fs::read(&edited).unwrap(), b"local pack customization");
        assert!(!exists(&cache.join("swap.json")).unwrap());
        marker_matches(&app, release.kind, "1.0.0").unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn interrupted_windows_handoff_restores_partial_personal_moves() {
        let Some(tmp) = fixture_dir() else { return };
        let root = tmp.path().canonicalize().unwrap().join("portable");
        let old = fixture(&root, "1.0.0");
        let cache = cache_for(&root).unwrap();
        let prev = slot(&cache, "previous");
        let new = slot(&cache, "replacement");
        fixture(&new, "1.1.0");
        fs::create_dir(root.join("data")).unwrap();
        fs::write(root.join("data/owner"), "before").unwrap();
        fs::create_dir(root.join("plugins/local")).unwrap();
        fs::write(root.join("plugins/local/file"), "plugin").unwrap();
        let a = stock(&root, old.kind, "1.0.0", true).unwrap();
        let b = stock(&new, old.kind, "1.1.0", false).unwrap();
        record(
            &cache,
            "swap.json",
            &Swap {
                old: a.stamp,
                new: b.stamp,
                expired: None,
                personal: a.personal,
            },
            false,
        )
        .unwrap();
        publish(&root, &prev).unwrap();
        publish(&prev.join("data"), &new.join("data")).unwrap();
        // Model restoration after termination in the helper's two-rename window.
        recover_transaction(&root, &cache).unwrap();
        marker_matches(&root, old.kind, "1.0.0").unwrap();
        assert_eq!(fs::read(root.join("data/owner")).unwrap(), b"before");
        assert_eq!(
            fs::read(root.join("plugins/local/file")).unwrap(),
            b"plugin"
        );
        assert!(!new.exists() && !prev.exists() && !cache.join("swap.json").exists());
    }
}
