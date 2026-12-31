//! 書き込んでよい場所の判定。すべてのファイル操作はここを通す。
//!
//! どの権限があっても、RustCode のデータフォルダー(権限の承認や信頼の設定がある)、
//! ほかのプラグインのフォルダー、RustCode 自身の実行ファイルと起動用のファイル、`.git` の中は
//! 変更できない。リンク、ジャンクション、大文字小文字、短い名前(8.3 形式)は、実際の場所に直して
//! から比べる。入れ子になったプラグインのフォルダーは、いちばん内側の持ち主だけが書ける。
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};
#[cfg(windows)]
use std::path::Prefix;

const MAX_PATH_CHARS: usize = 4_096;

/// Windows application aliases and Python Install Manager shortcuts may not
/// represent the interpreter process that a Windows Job can reliably stop.
/// Do not guess another Python version or interpret private manager metadata.
#[cfg(windows)]
pub(super) fn known_python_launcher(program: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    const REPARSE_POINT: u32 = 0x400;

    let Some(name) = program.file_name().and_then(|n| n.to_str()) else { return false };
    let name = name.to_ascii_lowercase();
    let Some(stem) = name.strip_suffix(".exe") else { return false };
    let python = matches!(stem, "python" | "python3")
        || stem.strip_prefix("python3.").is_some_and(|version| {
            let version = version.strip_suffix('t').unwrap_or(version);
            !version.is_empty() && version.bytes().all(|c| c.is_ascii_digit())
        });
    if !python || !program.is_absolute() || !probe_is_safe(program, None) {
        return false;
    }
    let Some(parent) = program.parent() else { return false };
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let at_location = |components: &[&str]| {
        let relative: PathBuf = components.iter().collect();
        let suffix: Vec<_> = ["AppData", "Local"].into_iter().chain(components.iter().copied())
            .map(str::to_lowercase).collect();
        let matches_location = |path: &Path| {
            local.as_ref().is_some_and(|base| same(path, &base.join(&relative)))
                || folded(path).ends_with(&suffix)
        };
        matches_location(parent) || parent.canonicalize().is_ok_and(|real| matches_location(&real))
    };
    let Ok(meta) = program.symlink_metadata() else { return false };
    if !meta.is_file() || meta.is_symlink() {
        return false;
    }
    if at_location(&["Microsoft", "WindowsApps"]) {
        return meta.len() == 0 && meta.file_attributes() & REPARSE_POINT != 0;
    }
    if at_location(&["Python", "bin"]) && meta.file_attributes() & REPARSE_POINT == 0 {
        let mut marker = program.as_os_str().to_owned();
        marker.push(".__target__");
        return PathBuf::from(marker).symlink_metadata().is_ok_and(|m| {
            m.is_file() && !m.is_symlink() && m.file_attributes() & REPARSE_POINT == 0
        });
    }
    false
}

#[cfg(windows)]
pub(super) fn reject_python_launcher(program: &Path) -> Result<(), String> {
    if known_python_launcher(program) {
        return Err(crate::tr!(
            "Cannot start {program}: {error}",
            program = program.display(),
            error = "Python launcher cannot be safely managed. Use the absolute path to an actual Python interpreter."
        ));
    }
    Ok(())
}

/// UNC の場所では、この名前のファイルがあるフォルダーの中は変更しない。
#[cfg(windows)]
const MARKERS: [&str; 3] = ["plugin-permissions.json", "trusted-folders.json", "plugin-settings.json"];

#[cfg(windows)]
fn plain_name(name: &str) -> Result<(), &'static str> {
    // "data." や "data " は Windows が "data" として扱い、":" は別のストリームを指す。
    if name.ends_with(['.', ' ']) || name.contains([':', '*', '?', '"', '<', '>', '|']) {
        return Err(crate::i18n::mark("The path contains characters that cannot be used"));
    }
    // "NUL.txt" のように拡張子が付いても、Windows はデバイス(書いても消える、ポートへ出る)として開く。
    let stem = name.split('.').next().unwrap_or(name).trim_end().to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.ends_with(|c: char| c.is_ascii_digit()));
    if device {
        return Err(crate::i18n::mark("Device names cannot be used"));
    }
    Ok(())
}

/// 存在する部分をリンクをたどって実際の場所にし、まだ存在しない部分をつなげる。
/// `path` は絶対パスで、".." を含んではいけない。
fn real_path(path: &Path) -> Result<PathBuf, &'static str> {
    if path.as_os_str().len() > MAX_PATH_CHARS {
        return Err(crate::i18n::mark("The path is too long"));
    }
    if !path.is_absolute() {
        return Err(crate::i18n::mark("An absolute path is required"));
    }
    for component in path.components() {
        match component {
            Component::ParentDir => return Err(crate::i18n::mark("Paths containing \"..\" cannot be used")),
            #[cfg(windows)]
            Component::Normal(name) => plain_name(&name.to_string_lossy())?,
            _ => {}
        }
    }
    let mut missing: Vec<OsString> = Vec::new();
    let mut existing = path;
    loop {
        match existing.symlink_metadata() {
            Ok(_) => break,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(crate::i18n::mark("Cannot resolve the path")),
        }
        let (Some(parent), Some(name)) = (existing.parent(), existing.file_name()) else {
            return Err(crate::i18n::mark("Cannot resolve the path"));
        };
        missing.push(name.to_os_string());
        existing = parent;
    }
    // 行き先のないリンクは、どこに書くことになるか分からないので失敗にする。
    let mut real = existing.canonicalize().map_err(|_| crate::i18n::mark("Cannot resolve the path"))?;
    real.extend(missing.iter().rev());
    Ok(real)
}

