//! Windows portable update handoff. The only helper invocation accepts a private,
//! inherited, bounded approval from the running RustCode executable. It does not
//! accept filesystem paths, shell commands, PIDs to kill, or arbitrary operations.
use crate::update::identity::parse_version as version;
use std::ffi::{OsString, c_void};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::AtomicBool;

use ring::digest::{Context, SHA256};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, DuplicateHandle, FILETIME, GetHandleInformation, HANDLE, INVALID_HANDLE_VALUE,
        WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    Security::SECURITY_ATTRIBUTES,
    System::{
        Diagnostics::ToolHelp::*,
        Pipes::{CreatePipe, PeekNamedPipe},
        Threading::*,
    },
};

use super::archive_apply::{self, Installation, Ready};
use super::archive_release::{ArchiveKind, ArchiveRelease, Failure};

type Result<T> = std::result::Result<T, Failure>;
const MODE: &str = "--internal-rustcode-archive-helper-v1";
const RECOVERY: &str = "--internal-rustcode-archive-recover-v1";
const HELPER: &str = "rustcode-archive-helper.exe";
const PENDING: &str = "pending-windows-update-v1";
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const MAX_TICKET: usize = 2048;
const MAX_IMAGE: u64 = 128 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Ticket {
    parent_pid: u32,
    parent_created: u64,
    nonce: [u8; 32],
    old_sha256: [u8; 32],
    stage: String,
    root_name: String,
    version: String,
    size: u64,
    sha256: [u8; 32],
}

fn valid_stage(name: &str) -> bool {
    name.strip_prefix("archive-stage-")
        .is_some_and(|tail| tail.len() == 6 && tail.bytes().all(|b| b.is_ascii_alphanumeric()))
}

impl Ticket {
    fn validate(&self) -> Result<()> {
        if self.parent_pid == 0
            || self.parent_created == 0
            || !valid_stage(&self.stage)
            || !valid_root_name(&self.root_name)
            || !(1..=MAX_IMAGE).contains(&self.size)
            || version(&self.version).is_none()
        {
            return Err(Failure::Invalid);
        }
        Ok(())
    }

    fn release(&self) -> Result<ArchiveRelease> {
        self.validate()?;
        if version(&self.version).ok_or(Failure::Invalid)?
            <= version(CURRENT).ok_or(Failure::Invalid)?
        {
            return Err(Failure::Invalid);
        }
        Ok(ArchiveRelease {
            kind: ArchiveKind::WindowsZip,
            version: self.version.clone(),
            size: self.size,
            sha256: self.sha256,
        })
    }
}

fn bounded_read(mut input: impl Read) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    input
        .by_ref()
        .take(MAX_TICKET as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Failure::Disk)?;
    if bytes.is_empty() || bytes.len() > MAX_TICKET {
        return Err(Failure::Invalid);
    }
    Ok(bytes)
}

fn private_file(path: &Path) -> Result<File> {
    archive_apply::checked(path, false)?;
    archive_apply::acl_safe(path, true)?;
    pinned_file(path)
}

fn pinned_file(path: &Path) -> Result<File> {
    OpenOptions::new()
        .read(true)
        .share_mode(1) // FILE_SHARE_READ: no writes or deletion until this handle closes
        .custom_flags(0x0020_0000) // FILE_FLAG_OPEN_REPARSE_POINT
        .open(path)
        .map_err(|_| Failure::Disk)
}

