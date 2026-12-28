//! Private immutable snapshots of large Windows system fonts.
//!
//! No system font is mapped or retained in a persistent font cache.
//! Every successful mapping is on the exclusive, randomly named local NTFS
//! file object created by this process. The writable handle is closed before
//! mapping; a strictly read-access duplicate keeps that same file object and
//! its original sharing denial alive. See the safety argument at map creation.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::{Component, Path, PathBuf};

use ring::rand::{SecureRandom, SystemRandom};
use windows_sys::Win32::Foundation::{
    DuplicateHandle, GetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TEMPORARY, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_DELETE_ON_CLOSE,
    FILE_GENERIC_READ, GetDriveTypeW, GetFinalPathNameByHandleW, GetVolumeInformationByHandleW,
    VOLUME_NAME_DOS, VOLUME_NAME_GUID,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

const MIN_BYTES: u64 = 4 * 1024 * 1024;
const MAX_BYTES: u64 = 128 * 1024 * 1024;
const CHUNK: usize = 64 * 1024;
// GetDriveTypeW's DRIVE_FIXED. Keep the narrow existing Win32 features.
const DRIVE_FIXED: u32 = 3;

fn unsupported() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "font snapshot safety requirement not met",
    )
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "font snapshot source or copy changed",
    )
}

fn raw(file: &File) -> HANDLE {
    file.as_raw_handle() as HANDLE
}

fn final_name(file: &File, flags: u32) -> io::Result<String> {
    let mut buffer = vec![0u16; 32768];
    // SAFETY: The owned File remains live and buffer is writable for its
    // supplied capacity; the returned length is validated before slicing.
    let count = unsafe {
        GetFinalPathNameByHandleW(raw(file), buffer.as_mut_ptr(), buffer.len() as u32, flags)
    } as usize;
    if count == 0 || count >= buffer.len() {
        return Err(unsupported());
    }
    String::from_utf16(&buffer[..count]).map_err(|_| unsupported())
}

fn local_fixed_ntfs(file: &File) -> io::Result<()> {
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(unsupported());
    }
    prove_fixed_ntfs_volume(file)
}

