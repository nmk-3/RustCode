//! Preserve ordinary Darwin metadata; refuse replacements that would silently change protections.
use std::collections::BTreeMap;
use std::ffi::{CStr, CString, c_void};
use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;

const ACL_TYPE_EXTENDED: libc::c_int = 0x100;
unsafe extern "C" {
    fn acl_get_fd_np(fd: libc::c_int, kind: libc::c_int) -> *mut c_void;
    fn acl_init(count: libc::c_int) -> *mut c_void;
    fn acl_size(acl: *mut c_void) -> libc::ssize_t;
    fn acl_copy_ext(buffer: *mut c_void, acl: *mut c_void, size: libc::ssize_t) -> libc::ssize_t;
    fn acl_free(acl: *mut c_void) -> libc::c_int;
}

struct Acl(*mut c_void);
impl Drop for Acl {
    fn drop(&mut self) {
        // SAFETY: the wrapper owns one non-null ACL returned by Darwin.
        unsafe { acl_free(self.0) };
    }
}

/// Darwin's external ACL contains global flags even when there are no entries.
/// Verify the full external representation against an ordinary empty ACL.
fn reject_non_plain_acl(acl: &Acl) -> io::Result<()> {
    // SAFETY: allocates a new empty ACL; ownership passes to Acl on success.
    let empty = unsafe { acl_init(0) };
    if empty.is_null() { return Err(io::Error::last_os_error()); }
    let empty = Acl(empty);
    // SAFETY: acl is live and owned by its wrapper.
    let size = unsafe { acl_size(acl.0) };
    if size < 0 { return Err(io::Error::last_os_error()); }
    // SAFETY: empty is live and owned by its wrapper.
    let empty_size = unsafe { acl_size(empty.0) };
    if empty_size < 0 { return Err(io::Error::last_os_error()); }
    if size != empty_size { return Err(io::ErrorKind::PermissionDenied.into()); }

    // The empty external representation is small. Aligned, bounded stack
    // storage avoids assumptions about the layout or allocating for large ACLs.
    let mut actual = [0u64; 16];
    let mut expected = [0u64; 16];
    if size == 0 || size as usize > std::mem::size_of_val(&actual) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    // SAFETY: the two buffers are aligned, initialized and have at least size
    // writable bytes. acl_copy_ext serializes the complete ACL into each buffer.
    let copied = unsafe { acl_copy_ext(actual.as_mut_ptr().cast(), acl.0, size) };
    if copied < 0 { return Err(io::Error::last_os_error()); }
    // SAFETY: as above, the second buffer and ACL satisfy the same contract.
    let copied_empty = unsafe { acl_copy_ext(expected.as_mut_ptr().cast(), empty.0, size) };
    if copied_empty < 0 { return Err(io::Error::last_os_error()); }
    if copied != size || copied_empty != size || actual != expected {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

// Darwin can attach large resource forks. Bound both the data and per-entry allocation;
// a document with metadata we cannot copy completely remains untouched.
const MAX_NAMES_BYTES: usize = 64 * 1024;
const MAX_VALUE_BYTES: usize = 1024 * 1024;
const MAX_ATTRIBUTES: usize = 256;
const PROVENANCE: &CStr = c"com.apple.provenance";
const ALLOWED_FLAGS: u32 = libc::UF_HIDDEN | libc::UF_NODUMP;

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct SaveMetadata {
    flags: u32,
    attrs: BTreeMap<CString, Vec<u8>>,
}

fn denied(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, reason)
}

fn copyable(name: &CStr) -> bool {
    // Do not transfer system-managed or content-dependent metadata (signatures,
    // compression, provenance, etc.) to new bytes. Opaque user attrs may be copied.
    let name = name.to_bytes();
    !name.starts_with(b"com.apple.")
        || matches!(name, b"com.apple.quarantine" | b"com.apple.FinderInfo"
            | b"com.apple.lastuseddate#PS" | b"com.apple.ResourceFork"
            | b"com.apple.metadata:_kMDItemUserTags" | b"com.apple.TextEncoding")
}

/// Darwin first reports the required byte count. A change between calls fails this save.
fn read_bounded(bytes: &mut Vec<u8>, limit: usize, read: impl Fn(*mut u8, usize) -> isize) -> io::Result<()> {
    let size = usize::try_from(read(std::ptr::null_mut(), 0)).map_err(|_| io::Error::last_os_error())?;
    if size > limit { return Err(denied("macOS file metadata exceeds the safe copy limit")); }
    bytes.resize(size, 0);
    if size == 0 { return Ok(()); }
    let n = read(bytes.as_mut_ptr(), bytes.len());
    if n < 0 { return Err(io::Error::last_os_error()); }
    if n as usize != size { return Err(io::Error::other("macOS file metadata changed during save")); }
    Ok(())
}

fn name_list(file: &File) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    match read_bounded(&mut bytes, MAX_NAMES_BYTES, |buffer, len| {
        // SAFETY: live fd; buffer is null for the size query or writable for len bytes.
        unsafe { libc::flistxattr(file.as_raw_fd(), buffer.cast(), len, 0) }
    }) {
        Err(e) if e.raw_os_error() == Some(libc::ENOTSUP) => Ok(Vec::new()),
        result => result.map(|()| bytes),
    }
}