fn image_hash(mut file: &File) -> Result<[u8; 32]> {
    file.seek(SeekFrom::Start(0)).map_err(|_| Failure::Disk)?;
    let size = file.metadata().map_err(|_| Failure::Disk)?.len();
    if !(1..=MAX_IMAGE).contains(&size) {
        return Err(Failure::Invalid);
    }
    let mut reader = file.take(size + 1);
    let mut hash = Context::new(&SHA256);
    let mut remaining = size;
    let mut buf = [0u8; 32 * 1024];
    loop {
        let n = reader.read(&mut buf).map_err(|_| Failure::Disk)?;
        if n == 0 {
            break;
        }
        remaining = remaining.checked_sub(n as u64).ok_or(Failure::Invalid)?;
        hash.update(&buf[..n]);
    }
    if remaining != 0 {
        return Err(Failure::Invalid);
    }
    let mut output = [0; 32];
    output.copy_from_slice(hash.finish().as_ref());
    Ok(output)
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn owned(raw: HANDLE) -> Result<OwnedHandle> {
    if raw.is_null() || raw == INVALID_HANDLE_VALUE {
        return Err(Failure::Disk);
    }
    let mut flags = 0;
    // Check numeric helper arguments before taking ownership of an inherited handle.
    // SAFETY: flags points to a live u32 and this API accepts an arbitrary handle value.
    if unsafe { GetHandleInformation(raw, &mut flags) } == 0 {
        return Err(Failure::Invalid);
    }
    // SAFETY: callers transfer a valid newly opened/duplicated or inherited handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}

fn raw(handle: &OwnedHandle) -> HANDLE {
    handle.as_raw_handle()
}

fn creation(handle: HANDLE) -> Result<u64> {
    let mut created = FILETIME::default();
    let mut exited = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: process handle and writable outputs remain live throughout.
    if unsafe { GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) } == 0 {
        return Err(Failure::Invalid);
    }
    Ok((u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
}

fn image_path(handle: HANDLE) -> Result<PathBuf> {
    // Max Windows extended path length; never allocate according to remote input.
    let mut buf = vec![0; 32768];
    let mut len = buf.len() as u32;
    // SAFETY: buffer is sized to len in UTF-16 units, valid handle.
    if unsafe { QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len) } == 0 {
        return Err(Failure::Invalid);
    }
    let path = PathBuf::from(OsString::from_wide(
        buf.get(..len as usize).ok_or(Failure::Invalid)?,
    ));
    fs::canonicalize(path).map_err(|_| Failure::Invalid)
}

fn processes(mut inspect: impl FnMut(&PROCESSENTRY32W) -> Result<()>) -> Result<()> {
    // SAFETY: snapshot is checked for invalid handles and closed by OwnedHandle.
    let snapshot = owned(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) })?;
    let mut item = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: item has the required size and lives through enumeration.
    if unsafe { Process32FirstW(raw(&snapshot), &mut item) } == 0 {
        return Err(Failure::Disk);
    }
    loop {
        inspect(&item)?;
        if unsafe { Process32NextW(raw(&snapshot), &mut item) } == 0 {
            return if std::io::Error::last_os_error().raw_os_error() == Some(18) {
                Ok(()) // ERROR_NO_MORE_FILES
            } else {
                Err(Failure::Disk)
            };
        }
    }
}

fn assert_parent(pid: u32) -> Result<()> {
    let mut found = false;
    processes(|item| {
        if item.th32ProcessID == std::process::id() {
            found = item.th32ParentProcessID == pid;
        }
        Ok(())
    })?;
    if found { Ok(()) } else { Err(Failure::Invalid) }
}

fn file_identity(path: &Path) -> Result<[u32; 3]> {
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let file = pinned_file(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: a live file handle and aligned writable output; no path-based mutation.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0
        || (info.nFileIndexHigh == 0 && info.nFileIndexLow == 0)
    {
        return Err(Failure::Invalid);
    }
    Ok([
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
    ])
}

fn assert_other_instances_closed(old: &Path) -> Result<()> {
    // The stable per-install lease gates this version. Older binaries may not
    // participate; inspect every RustCode-named process, but permit unrelated
    // accessible installations only when their actual image is demonstrably different.
    // Never terminate any other process or assume an inaccessible image is unrelated.
    let own_identity = file_identity(old)?;
    processes(|item| {
        let end = item
            .szExeFile
            .iter()
            .position(|u| *u == 0)
            .ok_or(Failure::Invalid)?;
        let name = String::from_utf16_lossy(&item.szExeFile[..end]);
        if !name.eq_ignore_ascii_case("rustcode.exe") {
            return Ok(());
        }
        // SAFETY: request only query/wait access and never permission to modify or kill.
        let process = owned(unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                0,
                item.th32ProcessID,
            )
        })?;
        let path = image_path(raw(&process))?;
        if path == old || file_identity(&path)? == own_identity {
            Err(Failure::Busy)
        } else {
            Ok(())
        }
    })
}

fn current_parent() -> Result<OwnedHandle> {
    let mut parent = null_mut();
    // SAFETY: duplicate only a query/wait handle, not a handle that could terminate
    // or modify the parent. The DuplicateHandle output is assigned on success.
    let process = unsafe { GetCurrentProcess() };
    if unsafe {
        DuplicateHandle(
            process,
            process,
            process,
            &mut parent,
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            1,
            0,
        )
    } == 0
    {
        return Err(Failure::Disk);
    }
    owned(parent)
}

fn inheritable() -> SECURITY_ATTRIBUTES {
    SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: null_mut(),
        bInheritHandle: 1,
    }
}

fn event() -> Result<OwnedHandle> {
    // SAFETY: unnamed, manual-reset event created with inheritable handle.
    owned(unsafe { CreateEventW(&inheritable(), 1, 0, null()) })
}

fn pipe(bytes: &[u8]) -> Result<OwnedHandle> {
    if bytes.len() > MAX_TICKET {
        return Err(Failure::Invalid);
    }
    let (mut read, mut write) = (null_mut(), null_mut());
    // SAFETY: both output handles and security attributes are valid. The bounded
    // ticket fits in the pipe's requested 4KiB buffer, so no receiver is needed yet.
    if unsafe { CreatePipe(&mut read, &mut write, &inheritable(), 4096) } == 0 {
        return Err(Failure::Disk);
    }
    let input = owned(read)?;
    let mut output = File::from(owned(write)?);
    output.write_all(bytes).map_err(|_| Failure::Disk)?;
    drop(output);
    Ok(input)
}