#[cfg(windows)]
fn is_local(path: &Path) -> bool {
    matches!(path.components().next(), Some(Component::Prefix(p))
        if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn is_local(path: &Path) -> bool {
    path.is_absolute() && !["/dev", "/proc", "/sys"].iter().any(|dir| path.starts_with(dir))
}

#[cfg(target_os = "macos")]
fn is_local(path: &Path) -> bool {
    path.is_absolute() && !path.components().nth(1).is_some_and(|part|
        ["dev", "proc", "sys"].iter().any(|name| part.as_os_str().eq_ignore_ascii_case(name)))
}

/// ドライブ文字(大文字)。ドライブ文字のないパスは None。
#[cfg(windows)]
fn drive_of(path: &Path) -> Option<u8> {
    match path.components().next()? {
        Component::Prefix(p) => match p.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => Some(letter.to_ascii_uppercase()),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(windows)]
fn is_network_drive(letter: u8) -> bool {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDriveTypeW(root: *const u16) -> u32;
    }
    const DRIVE_REMOTE: u32 = 4;
    let root = [u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0];
    // SAFETY: 終端のある文字列を渡すだけ。ドライブの種類は、ネットワークに触れずに分かる。
    unsafe { GetDriveTypeW(root.as_ptr()) == DRIVE_REMOTE }
}

/// `path` が、`root` とは別のネットワークドライブにあるか。
///
/// 切断されたドライブを調べると、UI スレッドが何十秒も戻らない。開いているフォルダー自体が
/// ネットワークドライブにあるときは、その同じドライブだけを許す。
#[cfg(windows)]
pub(crate) fn on_other_network_drive(path: &Path, root: Option<&Path>) -> bool {
    match drive_of(path) {
        Some(letter) => root.and_then(drive_of) != Some(letter) && is_network_drive(letter),
        None => false,
    }
}

#[cfg(not(windows))]
pub(crate) fn on_other_network_drive(_: &Path, _: Option<&Path>) -> bool {
    false
}

/// 存在を調べても、UI スレッドが待たされない場所か(ローカルのドライブか、`anchor` と同じドライブ)。
///
/// `\\サーバー\共有` や、つながらないネットワークドライブは、調べるだけで何十秒も戻らない。
/// PATH の項目や、起動するプログラムの場所を調べる前に使う。
pub(crate) fn probe_is_safe(path: &Path, anchor: Option<&Path>) -> bool {
    is_local(path) && !on_other_network_drive(path, anchor)
}

/// Verify a plugin-provided child without looking up an outside name or
/// following a link below a root already selected by the user. The root itself
/// may be a deliberate symlink; its actual location becomes the boundary.
pub(crate) fn verified_under(root: &Path, path: &Path) -> std::io::Result<(PathBuf, PathBuf)> {
    use std::io::{Error, ErrorKind};
    let invalid = || Error::from(ErrorKind::PermissionDenied);
    let relative = path.strip_prefix(root).map_err(|_| invalid())?;
    if !root.is_absolute() || !probe_is_safe(root, Some(root))
        || !probe_is_safe(path, Some(root))
        || root.components().any(|c| matches!(c, Component::ParentDir))
        || relative.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(invalid());
    }
    // Reject Windows device names and alternate streams before any child I/O.
    #[cfg(windows)]
    for component in relative.components() {
        plain_name(&component.as_os_str().to_string_lossy()).map_err(|_| invalid())?;
    }
    let real_root = root.canonicalize()?;
    if !probe_is_safe(&real_root, Some(root)) || !real_root.is_dir() {
        return Err(invalid());
    }
    let mut current = real_root.clone();
    let mut parts = relative.components().peekable();
    while let Some(component) = parts.next() {
        current.push(component.as_os_str());
        let meta = std::fs::symlink_metadata(&current)?;
        // Inspect the entry without following it. No further component is
        // touched if this is a symlink, junction or any other reparse point.
        if meta.is_symlink() || (parts.peek().is_some() && !meta.is_dir()) {
            return Err(invalid());
        }
        #[cfg(windows)] {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 { return Err(invalid()); }
        }
    }
    let real = current.canonicalize()?;
    if !real.starts_with(&real_root) || !probe_is_safe(&real, Some(&real_root)) {
        return Err(invalid());
    }
    Ok((real_root, real))
}

/// Stable native entry identity for revalidation immediately before use.
pub(crate) fn entry_id(path: &Path) -> std::io::Result<(u64, u128)> {
    #[cfg(unix)] {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::symlink_metadata(path)?;
        if meta.is_symlink() { return Err(std::io::ErrorKind::PermissionDenied.into()); }
        Ok((meta.dev(), u128::from(meta.ino())))
    }
    #[cfg(windows)] {
        use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_SHARE_DELETE, FILE_ID_INFO, FileIdInfo,
            GetFileInformationByHandleEx,
        };
        let file = std::fs::File::options().access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).open(path)?;
        use std::os::windows::fs::MetadataExt;
        if file.metadata()?.file_attributes() & 0x400 != 0 {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        let mut id = FILE_ID_INFO::default();
        // SAFETY: live metadata-only handle; native output size matches FileIdInfo.
        let ok = unsafe { GetFileInformationByHandleEx(file.as_raw_handle(), FileIdInfo, (&raw mut id).cast(), std::mem::size_of::<FILE_ID_INFO>() as u32) };
        if ok == 0 { return Err(std::io::Error::last_os_error()); }
        if id.FileId.Identifier == [0; 16] { return Err(std::io::ErrorKind::InvalidData.into()); }
        Ok((id.VolumeSerialNumber, u128::from_le_bytes(id.FileId.Identifier)))
    }
    #[cfg(not(any(unix, windows)))] {
        let _ = path;
        Err(std::io::ErrorKind::Unsupported.into())
    }
}

/// Normalize only the documented macOS system aliases. Ordinary links or
/// reparse point parents are not accepted for state transactions.
fn state_parent_path(path: &Path) -> std::io::Result<PathBuf> {
    let parent = std::path::absolute(path.parent().ok_or(std::io::ErrorKind::InvalidInput)?)?;
    #[cfg(target_os = "macos")]
    let parent = if !parent.starts_with("/private") {
        crate::paths::mac_system_alias(&parent).unwrap_or(parent)
    } else { parent };
    Ok(parent)
}

/// Inspect from the root outwards before looking below any entry. The return
/// value is the deepest already-existing ordinary directory.
fn plain_state_chain(parent: &Path) -> std::io::Result<PathBuf> {
    use std::io::ErrorKind;
    if !probe_is_safe(parent, None) || parent.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(ErrorKind::PermissionDenied.into());
    }
    let mut ancestors: Vec<_> = parent.ancestors().collect();
    ancestors.reverse();
    let mut existing = None;
    for dir in ancestors {
        let meta = match std::fs::symlink_metadata(dir) {
            Ok(meta) => meta,
            Err(error) if error.kind() == ErrorKind::NotFound => break,
            Err(error) => return Err(error),
        };
        if !meta.is_dir() || meta.is_symlink() { return Err(ErrorKind::PermissionDenied.into()); }
        #[cfg(windows)] {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 { return Err(ErrorKind::PermissionDenied.into()); }
        }
        existing = Some(dir.to_path_buf());
    }
    existing.ok_or(ErrorKind::NotFound.into())
}

pub(crate) fn private_state_parent(path: &Path) -> std::io::Result<PathBuf> {
    let parent = state_parent_path(path)?;
    if plain_state_chain(&parent)? != parent {
        return Err(std::io::ErrorKind::NotFound.into());
    }
    #[cfg(not(windows))]
    super::official_bundle::private_root(&parent).map_err(std::io::Error::other)?;
    Ok(parent)
}

