//! Revalidate ordinary Windows files using open handles before replacing by path.
use std::{fs::{File, OpenOptions}, io::{self, Seek}, os::windows::{fs::OpenOptionsExt, io::AsRawHandle}, path::Path};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_BASIC_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FILE_INFO_BY_HANDLE_CLASS,
    FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_STANDARD_INFO,
    FileBasicInfo, FileIdInfo, FileStandardInfo,
    GetFileInformationByHandleEx, GetFileInformationByHandle,
    GetVolumeInformationByHandleW, GetFinalPathNameByHandleW, GetDriveTypeW,
    BY_HANDLE_FILE_INFORMATION, FILE_NAME_OPENED, VOLUME_NAME_DOS,
};

fn changed() -> io::Error { io::Error::other(crate::i18n::t("The file changed during save").into_owned()) }

// Safety: T must be the native output structure documented for kind.
unsafe fn info<T: Default>(file: &File, kind: FILE_INFO_BY_HANDLE_CLASS) -> io::Result<T> {
    let mut result = T::default();
    // SAFETY: the file handle is live and the caller uses the matching native structure.
    if unsafe { GetFileInformationByHandleEx(file.as_raw_handle(), kind, (&mut result as *mut T).cast(), std::mem::size_of::<T>() as u32) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(result)
}

#[derive(PartialEq, Eq)]
enum FileIdentity {
    Native { volume: u64, id: [u8; 16] },
    // The FAT index is only useful while the original descriptor remains open.
    // Its directory-entry offset may be reused and may change after renames.
    // Include the exact opened native name so an original moved elsewhere
    // cannot masquerade as a new entry at the old name.
    Fat32 { volume: u32, index: u64, opened: Vec<u16> },
}
impl FileIdentity {
    fn is_fat32(&self) -> bool { matches!(self, Self::Fat32 { .. }) }
}

fn fat32_opened_path(file: &File) -> io::Result<Vec<u16>> {
    let mut buf = vec![0u16; 512];
    loop {
        // SAFETY: a live descriptor and writable UTF-16 buffer.
        let count = unsafe { GetFinalPathNameByHandleW(file.as_raw_handle(), buf.as_mut_ptr(),
            buf.len() as u32, FILE_NAME_OPENED | VOLUME_NAME_DOS) } as usize;
        if count == 0 { return Err(io::Error::last_os_error()); }
        if count > 32768 { return Err(changed()); }
        if count < buf.len() {
            buf.truncate(count);
            break;
        }
        buf.resize(count + 1, 0);
    }
    // No UNC path, device namespace, mapped network volume or virtual
    // filesystem may enter the legacy identity branch. Only local lettered
    // FAT32 removable/fixed volumes are intentionally supported.
    if buf.len() < 8 || !buf.starts_with(&[92, 92, 63, 92])
        || !(65..=90).contains(&buf[4]) && !(97..=122).contains(&buf[4])
        || buf[5..7] != [58, 92] || buf.contains(&0)
    { return Err(changed()); }
    let root = [buf[4], 58, 92, 0];
    // SAFETY: terminated drive root.
    if !matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3) {
        return Err(changed());
    }
    Ok(buf)
}

fn legacy_fat32_identity(file: &File, basic: &FILE_BASIC_INFO, standard: &FILE_STANDARD_INFO) -> io::Result<FileIdentity> {
    let opened = fat32_opened_path(file)?;
    let mut fs_name = [0u16; 32];
    let mut volume = 0u32;
    // SAFETY: the live descriptor names the actual volume; only the requested
    // output buffers are supplied, with matching lengths.
    if unsafe { GetVolumeInformationByHandleW(file.as_raw_handle(), std::ptr::null_mut(),
        0, &mut volume, std::ptr::null_mut(), std::ptr::null_mut(), fs_name.as_mut_ptr(),
        fs_name.len() as u32) } == 0 { return Err(io::Error::last_os_error()); }
    if fs_name[..6] != [70, 65, 84, 51, 50, 0] || volume == 0 { return Err(changed()); }

    let mut legacy = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: matches the documented native output structure.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut legacy) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let join = |hi: u32, lo: u32| (u64::from(hi) << 32) | u64::from(lo);
    let index = join(legacy.nFileIndexHigh, legacy.nFileIndexLow);
    let created = join(legacy.ftCreationTime.dwHighDateTime, legacy.ftCreationTime.dwLowDateTime);
    let written = join(legacy.ftLastWriteTime.dwHighDateTime, legacy.ftLastWriteTime.dwLowDateTime);
    // Independently check the legacy information against the extended basic
    // and standard metadata. FAT32 cannot have regular-file hard links.
    if index == 0 || legacy.dwVolumeSerialNumber != volume
        || legacy.nNumberOfLinks != 1 || standard.NumberOfLinks != 1
        || i64::try_from(join(legacy.nFileSizeHigh, legacy.nFileSizeLow)).ok() != Some(standard.EndOfFile)
        || legacy.dwFileAttributes != basic.FileAttributes
        || i64::try_from(created).ok() != Some(basic.CreationTime)
        || i64::try_from(written).ok() != Some(basic.LastWriteTime)
    { return Err(changed()); }
    Ok(FileIdentity::Fat32 { volume, index, opened })
}