fn wait(handle: HANDLE, millis: u32) -> Result<()> {
    // SAFETY: caller keeps handle alive. Only the named object is waited on.
    match unsafe { WaitForSingleObject(handle, millis) } {
        WAIT_OBJECT_0 => Ok(()),
        WAIT_TIMEOUT => Err(Failure::Cancelled),
        _ => Err(Failure::Invalid),
    }
}

fn signal(handle: &OwnedHandle) -> Result<()> {
    // SAFETY: an owned event handle, used only for this handshake.
    if unsafe { SetEvent(raw(handle)) } != 0 {
        Ok(())
    } else {
        Err(Failure::Disk)
    }
}

fn run_helper(helper: &Path, cache: &Path, handles: &[HANDLE; 4]) -> Result<OwnedHandle> {
    // The OS is given the exact executable and cwd. Only the four explicit
    // handles are inherited; unrelated editor, terminal and plug-in handles
    // must not be leaked. No shell or PATH search is involved.
    let mut args = String::new();
    for handle in handles {
        use std::fmt::Write as _;
        write!(args, " {}", *handle as usize).map_err(|_| Failure::Invalid)?;
    }
    // We must preserve non-UTF-8 Windows paths in argv[0], and a path cannot
    // contain a double quote. Construct argv[0] from the actual UTF-16 path.
    let mut command = vec![u16::from(b'"')];
    command.extend(helper.as_os_str().encode_wide());
    command.extend("\" ".encode_utf16());
    command.extend(MODE.encode_utf16());
    command.extend(args.encode_utf16());
    command.push(0);
    let mut bytes = 0usize;
    // SAFETY: the first call queries required bytes without dereferencing NULL.
    unsafe {
        InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut bytes);
    }
    if bytes == 0 || bytes > 65536 {
        return Err(Failure::Disk);
    }
    let mut buffer = vec![0usize; bytes.div_ceil(size_of::<usize>())];
    let attribute_list: LPPROC_THREAD_ATTRIBUTE_LIST = buffer.as_mut_ptr().cast();
    // SAFETY: correctly aligned, sufficiently large buffer stays live until deletion.
    if unsafe { InitializeProcThreadAttributeList(attribute_list, 1, 0, &mut bytes) } == 0 {
        return Err(Failure::Disk);
    }
    struct Delete(LPPROC_THREAD_ATTRIBUTE_LIST);
    impl Drop for Delete {
        fn drop(&mut self) {
            // SAFETY: initialized list is deleted exactly once before backing buffer drops.
            unsafe { DeleteProcThreadAttributeList(self.0) }
        }
    }
    let _delete = Delete(attribute_list);
    if unsafe {
        UpdateProcThreadAttribute(
            attribute_list,
            0,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
            handles.as_ptr().cast::<c_void>(),
            size_of_val(handles),
            null_mut(),
            null(),
        )
    } == 0
    {
        return Err(Failure::Disk);
    }
    let startup = STARTUPINFOEXW {
        StartupInfo: STARTUPINFOW {
            cb: size_of::<STARTUPINFOEXW>() as u32,
            ..Default::default()
        },
        lpAttributeList: attribute_list,
    };
    let mut info = PROCESS_INFORMATION::default();
    // SAFETY: all strings are NUL-terminated, writable command line, attributes and
    // associated handles stay valid through the call. No elevated privileges requested.
    if unsafe {
        CreateProcessW(
            wide(helper).as_ptr(),
            command.as_mut_ptr(),
            null(),
            null(),
            1,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_NO_WINDOW,
            null(),
            wide(cache).as_ptr(),
            &startup.StartupInfo,
            &mut info,
        )
    } == 0
    {
        return Err(Failure::Disk);
    }
    // SAFETY: both returned handles are owned by us.
    unsafe {
        CloseHandle(info.hThread);
    }
    owned(info.hProcess)
}

