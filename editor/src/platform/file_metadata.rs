//! Refuse a replacement when macOS metadata cannot yet be preserved losslessly.
use std::ffi::c_void;
use std::io;
use std::os::fd::AsRawFd;

const ACL_TYPE_EXTENDED: libc::c_int = 0x100;
unsafe extern "C" {
    fn acl_get_fd_np(fd: libc::c_int, kind: libc::c_int) -> *mut c_void;
    fn acl_init(count: libc::c_int) -> *mut c_void;
    fn acl_size(acl: *mut c_void) -> libc::ssize_t;
    fn acl_free(acl: *mut c_void) -> libc::c_int;
}

struct Acl(*mut c_void);
impl Drop for Acl {
    fn drop(&mut self) {
        // SAFETY: the wrapper owns one non-null ACL from acl_get_fd_np or acl_init.
        unsafe { acl_free(self.0) };
    }
}

pub(crate) fn reject_unpreserved_metadata(file: &std::fs::File) -> io::Result<()> {
    let fd = file.as_raw_fd();
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: fstat takes this full-sized writable structure and initializes it on success.
    if unsafe { libc::fstat(fd, stat.as_mut_ptr()) } != 0 { return Err(io::Error::last_os_error()); }
    if unsafe { stat.assume_init() }.st_flags != 0 { return Err(io::ErrorKind::PermissionDenied.into()); }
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
    let acl = Acl(acl);
    // Compare the external representation size with a newly allocated empty ACL.
    // Refuse a nonempty ACL; a failure to query either size must not permit saving.
    let empty = unsafe { acl_init(0) };
    if empty.is_null() { return Err(io::Error::last_os_error()); }
    let empty = Acl(empty);
    let size = unsafe { acl_size(acl.0) };
    let empty_size = unsafe { acl_size(empty.0) };
    if size < 0 || empty_size < 0 { return Err(io::Error::last_os_error()); }
    if size != empty_size { return Err(io::ErrorKind::PermissionDenied.into()); }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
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
    fn new_regular_file_has_no_unpreserved_metadata() {
        let file = tempfile::tempfile().unwrap();
        reject_unpreserved_metadata(&file).unwrap();
    }
}