#[derive(PartialEq, Eq)]
struct Snapshot {
    identity: FileIdentity,
    size: i64,
    created: i64,
    written: i64,
    changed: i64,
    attributes: u32,
    links: u32,
}
impl Snapshot {
    fn read(file: &File) -> io::Result<Self> {
        // SAFETY: each information class is paired with its exact native C output type.
        let id: io::Result<FILE_ID_INFO> = unsafe { info(file, FileIdInfo) };
        let basic: FILE_BASIC_INFO = unsafe { info(file, FileBasicInfo)? };
        let standard: FILE_STANDARD_INFO = unsafe { info(file, FileStandardInfo)? };
        if standard.DeletePending || standard.Directory || standard.EndOfFile < 0
            || basic.FileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return Err(changed());
        }
        if basic.FileAttributes & FILE_ATTRIBUTE_READONLY != 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let identity = match id {
            Ok(id) if id.FileId.Identifier != [0; 16] => FileIdentity::Native {
                volume: id.VolumeSerialNumber, id: id.FileId.Identifier,
            },
            Ok(_) => return Err(changed()),
            // Native FAT32 actually returns ERROR_INVALID_PARAMETER for
            // FileIdInfo. No fallback for other errors, zero native IDs or
            // filesystem types not independently proved above.
            Err(e) if e.raw_os_error() == Some(87) => legacy_fat32_identity(file, &basic, &standard)?,
            Err(e) => return Err(e),
        };
        Ok(Self { identity, size: standard.EndOfFile, created: basic.CreationTime,
            written: basic.LastWriteTime, changed: basic.ChangeTime,
            attributes: basic.FileAttributes, links: standard.NumberOfLinks })
    }
    fn same_file(&self, other: &Self) -> bool { self.identity == other.identity }
}

fn open(path: &Path) -> io::Result<File> {
    // Metadata-only access; share all three operations explicitly so ReplaceFileW and
    // independent writers are not blocked while the original descriptor is held.
    OpenOptions::new().access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(path)
}

// FAT32 lacks useful change timestamps and uses coarse write times. A held
// read descriptor denying shared writes both protects the staged snapshot and
// still permits Windows ReplaceFileW to rename the original to the backup.
// Read-only access and FILE_SHARE_DELETE are deliberate: no truncation and no
// replacing fallback. Native FAT32 testing confirmed this combination.
fn protect_fat32(path: &Path) -> io::Result<File> {
    OpenOptions::new().read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(path)
}

fn fat32_digest(file: &File, limit: u64) -> io::Result<[u8; 32]> {
    let mut reader = file;
    reader.rewind()?;
    super::bounded_content_digest(reader, limit)
}

pub(super) struct SaveTarget {
    handle: File,
    initial: Snapshot,
    fat32_content: Option<([u8; 32], u64)>,
}
impl SaveTarget {
    pub(super) fn open(path: &Path, content_limit: u64) -> io::Result<Self> {
        let handle = open(path)?;
        let initial = Snapshot::read(&handle)?;
        if initial.identity.is_fat32() {
            let held = protect_fat32(path)?;
            if initial != Snapshot::read(&held)? { return Err(changed()); }
            let digest = fat32_digest(&held, content_limit)?;
            if initial != Snapshot::read(&held)? || initial != Snapshot::read(&handle)?
                || initial != Snapshot::read(&open(path)?)? { return Err(changed()); }
            return Ok(Self { handle: held, initial, fat32_content: Some((digest, content_limit)) });
        }
        if !initial.same_file(&Snapshot::read(&open(path)?)?) { return Err(changed()); }
        Ok(Self { handle, initial, fat32_content: None })
    }