fn install_helper(install: &Installation, old: &Path) -> Result<[u8; 32]> {
    let helper = install.cache.join(HELPER);
    let expected = image_hash(&pinned_file(old)?)?;
    match helper.symlink_metadata() {
        Ok(_) => {
            if image_hash(&private_file(&helper)?)? == expected {
                return Ok(expected);
            }
            // The fixed helper is a disposable cached copy, not a user's original
            // executable. Its parent and owner were validated, and we hold the lease.
            fs::remove_file(&helper).map_err(|_| Failure::Disk)?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(Failure::Disk),
    }
    // Publish only a completely copied, verified helper. NamedTempFile also removes a
    // partial copy after any error; persist_noclobber never replaces an existing path.
    let mut staged = tempfile::NamedTempFile::new_in(&install.cache).map_err(|_| Failure::Disk)?;
    let copied = std::io::copy(&mut pinned_file(old)?.take(MAX_IMAGE + 1), &mut staged)
        .map_err(|_| Failure::Disk)?;
    if copied > MAX_IMAGE || copied == 0 {
        return Err(Failure::Invalid);
    }
    staged.as_file().sync_all().map_err(|_| Failure::Disk)?;
    if image_hash(staged.as_file())? != expected {
        return Err(Failure::Invalid);
    }
    staged
        .persist_noclobber(&helper)
        .map_err(|_| Failure::Disk)?;
    Ok(expected)
}

fn remove_ticket(cache: &Path, expected: &[u8]) {
    let path = cache.join(PENDING);
    if private_file(&path)
        .and_then(bounded_read)
        .is_ok_and(|bytes| bytes == expected)
    {
        let _ = fs::remove_file(path);
    }
}

fn valid_root_name(name: &str) -> bool {
    let path = Path::new(name);
    let mut components = path.components();
    matches!(components.next(), Some(std::path::Component::Normal(part)) if part == name)
        && components.next().is_none()
        && (1..=255).contains(&name.encode_utf16().count())
        && !name.chars().any(|c| {
            c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        })
        && !name.ends_with(['.', ' '])
}

fn parent_still_running(ticket: &Ticket) -> Result<bool> {
    let mut running = false;
    processes(|item| {
        if item.th32ProcessID == ticket.parent_pid {
            // SAFETY: query only; inaccessible candidates never authorize cleanup.
            let handle = owned(unsafe {
                OpenProcess(
                    PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                    0,
                    item.th32ProcessID,
                )
            })?;
            if creation(raw(&handle))? == ticket.parent_created {
                running = match unsafe { WaitForSingleObject(raw(&handle), 0) } {
                    WAIT_TIMEOUT => true,
                    WAIT_OBJECT_0 => false,
                    _ => return Err(Failure::Invalid),
                };
            }
        }
        Ok(())
    })?;
    Ok(running)
}

fn no_other_helpers(cache: &Path) -> Result<()> {
    processes(|item| {
        if item.th32ProcessID == std::process::id() {
            return Ok(());
        }
        let end = item
            .szExeFile
            .iter()
            .position(|u| *u == 0)
            .ok_or(Failure::Invalid)?;
        if !String::from_utf16_lossy(&item.szExeFile[..end]).eq_ignore_ascii_case(HELPER) {
            return Ok(());
        }
        // SAFETY: do not open with termination or write access.
        let process = owned(unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                0,
                item.th32ProcessID,
            )
        })?;
        if image_path(raw(&process))? == cache.join(HELPER) {
            Err(Failure::Cancelled)
        } else {
            Ok(())
        }
    })
}

fn absent(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(_) => Ok(false),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(_) => Err(Failure::Disk),
    }
}

fn ticket_from_cache(cache: &Path) -> Result<(Ticket, Vec<u8>)> {
    archive_apply::plain_chain(cache)?;
    archive_apply::acl_safe(cache, true)?;
    let bytes = bounded_read(private_file(&cache.join(PENDING))?)?;
    let ticket: Ticket = serde_json::from_slice(&bytes).map_err(|_| Failure::Invalid)?;
    ticket.validate()?;
    if image_hash(&private_file(&cache.join(HELPER))?)? != ticket.old_sha256 {
        return Err(Failure::Invalid);
    }
    Ok((ticket, bytes))
}

fn root_from_ticket(cache: &Path, ticket: &Ticket) -> Result<PathBuf> {
    if !valid_root_name(&ticket.root_name) {
        return Err(Failure::Invalid);
    }
    let parent = cache.parent().ok_or(Failure::Invalid)?;
    let root = parent.join(&ticket.root_name);
    if archive_apply::cache_path(&root)? != cache {
        return Err(Failure::Invalid);
    }
    // Use the same non-elevated, home-bound ancestor policy as detection.
    // OS-owned profile ancestors can be trusted without granting that ownership
    // exception to the cache, root, or any managed payload/receipt.
    archive_apply::verify_parent(&root)?;
    Ok(root)
}

/// An interrupted helper may leave its fixed owner-private marker. Clear only after
/// proving it belongs to this installation, no process is using it, and there is
/// no pending swap. Do not delete a stage directory authorized merely by disk data.
fn clear_stale_pending(install: &Installation, old: &Path) -> Result<()> {
    if absent(&install.cache.join(PENDING))? {
        return Ok(());
    }
    let (ticket, bytes) = ticket_from_cache(&install.cache)?;
    if root_from_ticket(&install.cache, &ticket)? != install.root
        || !absent(&install.cache.join("swap.json"))?
        || parent_still_running(&ticket)?
    {
        return Err(Failure::Invalid);
    }
    no_other_helpers(&install.cache)?;
    let stale_version = version(&ticket.version).ok_or(Failure::Invalid)?;
    let current = version(CURRENT).ok_or(Failure::Invalid)?;
    let source = if stale_version > current {
        old.to_owned()
    } else if stale_version == current {
        // A prior applied update can have completed the swap before its helper
        // was able to clear the ticket. Bind its preserved old executable too.
        install.cache.join("previous/rustcode.exe")
    } else {
        // A manual installation of a later version deliberately supersedes
        // this ticket. The private helper's digest was already checked by
        // ticket_from_cache, no swap is pending and all old processes exited.
        // Verify actual current stock and retire only the exact ticket.
        archive_apply::verify_current_stock(&install.root, install.kind)?;
        old.to_owned()
    };
    if stale_version >= current {
        archive_apply::checked(&source, false)?;
        archive_apply::protected(&source)?;
        if image_hash(&pinned_file(&source)?)? != ticket.old_sha256 {
            return Err(Failure::Invalid);
        }
    }
    remove_ticket(&install.cache, &bytes);
    if !absent(&install.cache.join(PENDING))? {
        return Err(Failure::Disk);
    }
    Ok(())
}