fn names(list: &[u8]) -> impl Iterator<Item = io::Result<&CStr>> {
    list.split_inclusive(|b| *b == 0).map(|entry| {
        let name = CStr::from_bytes_with_nul(entry).map_err(|_| io::ErrorKind::InvalidData)?;
        if name.to_bytes().is_empty() { return Err(io::ErrorKind::InvalidData.into()); }
        Ok(name)
    })
}

fn read_value(file: &File, name: &CStr, bytes: &mut Vec<u8>, limit: usize) -> io::Result<()> {
    read_bounded(bytes, limit, |buffer, len| {
        // SAFETY: fd/name are live; buffer is null or allocated for len bytes. Position 0 reads the full value.
        unsafe { libc::fgetxattr(file.as_raw_fd(), name.as_ptr(), buffer.cast(), len, 0, 0) }
    })
}

impl SaveMetadata {
    pub(crate) fn read(file: &File) -> io::Result<Self> {
        let flags = check_access_and_flags(file)?;
        let list = name_list(file)?;
        let mut attrs = BTreeMap::new();
        let mut remaining = MAX_VALUE_BYTES;
        for name in names(&list) {
            let name = name?;
            if (name != PROVENANCE && !copyable(name)) || attrs.len() >= MAX_ATTRIBUTES {
                return Err(denied("Cannot safely preserve this file's macOS extended attributes"));
            }
            let mut value = Vec::new();
            read_value(file, name, &mut value, remaining)?;
            remaining -= value.len();
            if attrs.insert(name.to_owned(), value).is_some() { return Err(io::ErrorKind::InvalidData.into()); }
        }
        Ok(Self { flags, attrs })
    }

    // Gatekeeper can stamp newly created files. Never synthesize, copy, or remove that
    // opaque value. Preserve a source stamp byte-for-byte; if only the new inode is
    // stamped, pin its own value for the final check without changing the source snapshot.
    fn take_added_provenance(&self, staged: &mut Self) -> io::Result<Option<Vec<u8>>> {
        if let Some(original) = self.attrs.get(PROVENANCE) {
            if staged.attrs.get(PROVENANCE) != Some(original) {
                return Err(denied("Cannot preserve the file's macOS provenance"));
            }
            return Ok(None);
        }
        let added = staged.attrs.remove(PROVENANCE);
        if let Some(value) = &added
            && (self.attrs.len() >= MAX_ATTRIBUTES
                || self.attrs.values().map(Vec::len).sum::<usize>() + value.len() > MAX_VALUE_BYTES)
        {
            return Err(denied("macOS file metadata exceeds the safe copy limit"));
        }
        Ok(added)
    }

    // TextEncoding is content-dependent. Accept only an exact known UTF-8 declaration
    // when the editor is actually writing UTF-8 (with or without a BOM). Generic byte
    // writes and other encodings cannot promise this attribute remains accurate.
    pub(crate) fn validate_text_encoding(&self, encoding: Option<crate::document::Encoding>) -> io::Result<()> {
        use crate::document::Encoding;
        if let Some(value) = self.attrs.get(c"com.apple.TextEncoding")
            && !(matches!(encoding, Some(Encoding::Utf8 | Encoding::Utf8Bom))
                && (value.eq_ignore_ascii_case(b"UTF-8") || value.eq_ignore_ascii_case(b"UTF-8;134217984")))
        {
            return Err(denied("Cannot preserve macOS TextEncoding with this save encoding; use UTF-8 or Save As to a new file"));
        }
        Ok(())
    }

