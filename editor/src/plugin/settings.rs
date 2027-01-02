//! プラグインが plugin.toml の `[[settings]]` で宣言した設定の値。
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use super::contrib::{SettingKind, SettingSpec};

const MAX_TEXT_BYTES: usize = 64 * 1024;
const OWNERS: &str = ""; // Not a valid plugin ID.
type Values = BTreeMap<String, Map<String, Value>>;

#[derive(Default)]
pub struct PluginSettings {
    file: Option<PathBuf>,
    values: Values,
}

/// Serializes owner discovery against other instances and ordinary setting writes.
/// The stable sidecar is never renamed with the JSON file.
pub(super) struct OwnerScan { guard: Option<File> }

impl Drop for OwnerScan {
    fn drop(&mut self) {
        // Unix flock belongs to the open file description, not the descriptor.
        // A simultaneous fork can briefly inherit it even with CLOEXEC set.
        // Release the scan lock at the end of its scope, before closing our
        // descriptor, so an unrelated child cannot delay the next scan.
        if let Some(guard) = &self.guard {
            let _ = guard.unlock();
        }
    }
}

/// A short exclusive owner-change transaction. Release at its logical end,
/// including error returns, before the descriptor is closed.
struct OwnerChangeLock<'a>(Option<&'a File>);

impl<'a> OwnerChangeLock<'a> {
    fn acquire(file: Option<&'a File>) -> io::Result<Self> {
        if let Some(file) = file {
            file.try_lock().map_err(io::Error::other)?;
        }
        Ok(Self(file))
    }

    fn release(mut self) -> io::Result<()> {
        if let Some(file) = self.0 {
            file.unlock()?;
            self.0 = None;
        }
        Ok(())
    }
}

impl Drop for OwnerChangeLock<'_> {
    fn drop(&mut self) {
        // As with OwnerScan, closing our descriptor alone can leave a Unix
        // open file description alive briefly during concurrent process launch.
        if let Some(file) = self.0 {
            let _ = file.unlock();
        }
    }
}

fn read_values(path: &Path) -> io::Result<Values> {
    match File::open(path) {
        Ok(file) => Ok(serde_json::from_reader(io::BufReader::new(file))?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Values::new()),
        Err(e) => Err(e),
    }
}