/// Settings are an application-selected path rather than a plugin-provided
/// child. Permit one deliberate user-owned directory alias only when both
/// sides are independently private. Never pass this resolver to plugin
/// storage, owner/permission receipts, workspace operations, or updates.
pub(crate) struct SettingsPath {
    path: PathBuf,
    alias: Option<SettingsAlias>,
}

struct SettingsAlias {
    link: PathBuf,
    raw_target: PathBuf,
    physical_target: PathBuf,
    requested_parent: PathBuf,
    #[cfg(unix)]
    id: (u64, u64),
    #[cfg(windows)]
    _pin: std::fs::File,
}

fn state_link(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)] {
        use std::os::windows::fs::MetadataExt;
        meta.is_symlink() || meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))] { meta.is_symlink() }
}

#[cfg(windows)]
fn pin_private_settings_link(path: &Path) -> std::io::Result<std::fs::File> {
    use std::io::ErrorKind;
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::{
        Foundation::{CloseHandle, LocalFree},
        Security::{Authorization::{GetSecurityInfo, SE_FILE_OBJECT}, *},
        Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_GENERIC_READ, FILE_SHARE_READ},
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };
    let invalid = || std::io::Error::from(ErrorKind::PermissionDenied);
    // Include real read/list access, not only READ_CONTROL/metadata access:
    // native sharing restrictions cannot pin a metadata-only open. The
    // actual reparse entry (not its target) has no write/delete sharing.
    let file = std::fs::File::options().access_mode(FILE_GENERIC_READ)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    if !state_link(&file.metadata()?) { return Err(invalid()); }
    // Inspect the *opened reparse object*, not a pathname ACL that might
    // describe the followed target. This allowlist mirrors the existing
    // trusted-data ACL policy; other mutating trustees fail closed.
    let valid = unsafe {
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(invalid());
        }
        let mut descriptor = std::ptr::null_mut();
        let allowed = (|| {
            let mut user_buffer = [0usize; 32];
            let mut length = 0;
            let (mut owner, mut dacl) = (std::ptr::null_mut(), std::ptr::null_mut());
            if GetTokenInformation(token, TokenUser, user_buffer.as_mut_ptr().cast(),
                std::mem::size_of_val(&user_buffer) as u32, &mut length) == 0
                || GetSecurityInfo(file.as_raw_handle(), SE_FILE_OBJECT,
                    OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                    &mut owner, std::ptr::null_mut(), &mut dacl, std::ptr::null_mut(), &mut descriptor) != 0
                || owner.is_null() || dacl.is_null() { return false; }
            let user = (*user_buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid;
            if EqualSid(user, owner) == 0 { return false; }
            for index in 0..(*dacl).AceCount {
                let mut ptr: *mut std::ffi::c_void = std::ptr::null_mut();
                if GetAce(dacl, u32::from(index), &mut ptr) == 0 || ptr.is_null() { return false; }
                let header = &*ptr.cast::<ACE_HEADER>();
                if header.AceType == 1 { continue; }
                if header.AceType != 0 || usize::from(header.AceSize) < std::mem::size_of::<ACCESS_ALLOWED_ACE>() {
                    return false;
                }
                let ace = ptr.cast::<ACCESS_ALLOWED_ACE>();
                if (*ace).Mask & 0x500d_0156 == 0 { continue; }
                let sid = std::ptr::addr_of_mut!((*ace).SidStart).cast();
                if EqualSid(user, sid) == 0
                    && IsWellKnownSid(sid, WinLocalSystemSid) == 0
                    && IsWellKnownSid(sid, WinBuiltinAdministratorsSid) == 0
                    && IsWellKnownSid(sid, WinCreatorOwnerRightsSid) == 0
                    && !(u32::from(header.AceFlags) & INHERIT_ONLY_ACE != 0
                        && IsWellKnownSid(sid, WinCreatorOwnerSid) != 0) { return false; }
            }
            true
        })();
        if !descriptor.is_null() { LocalFree(descriptor); }
        CloseHandle(token);
        allowed
    };
    if !valid { return Err(invalid()); }
    Ok(file)
}

fn resolve_settings_alias(parent: &Path) -> std::io::Result<(PathBuf, SettingsAlias)> {
    use std::io::ErrorKind;
    let invalid = || std::io::Error::from(ErrorKind::PermissionDenied);
    if !probe_is_safe(parent, None) || parent.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(invalid());
    }
    let mut ancestors: Vec<_> = parent.ancestors().collect();
    ancestors.reverse();
    let mut link = None;
    for entry in ancestors {
        let meta = std::fs::symlink_metadata(entry)?;
        if state_link(&meta) { link = Some(entry); break; }
        if !meta.is_dir() { return Err(invalid()); }
    }
    let link = link.ok_or_else(invalid)?;
    let link_parent = link.parent().ok_or_else(invalid)?;
    // No independently mutable ancestor or foreign-owned link parent.
    super::official_bundle::private_root(link_parent).map_err(std::io::Error::other)?;
    #[cfg(windows)]
    let pin = pin_private_settings_link(link)?;
    #[cfg(unix)]
    let id = {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::symlink_metadata(link)?;
        let uid = unsafe { libc::getuid() };
        if !m.is_symlink() || m.uid() != uid || m.nlink() != 1 || unsafe { libc::geteuid() } != uid {
            return Err(invalid());
        }
        (m.dev(), m.ino())
    };
    let raw_target = std::fs::read_link(link)?;
    // Inspect the target spelling before any canonicalization. Reject
    // remote/device paths, ambiguous '..', nested aliases and unknown reparse
    // types instead of following them to an unrelated filesystem.
    let target = if raw_target.is_absolute() { raw_target.clone() } else { link_parent.join(&raw_target) };
    if !probe_is_safe(&target, None) || target.components().any(|c| matches!(c, Component::ParentDir))
        || plain_state_chain(&target)? != target {
        return Err(invalid());
    }
    // Check the literal chain's ownership and ACLs BEFORE canonicalization;
    // a replaceable ancestor must not redirect to some unrelated private dir.
    super::official_bundle::private_root(&target).map_err(std::io::Error::other)?;
    let physical = target.canonicalize()?;
    super::official_bundle::private_root(&physical).map_err(std::io::Error::other)?;
    let relative = parent.strip_prefix(link).map_err(|_| invalid())?;
    if relative.components().any(|c| !matches!(c, Component::Normal(_))) { return Err(invalid()); }
    let resolved = physical.join(relative);
    let deepest = plain_state_chain(&resolved)?;
    super::official_bundle::private_root(&deepest).map_err(std::io::Error::other)?;
    let proof = SettingsAlias {
        link: link.to_path_buf(), raw_target, physical_target: physical, requested_parent: parent.to_path_buf(),
        #[cfg(unix)] id,
        #[cfg(windows)] _pin: pin,
    };
    proof.verify_link()?;
    Ok((resolved, proof))
}

