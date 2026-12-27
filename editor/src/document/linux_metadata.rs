//! Linux extended attributes must survive an atomic replacement or saving fails.
use std::{collections::BTreeMap, ffi::{CStr, CString}, fs::File, io, os::fd::AsRawFd};

const MAX_NAMES: usize = 64 * 1024;
const MAX_VALUES: usize = 1024 * 1024;
const MAX_ATTRS: usize = 256;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct SaveMetadata(BTreeMap<CString, Vec<u8>>);

fn denied() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, "Cannot safely preserve this file's Linux extended attributes")
}

fn read_bounded(limit: usize, read: impl Fn(*mut u8, usize) -> isize) -> io::Result<Vec<u8>> {
    let size = usize::try_from(read(std::ptr::null_mut(), 0)).map_err(|_| io::Error::last_os_error())?;
    if size > limit { return Err(denied()); }
    let mut bytes = vec![0; size];
    let n = read(bytes.as_mut_ptr(), size);
    if n < 0 { return Err(io::Error::last_os_error()); }
    if n as usize != size { return Err(denied()); }
    Ok(bytes)
}

fn ordinary(name: &CStr) -> bool {
    let bytes = name.to_bytes();
    bytes.starts_with(b"user.") && bytes.len() > b"user.".len()
}

impl SaveMetadata {
    pub(super) fn read(file: &File) -> io::Result<Self> {
        let list = match read_bounded(MAX_NAMES, |buf, len| {
            // SAFETY: valid descriptor; buffer is null for size query or writable for len.
            unsafe { libc::flistxattr(file.as_raw_fd(), buf.cast(), len) }
        }) {
            Ok(bytes) => bytes,
            Err(e) if e.raw_os_error() == Some(libc::EOPNOTSUPP) => Vec::new(),
            Err(e) => return Err(e),
        };
        let mut attrs = BTreeMap::new();
        let mut remaining = MAX_VALUES;
        for raw in list.split_inclusive(|&b| b == 0) {
            let name = CStr::from_bytes_with_nul(raw).map_err(|_| denied())?;
            if (!ordinary(name) && name != c"security.selinux") || attrs.len() >= MAX_ATTRS { return Err(denied()); }
            let value = read_bounded(remaining, |buf, len| {
                // SAFETY: valid descriptor and NUL-terminated name; buffer is writable for len.
                unsafe { libc::fgetxattr(file.as_raw_fd(), name.as_ptr(), buf.cast(), len) }
            })?;
            remaining -= value.len();
            if attrs.insert(name.to_owned(), value).is_some() { return Err(denied()); }
        }
        Ok(Self(attrs))
    }

    fn validate_target(&self, existing: &Self) -> io::Result<()> {
        if existing.0.iter().any(|(k, v)| self.0.get(k) != Some(v))
            || self.0.get(c"security.selinux") != existing.0.get(c"security.selinux")
        {
            return Err(denied());
        }
        Ok(())
    }

    pub(super) fn apply_to(&self, target: &File) -> io::Result<()> {
        let existing = Self::read(target)?;
        self.validate_target(&existing)?;
        for (name, value) in &self.0 {
            if existing.0.contains_key(name) { continue; }
            // SELinux labels are established by the OS for this location. Never
            // synthesize, copy or relabel them; refuse if the new file differs.
            if name.as_c_str() == c"security.selinux" { return Err(denied()); }
            // SAFETY: valid descriptor, name and readable value, including empty values.
            if unsafe { libc::fsetxattr(target.as_raw_fd(), name.as_ptr(), value.as_ptr().cast(), value.len(), libc::XATTR_CREATE) } != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    pub(super) fn verify(&self, file: &File) -> io::Result<()> {
        if &Self::read(file)? != self { return Err(denied()); }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protected_names_and_limits_are_rejected() {
        assert!(ordinary(c"user.test"));
        assert!(!ordinary(c"user."));
        assert!(!ordinary(c"system.posix_acl_access"));
        assert!(!ordinary(c"security.selinux"));
        assert!(!ordinary(c"trusted.test"));
        assert!(read_bounded(1, |_, _| 2).is_err());
    }

    #[test]
    fn selinux_label_must_be_the_os_generated_matching_value() {
        let label = c"security.selinux".to_owned();
        let original = SaveMetadata(BTreeMap::from([(label.clone(), b"original context".to_vec())]));
        let matching = SaveMetadata(BTreeMap::from([(label.clone(), b"original context".to_vec())]));
        let wrong = SaveMetadata(BTreeMap::from([(label, b"other context".to_vec())]));
        assert!(original.validate_target(&matching).is_ok());
        assert!(original.validate_target(&wrong).is_err());
        assert!(original.validate_target(&SaveMetadata(BTreeMap::new())).is_err());
    }

    #[test]
    fn binary_and_empty_xattrs_survive_save() {
        let dir = crate::paths::TempDir::new("linux-xattrs");
        let path = dir.file("text.txt", "original");
        let file = File::open(&path).unwrap();
        set(&file, c"user.rustcode.binary", &[0, 255, 0]);
        set(&file, c"user.rustcode.empty", &[]);
        let expected = SaveMetadata::read(&file).unwrap();
        crate::document::write_file(&path, b"updated").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"updated");
        expected.verify(&File::open(path).unwrap()).unwrap();
    }

    #[test]
    fn same_size_changes_and_inherited_metadata_are_not_ignored() {
        let original = tempfile::tempfile().unwrap();
        let target = tempfile::tempfile().unwrap();
        set(&original, c"user.rustcode.test", b"one");
        let snapshot = SaveMetadata::read(&original).unwrap();
        set(&original, c"user.rustcode.test", b"two");
        assert!(snapshot.verify(&original).is_err());
        set(&target, c"user.extra", b"keep");
        assert!(snapshot.apply_to(&target).is_err());
    }

    fn set(file: &File, name: &CStr, bytes: &[u8]) {
        // SAFETY: valid test descriptor, name and value.
        assert_eq!(unsafe { libc::fsetxattr(file.as_raw_fd(), name.as_ptr(), bytes.as_ptr().cast(), bytes.len(), 0) }, 0, "{}", io::Error::last_os_error());
    }
}
