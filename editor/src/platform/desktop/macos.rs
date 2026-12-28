//! System font candidates and preferred UI language on macOS.
use super::{Cjk, FontCandidates};
use std::ffi::{CStr, c_void};
use std::path::PathBuf;

pub(crate) const UI: FontCandidates = &[("HelveticaNeue.ttc", 0), ("Supplemental/Arial.ttf", 0)];
pub(crate) const SEMIBOLD: FontCandidates = &[("Supplemental/Arial Bold.ttf", 0), ("HelveticaNeue.ttc", 0)];
pub(crate) const MONO: FontCandidates = &[("Menlo.ttc", 0), ("Monaco.ttf", 0)];
pub(crate) const SYMBOLS: FontCandidates = &[("Apple Symbols.ttf", 0)];

pub(crate) fn font_dir() -> PathBuf { PathBuf::from("/System/Library/Fonts") }

// APFS boot snapshots are immutable point-in-time filesystem objects. Merely
// observing read-only permissions or a read-only mount is not sufficient for
// Rust's mmap safety contract: these can be changed while an app is alive.
fn immutable_root_snapshot(file: &std::fs::File) -> bool {
    use std::{mem::MaybeUninit, os::fd::AsRawFd};
    // Extremely large or empty files are not mmap candidates.
    const MAX_MAPPED_FONT_BYTES: u64 = 128 * 1024 * 1024;
    if !file.metadata().is_ok_and(|metadata| metadata.is_file()
        && (1..=MAX_MAPPED_FONT_BYTES).contains(&metadata.len())) {
        return false;
    }
    let mut info = MaybeUninit::<libc::statfs>::zeroed();
    // SAFETY: An open file owns this descriptor. fstatfs receives a writable,
    // correctly sized stack buffer; the value is read only on success.
    let info = unsafe {
        if libc::fstatfs(file.as_raw_fd(), info.as_mut_ptr()) != 0 {
            return false;
        }
        info.assume_init()
    };
    let required = (libc::MNT_RDONLY | libc::MNT_ROOTFS | libc::MNT_LOCAL | libc::MNT_SNAPSHOT) as u32;
    info.f_flags & required == required
        && info.f_fstypename[..5] == [b'a' as libc::c_char, b'p' as libc::c_char, b'f' as libc::c_char, b's' as libc::c_char, 0]
        && info.f_mntonname[..2] == [b'/' as libc::c_char, 0]
}

pub(super) fn map_system_font(path: &std::path::Path, file: &std::fs::File) -> Option<memmap2::Mmap> {
    let root = font_dir();
    let relative = path.strip_prefix(root).ok()?;
    if relative.as_os_str().is_empty()
        || !relative.components().all(|part| matches!(part, std::path::Component::Normal(_))) {
        return None;
    }
    if !immutable_root_snapshot(file) {
        return None;
    }
    // SAFETY: The *opened descriptor*, not just the path, identifies a regular
    // file on the local APFS root snapshot (MNT_SNAPSHOT, MNT_RDONLY). APFS
    // snapshots cannot be modified; OS updates boot a different snapshot.
    // Renaming or replacing a path cannot mutate an already-opened inode.
    // Non-snapshot, writable/custom, and redirected files use an owned copy.
    // See Apple Platform Security, Role of Apple File System:
    // https://support.apple.com/guide/security/seca6147599e/web
    unsafe { memmap2::Mmap::map(file).ok() }
}