impl SettingsAlias {
    fn verify_link(&self) -> std::io::Result<()> {
        use std::io::ErrorKind;
        let invalid = || std::io::Error::from(ErrorKind::PermissionDenied);
        super::official_bundle::private_root(self.link.parent().ok_or_else(invalid)?).map_err(std::io::Error::other)?;
        let meta = std::fs::symlink_metadata(&self.link)?;
        if !state_link(&meta) { return Err(invalid()); }
        #[cfg(unix)] {
            use std::os::unix::fs::MetadataExt;
            if (meta.dev(), meta.ino()) != self.id || meta.uid() != unsafe { libc::getuid() } || meta.nlink() != 1 {
                return Err(invalid());
            }
        }
        if std::fs::read_link(&self.link)? != self.raw_target { return Err(invalid()); }
        let target = if self.raw_target.is_absolute() { self.raw_target.clone() } else {
            self.link.parent().ok_or_else(invalid)?.join(&self.raw_target)
        };
        if !probe_is_safe(&target, None) || plain_state_chain(&target)? != target { return Err(invalid()); }
        super::official_bundle::private_root(&target).map_err(std::io::Error::other)?;
        if target.canonicalize()? != self.physical_target { return Err(invalid()); }
        Ok(())
    }
}

pub(crate) fn settings_path(requested: &Path) -> std::io::Result<SettingsPath> {
    let parent = state_parent_path(requested)?;
    let name = requested.file_name().ok_or(std::io::ErrorKind::InvalidInput)?;
    let (parent, alias) = match plain_state_chain(&parent) {
        Ok(_) => (parent, None),
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            let (resolved, proof) = resolve_settings_alias(&parent)?;
            (resolved, Some(proof))
        }
        Err(error) => return Err(error),
    };
    Ok(SettingsPath { path: parent.join(name), alias })
}

impl SettingsPath {
    pub(crate) fn path(&self) -> &Path { &self.path }