fn open_lock(path: &Path) -> io::Result<File> {
    if let Some(dir) = path.parent() { crate::update::create_private_dirs(dir)?; }
    let mut options = File::options();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

fn open_owner_lock(path: &Path) -> io::Result<File> {
    let file = open_lock(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // Existing ordinary plugins keep running if migration is unsafe or a
        // second process holds a legacy shared lease. Official updates still
        // reject unchecked owner locks. Never unlink or replace the inode.
        if file.metadata()?.mode() & 0o7777 == 0o664
            && path.parent().is_some_and(|parent| super::official_bundle::private_root(parent).is_ok())
            && let Ok(repaired) = crate::update::repair_legacy_plugin_owner_lease(path)
        {
            return Ok(repaired);
        }
    }
    Ok(file)
}

// Recovery uses the exact same per-ID lease as active plugin owners. The
// caller must already hold the owner-scan lock and have validated the journal.
pub(super) fn checked_update_owner(data: &Path, id: &str) -> io::Result<File> {
    super::manifest::validate_id(id).map_err(io::Error::other)?;
    let path = std::path::absolute(super::api::storage_path(data, id).with_extension("owner-lock"))?;
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    super::official_bundle::private_root(parent).map_err(io::Error::other)?;
    super::official_bundle::checked(&path, false).map_err(io::Error::other)?;
    let mut options = File::options();
    options.read(true).write(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(&path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() != 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 { return Err(io::ErrorKind::InvalidData.into()); }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 { return Err(io::ErrorKind::InvalidData.into()); }
    }
    Ok(file)
}

pub(super) fn recovery_owner(data: &Path, id: &str) -> io::Result<File> {
    let file = checked_update_owner(data, id)?;
    file.try_lock().map_err(io::Error::other)?;
    Ok(file)
}

impl PluginSettings {
    pub fn load(file: PathBuf) -> Self {
        Self { values: read_values(&file).unwrap_or_default(), file: Some(file) }
    }

    pub(super) fn begin_scan(&mut self) -> io::Result<OwnerScan> {
        let Some(file) = &self.file else { return Ok(OwnerScan { guard: None }) };
        let lock_path = file.with_extension("json.lock");
        let contextual = |path: &Path, error: io::Error| {
            io::Error::new(error.kind(), format!("{}: {error}", path.display()))
        };
        let lock = open_lock(&lock_path).map_err(|error| contextual(&lock_path, error))?;
        lock.try_lock().map_err(|error| match error {
            std::fs::TryLockError::WouldBlock => io::ErrorKind::WouldBlock.into(),
            std::fs::TryLockError::Error(error) => error,
        })?;
        // Guard the lock immediately, including an error while reading settings.
        let scan = OwnerScan { guard: Some(lock) };
        // Don't overwrite unreadable or malformed settings with an empty map.
        self.values = read_values(file).map_err(|error| contextual(file, error))?;
        Ok(scan)
    }

    pub(super) fn absent_owners(&self, present: &BTreeSet<String>) -> Vec<String> {
        self.values.get(OWNERS).into_iter().flat_map(|owners| owners.iter())
            .filter(|(_, folder)| !folder.as_str().is_some_and(|f| present.contains(f)))
            .map(|(id, _)| id.clone()).collect()
    }

    /// Change ownership only after storage retirement succeeds. A running owner
    /// holds a shared lease for its lifetime, including while its scripts are idle.
    pub(super) fn claim(
        &mut self, scan: &OwnerScan, data: Option<&Path>, id: &str, folder: Option<&str>,
    ) -> io::Result<(Option<File>, bool)> {
        self.claim_with_writer(scan, data, id, folder, Self::write)
    }

    fn claim_with_writer(
        &mut self, _scan: &OwnerScan, data: Option<&Path>, id: &str, folder: Option<&str>,
        persist: impl FnOnce(&Self) -> io::Result<()>,
    ) -> io::Result<(Option<File>, bool)> {
        super::manifest::validate_id(id).map_err(io::Error::other)?;
        let folder = folder.map(super::normalize_folder);
        let previous = self.values.get(OWNERS).and_then(|owners| owners.get(id));
        let previous = previous.map(|v| v.as_str().ok_or(io::ErrorKind::InvalidData)).transpose()?;
        let changed = previous != folder.as_deref();
        let retired = changed && previous.is_some();
        let path = data.map(|dir| super::api::storage_path(dir, id));
        let lease = path.as_ref().map(|path| open_owner_lock(&path.with_extension("owner-lock"))).transpose()?;

        if changed {
            let transaction = OwnerChangeLock::acquire(lease.as_ref())?;
            let archived = if retired && let Some(path) = &path { archive_storage(path)? } else { None };
            let owners = self.values.entry(OWNERS.to_owned()).or_default();
            let old_owner = match &folder {
                Some(name) => owners.insert(id.to_owned(), Value::from(name.clone())),
                None => owners.remove(id),
            };
            // Keep pre-ownership-format settings on first adoption for compatibility.
            let old_values = if retired { self.values.remove(id) } else { None };
            if let Err(e) = persist(self) {
                let owners = self.values.entry(OWNERS.to_owned()).or_default();
                match old_owner {
                    Some(value) => { owners.insert(id.to_owned(), value); }
                    None => { owners.remove(id); }
                }
                if let Some(values) = old_values { self.values.insert(id.to_owned(), values); }
                if let (Some(archive), Some(active)) = (archived, &path) {
                    let restore = || -> io::Result<()> {
                        // An indeterminate settings write must not attach old values to a new owner.
                        if let Some(file) = &self.file {
                            let durable = read_values(file)?;
                            if durable.get(OWNERS).and_then(|m| m.get(id)) != self.values.get(OWNERS).and_then(|m| m.get(id)) {
                                return Err(io::Error::other("the stored owner has changed"));
                            }
                        }
                        // Same-volume, no-clobber restore with the original object's metadata.
                        fs::hard_link(&archive, active)?;
                        if fs::remove_file(&archive).is_ok() && let Some(parent) = archive.parent() {
                            let _ = fs::remove_dir(parent);
                        }
                        Ok(())
                    };
                    if let Err(reason) = restore() {
                        return Err(io::Error::other(format!("{e}; could not restore storage: {reason}; recovery copy: {}", archive.display())));
                    }
                }
                return Err(e);
            }
            transaction.release()?;
        }
        if folder.is_none() { return Ok((None, retired)); }
        if let Some(file) = &lease { file.try_lock_shared().map_err(io::Error::other)?; }
        Ok((lease, retired))
    }

    fn write(&self) -> io::Result<()> {
        let Some(file) = &self.file else { return Ok(()) };
        crate::document::write_encoded_file(file, &serde_json::to_vec_pretty(&self.values)?, crate::document::Encoding::Utf8)
    }

    pub fn get(&self, plugin: &str, spec: &SettingSpec) -> Value {
        self.values
            .get(plugin)
            .and_then(|values| values.get(&spec.key))
            .filter(|value| accepts(spec, value).is_ok())
            .cloned()
            .unwrap_or_else(|| spec.default_value())
    }

    pub fn set(&mut self, plugin: &str, spec: &SettingSpec, value: Value) -> Result<(), String> {
        accepts(spec, &value)?;
        let _scan = self.begin_scan().map_err(|e| crate::tr!("Cannot save the plugin settings: {error}", error = e))?;
        let new_section = !self.values.contains_key(plugin);
        let previous = self.values.entry(plugin.to_owned()).or_default().insert(spec.key.clone(), value);
        self.write().map_err(|e| {
            if new_section {
                self.values.remove(plugin);
            } else if let Some(values) = self.values.get_mut(plugin) {
                match previous {
                    Some(old) => { values.insert(spec.key.clone(), old); }
                    None => { values.remove(&spec.key); }
                }
            }
            crate::tr!("Cannot save the plugin settings: {error}", error = e)
        })
    }
}

/// 値が宣言の型と範囲に合うか。
pub fn accepts(spec: &SettingSpec, value: &Value) -> Result<(), String> {
    let ok = match spec.kind {
        SettingKind::Boolean => value.is_boolean(),
        SettingKind::Number => value.as_f64().is_some_and(|n| {
            spec.min.is_none_or(|min| n >= min) && spec.max.is_none_or(|max| n <= max)
        }),
        SettingKind::String | SettingKind::Text => value.as_str().is_some_and(|s| s.len() <= MAX_TEXT_BYTES),
        SettingKind::Select => value.as_str().is_some_and(|s| spec.options.iter().any(|o| o == s)),
    };
    if ok { Ok(()) } else { Err(crate::tr!("The value of the setting \"{key}\" is invalid: {value}", key = spec.key, value = value)) }
}

/// Reserve a fresh archive directory so repeated owner changes never overwrite
/// a previous recovery copy. Missing storage is a successful no-op.
fn archive_storage(path: &Path) -> io::Result<Option<PathBuf>> {
    match path.symlink_metadata() {
        Ok(m) if m.is_file() => (),
        Ok(_) => return Err(io::ErrorKind::InvalidData.into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    }
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let archive = tempfile::Builder::new().prefix(".retired-").tempdir_in(parent)?;
    fs::rename(path, archive.path().join(name))?;
    Ok(Some(archive.keep().join(name)))
}

#[cfg(test)]
mod rollback_tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn owner_scan_releases_flock_even_if_a_descriptor_was_inherited() {
        let dir = crate::paths::TempDir::new("plugin-scan-inherited");
        let path = dir.0.join("settings.json");
        let mut first = PluginSettings::load(path.clone());
        let mut second = PluginSettings::load(path);
        let scan = first.begin_scan().unwrap();
        // A duplicated descriptor shares the flock just as a forked child does.
        let inherited = scan.guard.as_ref().unwrap().try_clone().unwrap();
        assert!(matches!(second.begin_scan(), Err(e) if e.kind() == io::ErrorKind::WouldBlock));
        drop(scan);
        // The logical scan is over, even if the other descriptor has not closed.
        let next = second.begin_scan().expect("completed scan retained its lock");
        assert!(matches!(first.begin_scan(), Err(e) if e.kind() == io::ErrorKind::WouldBlock));
        drop(inherited);
        // Closing the old descriptor must not unlock the second scan.
        assert!(matches!(first.begin_scan(), Err(e) if e.kind() == io::ErrorKind::WouldBlock));
        drop(next);
        assert!(first.begin_scan().is_ok());
    }
    #[test]
    fn active_owner_blocks_transfer_until_both_editors_close() {
        let dir = crate::paths::TempDir::with_plugins();
        let original = dir.write_plugin("plugins/first", "id='sample'\nname='Sample'", "");
        let first = dir.host();
        let second = dir.host();
        assert!(first.plugins[0].error.is_none() && second.plugins[0].error.is_none());
        let store = crate::plugin::api::storage_path(&dir.data(), "sample");
        fs::write(&store, "{}").unwrap();
        fs::rename(original, dir.plugins().join("second")).unwrap();
        let mut next = dir.host();
        assert!(next.plugins[0].error.is_some() && next.plugins[0].manifest.is_none());
        assert_eq!(fs::read(&store).unwrap(), b"{}");
        drop(first);
        next.load(&dir.plugins(), &BTreeSet::new());
        assert!(next.plugins[0].error.is_some());
        drop(second);
        next.load(&dir.plugins(), &BTreeSet::new());
        assert!(next.plugins[0].error.is_none(), "{:?}", next.plugins[0].error);
        assert!(!store.exists());
    }

    #[test]
    fn failed_retirement_preserves_the_durable_owner_and_can_be_retried() {
        let dir = crate::paths::TempDir::new("plugin-retire");
        let file = dir.0.join("settings.json");
        let mut settings = PluginSettings::load(file.clone());
        let scan = settings.begin_scan().unwrap();
        drop(settings.claim(&scan, Some(&dir.0), "sample", Some("first")).unwrap().0);
        let store = crate::plugin::api::storage_path(&dir.0, "sample");
        // A directory where a regular values file was expected is not moved.
        fs::create_dir(&store).unwrap();
        assert!(settings.claim(&scan, Some(&dir.0), "sample", None).is_err());
        assert!(settings.claim(&scan, Some(&dir.0), "sample", Some("second")).is_err());
        assert_eq!(read_values(&file).unwrap()[OWNERS]["sample"], "first");
        assert!(store.is_dir());
        fs::remove_dir(&store).unwrap();
        assert!(settings.claim(&scan, Some(&dir.0), "sample", Some("second")).unwrap().1);
        assert_eq!(read_values(&file).unwrap()[OWNERS]["sample"], "second");
    }

    #[test]
    fn failed_owner_write_restores_old_storage_but_never_overwrites_an_existing_file() {
        let dir = crate::paths::TempDir::new("plugin-owner-rollback");
        let file = dir.0.join("settings.json");
        let mut settings = PluginSettings::load(file.clone());
        let scan = settings.begin_scan().unwrap();
        let (initial, _) = settings.claim(&scan, Some(&dir.0), "sample", Some("first")).unwrap();
        initial.unwrap().unlock().unwrap();
        let store = crate::plugin::api::storage_path(&dir.0, "sample");
        fs::write(&store, "original").unwrap();
        let fail = |_: &PluginSettings| Err(io::Error::other("fixture write failure"));
        let err = settings.claim_with_writer(&scan, Some(&dir.0), "sample", Some("next"), fail).unwrap_err();
        assert_eq!(err.to_string(), "fixture write failure");
        assert_eq!(fs::read_to_string(&store).unwrap(), "original");
        assert_eq!(read_values(&file).unwrap()[OWNERS]["sample"], "first");
        let mut writer_called = false;
        let err = settings.claim_with_writer(&scan, Some(&dir.0), "sample", Some("next"), |_| {
            writer_called = true;
            fs::write(&store, "other writer")?;
            Err(io::Error::other("fixture write failure"))
        }).unwrap_err();
        assert!(writer_called, "the injected writer must have run: {err}");
        assert_eq!(fs::read_to_string(&store).unwrap(), "other writer");
        let msg = err.to_string();
        assert!(msg.starts_with("fixture write failure; could not restore storage: "), "{msg}");
        let (_, recovery) = msg.split_once("recovery copy: ").unwrap();
        assert_eq!(fs::read_to_string(recovery).unwrap(), "original");
    }

    #[cfg(unix)]
    #[test]
    fn owner_change_unlocks_at_transaction_end_with_retained_descriptor() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.owner-lock");
        let file = open_owner_lock(&path).unwrap();
        let transaction = OwnerChangeLock::acquire(Some(&file)).unwrap();
        let retained = file.try_clone().unwrap();
        let next = open_owner_lock(&path).unwrap();
        assert!(OwnerChangeLock::acquire(Some(&next)).is_err());
        // Dropping on an error path must end the transaction immediately.
        drop(transaction);
        drop(file);
        let second = OwnerChangeLock::acquire(Some(&next)).expect("previous transaction retained its lock");
        let third = open_owner_lock(&path).unwrap();
        assert!(OwnerChangeLock::acquire(Some(&third)).is_err());
        drop(retained);
        assert!(OwnerChangeLock::acquire(Some(&third)).is_err());
        second.release().unwrap();
        assert!(OwnerChangeLock::acquire(Some(&third)).is_ok());
    }

    #[test]
    fn retirement_keeps_each_recovery_copy() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sample.json");
        for contents in ["first", "second"] {
            fs::write(&file, contents).unwrap();
            assert!(archive_storage(&file).unwrap().is_some());
        }
        let copies: BTreeSet<_> = fs::read_dir(dir.path()).unwrap()
            .map(|entry| fs::read_to_string(entry.unwrap().path().join("sample.json")).unwrap()).collect();
        assert_eq!(copies, BTreeSet::from(["first".to_owned(), "second".to_owned()]));
    }

    #[test]
    fn write_failure_restores_exact_prior_sections() {
        let dir = crate::paths::TempDir::new("plugin-settings");
        let file_as_parent = dir.file("block", "not a directory");
        let spec: SettingSpec = toml::from_str("key='key'\ntype='boolean'\ntitle='Key'").unwrap();
        let mut settings = PluginSettings::load(file_as_parent.join("settings.json"));
        settings.values.insert("empty".into(), Map::new());
        settings.values.entry("old".into()).or_default().insert("key".into(), Value::Bool(true));
        let before = settings.values.clone();
        for section in ["new", "empty", "old"] {
            assert!(settings.set(section, &spec, Value::Bool(false)).is_err());
            assert_eq!(settings.values, before);
        }
    }
}