/// Explicit recovery-only mode: no path argument, no approval or download,
/// and no ability to apply a new version. It restores the known old package
/// only when the original root is absent in a verified interrupted swap.
fn recover_missing_root() -> Result<()> {
    if std::env::var_os("RUSTCODE_HOME").is_some() {
        return Err(Failure::Invalid);
    }
    let helper = fs::canonicalize(std::env::current_exe().map_err(|_| Failure::Disk)?)
        .map_err(|_| Failure::Disk)?;
    let cache = helper.parent().ok_or(Failure::Invalid)?;
    let (ticket, bytes) = ticket_from_cache(cache)?;
    let root = root_from_ticket(cache, &ticket)?;
    let release = ticket.release()?;
    let lease_path = cache.join("windows.lock");
    archive_apply::checked(&lease_path, false)?;
    archive_apply::acl_safe(&lease_path, true)?;
    let lease = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(0x0020_0000)
        .open(lease_path)
        .map_err(|_| Failure::Disk)?;
    lease.try_lock().map_err(|_| Failure::Cancelled)?;
    if !absent(&root)?
        || absent(&cache.join("swap.json"))?
        || parent_still_running(&ticket)?
        || bounded_read(private_file(&cache.join(PENDING))?)? != bytes
    {
        return Err(Failure::Invalid);
    }
    no_other_helpers(cache)?;
    let previous = cache.join("previous");
    archive_apply::plain_chain(&previous)?;
    archive_apply::acl_safe(&previous, false)?;
    archive_apply::marker_matches(&previous, release.kind, CURRENT)?;
    let old = previous.join("rustcode.exe");
    archive_apply::protected(&old)?;
    if image_hash(&pinned_file(&old)?)? != ticket.old_sha256 {
        return Err(Failure::Invalid);
    }
    // No mapped old/new image may be moved. These calls also reject an
    // inaccessible RustCode process rather than guessing it is unrelated.
    assert_other_instances_closed(&old)?;
    let replacement = cache.join("replacement/rustcode.exe");
    archive_apply::checked(&replacement, false)?;
    assert_other_instances_closed(&replacement)?;
    // The journal is private and archive_apply independently verifies both
    // package stamps and exact portable-data locations before rollback.
    private_file(&cache.join("swap.json"))?;
    archive_apply::recover(&root, cache)?;
    archive_apply::verify_root(&root, ArchiveKind::WindowsZip)?;
    let _ = super::archive::record_outcome(cache, &release.version, false);
    remove_ticket(cache, &bytes);
    // Keep the lease through the completed receipt and fixed marker cleanup.
    drop(lease);
    Ok(())
}

/// Called with the installation lease already upgraded to exclusive by the ordinary app.
/// A success means the independently authenticated helper received the approval, not that
/// the update has been applied. The helper may run only after this actual process exits.
pub(super) fn defer(install: &Installation, ready: Ready) -> Result<()> {
    if install.kind != ArchiveKind::WindowsZip || ready.release.kind != install.kind {
        return Err(Failure::Invalid);
    }
    let old = fs::canonicalize(std::env::current_exe().map_err(|_| Failure::Disk)?)
        .map_err(|_| Failure::Disk)?;
    if old.parent() != Some(install.root.as_path())
        || old.file_name().is_none_or(|name| name != "rustcode.exe")
        || archive_apply::cache_path(&install.root)? != install.cache
        || ready.staging.path().parent() != Some(install.cache.as_path())
    {
        return Err(Failure::Invalid);
    }
    archive_apply::marker_matches(&install.root, install.kind, CURRENT)?;
    archive_apply::acl_safe(&install.cache, true)?;
    archive_apply::acl_safe(ready.staging.path(), true)?;
    clear_stale_pending(install, &old)?;
    let parent = current_parent()?;
    let mut nonce = [0; 32];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| Failure::Disk)?;
    let ticket = Ticket {
        parent_pid: std::process::id(),
        parent_created: creation(raw(&parent))?,
        nonce,
        old_sha256: install_helper(install, &old)?,
        root_name: install
            .root
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or(Failure::Invalid)?
            .to_owned(),
        stage: ready
            .staging
            .path()
            .file_name()
            .and_then(|v| v.to_str())
            .ok_or(Failure::Invalid)?
            .to_owned(),
        version: ready.release.version.clone(),
        size: ready.release.size,
        sha256: ready.release.sha256,
    };
    ticket.release()?;
    let bytes = serde_json::to_vec(&ticket).map_err(|_| Failure::Invalid)?;
    if bytes.len() > MAX_TICKET {
        return Err(Failure::Invalid);
    }
    let mut pending = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(install.cache.join(PENDING))
        .map_err(|_| Failure::Disk)?;
    // Keep compare/remove separate from creation. Never adopt an older pending ticket.
    let written = pending.write_all(&bytes).and_then(|_| pending.sync_all());
    drop(pending);
    if written.is_err() {
        let _ = fs::remove_file(install.cache.join(PENDING));
        return Err(Failure::Disk);
    }
    let result = (|| {
        let approval = pipe(&bytes)?;
        let ready_event = event()?;
        let authorized = event()?;
        let helper = install.cache.join(HELPER);
        // Pin the exact just-copied helper until the child is alive and validates it.
        let pinned = private_file(&helper)?;
        if image_hash(&pinned)? != ticket.old_sha256 {
            return Err(Failure::Invalid);
        }
        let _child = run_helper(
            &helper,
            &install.cache,
            &[
                raw(&parent),
                raw(&approval),
                raw(&ready_event),
                raw(&authorized),
            ],
        )?;
        wait(raw(&ready_event), 15000)?;
        signal(&authorized)?;
        Ok(())
    })();
    if result.is_ok() {
        // The helper takes ownership only after acceptance; it cannot touch the package
        // or root until the parent is genuinely gone. Never orphan a stage on rejection.
        let _ = ready.staging.keep();
    } else {
        remove_ticket(&install.cache, &bytes);
    }
    result
}