    pub(crate) fn apply_to(&self, target: &File, encoding: Option<crate::document::Encoding>) -> io::Result<Option<Vec<u8>>> {
        self.validate_text_encoding(encoding)?;
        let mut existing = Self::read(target)?;
        let added = self.take_added_provenance(&mut existing)?;
        if existing.flags & !self.flags != 0 || existing.attrs.iter().any(|(k, v)| self.attrs.get(k) != Some(v)) {
            // Never remove or weaken additional security metadata inherited by the temporary file.
            return Err(denied("The temporary file has different macOS metadata"));
        }
        for (name, value) in &self.attrs {
            if name.as_c_str() == PROVENANCE || existing.attrs.contains_key(name) { continue; }
            // SAFETY: live descriptor, NUL-terminated name and readable value bytes (empty values are valid).
            let result = unsafe {
                libc::fsetxattr(target.as_raw_fd(), name.as_ptr(), value.as_ptr().cast(), value.len(), 0, libc::XATTR_CREATE)
            };
            if result != 0 { return Err(io::Error::last_os_error()); }
        }
        if existing.flags != self.flags {
            // SAFETY: live descriptor and only ordinary user-settable flags validated at capture.
            if unsafe { libc::fchflags(target.as_raw_fd(), self.flags) } != 0 { return Err(io::Error::last_os_error()); }
        }
        Ok(added)
    }

    pub(crate) fn verify(&self, file: &File) -> io::Result<()> {
        self.verify_with_added_provenance(file, None)
    }

    pub(crate) fn verify_with_added_provenance(&self, file: &File, added: Option<&[u8]>) -> io::Result<()> {
        let changed = || io::Error::other("macOS file metadata changed during save");
        if check_access_and_flags(file)? != self.flags { return Err(changed()); }
        // Darwin does not promise a listing order. Compare exact names (including count)
        // before reading any values. One extra name is enough to reject a changed file.
        let list = name_list(file)?;
        let count = self.attrs.len() + usize::from(added.is_some());
        let mut actual: Vec<_> = names(&list).take(count + 1).collect::<io::Result<_>>()?;
        if actual.len() != count { return Err(changed()); }
        actual.sort_unstable();
        if added.is_some() {
            let index = actual.binary_search(&PROVENANCE).map_err(|_| changed())?;
            actual.remove(index);
        }
        if actual.into_iter().ne(self.attrs.keys().map(CString::as_c_str)) { return Err(changed()); }

        // Compare one value at a time instead of rebuilding the entire snapshot.
        // Keep the size query even for resource forks, which support partial reads.
        let values = self.attrs.iter().map(|(k, v)| (k.as_c_str(), v.as_slice()))
            .chain(added.map(|value| (PROVENANCE, value)));
        let mut scratch = Vec::with_capacity(values.clone().map(|(_, v)| v.len()).max().unwrap_or(0));
        for (name, expected) in values {
            read_value(file, name, &mut scratch, expected.len())?;
            if scratch != expected { return Err(changed()); }
        }
        Ok(())
    }
}