pub(crate) fn cjk(kind: Cjk, bold: bool) -> FontCandidates {
    match (kind, bold) {
        (Cjk::Japanese, false) => &[("ヒラギノ角ゴシック W3.ttc", 0), ("Supplemental/Arial Unicode.ttf", 0)],
        (Cjk::Japanese, true) => &[("ヒラギノ角ゴシック W6.ttc", 0), ("ヒラギノ角ゴシック W3.ttc", 0)],
        (Cjk::Korean, _) => &[("AppleSDGothicNeo.ttc", 0), ("Supplemental/Arial Unicode.ttf", 0)],
        (Cjk::SimplifiedChinese, _) => &[("PingFang.ttc", 0), ("Hiragino Sans GB.ttc", 0), ("Supplemental/Arial Unicode.ttf", 0)],
        (Cjk::TraditionalChinese, _) => &[("Supplemental/Arial Unicode.ttf", 0), ("PingFang.ttc", 0)],
    }
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFLocaleCopyPreferredLanguages() -> *const c_void;
    fn CFArrayGetCount(array: *const c_void) -> isize;
    fn CFArrayGetValueAtIndex(array: *const c_void, index: isize) -> *const c_void;
    fn CFStringGetCString(string: *const c_void, buffer: *mut libc::c_char, size: isize, encoding: u32) -> u8;
    fn CFRelease(value: *const c_void);
}

fn preferred_language() -> Option<String> {
    const UTF8: u32 = 0x08000100;
    // SAFETY: Apple specifies an owned array of CFString objects. Convert a
    // borrowed element to a bounded, owned Rust string before releasing it.
    unsafe {
        let list = CFLocaleCopyPreferredLanguages();
        if list.is_null() { return None; }
        let mut buffer = [0; 256];
        let found = CFArrayGetCount(list) > 0
            && CFStringGetCString(CFArrayGetValueAtIndex(list, 0), buffer.as_mut_ptr(), buffer.len() as isize, UTF8) != 0;
        CFRelease(list);
        found.then(|| CStr::from_ptr(buffer.as_ptr()).to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
    }
}

pub(crate) fn system_locale() -> String {
    preferred_language().or_else(|| {
        ["LC_ALL", "LC_MESSAGES", "LANG"].into_iter().filter_map(|key| std::env::var(key).ok())
            .find(|value| !value.is_empty())
    }).unwrap_or_default()
}

#[cfg(test)]
mod snapshot_tests {
    use super::*;

    #[test]
    fn mapping_rejects_mutable_files_and_noncanonical_paths() {
        let mut outside = tempfile::NamedTempFile::new().unwrap();
        use std::io::Write;
        outside.write_all(b"mutable-font").unwrap();
        assert!(!immutable_root_snapshot(outside.as_file()));
        assert!(map_system_font(outside.path(), outside.as_file()).is_none());
        assert!(map_system_font(&font_dir().join("HelveticaNeue.ttc"), outside.as_file()).is_none());
        assert!(map_system_font(&font_dir().join("../Fonts/HelveticaNeue.ttc"), outside.as_file()).is_none());
        let linked = tempfile::TempDir::new().unwrap();
        let path = linked.path().join("outside.ttf");
        std::os::unix::fs::symlink(font_dir().join("HelveticaNeue.ttc"), &path).unwrap();
        assert!(map_system_font(&path, &std::fs::File::open(&path).unwrap()).is_none());
        let bytes = super::super::font_blob(outside.path()).unwrap();
        outside.as_file().set_len(0).unwrap();
        assert_eq!(bytes.as_ref().as_ref(), b"mutable-font");
    }

    #[test]
    fn system_snapshot_mapping_matches_heap_bytes_and_retains_collection() {
        let path = font_dir().join("HelveticaNeue.ttc");
        let Ok(file) = std::fs::File::open(&path) else { return };
        if !immutable_root_snapshot(&file) {
            assert!(map_system_font(&path, &file).is_none(), "custom system must retain heap path");
            return;
        }
        let map = map_system_font(&path, &file).expect("immutable local boot font should map");
        let heap = std::fs::read(&path).unwrap();
        assert_eq!(map.as_ref(), heap.as_slice());
        assert_eq!(map.get(..4), Some(&b"ttcf"[..]));
        assert_eq!(map.len(), file.metadata().unwrap().len() as usize);
        // Closing the File does not invalidate the mapping's own lifetime.
        drop(file);
        assert_eq!(map.as_ref(), heap.as_slice());
    }
}