fn no_duplicate_handles(args: &[OsString]) -> Option<[usize; 4]> {
    let mut values = [0; 4];
    if args.len() != values.len() {
        return None;
    }
    for (i, arg) in args.iter().enumerate() {
        let value = arg.to_str()?.parse::<usize>().ok()?;
        if value == 0 || value == usize::MAX || values[..i].contains(&value) {
            return None;
        }
        values[i] = value;
    }
    Some(values)
}

struct Approved {
    root: PathBuf,
    cache: PathBuf,
    stage: PathBuf,
    old: PathBuf,
    release: ArchiveRelease,
    old_sha256: [u8; 32],
}

fn approve(parent: &OwnedHandle, bytes: &[u8]) -> Result<Approved> {
    let ticket: Ticket = serde_json::from_slice(bytes).map_err(|_| Failure::Invalid)?;
    let release = ticket.release()?;
    let parent_handle = raw(parent);
    // The inherited handle, process creation time, AND actual parent PID must match.
    if unsafe { GetProcessId(parent_handle) } != ticket.parent_pid
        || creation(parent_handle)? != ticket.parent_created
        || unsafe { WaitForSingleObject(parent_handle, 0) } != WAIT_TIMEOUT
    {
        return Err(Failure::Invalid);
    }
    assert_parent(ticket.parent_pid)?;
    let old = image_path(parent_handle)?;
    if old.file_name().is_none_or(|name| name != "rustcode.exe") {
        return Err(Failure::Invalid);
    }
    let root = old.parent().ok_or(Failure::Invalid)?.to_owned();
    let helper = fs::canonicalize(std::env::current_exe().map_err(|_| Failure::Disk)?)
        .map_err(|_| Failure::Disk)?;
    if helper.file_name().is_none_or(|name| name != HELPER) {
        return Err(Failure::Invalid);
    }
    let cache = helper.parent().ok_or(Failure::Invalid)?.to_owned();
    // Canonical roots and a deterministic private cache; never trust a free-form
    // root or helper path passed in arguments, environment, or ticket bytes.
    archive_apply::verify_root(&root, release.kind)?;
    archive_apply::enabled_at_root(&root)?;
    archive_apply::plain_chain(&root)?;
    archive_apply::protected(&root)?;
    archive_apply::protected(&old)?;
    archive_apply::marker_matches(&root, release.kind, CURRENT)?;
    archive_apply::plain_chain(&cache)?;
    archive_apply::acl_safe(&cache, true)?;
    if root_from_ticket(&cache, &ticket)? != root
        || archive_apply::cache_path(&root)? != cache
        || image_hash(&pinned_file(&old)?)? != ticket.old_sha256
        || image_hash(&private_file(&helper)?)? != ticket.old_sha256
        || bounded_read(private_file(&cache.join(PENDING))?)? != bytes
    {
        return Err(Failure::Invalid);
    }
    let stage = cache.join(&ticket.stage);
    archive_apply::plain_chain(&stage)?;
    archive_apply::acl_safe(&stage, true)?;
    let archive = stage.join(release.kind.filename(&release.version));
    archive_apply::checked(&archive, false)?;
    archive_apply::acl_safe(&archive, true)?;
    Ok(Approved {
        root,
        cache,
        stage,
        old,
        release,
        old_sha256: ticket.old_sha256,
    })
}