pub(crate) fn check_access_and_flags(file: &File) -> io::Result<u32> {
    use std::os::macos::fs::MetadataExt;
    let stat = file.metadata()?;
    let flags = stat.st_flags();
    if flags & !ALLOWED_FLAGS != 0 || stat.st_mode() & 0o7000 != 0 {
        return Err(denied("Cannot safely replace a file with protected flags or special permissions"));
    }
    // SAFETY: ACL_TYPE_EXTENDED is the Darwin ACL type and fd remains open.
    let acl = unsafe { acl_get_fd_np(file.as_raw_fd(), ACL_TYPE_EXTENDED) };
    if acl.is_null() {
        let error = io::Error::last_os_error();
        return match error.raw_os_error() {
            Some(libc::ENOENT | libc::ENOTSUP) => Ok(flags),
            _ => Err(error),
        };
    }
    reject_non_plain_acl(&Acl(acl))?;
    Ok(flags)
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "C" {
        fn acl_from_text(text: *const libc::c_char) -> *mut c_void;
    }

    #[test]
    fn empty_acl_with_global_flags_is_not_plain() {
        // SAFETY: each string is NUL-terminated; returned ACLs are independently owned.
        let plain = unsafe { acl_from_text(c"!#acl 1\n".as_ptr()) };
        assert!(!plain.is_null(), "{}", io::Error::last_os_error());
        let plain = Acl(plain);
        let flagged = unsafe { acl_from_text(c"!#acl 1 no_inherit\n".as_ptr()) };
        assert!(!flagged.is_null(), "{}", io::Error::last_os_error());
        let flagged = Acl(flagged);
        reject_non_plain_acl(&plain).unwrap();
        // This is a comparison of two empty ACLs with different header flags,
        // independent of whether the test filesystem permits storing that ACL.
        assert!(reject_non_plain_acl(&flagged).is_err());
    }

    fn set_attr(file: &File, name: &CStr, value: &[u8]) {
        // SAFETY: live descriptor, valid name and readable value bytes.
        let result = unsafe { libc::fsetxattr(file.as_raw_fd(), name.as_ptr(), value.as_ptr().cast(), value.len(), 0, 0) };
        assert_eq!(result, 0, "{}", io::Error::last_os_error());
    }

    #[test]
    fn saving_keeps_quarantine_finder_user_attrs_and_hidden_flag() {
        let dir = crate::paths::TempDir::new("mac-metadata");
        let path = dir.file("text.txt", "original");
        let file = File::open(&path).unwrap();
        set_attr(&file, c"com.rustcode.test", &[0, 0xff, 9]);
        set_attr(&file, c"com.rustcode.empty", &[]);
        set_attr(&file, c"com.apple.quarantine", b"0083;65000000;RustCode;7FDAC741-DF10-4B8A-9523-03C2311E8433");
        set_attr(&file, c"com.apple.lastuseddate#PS", &[1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        let mut info = [0; 32];
        info[..4].copy_from_slice(b"TEXT");
        set_attr(&file, c"com.apple.FinderInfo", &info);
        // SAFETY: file is open and owned by this test; UF_HIDDEN is a normal user flag.
        assert_eq!(unsafe { libc::fchflags(file.as_raw_fd(), libc::UF_HIDDEN) }, 0);
        // Compare what Darwin actually stored (especially quarantine and FinderInfo).
        let expected = SaveMetadata::read(&file).unwrap();
        assert!(expected.attrs.contains_key(c"com.apple.quarantine"));
        assert!(expected.attrs.contains_key(c"com.apple.lastuseddate#PS"));
        assert!(expected.attrs.contains_key(c"com.apple.FinderInfo"));
        assert_eq!(expected.flags & libc::UF_HIDDEN, libc::UF_HIDDEN);
        assert_eq!(expected.attrs.get(c"com.rustcode.empty").unwrap(), &[] as &[u8]);
        let mut doc = crate::document::Document::open(1, &path).unwrap();
        doc.text = "edited".to_string();
        doc.save_to(&path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"edited");
        assert!(!doc.is_dirty());
        assert_eq!(SaveMetadata::read(&File::open(path).unwrap()).unwrap(), expected);
    }

    #[test]
    fn text_encoding_survives_compatible_utf8_save_and_refuses_incompatible_conversion() {
        let dir = crate::paths::TempDir::new("mac-text-encoding");
        let path = dir.file("memo.txt", "original");
        let file = File::open(&path).unwrap();
        set_attr(&file, c"com.apple.TextEncoding", b"UTF-8;134217984");
        let original = SaveMetadata::read(&file).unwrap();
        let mut doc = crate::document::Document::open(1, &path).unwrap();
        doc.text = "edited".to_owned();
        doc.save_to(&path).unwrap();
        original.verify(&File::open(&path).unwrap()).unwrap();
        doc.set_encoding(crate::document::Encoding::ShiftJis);
        doc.text = "different".to_owned();
        assert!(doc.save_to(&path).is_err());
        assert!(doc.is_dirty());
        assert_eq!(std::fs::read(&path).unwrap(), b"edited");
        original.verify(&File::open(&path).unwrap()).unwrap();
    }

    #[test]
    fn metadata_changes_of_the_same_size_are_not_equal() {
        let file = tempfile::tempfile().unwrap();
        set_attr(&file, c"com.rustcode.a", b"one");
        let first = SaveMetadata::read(&file).unwrap();
        set_attr(&file, c"com.rustcode.a", b"two");
        assert!(first.verify(&file).is_err());
        // SAFETY: the named attr belongs to the live test file.
        assert_eq!(unsafe { libc::fremovexattr(file.as_raw_fd(), c"com.rustcode.a".as_ptr(), 0) }, 0);
        set_attr(&file, c"com.rustcode.b", b"one");
        assert!(first.verify(&file).is_err());
    }

    #[test]
    fn verification_checks_empty_values_and_growth_with_the_same_prefix() {
        let file = tempfile::tempfile().unwrap();
        set_attr(&file, c"com.rustcode.empty", &[]);
        set_attr(&file, c"com.rustcode.binary", &[0, 255]);
        set_attr(&file, c"com.apple.ResourceFork", b"prefix");
        let snapshot = SaveMetadata::read(&file).unwrap();
        snapshot.verify(&file).unwrap();
        set_attr(&file, c"com.rustcode.empty", b"x");
        assert!(snapshot.verify(&file).is_err());
        set_attr(&file, c"com.rustcode.empty", &[]);
        snapshot.verify(&file).unwrap();
        set_attr(&file, c"com.rustcode.binary", &[0]);
        assert!(snapshot.verify(&file).is_err());
        set_attr(&file, c"com.rustcode.binary", &[0, 255]);
        snapshot.verify(&file).unwrap();
        set_attr(&file, c"com.apple.ResourceFork", b"prefix-extra");
        assert!(snapshot.verify(&file).is_err());
    }

    #[test]
    fn inherited_metadata_is_not_removed_or_overwritten() {
        let temp = tempfile::tempfile().unwrap();
        let original = tempfile::tempfile().unwrap();
        set_attr(&temp, c"com.rustcode.extra", b"restrict");
        let before = SaveMetadata::read(&temp).unwrap();
        assert!(SaveMetadata::read(&original).unwrap().apply_to(&temp, None).is_err());
        set_attr(&original, c"com.rustcode.extra", b"different");
        assert!(SaveMetadata::read(&original).unwrap().apply_to(&temp, None).is_err());
        assert_eq!(SaveMetadata::read(&temp).unwrap(), before);
    }

    #[test]
    fn provenance_must_be_preserved_but_is_never_written_by_the_editor() {
        fn snapshot(stamp: Option<&[u8]>) -> SaveMetadata {
            let attrs = stamp.map(|value| (PROVENANCE.to_owned(), value.to_vec())).into_iter().collect();
            SaveMetadata { flags: 0, attrs }
        }
        for (original, staged, allowed) in [
            (None, None, true), (None, Some(&b"new"[..]), true),
            (Some(&b"old"[..]), Some(&b"old"[..]), true),
            (Some(&b"old"[..]), None, false), (Some(&b"old"[..]), Some(&b"new"[..]), false),
        ] {
            let subject = snapshot(original);
            let result = subject.take_added_provenance(&mut snapshot(staged));
            assert_eq!(result.is_ok(), allowed);
            if let Ok(added) = result {
                assert_eq!(added.as_deref(), staged.filter(|_| original.is_none()));
            }
        }
        assert!(!copyable(PROVENANCE));
    }

    #[test]
    fn atomic_resave_preserves_the_actual_system_stamp() {
        let dir = crate::paths::TempDir::new("mac-resave");
        let path = dir.0.join("editor.txt");
        crate::document::write_file(&path, b"first").unwrap();
        let mut original = SaveMetadata::read(&File::open(&path).unwrap()).unwrap();
        for contents in [b"second".as_slice(), b"third"] {
            crate::document::write_file(&path, contents).unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), contents);
            original.verify(&File::open(&path).unwrap()).unwrap();
        }
        // Validate replacement-only tracking using the real OS-issued stamp when present;
        // exercise the policy matrix above on systems that do not stamp test files.
        if let Some(stamp) = original.attrs.remove(PROVENANCE) {
            let file = File::open(path).unwrap();
            assert!(original.verify(&file).is_err());
            original.verify_with_added_provenance(&file, Some(&stamp)).unwrap();
            let mut wrong = stamp;
            wrong.push(0);
            assert!(original.verify_with_added_provenance(&file, Some(&wrong)).is_err());
        }
    }

    #[test]
    fn unknown_system_attributes_and_large_metadata_are_not_copied() {
        assert!(!copyable(c"com.apple.decmpfs"));
        assert!(!copyable(c"com.apple.cs.CodeDirectory"));
        assert!(!copyable(c"com.apple.provenance"));
        assert!(read_bounded(&mut Vec::new(), 8, |_, _| 9).is_err());
    }

    #[test]
    fn special_mode_is_not_silently_dropped() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::paths::TempDir::new("mac-special-mode");
        let path = dir.file("ordinary.txt", "original");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o4644)).unwrap();
        let before = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_ne!(before & 0o4000, 0);
        assert!(crate::document::write_file(&path, b"replacement").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"original");
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode(), before);
    }

    #[test]
    fn new_regular_file_has_no_unpreserved_metadata() {
        let file = tempfile::tempfile().unwrap();
        SaveMetadata::read(&file).unwrap();
    }
}