#[cfg(all(test, unix))]
#[test]
fn review_plugin_a4_1_private_owner_lease_created_and_legacy_mode_repaired() {
    if !crate::update::isolated_umasks("plugin::settings::review_plugin_a4_1_private_owner_lease_created_and_legacy_mode_repaired") {
        return;
    }
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let tmp = tempfile::Builder::new().prefix("owner-audit").tempdir_in(std::env::home_dir().unwrap()).unwrap();
    let data = tmp.path().canonicalize().unwrap();
    // Model startup's explicitly private directory, even under umask 002.
    fs::set_permissions(&data, fs::Permissions::from_mode(0o700)).unwrap();
    let owner = super::api::storage_path(&data, "owner-audit").with_extension("owner-lock");
    let parent = owner.parent().unwrap();
    let file = open_owner_lock(&owner).unwrap();
    let mode = || fs::symlink_metadata(&owner).unwrap().mode() & 0o7777;
    assert_eq!(fs::metadata(parent).unwrap().mode() & 0o777, 0o700);
    assert_eq!(mode(), 0o600);
    file.set_permissions(fs::Permissions::from_mode(0o664)).unwrap();
    let inode = file.metadata().unwrap().ino();
    file.try_lock_shared().unwrap();
    let active = open_owner_lock(&owner).unwrap();
    assert_eq!(active.metadata().unwrap().ino(), inode);
    assert_eq!(mode(), 0o664); // an old owner's active lease cannot be repaired
    assert!(checked_update_owner(&data, "owner-audit").is_err());
    drop(active);
    file.unlock().unwrap();
    drop(file);
    let file = open_owner_lock(&owner).unwrap();
    assert_eq!(file.metadata().unwrap().ino(), inode);
    assert_eq!(mode(), 0o600);
    drop(file);
    let file = checked_update_owner(&data, "owner-audit").unwrap();
    file.set_permissions(fs::Permissions::from_mode(0o664)).unwrap();
    drop(file);
    fs::set_permissions(&data, fs::Permissions::from_mode(0o775)).unwrap();
    drop(open_owner_lock(&owner).unwrap());
    assert_eq!(mode(), 0o664); // untrusted parent must not be repaired
    assert!(checked_update_owner(&data, "owner-audit").is_err());
    fs::set_permissions(&data, fs::Permissions::from_mode(0o700)).unwrap();

    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        // A native named-group ACL adds metadata without changing the legacy
        // 0664 base mode. Only a private disposable test file is touched.
        let file = File::options().read(true).write(true).open(&owner).unwrap();
        let group = if file.metadata().unwrap().gid() == 65534 { 65533 } else { 65534 };
        let mut acl = 2u32.to_le_bytes().to_vec(); // Linux POSIX ACL xattr version
        for (tag, perms, qualifier) in [(1u16, 6u16, u32::MAX), (4, 4, u32::MAX),
            (8, 4, group), (16, 6, u32::MAX), (32, 4, u32::MAX)] {
            acl.extend_from_slice(&tag.to_le_bytes());
            acl.extend_from_slice(&perms.to_le_bytes());
            acl.extend_from_slice(&qualifier.to_le_bytes());
        }
        // SAFETY: valid fd and bounded native access ACL bytes on this fixture.
        let rc = unsafe { libc::fsetxattr(file.as_raw_fd(), c"system.posix_acl_access".as_ptr(),
            acl.as_ptr().cast(), acl.len(), 0) };
        if rc == 0 {
            assert_eq!(mode(), 0o664);
            drop(file);
            drop(open_owner_lock(&owner).unwrap());
            assert_eq!(mode(), 0o664);
            assert!(checked_update_owner(&data, "owner-audit").is_err());
        } else {
            assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::EOPNOTSUPP));
        }
    }
}