    pub(super) fn verify(&self, requested: &Path, path: &Path) -> io::Result<()> {
        if requested.canonicalize()? != path || self.initial != Snapshot::read(&open(path)?)?
            || self.initial != Snapshot::read(&self.handle)? { return Err(changed()); }
        if let Some((digest, limit)) = self.fat32_content {
            // Directory-entry indices alone are not stable across replacement.
            // Read the exact visible entry as well as the continuously held
            // original, and revalidate both before any name-based replacement.
            let visible = protect_fat32(path)?;
            if self.initial != Snapshot::read(&visible)?
                || fat32_digest(&self.handle, limit)? != digest || fat32_digest(&visible, limit)? != digest
                || self.initial != Snapshot::read(&self.handle)?
                || self.initial != Snapshot::read(&visible)?
                || requested.canonicalize()? != path
                || self.initial != Snapshot::read(&open(path)?)?
            { return Err(changed()); }
        }
        Ok(())
    }
}

// Optional read-only identity, including change time where available. Unsupported
// filesystems still open using the previous length/mtime checks; saving retains
// its independent strict Snapshot guard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReadIdentity {
    volume: u64,
    id: [u8; 16],
    changed: Option<i64>,
}

pub(crate) fn read_identity(file: &File) -> Option<ReadIdentity> {
    // SAFETY: the information classes match the native output types.
    let id: FILE_ID_INFO = unsafe { info(file, FileIdInfo).ok()? };
    if id.FileId.Identifier == [0; 16] { return None; }
    let basic: Option<FILE_BASIC_INFO> = unsafe { info(file, FileBasicInfo).ok() };
    Some(ReadIdentity { volume: id.VolumeSerialNumber, id: id.FileId.Identifier,
        changed: basic.map(|info| info.ChangeTime) })
}

#[derive(PartialEq, Eq)]
pub(super) struct RecoveryIdentity {
    volume: u64,
    id: [u8; 16],
    created: i64,
    attributes: u32,
}
impl RecoveryIdentity {
    pub(super) fn read(file: &File) -> io::Result<Self> {
        let snapshot = Snapshot::read(file)?;
        if snapshot.links != 1 { return Err(changed()); }
        // Do not remember legacy IDs between saves. FAT directory-entry
        // indices can be reused after the original descriptor is closed.
        let FileIdentity::Native { volume, id } = snapshot.identity else { return Err(changed()); };
        Ok(Self { volume, id, created: snapshot.created, attributes: snapshot.attributes })
    }
}