    pub(crate) fn verify(&self) -> std::io::Result<()> {
        use std::io::ErrorKind;
        let parent = private_state_parent(&self.path)?;
        if let Some(alias) = &self.alias {
            alias.verify_link()?;
            super::official_bundle::private_root(&parent).map_err(std::io::Error::other)?;
            if alias.requested_parent.canonicalize()? != parent.canonicalize()? {
                return Err(ErrorKind::PermissionDenied.into());
            }
        }
        // A file alias could name the same data from a different lock domain.
        // Permit a directory alias, not an arbitrary linked state JSON file.
        match std::fs::symlink_metadata(&self.path) {
            Ok(meta) if meta.is_file() && !state_link(&meta) => Ok(()),
            Ok(_) => Err(ErrorKind::PermissionDenied.into()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }
}

/// A lock domain is independent of the atomic JSON replacement. Windows
/// portable installations can inherit broad drive ACLs, so a filesystem
/// sidecar is not a safe lock there. Use a named kernel mutex instead: it
/// cannot be replaced by unlinking a file or changing its ACL while held.
pub(crate) struct PrivateWriteLock {
    parent: PathBuf,
    parent_id: (u64, u128),
    #[cfg(unix)]
    sidecar: PathBuf,
    #[cfg(unix)]
    sidecar_id: (u64, u128),
    #[cfg(unix)]
    _file: std::fs::File,
    #[cfg(windows)]
    mutex: windows_sys::Win32::Foundation::HANDLE,
}

impl PrivateWriteLock {
    pub(crate) fn verify(&self, path: &Path) -> std::io::Result<()> {
        let parent = private_state_parent(path)?;
        if parent.canonicalize()? != self.parent || entry_id(&self.parent)? != self.parent_id {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        #[cfg(unix)]
        if entry_id(&self.sidecar)? != self.sidecar_id || !crate::update::private_data_member(&self.sidecar) {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        Ok(())
    }
}

#[cfg(unix)]
impl Drop for PrivateWriteLock {
    fn drop(&mut self) {
        // A simultaneous fork may briefly retain this file description even
        // with CLOEXEC. Release the lock when the logical write ends, just
        // like OwnerScan, rather than waiting for the last descriptor to close.
        let _ = self._file.unlock();
    }
}

#[cfg(windows)]
impl Drop for PrivateWriteLock {
    fn drop(&mut self) {
        use windows_sys::Win32::{Foundation::CloseHandle, System::Threading::ReleaseMutex};
        // SAFETY: this guard owns a live mutex acquired on this thread.
        unsafe { ReleaseMutex(self.mutex); CloseHandle(self.mutex); }
    }
}

#[cfg(windows)]
fn mutex_owned_by_user(mutex: windows_sys::Win32::Foundation::HANDLE) -> bool {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, LocalFree},
        Security::{Authorization::{GetSecurityInfo, SE_KERNEL_OBJECT}, *,},
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };
    // SAFETY: the token and security descriptor remain live during SID comparison.
    unsafe {
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let mut user_buffer = [0usize; 32];
        let mut length = 0;
        let mut owner = std::ptr::null_mut();
        let mut descriptor = std::ptr::null_mut();
        let valid = GetTokenInformation(token, TokenUser, user_buffer.as_mut_ptr().cast(),
            std::mem::size_of_val(&user_buffer) as u32, &mut length) != 0
            && GetSecurityInfo(mutex, SE_KERNEL_OBJECT, OWNER_SECURITY_INFORMATION,
                &mut owner, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), &mut descriptor) == 0
            && !owner.is_null()
            && EqualSid(owner, (*user_buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid) != 0;
        if !descriptor.is_null() { LocalFree(descriptor); }
        CloseHandle(token);
        valid
    }
}

pub(crate) fn private_write_lock(path: &Path) -> std::io::Result<PrivateWriteLock> {
    use std::io::ErrorKind;
    let parent = state_parent_path(path)?;
    let existing = plain_state_chain(&parent)?;
    #[cfg(not(windows))]
    super::official_bundle::private_root(&existing).map_err(std::io::Error::other)?;
    let _ = existing;
    crate::update::create_private_dirs(&parent)?;
    let parent = private_state_parent(path)?.canonicalize()?;
    let parent_id = entry_id(&parent)?;
    let sidecar_name = path.file_name().ok_or(ErrorKind::InvalidInput)?;
    #[cfg(windows)]
    {
        use windows_sys::Win32::{
            Foundation::{CloseHandle, WAIT_ABANDONED_0, WAIT_OBJECT_0, WAIT_TIMEOUT},
            System::Threading::{CreateMutexW, WaitForSingleObject},
        };
        // Basenames are generated ASCII settings/storage IDs. Native identity
        // merges case/spelling aliases of the same physical parent, without
        // globally folding distinct case-sensitive directories.
        let name = sidecar_name.to_str().ok_or(ErrorKind::InvalidInput)?;
        let material = format!("{:016x}:{:032x}:{}", parent_id.0, parent_id.1, name.to_ascii_lowercase());
        let hash = ring::digest::digest(&ring::digest::SHA256, material.as_bytes());
        let name: String = hash.as_ref().iter().map(|b| format!("{b:02x}")).collect();
        let wide: Vec<u16> = format!(r"Global\RustCode.State.{name}").encode_utf16().chain([0]).collect();
        // SAFETY: NUL-terminated name, default security attributes, no initial ownership.
        let mutex = unsafe { CreateMutexW(std::ptr::null(), 0, wide.as_ptr()) };
        if mutex.is_null() { return Err(std::io::Error::last_os_error()); }
        if !mutex_owned_by_user(mutex) {
            // Reject a foreign precreated object, even if its DACL allowed us to open it.
            unsafe { CloseHandle(mutex); }
            return Err(ErrorKind::PermissionDenied.into());
        }
        // SAFETY: live kernel mutex. Acquisition is nonblocking; WAIT_ABANDONED
        // is ownership after a previous process died, and JSON writes are atomic.
        let result = unsafe { WaitForSingleObject(mutex, 0) };
        if result != WAIT_OBJECT_0 && result != WAIT_ABANDONED_0 {
            let err = if result == WAIT_TIMEOUT { std::io::Error::from(ErrorKind::WouldBlock) }
                else { std::io::Error::last_os_error() };
            unsafe { CloseHandle(mutex); }
            return Err(err);
        }
        let guard = PrivateWriteLock { parent, parent_id, mutex };
        guard.verify(path)?;
        Ok(guard)
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, MetadataExt};
        let sidecar = parent.join(sidecar_name);
        let file = std::fs::File::options().read(true).write(true).create(true).truncate(false)
            .mode(0o600).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(&sidecar)?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.len() != 0 || meta.nlink() != 1
            || !crate::update::private_data_member(&sidecar) {
            return Err(ErrorKind::PermissionDenied.into());
        }
        let sidecar_id = (meta.dev(), u128::from(meta.ino()));
        file.try_lock().map_err(std::io::Error::other)?;
        let guard = PrivateWriteLock { parent, parent_id, sidecar, sidecar_id, _file: file };
        guard.verify(path)?;
        Ok(guard)
    }
    #[cfg(not(any(windows, unix)))]
    { let _ = (parent, parent_id, sidecar_name); Err(ErrorKind::Unsupported.into()) }
}

#[cfg(windows)]
fn folded(path: &Path) -> Vec<String> {
    path.components()
        .map(|c| {
            // "\\?\C:" と "C:"、"\\?\UNC\h\s" と "\\h\s" は同じ場所。
            let text = match c {
                Component::Prefix(p) => match p.kind() {
                    Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => format!("{}:", char::from(letter)),
                    Prefix::UNC(host, share) | Prefix::VerbatimUNC(host, share) => {
                        format!(r"\\{}\{}", host.to_string_lossy(), share.to_string_lossy())
                    }
                    _ => c.as_os_str().to_string_lossy().into_owned(),
                },
                _ => c.as_os_str().to_string_lossy().into_owned(),
            };
            text.to_lowercase()
        })
        .collect()
}

/// 両方とも実際の場所に直す。Linux では大小文字と非 UTF-8 の名前を区別する。
pub(crate) fn inside(path: &Path, dir: &Path) -> bool {
    #[cfg(windows)]
    return folded(path).starts_with(&folded(dir));
    #[cfg(target_os = "macos")]
    return path.starts_with(dir) || macos_inside(path, dir);
    #[cfg(not(any(windows, target_os = "macos")))]
    return path.starts_with(dir);
}

fn same(path: &Path, other: &Path) -> bool {
    #[cfg(windows)]
    return folded(path) == folded(other);
    #[cfg(target_os = "macos")]
    return path == other || macos_same(path, other);
    #[cfg(not(any(windows, target_os = "macos")))]
    return path == other;
}

// APFS volumes can be case-sensitive or case-insensitive. Compare native directory
// identity instead of widening permissions by lowercasing paths on every volume.
#[cfg(target_os = "macos")]
fn macos_same(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (a.symlink_metadata(), b.symlink_metadata()) {
        (Ok(a), Ok(b)) => !a.file_type().is_symlink() && !b.file_type().is_symlink()
            && a.dev() == b.dev() && a.ino() == b.ino(),
        _ => false,
    }
}

#[cfg(target_os = "macos")]
fn macos_inside(path: &Path, dir: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(root) = dir.symlink_metadata() else { return false };
    if !root.is_dir() { return false; }
    path.ancestors().any(|ancestor| ancestor.symlink_metadata().is_ok_and(|m|
        m.is_dir() && root.dev() == m.dev() && root.ino() == m.ino()))
}

fn relative_workspace_spelling(path: &Path, root: &Path) -> Option<PathBuf> {
    if let Ok(relative) = path.strip_prefix(root) {
        return Some(relative.to_path_buf());
    }
    #[cfg(windows)]
    {
        let mut path_parts = path.components();
        let mut root_parts = root.components();
        let (Component::Prefix(path_prefix), Component::Prefix(root_prefix)) = (path_parts.next()?, root_parts.next()?) else { return None };
        let same_prefix = match (path_prefix.kind(), root_prefix.kind()) {
            (Prefix::Disk(a) | Prefix::VerbatimDisk(a), Prefix::Disk(b) | Prefix::VerbatimDisk(b)) => a.eq_ignore_ascii_case(&b),
            (Prefix::UNC(a, b) | Prefix::VerbatimUNC(a, b), Prefix::UNC(c, d) | Prefix::VerbatimUNC(c, d)) =>
                a.eq_ignore_ascii_case(c) && b.eq_ignore_ascii_case(d),
            _ => false,
        };
        if !same_prefix { return None; }
        for component in root_parts {
            if path_parts.next()? != component { return None; }
        }
        Some(path_parts.collect())
    }
    #[cfg(not(windows))]
    None
}

/// `root` の中の場所にする。相対パスは `root` が基準。外に出る場合は失敗する。
pub(crate) fn within(root: &Path, path: &str) -> Result<PathBuf, &'static str> {
    let selected_root = root;
    let root = root.canonicalize().map_err(|_| crate::i18n::mark("Cannot resolve the folder"))?;
    let path = Path::new(path);
    let full = if path.is_absolute() {
        // The already opened mapped-drive/UNC (or Unix alias) is allowed, not
        // any other network location. Map its exact spelling without probing
        // the leaf; real_path and the final containment check still apply.
        relative_workspace_spelling(path, selected_root)
            .or_else(|| relative_workspace_spelling(path, &root))
            .map_or_else(|| path.to_path_buf(), |relative| root.join(relative))
    } else if path.components().any(|c| matches!(c, Component::Prefix(_) | Component::RootDir)) {
        return Err(crate::i18n::mark("Specify a relative or absolute path"));
    } else {
        root.join(path)
    };
    // ネットワークの場所は、調べるだけで外部に接続してしまう。
    if !is_local(&full) && !full.starts_with(&root) {
        return Err(crate::i18n::mark("Network and device paths cannot be used"));
    }
    if on_other_network_drive(&full, Some(&root)) {
        return Err(crate::i18n::mark("Network drive paths cannot be used"));
    }
    let real = real_path(&full)?;
    #[cfg(not(windows))]
    if !is_local(&real) {
        return Err(crate::i18n::mark("Network and device paths cannot be used"));
    }
    if !inside(&real, &root) {
        return Err(crate::i18n::mark("Locations outside the open folder cannot be used"));
    }
    Ok(real)
}