fn prove_fixed_ntfs_volume(file: &File) -> io::Result<()> {
    // Prove the actual opened object refers to a local NTFS volume; don't
    // use an untrusted textual temp/source path as the volume evidence.
    let name = final_name(file, VOLUME_NAME_GUID)?;
    let rest = name.strip_prefix(r"\\?\Volume{").ok_or_else(unsupported)?;
    let closing = rest.find('}').ok_or_else(unsupported)?;
    let guid = &rest[..closing];
    if guid.len() != 36
        || !guid.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
        || rest.as_bytes().get(closing + 1) != Some(&b'\\')
    {
        return Err(unsupported());
    }
    let guid_root: Vec<u16> = format!(r"\\?\Volume{{{guid}}}\")
        .encode_utf16()
        .chain([0])
        .collect();
    let mut fs_name = [0u16; 32];
    // SAFETY: guid_root is a nul-terminated actual volume root, the owned
    // file object is live, and fs_name has the specified writable size.
    let proven = unsafe {
        GetDriveTypeW(guid_root.as_ptr()) == DRIVE_FIXED
            && GetVolumeInformationByHandleW(
                raw(file),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                fs_name.as_mut_ptr(),
                fs_name.len() as u32,
            ) != 0
    };
    if !proven || fs_name[..5] != [b'N' as u16, b'T' as u16, b'F' as u16, b'S' as u16, 0] {
        return Err(unsupported());
    }
    Ok(())
}

/// The writer is created new with deny-all sharing and delete-on-close from
/// the start. Do not use a named tempfile that opens with shared access, and
/// do not open a path again once we have this file object.
fn exclusive_temp(dir: &Path) -> io::Result<(File, PathBuf)> {
    let mut random = [0u8; 16];
    SystemRandom::new()
        .fill(&mut random)
        .map_err(|_| unsupported())?;
    let suffix: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    // Pre-check the actual directory too. A path can race or redirect after
    // this point, so prove the new file itself before any real data is written.
    let dir = dir.canonicalize()?;
    let opened_dir = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(&dir)?;
    if !opened_dir.metadata()?.is_dir() {
        return Err(unsupported());
    }
    prove_fixed_ntfs_volume(&opened_dir)?;
    drop(opened_dir);
    let path = dir.join(format!("rustcode-font-snapshot-{suffix}.tmp"));
    let writer = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .share_mode(0)
        // Permit the cache manager to avoid flushing transient data when
        // memory allows. Exclusivity and delete-on-close still start at creation.
        .attributes(FILE_ATTRIBUTE_TEMPORARY)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
        .open(&path)?;
    // Prove the real filesystem before streaming any system font bytes.
    local_fixed_ntfs(&writer)?;
    Ok((writer, path))
}

/// A reduced-right duplicate of the same Windows file object (no path open).
/// This preserves the original deny-all share and delete-on-close state,
/// and cannot write data/attributes or set the file length via this handle.
fn read_only_duplicate(writer: &File) -> io::Result<File> {
    let mut handle: HANDLE = std::ptr::null_mut();
    // SAFETY: The source File is live, the pseudo-process handles refer to
    // this process, and the output pointer is writable. No SAME_ACCESS:
    // FILE_GENERIC_READ does not grant FILE_WRITE_DATA/APPEND/DELETE.
    let ok = unsafe {
        let process = GetCurrentProcess();
        DuplicateHandle(
            process,
            raw(writer),
            process,
            &mut handle,
            FILE_GENERIC_READ,
            0,
            0,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    if handle.is_null() {
        return Err(unsupported());
    }
    // SAFETY: successful DuplicateHandle returns a new owned local handle;
    // it is closed exactly once by File.
    let reader = unsafe { File::from_raw_handle(handle as _) };
    let mut flags = 0u32;
    // SAFETY: reader owns the handle and flags is a valid writable DWORD.
    if unsafe { GetHandleInformation(raw(&reader), &mut flags) } == 0
        || flags & HANDLE_FLAG_INHERIT != 0
    {
        return Err(unsupported());
    }
    Ok(reader)
}

fn copy_exact(
    reader: &mut impl Read,
    writer: &mut (impl Read + Write + Seek),
    len: u64,
) -> io::Result<()> {
    // Compare each chunk against the actual copy while it is exclusively
    // opened, without keeping the full font on the heap or hashing it twice.
    // Verification reads the file, not mapped pages.
    let mut data = vec![0u8; CHUNK];
    let mut copied = vec![0u8; CHUNK];
    let mut count = 0u64;
    loop {
        let n = reader.read(&mut data)?;
        if n == 0 { break; }
        let start = count;
        count = count.checked_add(n as u64).ok_or_else(invalid)?;
        if count > len || count > MAX_BYTES { return Err(invalid()); }
        let bytes = &data[..n];
        writer.write_all(bytes)?;
        if writer.seek(SeekFrom::Start(start))? != start { return Err(invalid()); }
        writer.read_exact(&mut copied[..n])?;
        if copied[..n] != *bytes { return Err(invalid()); }
        // The verified read leaves the cursor at the end of this chunk.
    }
    if count != len { return Err(invalid()); }
    Ok(())
}

struct Snapshot {
    // Rust drops fields in order. Unmap before the exclusive local file
    // keeper closes (the kernel then deletes its private temporary file).
    map: memmap2::Mmap,
    _keeper: File,
    #[cfg(test)]
    path: PathBuf,
}

impl AsRef<[u8]> for Snapshot {
    fn as_ref(&self) -> &[u8] {
        self.map.as_ref()
    }
}

fn snapshot(mut source: File, dir: &Path) -> io::Result<Snapshot> {
    local_fixed_ntfs(&source)?;
    let len = source.metadata()?.len();
    if !(MIN_BYTES..=MAX_BYTES).contains(&len) {
        return Err(unsupported());
    }
    let (mut writer, path) = exclusive_temp(dir)?;
    copy_exact(&mut source, &mut writer, len)?;
    // Same normal open semantics as existing fs::read. Never retain the
    // original OS font handle or impose a long-lived system font write lock.
    drop(source);
    writer.flush()?;
    if writer.metadata()?.len() != len {
        return Err(invalid());
    }
    let mut keeper = read_only_duplicate(&writer)?;
    drop(writer);
    keeper.seek(SeekFrom::Start(0))?;
    // Every chunk was read back byte-for-byte from the exclusive copy while
    // the same object was held. No data write occurred after its verification;
    // the now reduced-right duplicate preserves that exclusive object.
    if keeper.metadata()?.len() != len { return Err(invalid()); }
    // No writable data handle, path reopen, mutable map, or exposed File
    // remains. The only live data-capable handle is the reduced-right
    // duplicate to the same exclusive newly-created file object. CreateFile's
    // share mode zero denies competing data read/write/delete until it closes
    // (metadata-only access may still be possible but cannot modify bytes).
    // DuplicateHandle shares the file object and delete-on-close.
    // The actual local NTFS volume was verified before writing. Windows
    // ordinary user-mode file access cannot change these bytes in/out of
    // process while the keeper and mapping exist. This does not defend an
    // administrator/kernel/raw-disk or process-memory tamperer.
    //
    // https://learn.microsoft.com/windows/win32/fileio/file-handles
    // https://learn.microsoft.com/windows/win32/api/handleapi/nf-handleapi-duplicatehandle
    // https://learn.microsoft.com/windows/win32/api/fileapi/nf-fileapi-createfilew
    // SAFETY: the invariant above is established before this read-only map;
    // Snapshot owns keeper until *after* map is unmapped. No method exposes
    // keeper/RawHandle or permits mutation. The closed source can still change.
    let map = unsafe { memmap2::MmapOptions::new().len(len as usize).map(&keeper)? };
    #[cfg(not(test))]
    let _ = path;
    Ok(Snapshot {
        map,
        _keeper: keeper,
        #[cfg(test)]
        path,
    })
}

fn system_font(path: &Path, font_dir: &Path, temp_dir: &Path) -> io::Result<Snapshot> {
    let relative = path.strip_prefix(font_dir).map_err(|_| unsupported())?;
    if relative.as_os_str().is_empty()
        || !relative
            .components()
            .all(|p| matches!(p, Component::Normal(_)))
    {
        return Err(unsupported());
    }
    let source = File::open(path)?;
    if !(MIN_BYTES..=MAX_BYTES).contains(&source.metadata()?.len()) {
        return Err(unsupported());
    }
    let canonical_root = font_dir.canonicalize()?;
    // This is the real opened file rather than a second path open. Refuse
    // redirected fonts outside the machine's configured system font directory.
    let actual = PathBuf::from(final_name(&source, VOLUME_NAME_DOS)?);
    if !actual.starts_with(canonical_root) {
        return Err(unsupported());
    }
    snapshot(source, temp_dir)
}

/// An unsuitable or inaccessible temporary location, concurrent font update,
/// unsupported filesystem, or any snapshot error must not prevent font
/// loading. The fallback is the original owned-byte read.
pub(super) fn font_blob(
    path: &Path,
    font_dir: &Path,
    temp_dir: &Path,
) -> Option<eframe::epaint::text::Blob> {
    if let Ok(data) = system_font(path, font_dir, temp_dir) {
        return Some(std::sync::Arc::new(data));
    }
    Some(std::sync::Arc::new(std::fs::read(path).ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::ffi::OsStrExt;
    use std::process::Command;
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Storage::FileSystem::GetVolumePathNameW;

    fn write_sample(path: &Path) -> Vec<u8> {
        let bytes: Vec<u8> = (0..MIN_BYTES as usize).map(|i| (i % 251) as u8).collect();
        std::fs::write(path, &bytes).unwrap();
        bytes
    }

    // Independently classify actual test prerequisites. Do not treat an
    // arbitrary snapshot error as a skip on a supported fixed NTFS volume.
    // The path query below is *only* for tests; production safety decisions
    // remain handle-based and recheck the created file.
    fn known_unsupported_test_volume(dir: &Path) -> bool {
        let actual = dir.canonicalize().unwrap();
        let opened = OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(&actual)
            .unwrap();
        let mut fs_name = [0u16; 32];
        // SAFETY: opened is a live directory handle, fs_name is writable,
        // and optional output arguments are null.
        let fs_ok = unsafe {
            GetVolumeInformationByHandleW(
                raw(&opened),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                fs_name.as_mut_ptr(),
                fs_name.len() as u32,
            )
        } != 0;
        if fs_ok && fs_name[..5] != [b'N' as u16, b'T' as u16, b'F' as u16, b'S' as u16, 0] {
            return true;
        }
        // A canonical UNC path is explicitly unsupported by the local
        // fixed-volume policy, even when its server reports NTFS.
        if matches!(actual.components().next(), Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), std::path::Prefix::UNC(_, _) | std::path::Prefix::VerbatimUNC(_, _)))
        {
            return true;
        }
        let name: Vec<u16> = actual.as_os_str().encode_wide().chain([0]).collect();
        let mut volume = vec![0u16; 32768];
        // SAFETY: NUL-terminated path and writable output capacity.
        let volume_ok =
            unsafe { GetVolumePathNameW(name.as_ptr(), volume.as_mut_ptr(), volume.len() as u32) }
                != 0;
        if volume_ok {
            // SAFETY: successful GetVolumePathNameW returned a NUL-terminated local volume path.
            let drive = unsafe { GetDriveTypeW(volume.as_ptr()) };
            // DRIVE_REMOVABLE, DRIVE_REMOTE, DRIVE_CDROM, DRIVE_RAMDISK;
            // unknown/no-root are not treated as evidence of unsupported.
            if matches!(drive, 2 | 4..=6) {
                return true;
            }
        }
        false
    }

    fn mapping_test_supported(dir: &Path) -> bool {
        if !known_unsupported_test_volume(dir) {
            return true;
        }
        // An unsupported filesystem is a normal owned-read case. Assert the
        // real mapping rejection/fallback rather than silently omitting all
        // coverage. The fixture is inside our temporary directory.
        let input = dir.join("unsupported-volume.dat");
        let expected = write_sample(&input);
        assert!(system_font(&input, dir, dir).is_err());
        let fallback = font_blob(&input, dir, dir).unwrap();
        assert_eq!(fallback.as_ref().as_ref(), expected.as_slice());
        assert_eq!(
            std::fs::read_dir(dir)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .collect::<Vec<_>>(),
            vec![input]
        );
        false
    }

    #[test]
    fn unsupported_snapshot_inputs_preserve_owned_font_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("synthetic.dat");
        let expected = write_sample(&source);
        let bad_temp = dir.path().join("not-a-directory");
        std::fs::write(&bad_temp, b"sentinel").unwrap();
        assert!(exclusive_temp(&bad_temp).is_err());
        assert!(system_font(&source, dir.path(), &bad_temp).is_err());
        assert_eq!(
            font_blob(&source, dir.path(), &bad_temp)
                .unwrap()
                .as_ref()
                .as_ref(),
            expected.as_slice()
        );
        // The owned fallback is also exact for a source outside the permitted
        // font root and below the snapshot size threshold.
        let unrelated_root = dir.path().join("other-font-root");
        std::fs::create_dir(&unrelated_root).unwrap();
        assert!(system_font(&source, &unrelated_root, dir.path()).is_err());
        assert_eq!(
            font_blob(&source, &unrelated_root, dir.path())
                .unwrap()
                .as_ref()
                .as_ref(),
            expected.as_slice()
        );
        let tiny = dir.path().join("tiny.dat");
        std::fs::write(&tiny, b"tiny font fixture").unwrap();
        assert!(system_font(&tiny, dir.path(), dir.path()).is_err());
        assert_eq!(
            font_blob(&tiny, dir.path(), dir.path())
                .unwrap()
                .as_ref()
                .as_ref(),
            b"tiny font fixture"
        );
        assert_eq!(std::fs::read(&bad_temp).unwrap(), b"sentinel");
        assert!(std::fs::read_dir(dir.path()).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("rustcode-font-snapshot-")
        }));
    }

    fn gone(path: &Path) {
        let until = Instant::now() + Duration::from_secs(3);
        // Read directory names rather than metadata: a sharing violation is
        // not proof a file was deleted.
        loop {
            let exists = std::fs::read_dir(path.parent().unwrap())
                .unwrap()
                .any(|e| e.unwrap().path() == path);
            if !exists {
                return;
            }
            assert!(Instant::now() < until, "snapshot file still exists");
            std::thread::sleep(Duration::from_millis(25));
        }
    }


    #[test]
    fn chunked_snapshot_copy_rejects_corrupted_readback_and_length_changes() {
        use std::io::{Cursor, SeekFrom};
        struct Corrupt(Cursor<Vec<u8>>);
        impl Read for Corrupt { fn read(&mut self, b: &mut [u8]) -> io::Result<usize> { self.0.read(b) } }
        impl Seek for Corrupt { fn seek(&mut self, p: SeekFrom) -> io::Result<u64> { self.0.seek(p) } }
        impl Write for Corrupt {
            fn write(&mut self, b: &[u8]) -> io::Result<usize> {
                let mut b = b.to_vec();
                if let Some(first) = b.first_mut() { *first ^= 1; }
                self.0.write(&b)
            }
            fn flush(&mut self) -> io::Result<()> { Ok(()) }
        }
        let source = vec![0x5a; CHUNK * 2 + 7];
        let mut good = Cursor::new(Vec::new());
        copy_exact(&mut source.as_slice(), &mut good, source.len() as u64).unwrap();
        assert_eq!(good.into_inner(), source);
        let mut broken = Corrupt(Cursor::new(Vec::new()));
        assert!(copy_exact(&mut source.as_slice(), &mut broken, source.len() as u64).is_err());
        assert!(copy_exact(&mut source.as_slice(), &mut Cursor::new(Vec::new()), source.len() as u64 - 1).is_err());
        assert!(copy_exact(&mut source.as_slice(), &mut Cursor::new(Vec::new()), source.len() as u64 + 1).is_err());
    }

    #[test]
    fn night_review_snapshot_is_marked_temporary() {
        let dir = tempfile::tempdir().unwrap();
        if !mapping_test_supported(dir.path()) { return; }
        let (writer, path) = exclusive_temp(dir.path()).unwrap();
        let attrs = writer.metadata().unwrap().file_attributes();
        drop(writer);
        gone(&path);
        assert_ne!(attrs & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_TEMPORARY, 0, "temp writer attributes {attrs:#x}");
    }

    #[test]
    fn reduced_duplicate_has_no_write_rights_and_lifetime_deletes() {
        let dir = tempfile::tempdir().unwrap();
        if !mapping_test_supported(dir.path()) {
            return;
        }
        let (mut writer, path) = exclusive_temp(dir.path())
            .expect("Windows test temp volume supports exclusive local NTFS");
        writer.write_all(b"synthetic").unwrap();
        let reader = read_only_duplicate(&writer).unwrap();
        drop(writer);
        // Test actual access denial BEFORE exposing an mmap. No mutation is
        // attempted on a live mapping even in a hypothetical broken invariant.
        assert!(reader.set_len(0).is_err());
        assert!((&reader).write_all(b"x").is_err());
        assert!(OpenOptions::new().write(true).open(&path).is_err());
        assert!(std::fs::remove_file(&path).is_err());
        drop(reader);
        gone(&path);
    }

    #[test]
    fn production_blob_maps_supported_fonts_and_releases_the_private_file() {
        let dir = tempfile::tempdir().unwrap();
        if !mapping_test_supported(dir.path()) {
            return;
        }
        let input = dir.path().join("font.dat");
        let expected = write_sample(&input);
        let blob = font_blob(&input, dir.path(), dir.path()).unwrap();
        assert_eq!(blob.as_ref().as_ref(), expected.as_slice());
        let mut private_files = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path != &input);
        let snapshot = private_files
            .next()
            .expect("production path must map this supported font");
        assert!(
            snapshot
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("rustcode-font-snapshot-")
        );
        assert!(private_files.next().is_none());
        assert!(OpenOptions::new().write(true).open(&snapshot).is_err());
        drop(blob);
        gone(&snapshot);
        assert_eq!(std::fs::read(&input).unwrap(), expected);
    }

    #[test]
    fn private_snapshot_preserves_source_bytes_and_releases_last_arc() {
        let dir = tempfile::tempdir().unwrap();
        if !mapping_test_supported(dir.path()) {
            return;
        }
        let original = dir.path().join("synthetic.dat");
        let expected = write_sample(&original);
        let mapped = snapshot(File::open(&original).unwrap(), dir.path()).unwrap();
        assert_eq!(mapped.as_ref(), expected.as_slice());
        let path = mapped.path.clone();
        let data = Arc::new(mapped);
        let cloned = Arc::clone(&data);
        // Observe share denial without creating an unsafe writable mapping.
        assert!(OpenOptions::new().write(true).open(&path).is_err());
        assert!(std::fs::remove_file(&path).is_err());
        assert!(std::fs::rename(&path, dir.path().join("changed-snapshot")).is_err());
        std::fs::rename(&original, dir.path().join("updated.dat")).unwrap();
        std::fs::write(dir.path().join("updated.dat"), b"independent source update").unwrap();
        assert_eq!(cloned.as_ref().as_ref(), expected.as_slice());
        drop(data);
        assert!(OpenOptions::new().write(true).open(&path).is_err());
        drop(cloned);
        gone(&path);
    }

    #[test]
    fn child_snapshot_exit_without_drop() {
        let Some(dir) = std::env::var_os("RUSTCODE_TEST_FONT_SNAPSHOT_CHILD") else {
            return;
        };
        let dir = PathBuf::from(dir);
        let input = dir.join("input.dat");
        let data = snapshot(File::open(input).unwrap(), &dir).unwrap();
        assert_eq!(data.as_ref().len(), MIN_BYTES as usize);
        assert!(
            std::fs::read_dir(&dir)
                .unwrap()
                .any(|e| Some(e.unwrap().file_name().as_os_str()) == data.path.file_name())
        );
        eprintln!("CHILD_HAS_PRIVATE_SNAPSHOT");
        // Skip Rust destructors; the kernel must close handles/unmap/delete.
        std::process::exit(0);
    }

    #[test]
    fn process_exit_cleans_ephemeral_snapshot_even_without_destructors() {
        let dir = tempfile::tempdir().unwrap();
        if !mapping_test_supported(dir.path()) {
            return;
        }
        let input = dir.path().join("input.dat");
        write_sample(&input);
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "platform::desktop::windows_font_snapshot::tests::child_snapshot_exit_without_drop",
                "--nocapture",
            ])
            .env("RUSTCODE_TEST_FONT_SNAPSHOT_CHILD", dir.path())
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("CHILD_HAS_PRIVATE_SNAPSHOT"),
            "{output:?}"
        );
        assert_eq!(
            std::fs::read_dir(dir.path())
                .unwrap()
                .map(|e| e.unwrap().path())
                .collect::<Vec<_>>(),
            vec![input]
        );
    }
}