/// Delete the exact duplicate inode through a handle, never by a second path
/// operation. If the filesystem or ACL does not support it, keep the recovery.
pub(super) fn delete_verified_duplicate(path: &Path, checked: &File) -> io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::{
        DELETE, FILE_DISPOSITION_INFO, FileDispositionInfo, SetFileInformationByHandle,
    };
    let checked_snapshot = Snapshot::read(checked)?;
    if checked_snapshot.identity.is_fat32() || checked_snapshot.links != 1 {
        return Err(changed());
    }
    let file = OpenOptions::new().access_mode(FILE_READ_ATTRIBUTES | DELETE)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(path)?;
    let opened_snapshot = Snapshot::read(&file)?;
    if opened_snapshot.identity.is_fat32() || checked_snapshot != opened_snapshot
        || checked_snapshot != Snapshot::read(checked)? {
        return Err(changed());
    }
    verify_temp_identity(path, &file)?;
    let info = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: live handle with deletion access, documented native descriptor/size.
    if unsafe { SetFileInformationByHandle(file.as_raw_handle(), FileDispositionInfo,
        (&info as *const FILE_DISPOSITION_INFO).cast(),
        std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) fn has_native_temp_identity(file: &File) -> bool {
    // Only an affirmative native ID allows the established cleanup path.
    // Snapshot failure and legacy FAT32 IDs both leave the recovery untouched.
    Snapshot::read(file).is_ok_and(|s| !s.identity.is_fat32() && s.links == 1)
}

pub(super) fn verify_temp_identity(path: &Path, file: &File) -> io::Result<()> {
    let held = Snapshot::read(file)?;
    if held != Snapshot::read(&open(path)?)? { return Err(changed()); }
    Ok(())
}


#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// Explicitly opted-in physical FAT32 test, never touches another directory
    /// or formats a device. Each invocation owns one random subdirectory.
    #[test]
    #[ignore = "requires RUSTCODE_FAT32_TEST_ROOT on an authorized FAT32 test directory"]
    fn native_fat32_legacy_identity_and_document_save() {
        let root = PathBuf::from(std::env::var_os("RUSTCODE_FAT32_TEST_ROOT").expect("dedicated test directory required"));
        assert!(root.is_absolute() && root.is_dir());
        let dir = tempfile::Builder::new().prefix("rustcode-fat32-").tempdir_in(&root).unwrap();
        let target = dir.path().join("original.txt");
        let other = dir.path().join("other.txt");
        std::fs::write(&target, "original").unwrap();
        std::fs::write(&other, "different").unwrap();
        let file = open(&target).unwrap();
        assert!(Snapshot::read(&file).unwrap().identity.is_fat32());
        assert!(Snapshot::read(&file).unwrap().same_file(&Snapshot::read(&open(&target).unwrap()).unwrap()));
        assert!(!Snapshot::read(&file).unwrap().same_file(&Snapshot::read(&open(&other).unwrap()).unwrap()));
        assert!(RecoveryIdentity::read(&file).is_err(), "never persist a legacy ID for future dedup");
        assert!(!has_native_temp_identity(&file));
        assert!(delete_verified_duplicate(&target, &file).is_err());
        super::super::remove_our_temp(&target, &file);
        drop(file);
        assert_eq!(std::fs::read(&target).unwrap(), b"original");

        // Simulate a staged write failing before any replacement. The exact
        // recovery pathname stays intact with its previous bytes on FAT32.
        let staged = dir.path().join("failed-stage.txt");
        std::fs::write(&staged, b"keep staging bytes").unwrap();
        let result = super::super::write_file_with(&target, b"edit", |_| {
            Ok((staged.clone(), File::open(&staged)?))
        }, |_, _| panic!("failed staging must not replace the target"));
        assert!(result.is_err());
        assert_eq!(std::fs::read(&staged).unwrap(), b"keep staging bytes");
        assert_eq!(std::fs::read(&target).unwrap(), b"original");

        // A racing creator wins Save As, but TempPath must not delete the
        // unpersisted copy using only the weaker legacy identity.
        let raced = dir.path().join("raced.txt");
        let mut recovery = PathBuf::new();
        let result = super::super::write_file_with(&raced, b"mine", |requested| {
            let pending = super::super::create_temp(requested)?;
            recovery = pending.0.clone();
            std::fs::write(requested, b"theirs")?;
            Ok(pending)
        }, |_, _| panic!("new destination must never be overwritten"));
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&raced).unwrap(), b"theirs");
        assert_eq!(std::fs::read(&recovery).unwrap(), b"mine");
        std::fs::remove_file(&recovery).unwrap();

        let mut doc = super::super::Document::open(1, &target).unwrap();
        doc.text = "updated".into();
        doc.save_to(&target).unwrap();
        assert!(!doc.is_dirty());
        assert_eq!(std::fs::read(&target).unwrap(), b"updated");
        assert!(!std::fs::read_dir(dir.path()).unwrap().flatten()
            .any(|entry| entry.file_name().to_string_lossy().starts_with(".rustcode-recovery-")),
            "successful save must not leave backup data or an empty recovery directory");

        // A writer that was already open must prevent the protected read from
        // being acquired; Save must fail without changing disk or dirty state.
        let writer = OpenOptions::new().write(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).open(&target).unwrap();
        doc.text = "blocked".into();
        assert!(doc.save_to(&target).is_err());
        assert!(doc.is_dirty());
        assert_eq!(doc.text, "blocked");
        assert_eq!(std::fs::read(&target).unwrap(), b"updated");
        drop(writer);

        let fresh = dir.path().join("fresh.txt");
        doc.text = "new file".into();
        doc.save_to(&fresh).unwrap();
        assert_eq!(std::fs::read(&fresh).unwrap(), b"new file");
        assert!(!doc.is_dirty());
        assert_eq!(std::fs::read(&target).unwrap(), b"updated");

        // Coarse FAT32 timestamps cannot hide an in-place overwrite during
        // staging: the held descriptor denies new WRITE opens.
        let protected = SaveTarget::open(&target, super::super::MAX_FILE_BYTES).unwrap();
        assert!(OpenOptions::new().write(true).open(&target).is_err());
        protected.verify(&target, &target.canonicalize().unwrap()).unwrap();
        drop(protected);

        // A newly created entry at the same old name must not win the legacy
        // snapshot identity check or overwrite the concurrent writer.
        let canonical = target.canonicalize().unwrap();
        let original = SaveTarget::open(&canonical, super::super::MAX_FILE_BYTES).unwrap();
        let moved = dir.path().join("moved.txt");
        std::fs::rename(&target, &moved).unwrap();
        std::fs::write(&target, "changed").unwrap();
        assert!(original.verify(&target, &canonical).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"changed");
        assert_eq!(std::fs::read(&moved).unwrap(), b"updated");
    }
}