fn after_exit_lock(approved: &Approved, parent: &OwnedHandle) -> Result<File> {
    wait(raw(parent), 60000)?;
    let mut code = u32::MAX;
    // SAFETY: actual parent handle remains live even after the process exits.
    if unsafe { GetExitCodeProcess(raw(parent), &mut code) } == 0 || code != 0 {
        return Err(Failure::Cancelled);
    }
    let lease_path = approved.cache.join("windows.lock");
    archive_apply::checked(&lease_path, false)?;
    archive_apply::acl_safe(&lease_path, true)?;
    let lease = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(0x0020_0000)
        .open(lease_path)
        .map_err(|_| Failure::Disk)?;
    lease.try_lock().map_err(|error| {
        if matches!(error, fs::TryLockError::WouldBlock) { Failure::Busy } else { Failure::Disk }
    })?;
    Ok(lease)
}

fn apply(approved: &Approved, marker: &[u8]) -> Result<()> {
    // The lock remains exclusive from here until after mutation. New RustCode
    // instances consult the same lock during preflight, before opening any files.
    assert_other_instances_closed(&approved.old)?;
    archive_apply::enabled_at_root(&approved.root)?;
    archive_apply::plain_chain(&approved.root)?;
    archive_apply::protected(&approved.old)?;
    archive_apply::marker_matches(&approved.root, approved.release.kind, CURRENT)?;
    if bounded_read(private_file(&approved.cache.join(PENDING))?)? != marker
        || image_hash(&pinned_file(&approved.old)?)? != approved.old_sha256
    {
        return Err(Failure::Invalid);
    }
    // Re-extract from raw approved bytes, not an earlier staged executable. The
    // unpacker snapshots, checks exact length and SHA-256, and then extracts only
    // the expected safe release layout. Keep the raw source pinned against writes.
    let source = approved
        .stage
        .join(approved.release.kind.filename(&approved.release.version));
    let _pin = private_file(&source)?;
    let staging = tempfile::Builder::new()
        .prefix("helper-stage-")
        .tempdir_in(&approved.cache)
        .map_err(|_| Failure::Disk)?;
    let product = super::archive_unpack::unpack(
        &source,
        staging.path(),
        &approved.release,
        &AtomicBool::new(false),
    )?;
    // Recheck before mutation too (including older instances without a lease).
    assert_other_instances_closed(&approved.old)?;
    archive_apply::apply_windows_after_exit(
        &approved.root,
        &approved.cache,
        &product,
        &approved.release,
    )
}

fn read_approval(mut approval: &File) -> Result<Vec<u8>> {
    let mut available = 0;
    // SAFETY: num available is a writable u32; no user allocation or blocking read.
    if unsafe {
        PeekNamedPipe(
            approval.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            &mut available,
            null_mut(),
        )
    } == 0
        || !(1..=MAX_TICKET as u32).contains(&available)
    {
        return Err(Failure::Invalid);
    }
    let mut bytes = vec![0; available as usize];
    approval
        .read_exact(&mut bytes)
        .map_err(|_| Failure::Invalid)?;
    Ok(bytes)
}

fn run(handles: [usize; 4]) -> Result<()> {
    let [parent, approval, ready, authorized] = handles.map(|value| owned(value as HANDLE));
    let parent = parent?;
    let approval = File::from(approval?);
    let ready = ready?;
    let authorized = authorized?;
    // Reject a manual helper invocation before reading a possibly forged handle.
    let pid = unsafe { GetProcessId(raw(&parent)) };
    if pid == 0 {
        return Err(Failure::Invalid);
    }
    assert_parent(pid)?;
    let bytes = read_approval(&approval)?;
    let approved = approve(&parent, &bytes)?;
    signal(&ready)?;
    wait(raw(&authorized), 20000)?;
    let lease = after_exit_lock(&approved, &parent);
    let result = match &lease {
        Ok(_) => apply(&approved, &bytes),
        Err(failure) => Err(*failure),
    };
    match result {
        Err(Failure::Busy) => {
            let _ = super::archive::record_deferred(&approved.cache, &approved.release.version);
        }
        Err(Failure::Cancelled) => {}
        _ => {
            let _ = super::archive::record_outcome(&approved.cache, &approved.release.version, result.is_ok());
        }
    }
    // Only the direct, previously validated owner-private temp directory referenced by
    // the inherited approval may be cleaned. No user workspace or install paths here.
    if archive_apply::plain_chain(&approved.stage).is_ok()
        && archive_apply::acl_safe(&approved.stage, true).is_ok()
        && approved.stage.parent() == Some(approved.cache.as_path())
        && approved
            .stage
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(valid_stage)
    {
        let _ = fs::remove_dir_all(&approved.stage);
    }
    // If rollback still needs the journal, retain the exact ticket for recovery.
    if absent(&approved.cache.join("swap.json")).is_ok_and(|v| v)
        && absent(&approved.root).is_ok_and(|v| !v)
    {
        remove_ticket(&approved.cache, &bytes);
    }
    drop(lease);
    result
}

