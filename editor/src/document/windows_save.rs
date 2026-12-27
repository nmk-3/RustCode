//! Revalidate ordinary Windows files using open handles before replacing by path.
use std::{fs::{File, OpenOptions}, io, os::windows::{fs::OpenOptionsExt, io::AsRawHandle}, path::Path};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_BASIC_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FILE_INFO_BY_HANDLE_CLASS,
    FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_STANDARD_INFO,
    FileBasicInfo, FileIdInfo, FileStandardInfo,
    GetFileInformationByHandleEx,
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
struct Snapshot {
    volume: u64,
    id: [u8; 16],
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
        let id: FILE_ID_INFO = unsafe { info(file, FileIdInfo)? };
        let basic: FILE_BASIC_INFO = unsafe { info(file, FileBasicInfo)? };
        let standard: FILE_STANDARD_INFO = unsafe { info(file, FileStandardInfo)? };
        if id.FileId.Identifier == [0; 16] || standard.DeletePending || standard.Directory
            || basic.FileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return Err(changed());
        }
        if basic.FileAttributes & FILE_ATTRIBUTE_READONLY != 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(Self { volume: id.VolumeSerialNumber, id: id.FileId.Identifier, size: standard.EndOfFile,
            created: basic.CreationTime, written: basic.LastWriteTime, changed: basic.ChangeTime,
            attributes: basic.FileAttributes, links: standard.NumberOfLinks })
    }
    fn same_file(&self, other: &Self) -> bool { self.volume == other.volume && self.id == other.id }
}

fn open(path: &Path) -> io::Result<File> {
    // Metadata-only access; share all three operations explicitly so ReplaceFileW and
    // independent writers are not blocked while the original descriptor is held.
    OpenOptions::new().access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(path)
}

pub(super) struct SaveTarget {
    handle: File,
    initial: Snapshot,
}
impl SaveTarget {
    pub(super) fn open(path: &Path) -> io::Result<Self> {
        let handle = open(path)?;
        let initial = Snapshot::read(&handle)?;
        if !initial.same_file(&Snapshot::read(&open(path)?)?) { return Err(changed()); }
        Ok(Self { handle, initial })
    }

    pub(super) fn verify(&self, requested: &Path, path: &Path) -> io::Result<()> {
        if requested.canonicalize()? != path || self.initial != Snapshot::read(&open(path)?)?
            || self.initial != Snapshot::read(&self.handle)? { return Err(changed()); }
        Ok(())
    }
}

pub(super) fn verify_temp_identity(path: &Path, file: &File) -> io::Result<()> {
    let held = Snapshot::read(file)?;
    if held != Snapshot::read(&open(path)?)? { return Err(changed()); }
    Ok(())
}