/// 実行ファイルや起動用のファイルの拡張子。置き換えられると、次の起動や実行で動いてしまう。
const PROGRAM_EXTENSIONS: [&str; 15] = [
    "exe", "dll", "bat", "cmd", "com", "ps1", "vbs", "vbe", "js", "jse", "wsf", "lnk", "msi", "scr", "pif",
];

/// RustCode 自身の実行ファイルと、その置き場(起動用の .bat など)。
#[derive(Default)]
struct Program {
    exe: Option<PathBuf>,
    dirs: Vec<PathBuf>,
    #[cfg(target_os = "macos")]
    bundle: Option<PathBuf>,
}

impl Program {
    /// 起動してからは変わらないので、一度だけ調べる。
    fn get() -> &'static Self {
        static PROGRAM: std::sync::OnceLock<Program> = std::sync::OnceLock::new();
        PROGRAM.get_or_init(Self::find)
    }

    fn find() -> Self {
        let real = |path: PathBuf| {
            let path = std::path::absolute(path).ok()?;
            Some(real_path(&path).unwrap_or(path))
        };
        let exe = std::env::current_exe().ok().and_then(real);
        let root = real(crate::paths::app_root());
        let dirs: Vec<_> = exe.iter().filter_map(|e| e.parent().map(Path::to_path_buf)).chain(root).collect();
        #[cfg(target_os = "macos")]
        let (dirs, bundle) = {
            let bundle = exe.as_deref().and_then(crate::platform::paths::macos::bundle_root).map(Path::to_path_buf);
            let mut dirs = dirs;
            dirs.extend(bundle.iter().cloned());
            (dirs, bundle)
        };
        Self { exe, dirs, #[cfg(target_os = "macos")] bundle }
    }

    fn contains(&self, real: &Path) -> bool {
        #[cfg(target_os = "macos")]
        if self.bundle.as_deref().is_some_and(|bundle| inside(real, bundle)) {
            return true;
        }
        if self.exe.as_deref().is_some_and(|exe| same(exe, real)) {
            return true;
        }
        if !real.parent().is_some_and(|dir| self.dirs.iter().any(|d| same(d, dir))) {
            return false;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if real.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0) {
                return true;
            }
        }
        real.extension()
            .is_some_and(|e| PROGRAM_EXTENSIONS.iter().any(|known| e.eq_ignore_ascii_case(known)))
    }
}

/// 実際の場所に直した、守る場所。プラグインを読み込むときに一度だけ作り、書き込みの確認のたびに使う
/// (プラグインが多いと、毎回作るには重い)。
pub(crate) struct Protected {
    private: Vec<PathBuf>,
    bundled: Vec<PathBuf>,
    /// プラグインのフォルダーと、リンクの先にある各プラグインのフォルダー。
    /// プラグインのフォルダーの直下にある普通のフォルダーは、プラグインのフォルダーに含まれる。
    plugins: Vec<PathBuf>,
}

fn resolved(path: &Path) -> Option<PathBuf> {
    let path = std::path::absolute(path).ok()?;
    Some(real_path(&path).unwrap_or(path))
}

impl Protected {
    pub(crate) fn resolve(
        private_dirs: &[&Path], plugins_dir: &Path, folders: &[PathBuf], bundled_dirs: &[PathBuf],
    ) -> Self {
        let linked = |folder: &&PathBuf| {
            // フォルダー自体がリンクなら、実体は別の場所にある。
            let ordinary = folder.parent() == Some(plugins_dir)
                && folder.symlink_metadata().is_ok_and(|m| !m.file_type().is_symlink());
            !ordinary
        };
        let plugins = std::iter::once(plugins_dir)
            .chain(folders.iter().filter(linked).map(PathBuf::as_path))
            .filter(|p| !p.as_os_str().is_empty())
            .filter_map(resolved)
            .collect();
        let private = private_dirs.iter().copied().filter(|p| !p.as_os_str().is_empty()).filter_map(resolved).collect();
        let bundled = bundled_dirs.iter().map(PathBuf::as_path).filter_map(resolved).collect();
        Self { private, bundled, plugins }
    }
}

pub(crate) struct PathGuard {
    protected: std::rc::Rc<Protected>,
    own: Option<PathBuf>,
    program: &'static Program,
}

impl PathGuard {
    /// 毎回すべてを調べ直す(テスト用。ふだんは `with` に、読み込み時に作った `Protected` を渡す)。
    #[cfg(test)]
    pub(crate) fn new(data_dir: &Path, plugins_dir: &Path, folders: &[PathBuf], own: &Path) -> Self {
        Self::with(std::rc::Rc::new(Protected::resolve(&[data_dir], plugins_dir, folders, &[])), own)
    }

    pub(crate) fn with(protected: std::rc::Rc<Protected>, own: &Path) -> Self {
        let own = (!own.as_os_str().is_empty()).then(|| resolved(own)).flatten();
        Self { protected, own, program: Program::get() }
    }