/// Called before path arguments, settings, plug-ins, or any native GUI startup.
pub(super) fn entry() -> Option<i32> {
    let mut args = std::env::args_os().skip(1);
    let is_helper = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(OsString::from))
        .as_deref()
        == Some(HELPER.as_ref());
    let mode = args.next();
    if mode.as_deref() == Some(RECOVERY.as_ref()) {
        return Some(
            if is_helper && args.next().is_none() && recover_missing_root().is_ok() {
                0
            } else {
                1
            },
        );
    }
    if mode.as_deref() != Some(MODE.as_ref()) {
        return is_helper.then_some(1);
    }
    if !is_helper {
        return Some(1);
    }
    let args: Vec<_> = args.take(5).collect();
    let result = no_duplicate_handles(&args)
        .ok_or(Failure::Invalid)
        .and_then(run);
    Some(if result.is_ok() { 0 } else { 1 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inherited_pipe_delivers_bounded_approval_after_writer_closes() {
        let expected = [0x52; MAX_TICKET];
        let reader = File::from(pipe(&expected).expect("create private approval pipe"));
        assert_eq!(read_approval(&reader).unwrap(), expected.as_slice());
        assert!(read_approval(&reader).is_err());
        assert!(pipe(&[0; MAX_TICKET + 1]).is_err());
    }

    #[test]
    fn recovery_ticket_root_is_a_single_literal_name() {
        for good in [
            "RustCode-v1.2.3-windows-x64",
            "日本語のRustCode",
            "My RustCode",
        ] {
            assert!(valid_root_name(good));
        }
        for bad in [
            "",
            ".",
            "..",
            "root/child",
            "parent\\child",
            "C:\\root",
            "payload:ads",
            "bad.",
            "bad ",
            "NUL\0name",
            "\\server\\folder",
        ] {
            assert!(!valid_root_name(bad), "{bad}");
        }
    }

    #[test]
    fn recovery_ticket_uses_the_same_profile_ancestor_policy_as_detection() {
        let Some(home) = std::env::home_dir().and_then(|home| home.canonicalize().ok()) else {
            eprintln!("No canonical home available for recovery ticket test");
            return;
        };
        // No files or ACLs are created or changed by this test. In a normal
        // non-elevated process with an OS-owned profile directory, this exercises
        // the real regression; an elevated runner must still reject the entry.
        let mut ticket = Ticket {
            parent_pid: 1,
            parent_created: 1,
            nonce: [1; 32],
            old_sha256: [2; 32],
            stage: "archive-stage-a1B2c3".into(),
            root_name: "RustCode-recovery-test".into(),
            version: "1.2.3".into(),
            size: 1,
            sha256: [3; 32],
        };
        let root = home.join(&ticket.root_name);
        let cache = archive_apply::cache_path(&root).unwrap();
        if archive_apply::verify_parent(&root).is_ok() {
            assert_eq!(root_from_ticket(&cache, &ticket).unwrap(), root);
            if archive_apply::protected(&home).is_err() {
                eprintln!("Exercised trusted OS-owned profile ancestor");
            }
        } else {
            assert!(root_from_ticket(&cache, &ticket).is_err());
        }
        let wrong_cache = home.join(".rustcode-updates-wrong");
        assert!(root_from_ticket(&wrong_cache, &ticket).is_err());
        if let Some(outside) = home.parent() {
            let outside_root = outside.join(&ticket.root_name);
            let outside_cache = archive_apply::cache_path(&outside_root).unwrap();
            assert!(root_from_ticket(&outside_cache, &ticket).is_err());
        }
        ticket.root_name = "..".into();
        assert!(root_from_ticket(&cache, &ticket).is_err());
    }

    #[test]
    fn helper_rejects_paths_and_surplus_or_duplicate_handles() {
        let values = |args: &[&str]| args.iter().map(OsString::from).collect::<Vec<_>>();
        assert_eq!(
            no_duplicate_handles(&values(&["1", "2", "3", "4"])),
            Some([1, 2, 3, 4])
        );
        for invalid in [
            vec!["0", "2", "3", "4"],
            vec!["1", "2", "3", "3"],
            vec!["1", "2", "3", "4", "extra"],
            vec!["C:/folder", "2", "3", "4"],
            vec!["1", "2"],
            vec!["1", "2", "3", "-1"],
        ] {
            assert!(no_duplicate_handles(&values(&invalid)).is_none());
        }
        assert!(valid_stage("archive-stage-a1B2c3"));
        for invalid in [
            "archive-stage-../up",
            "archive-stage-a1b2c",
            "other-a1b2c3",
            "archive-stage-abc/12",
            "archive-stage-a1b2c3:ads",
        ] {
            assert!(!valid_stage(invalid));
        }
    }

    #[test]
    fn ticket_is_bounded_and_exact_version_only() {
        assert!(bounded_read([0; MAX_TICKET + 1].as_slice()).is_err());
        assert!(bounded_read([].as_slice()).is_err());
        for invalid in [
            "1.2",
            "01.2.3",
            "1.2.3.4",
            "1.2.3/evil",
            "+1.2.3",
            "1.2.3-pre",
        ] {
            assert_eq!(version(invalid), None);
        }
    }
}
