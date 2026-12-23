//! Refuse a replacement when macOS metadata cannot yet be preserved losslessly.
use std::ffi::c_void;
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

pub(crate) fn reject_unpreserved_metadata(file: &std::fs::File) -> io::Result<()> {
    let fd = file.as_raw_fd();
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: fstat takes this full-sized writable structure and initializes it on success.
    if unsafe { libc::fstat(fd, stat.as_mut_ptr()) } != 0 { return Err(io::Error::last_os_error()); }
    // SAFETY: fstat succeeded.
    let stat = unsafe { stat.assume_init() };
    // Ordinary save only copies the low 0777 permission bits. Refuse special
    // mode bits instead of silently dropping them or recreating privileges.
    if stat.st_flags != 0 || stat.st_mode & 0o7000 != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    // SAFETY: a null buffer and size 0 query the byte count without reading the attributes.
    let attributes = unsafe { libc::flistxattr(fd, std::ptr::null_mut(), 0, 0) };
    if attributes > 0 { return Err(io::ErrorKind::PermissionDenied.into()); }
    if attributes < 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::ENOTSUP) { return Err(error); }
    }
    // SAFETY: ACL_TYPE_EXTENDED is the Darwin ACL type and fd remains open.
    let acl = unsafe { acl_get_fd_np(fd, ACL_TYPE_EXTENDED) };
    if acl.is_null() {
        let error = io::Error::last_os_error();
        return match error.raw_os_error() {
            Some(libc::ENOENT | libc::ENOTSUP) => Ok(()),
            _ => Err(error),
        };
    }
    reject_non_plain_acl(&Acl(acl))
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

    #[test]
    fn existing_file_with_extra_metadata_is_not_replaced() {
        let dir = crate::paths::TempDir::new("mac-xattr");
        let path = dir.file("text.txt", "original");
        let file = std::fs::File::open(&path).unwrap();
        let data = b"preserve";
        // SAFETY: live fd, NUL-terminated attribute name and valid byte range.
        let result = unsafe {
            libc::fsetxattr(file.as_raw_fd(), c"com.rustcode.test".as_ptr(), data.as_ptr().cast(), data.len(), 0, 0)
        };
        assert_eq!(result, 0, "{}", io::Error::last_os_error());
        assert!(reject_unpreserved_metadata(&file).is_err());
        assert!(crate::document::write_file(&path, b"replacement").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"original");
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
        reject_unpreserved_metadata(&file).unwrap();
    }
}