    fn check(&self, real: &Path) -> Result<(), &'static str> {
        let Protected { private, bundled, plugins } = &*self.protected;
        if private.iter().any(|dir| inside(real, dir)) {
            return Err(crate::i18n::mark("Plugins cannot change the RustCode settings folder"));
        }
        if bundled.iter().any(|dir| inside(real, dir)) {
            return Err(crate::i18n::mark("Plugins cannot change the folders of other plugins"));
        }
        #[cfg(not(windows))]
        if !is_local(real) {
            return Err(crate::i18n::mark("Cannot write to network or device paths"));
        }
        // リンクで、プラグインのフォルダーが別のプラグインのフォルダーの中に実体を持つことがある。
        // いちばん内側のフォルダーで決める(外側のプラグインが、内側のプラグインを書き換えられない)。
        let innermost = plugins
            .iter()
            .chain(&self.own)
            .filter(|dir| inside(real, dir))
            .max_by_key(|dir| dir.components().count());
        if let Some(dir) = innermost
            && !self.own.as_deref().is_some_and(|own| same(own, dir))
        {
            return Err(crate::i18n::mark("Plugins cannot change the folders of other plugins"));
        }
        if self.program.contains(real) {
            return Err(crate::i18n::mark("Plugins cannot change RustCode's executable or startup files"));
        }
        // git のフックを置くと、利用者の操作でプログラムが動いてしまう。
        if real.components().any(|c| c.as_os_str().eq_ignore_ascii_case(".git")) {
            return Err(crate::i18n::mark("Plugins cannot change the inside of a .git folder"));
        }
        Ok(())
    }


    /// RustCode の設定フォルダー(ほかのプラグインの保存領域や設定の値がある)。読み取りも許さない。
    pub(crate) fn private_dirs(&self) -> Vec<PathBuf> {
        #[cfg(windows)]
        return self.protected.private.clone();
        #[cfg(not(windows))]
        return self.protected.private.iter().cloned().chain(["/dev", "/proc", "/sys"].map(PathBuf::from)).collect();
    }

    /// 読んでよいファイルか。設定フォルダーの中(ほかのプラグインの保存領域や設定の値、API キーなどの
    /// 入力を含む)は、開いているフォルダーに含まれていても、`workspace.read` や `fs` で読ませない。
    pub(crate) fn readable(&self, path: &Path) -> Result<(), &'static str> {
        // 実際の場所に直して(リンクや短い名前を解いて)比べる。
        let path = std::path::absolute(path).map_err(|_| crate::i18n::mark("Cannot resolve the path"))?;
        #[cfg(not(windows))]
        if !is_local(&path) {
            return Err(crate::i18n::mark("Network and device paths cannot be used"));
        }
        let real = real_path(&path)?;
        #[cfg(not(windows))]
        if !is_local(&real)
            || real.metadata().is_ok_and(|meta| !meta.is_dir() && !meta.is_file())
        {
            return Err(crate::i18n::mark("Network and device paths cannot be used"));
        }
        if self.protected.private.iter().any(|dir| inside(&real, dir)) {
            return Err(crate::i18n::mark("Plugins cannot read the RustCode settings folder"));
        }
        Ok(())
    }

    /// 作成・書き込みをしてよい場所なら、実際の場所を返す。操作には戻り値を使う。
    pub(crate) fn writable(&self, path: &Path) -> Result<PathBuf, &'static str> {
        if !is_local(path) {
            return Err(crate::i18n::mark("Cannot write to network or device paths"));
        }
        let real = real_path(path)?;
        if !is_local(&real) {
            return Err(crate::i18n::mark("Cannot write to network or device paths"));
        }
        self.check(&real)?;
        Ok(real)
    }

    /// 削除や名前の変更をしてよい場所。守る対象を中に含むフォルダーも拒む。
    /// リンクは、リンク自体ではなく行き先で判定する。
    pub(crate) fn removable(&self, path: &Path) -> Result<PathBuf, &'static str> {
        let real = self.writable(path)?;
        let mut protected = self.protected.private.iter().chain(&self.protected.bundled);
        let mut plugins = self.protected.plugins.iter();
        let own = self.own.as_deref();
        // RustCode の実行ファイルや起動用のファイルがあるフォルダーも、中に含めて消させない。
        let program = self.program.dirs.iter().any(|dir| inside(dir, &real));
        if program
            || protected.any(|dir| inside(dir, &real))
            || plugins.any(|dir| inside(dir, &real) && !own.is_some_and(|own| same(own, dir)))
        {
            return Err(crate::i18n::mark("Folders that contain RustCode or plugins cannot be deleted or moved"));
        }
        // リポジトリのフォルダーごと消すと、`.git` の中も消える。調べるのは直下だけ
        // (深くまでたどると、UI スレッドが止まり、依存物の中の `.git` で普通の削除もできなくなる)。
        if real.join(".git").symlink_metadata().is_ok() {
            return Err(crate::i18n::mark("Plugins cannot change the inside of a .git folder"));
        }
        Ok(real)
    }

    /// 開いている本文をプラグインが書き換えてよいか。ネットワーク上のファイルも編集できる。
    pub(crate) fn editable(&self, path: &Path) -> Result<(), &'static str> {
        let Ok(path) = std::path::absolute(path) else { return Err(crate::i18n::mark("Cannot resolve the path")) };
        let real = real_path(&path)?;
        // ネットワーク上でも、`.git` の中やプラグインのフォルダーは、同じように守る。
        self.check(&real)?;
        if is_local(&real) {
            return Ok(());
        }
        // 共有名からは実際の場所が分からないので、目印のファイルでも判定する。
        #[cfg(windows)]
        if real.ancestors().skip(1).any(|dir| MARKERS.iter().any(|m| dir.join(m).is_file())) {
            return Err(crate::i18n::mark("Plugins cannot change the RustCode settings folder"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod state_lock_tests {
    use super::*;

    #[test]
    fn independent_threads_contend_for_one_state_lock() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json.write-lock");
        let lock = private_write_lock(&path).unwrap();
        let other = path.clone();
        // Mutexes are reentrant on Windows, hence the independent thread.
        assert!(std::thread::spawn(move || private_write_lock(&other).is_err()).join().unwrap());
        lock.verify(&path).unwrap();
        drop(lock);
        assert!(private_write_lock(&path).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn write_lock_releases_at_end_of_scope_even_with_inherited_descriptor() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json.write-lock");
        let first = private_write_lock(&path).unwrap();
        let inherited = first._file.try_clone().unwrap();
        assert!(private_write_lock(&path).is_err());
        drop(first);
        let second = private_write_lock(&path).expect("completed write retained its lock");
        assert!(private_write_lock(&path).is_err());
        drop(inherited);
        assert!(private_write_lock(&path).is_err());
        drop(second);
        assert!(private_write_lock(&path).is_ok());
    }

    #[cfg(windows)]
    #[test]
    fn settings_alias_pin_acl_and_physical_lock_domain() {
        let home = std::env::home_dir().unwrap();
        let temp = tempfile::tempdir_in(&home).unwrap();
        let physical = temp.path().join("physical");
        std::fs::create_dir(&physical).unwrap();
        let make_junction = |link: &Path| {
            let made = std::process::Command::new("cmd").args(["/C", "mklink", "/J"])
                .arg(link).arg(&physical).output().unwrap();
            assert!(made.status.success(), "junction fixture {made:?}");
        };
        let alias = temp.path().join("alias");
        make_junction(&alias);
        // Success proves actual User SID ownership and restrictive link ACL,
        // rather than only inspecting the target's ACL.
        let resolved = settings_path(&alias.join("settings.json")).unwrap();
        assert_eq!(resolved.path().parent(), Some(physical.canonicalize().unwrap().as_path()));
        let lock = private_write_lock(&resolved.path().with_extension("json.write-lock")).unwrap();
        resolved.verify().unwrap();
        lock.verify(resolved.path()).unwrap();
        let other = physical.join("settings.json.write-lock");
        assert!(std::thread::spawn(move || private_write_lock(&other).is_err()).join().unwrap());
        // A live, reduced-sharing reparse handle must prevent retargeting by
        // removal. This touches only our junction inside the private fixture.
        assert!(std::fs::remove_dir(&alias).is_err());
        drop(lock);
        drop(resolved);
        std::fs::remove_dir(&alias).unwrap();
        assert!(physical.is_dir());

        let broad = temp.path().join("broad");
        make_junction(&broad);
        let icacls = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32/icacls.exe");
        // /L applies only to this fixture's reparse entry; the private
        // target remains unchanged. Everyone gets write access only here.
        let grant = std::process::Command::new(icacls).arg(&broad)
            .args(["/grant", "*S-1-1-0:(W)", "/L"]).output().unwrap();
        assert!(grant.status.success(), "ACL fixture {grant:?}");
        assert!(super::super::official_bundle::private_root(&physical.canonicalize().unwrap()).is_ok());
        let denied_by_link_acl = pin_private_settings_link(&broad).is_err();
        let denied_by_resolver = settings_path(&broad.join("settings.json")).is_err();
        std::fs::remove_dir(&broad).unwrap();
        assert!(denied_by_link_acl && denied_by_resolver, "wide ACL on the link must not be accepted");
    }

    #[test]
    fn verified_children_refuse_outside_and_links_without_following() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("workspace");
        std::fs::create_dir(&root).unwrap();
        let child = root.join("file");
        std::fs::write(&child, "normal").unwrap();
        assert!(verified_under(&root, &child).is_ok());
        assert!(verified_under(&root, &root.join("../outside")).is_err());
        assert!(verified_under(&root, &dir.path().join("outside")).is_err());
        #[cfg(unix)] {
            std::os::unix::fs::symlink(dir.path(), root.join("link")).unwrap();
            assert!(verified_under(&root, &root.join("link")).is_err());
            assert!(verified_under(&root, &root.join("link/outside")).is_err());
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn verbatim_and_plain_spellings_are_the_same_place() {
        assert!(inside(Path::new(r"\\?\C:\Data\x"), Path::new(r"c:\data")));
        assert!(inside(Path::new(r"\\h\s\a"), Path::new(r"\\?\UNC\H\S")));
        assert!(!inside(Path::new(r"D:\data\x"), Path::new(r"C:\data")));
    }
}

#[cfg(all(test, target_os = "macos"))]
mod macos_tests {
    use super::*;

    #[test]
    fn path_identity_respects_the_actual_volume_case_rules() {
        let temp = crate::paths::TempDir::new("mac-case");
        let root = temp.0.join("Private");
        std::fs::create_dir(&root).unwrap();
        let alias = temp.0.join("PRIVATE");
        // Only admit a spelling variant if this particular volume resolves it.
        assert_eq!(inside(&alias.join("new.txt"), &root), alias.is_dir());
        assert_eq!(same(&alias, &root), alias.is_dir());
        assert!(!is_local(Path::new("/DEV/null")));
        assert!(!inside(&temp.0.join("Other"), &root));
    }
}

#[cfg(all(test, target_os = "linux"))]
mod linux_tests {
    use super::*;

    #[test]
    fn plugin_roots_have_distinct_access_and_unix_names() {
        let temp = crate::paths::TempDir::with_plugins();
        let config = temp.0.join("Config");
        let workspace = temp.0.join("Workspace");
        let own = temp.plugins().join("Me");
        let other = temp.plugins().join("Other");
        let bundled = temp.0.join("bundled");
        for dir in [&config, &workspace, &own, &other, &bundled] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let data = temp.data();
        let protected = Protected::resolve(&[&data, &config], &temp.plugins(), &[own.clone(), other.clone()], std::slice::from_ref(&bundled));
        let guard = PathGuard::with(std::rc::Rc::new(protected), &own);
        assert!(guard.writable(&own.join("notes.txt")).is_ok());
        assert!(guard.writable(&other.join("notes.txt")).is_err());
        assert!(guard.writable(&bundled.join("readme.txt")).is_err());
        assert!(guard.readable(&config.join("preferences.json")).is_err());
        assert!(guard.readable(&data.join("saved.json")).is_err());
        assert!(guard.removable(&temp.0).is_err());
        assert!(guard.writable(&workspace.join("notes.txt")).is_ok());
        assert!(!inside(&workspace, &temp.0.join("workspace")));
    }
}

#[cfg(all(test, windows))]
#[test]
fn review_plugin_a3_5_network_workspace_prefix_spelling_is_lexical_and_bounded() {
    for (root, path) in [
        (r"Z:\proj", r"\\?\Z:\proj\a.txt"),
        (r"\\server\share\proj", r"\\?\UNC\server\share\proj\a.txt"),
        (r"\\?\UNC\server\share\proj", r"\\server\share\proj\a.txt"),
    ] {
        assert_eq!(relative_workspace_spelling(Path::new(path), Path::new(root)), Some(PathBuf::from("a.txt")));
    }
    for path in [r"\\server\other\proj\a.txt", r"\\server\share\another\a.txt", r"\\?\GLOBALROOT\Device\a.txt"] {
        assert!(relative_workspace_spelling(Path::new(path), Path::new(r"\\server\share\proj")).is_none());
    }
}
