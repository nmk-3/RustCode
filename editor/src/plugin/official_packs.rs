//! Official language updates are inert data overlays, never plugin installs.
//! The base manifest and translation file must both be recognizable before any
//! overlay is read or written. Pack directories and shipped assets stay untouched.
use crate::update::identity::{lower_hex as from_hex, parse_version as version};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use ring::digest::{SHA256, digest};
use serde::{Deserialize, Serialize};

use super::{Plugin, contrib::TranslationSpec, manifest::RuntimeKind};

#[path = "official_fingerprints.rs"]
mod fingerprints;

const CORE: &str = env!("CARGO_PKG_VERSION");
const CACHE: &str = "official-language-updates";
const FORMAT: &str = "rustcode-official-language-v1";
const MAX_MANIFEST: u64 = 256 * 1024;
const MAX_PAYLOAD: u64 = crate::i18n::MAX_PACK_BYTES;
const MAX_ENVELOPE: u64 = 2 * MAX_PAYLOAD + 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Target {
    pub(super) id: &'static str,
    pub(super) locale: &'static str,
    pub(super) base_version: &'static str,
    pub(super) base_sha256: [u8; 32],
    pub(super) dir: PathBuf,
}

type Fingerprint = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
);
fn shipped(id: &str, locale: &str, version: &str) -> Option<Fingerprint> {
    fingerprints::SHIPPED
        .iter()
        .copied()
        .find(|p| (p.0, p.1, p.2) == (id, locale, version))
}

fn hash(text: &str) -> [u8; 32] {
    digest(&SHA256, text.as_bytes())
        .as_ref()
        .try_into()
        .expect("SHA-256 is 32 bytes")
}

// Git/ZIP builds can differ in newline convention. No trimming, BOM removal,
// lossy decoding, or TOML/JSON reserialization is used to establish identity.
fn normalized_hash(text: &str) -> [u8; 32] {
    if text.contains("\r\n") {
        hash(&text.replace("\r\n", "\n"))
    } else {
        hash(text)
    }
}

fn newer(candidate: &str, current: &str) -> bool {
    matches!((version(candidate),version(current)),(Some(candidate),Some(current)) if candidate > current)
}

fn io_error(error: io::Error) -> String {
    error.to_string()
}
fn invalid() -> String {
    "Invalid official language-pack update".into()
}

fn link(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        m.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        m.is_symlink()
    }
}

fn checked(m: &fs::Metadata, directory: bool) -> bool {
    !link(m) && if directory { m.is_dir() } else { m.is_file() }
}

fn local_absolute(path: &Path) -> bool {
    let local = path.is_absolute() && !path.components().any(|c| matches!(c, Component::ParentDir));
    #[cfg(windows)]
    let local = local && {
        use std::path::Prefix;
        matches!(path.components().next(),Some(Component::Prefix(p))
            if matches!(p.kind(),Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
    };
    local
}

fn plain_chain(path: &Path, create: bool) -> Result<(), String> {
    directory_chain(path, create, false)
}

fn directory_chain(path: &Path, create: bool, secure: bool) -> Result<(), String> {
    if !local_absolute(path) {
        return Err(invalid());
    }
    let mut dirs: Vec<_> = path.ancestors().collect();
    dirs.reverse();
    // Windows' volume roots commonly allow directory creation. For a path
    // inside the OS-provided profile, start ownership/DACL checks at that
    // profile boundary (the same boundary as archive updates). All components
    // still reject links; outside that profile check the entire ancestry.
    #[cfg(windows)]
    let first = if secure {
        std::env::home_dir()
            .and_then(|p| p.canonicalize().ok())
            .and_then(|home| {
                dirs.iter()
                    .position(|dir| dir.canonicalize().ok().as_ref() == Some(&home))
            })
            .unwrap_or(0)
    } else {
        0
    };
    #[cfg(unix)]
    let first = 0;
    for (index, dir) in dirs.into_iter().enumerate() {
        let m = match dir.symlink_metadata() {
            Ok(m) => m,
            Err(e) if create && e.kind() == io::ErrorKind::NotFound => {
                #[cfg(unix)]
                let created = {
                    use std::os::unix::fs::DirBuilderExt;
                    fs::DirBuilder::new().mode(0o700).create(dir)
                };
                #[cfg(windows)]
                let created = fs::create_dir(dir);
                if let Err(e) = created
                    && e.kind() != io::ErrorKind::AlreadyExists
                {
                    return Err(io_error(e));
                }
                dir.symlink_metadata().map_err(io_error)?
            }
            Err(e) => return Err(io_error(e)),
        };
        if !checked(&m, true)
            || (secure && index >= first && !crate::update::trusted_data_ancestor(dir))
        {
            return Err(invalid());
        }
    }
    Ok(())
}

fn nofollow(options: &mut OpenOptions) {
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
}

fn open_regular(path: &Path, limit: u64) -> Result<File, String> {
    let m = path.symlink_metadata().map_err(io_error)?;
    if !checked(&m, false) || m.len() > limit {
        return Err(invalid());
    }
    let mut options = OpenOptions::new();
    options.read(true);
    nofollow(&mut options);
    let file = options.open(path).map_err(io_error)?;
    let m = file.metadata().map_err(io_error)?;
    if !checked(&m, false) || m.len() > limit {
        return Err(invalid());
    }
    Ok(file)
}

fn read_text(path: &Path, limit: u64) -> Result<String, String> {
    let file = open_regular(path, limit)?;
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(io_error)?;
    if bytes.len() as u64 > limit {
        return Err(invalid());
    }
    String::from_utf8(bytes).map_err(|_| invalid())
}

fn translation_path(dir: &Path, locale: &str) -> PathBuf {
    dir.join("i18n").join(format!("{locale}.json"))
}

fn matches_base(dir: &Path, fingerprint: Fingerprint, supplied: Option<&str>) -> bool {
    let (_, locale, _, manifest_sha, text_sha) = fingerprint;
    let Some(manifest_sha) = from_hex(manifest_sha) else {
        return false;
    };
    let Some(text_sha) = from_hex(text_sha) else {
        return false;
    };
    if plain_chain(dir, false).is_err() || plain_chain(&dir.join("i18n"), false).is_err() {
        return false;
    }
    if supplied
        .is_some_and(|text| text.len() as u64 > MAX_PAYLOAD || normalized_hash(text) != text_sha)
    {
        return false;
    }
    read_text(&dir.join(super::manifest::MANIFEST_FILE), MAX_MANIFEST)
        .is_ok_and(|text| normalized_hash(&text) == manifest_sha)
        && read_text(&translation_path(dir, locale), MAX_PAYLOAD)
            .is_ok_and(|text| normalized_hash(&text) == text_sha)
}

pub(super) fn identify(plugin: &Plugin, spec: &TranslationSpec, text: &str) -> Option<Target> {
    let manifest = plugin.manifest.as_ref()?;
    let official = shipped(&plugin.id, &spec.language, &manifest.version)?;
    let (id, locale, base_version, _, base_sha) = official;
    // Reconfirm the *loaded* data-only declaration as well as the bytes on
    // disk. A plugin replaced after loading must not retain official identity.
    let c = &manifest.contributes;
    if plugin.id != manifest.id
        || plugin.version != base_version
        || manifest.author != "RustCode"
        || manifest.main.is_some()
        || manifest.runtime != RuntimeKind::Rhai
        || !manifest.command.is_empty()
        || !manifest.permissions.is_empty()
        || !manifest.settings.is_empty()
        || !manifest.commands.is_empty()
        || !manifest.themes.is_empty()
        || !c.commands.is_empty()
        || !c.themes.is_empty()
        || !c.views.is_empty()
        || !c.menus.is_empty()
        || !c.snippets.is_empty()
        || !c.languages.is_empty()
        || !c.keybindings.is_empty()
        || c.translations.len() != 1
        || spec.file != format!("i18n/{locale}.json")
        || c.translations[0].language != locale
        || c.translations[0].file != spec.file
    {
        return None;
    }
    let absolute = std::path::absolute(&plugin.dir).ok()?;
    plain_chain(&absolute, false).ok()?;
    let dir = absolute.canonicalize().ok()?;
    if !matches_base(&dir, official, Some(text)) {
        return None;
    }
    Some(Target {
        id,
        locale,
        base_version,
        base_sha256: from_hex(base_sha)?,
        dir,
    })
}

pub(super) fn is_current(target: &Target) -> bool {
    let Some(official) = shipped(target.id, target.locale, target.base_version) else {
        return false;
    };
    from_hex(official.4) == Some(target.base_sha256)
        && target.dir.canonicalize().ok().as_ref() == Some(&target.dir)
        && matches_base(&target.dir, official, None)
}

// Reject duplicate keys, nested values, reserved prompts and values that the
// normal language parser would silently discard. Comments are inert strings.
fn validate_payload(payload: &str) -> Result<crate::i18n::Table, String> {
    use serde::de::{Error as _, MapAccess, Visitor};
    use std::collections::HashSet;
    struct Flat;
    impl<'de> Visitor<'de> for Flat {
        type Value = usize;
        fn expecting(&self, fmt: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            fmt.write_str("a flat official translation table with unique string keys")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<usize, A::Error> {
            let mut keys = HashSet::new();
            let mut count = 0;
            while let Some((key, text)) = map.next_entry::<String, String>()? {
                if keys.len() >= crate::i18n::MAX_ENTRIES
                    || key.is_empty()
                    || key.len() > 2000
                    || text.len() > 8000
                    || key.chars().any(crate::i18n::is_hidden)
                    || text.chars().any(crate::i18n::is_hidden)
                    || !keys.insert(key.clone())
                {
                    return Err(A::Error::custom("Invalid or duplicate translation entry"));
                }
                if key.starts_with("//") {
                    continue;
                }
                if text.trim().is_empty() || crate::i18n::is_locked(&key) {
                    return Err(A::Error::custom("Empty or reserved translation"));
                }
                count += 1;
            }
            if count == 0 {
                return Err(A::Error::custom("Empty translation table"));
            }
            Ok(count)
        }
    }
    if payload.is_empty() || payload.len() as u64 > MAX_PAYLOAD {
        return Err(invalid());
    }
    let mut input = serde_json::Deserializer::from_str(payload);
    let count =
        serde::de::Deserializer::deserialize_map(&mut input, Flat).map_err(|_| invalid())?;
    input.end().map_err(|_| invalid())?;
    let mut warnings = Vec::new();
    let table = crate::i18n::parse_pack(payload, "official language update", &mut warnings)?;
    if warnings.is_empty() && table.len() == count {
        Ok(table)
    } else {
        Err(invalid())
    }
}

/// The current shipped base is a fingerprinted complete catalog. An update
/// may change translations, never remove entries or add unrelated keys.
fn complete_payload(target: &Target, payload: &str) -> Result<(), String> {
    let table = validate_payload(payload)?;
    let base = read_text(&translation_path(&target.dir, target.locale), MAX_PAYLOAD)?;
    if normalized_hash(&base) != target.base_sha256 {
        return Err(invalid());
    }
    let expected = validate_payload(&base)?;
    if table.len() != expected.len() || table.keys().any(|key| !expected.contains_key(key)) {
        return Err(invalid());
    }
    Ok(())
}
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    format: String,
    core_version: String,
    id: String,
    locale: String,
    base_version: String,
    base_sha256: [u8; 32],
    version: String,
    sha256: [u8; 32],
    payload: String,
}
impl Envelope {
    fn known(&self, target: &Target) -> Result<(), String> {
        if self.format != FORMAT
            || self.id != target.id
            || self.locale != target.locale
            || version(&self.core_version).is_none()
            || !newer(&self.version, &self.base_version)
            || self.payload.len() as u64 > MAX_PAYLOAD
            || hash(&self.payload) != self.sha256
        {
            return Err(invalid());
        }
        validate_payload(&self.payload).map(|_| ())
    }
    fn compatible(&self, target: &Target) -> bool {
        self.core_version == CORE
            && self.base_version == target.base_version
            && self.base_sha256 == target.base_sha256
            && newer(&self.version, target.base_version)
    }
}

fn cache_dir(data: &Path, create: bool) -> Result<PathBuf, String> {
    let data = std::path::absolute(data).map_err(io_error)?;
    let path = data.join(CACHE);
    directory_chain(&path, create, true)?;
    if !crate::update::private_data_member(&data) || !crate::update::private_data_member(&path) {
        return Err(invalid());
    }
    Ok(path)
}
fn existing(path: &Path, target: &Target) -> Result<Option<Envelope>, String> {
    match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(io_error(e)),
        Ok(m) if !checked(&m, false) || m.len() > MAX_ENVELOPE => return Err(invalid()),
        Ok(_) => {}
    }
    if !crate::update::private_data_member(path) {
        return Err(invalid());
    }
    let data = read_text(path, MAX_ENVELOPE)?;
    let envelope: Envelope = serde_json::from_str(&data).map_err(|_| invalid())?;
    envelope.known(target)?;
    Ok(Some(envelope))
}

#[cfg(unix)]
fn lock(cache: &Path) -> Result<File, String> {
    // Same inode-bound policy as archive updates. Fresh locks are private
    // even under umask 0002; only the known empty legacy lock may be repaired.
    crate::update::official_language_lease(cache)
}

#[cfg(windows)]
fn lock(cache: &Path) -> Result<File, String> {
    let path = cache.join("updates.lock");
    let mut options = OpenOptions::new();
    options.read(true).write(true).create_new(true);
    nofollow(&mut options);
    let file = match options.open(&path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            let m = path.symlink_metadata().map_err(io_error)?;
            if !checked(&m, false) || m.len() != 0 || !crate::update::private_data_member(&path) {
                return Err(invalid());
            }
            let mut options = OpenOptions::new();
            options.read(true).write(true);
            nofollow(&mut options);
            options.open(&path).map_err(io_error)?
        }
        Err(e) => return Err(io_error(e)),
    };
    let m = file.metadata().map_err(io_error)?;
    if !checked(&m, false) || m.len() != 0 || !crate::update::private_data_member(&path) {
        return Err(invalid());
    }
    file.try_lock()
        .map_err(|_| "Another official language update is in progress".to_owned())?;
    Ok(file)
}

fn receipt(cache: &Path, target: &Target) -> PathBuf {
    cache.join(format!("{}.json", target.id))
}

/// Return the validated payload and version together when loading contributions.
pub(super) fn read_installed(data_dir: &Path, target: &Target) -> Option<(String, String)> {
    if !is_current(target) {
        return None;
    }
    let cache = cache_dir(data_dir, false).ok()?;
    let record = existing(&receipt(&cache, target), target).ok()??;
    if !record.compatible(target) || complete_payload(target, &record.payload).is_err() {
        return None;
    }
    Some((record.version, record.payload))
}

pub(super) fn current_version(data_dir: &Path, target: &Target) -> String {
    read_installed(data_dir, target)
        .map_or_else(|| target.base_version.into(), |(version, _)| version)
}

#[cfg(test)]
fn read_overlay(data_dir: &Path, target: &Target) -> Option<String> {
    read_installed(data_dir, target).map(|(_, payload)| payload)
}

/// A result of true means a newer data-only overlay was durably published.
/// false means a valid equal/newer receipt already exists. No official or
/// user-added plugin file is written, removed, renamed, or executed.
pub(super) fn apply_overlay(
    data_dir: &Path,
    target: &Target,
    candidate: &str,
    sha256: [u8; 32],
    payload: &str,
) -> Result<bool, String> {
    if !is_current(target)
        || !newer(candidate, target.base_version)
        || payload.len() as u64 > MAX_PAYLOAD
        || hash(payload) != sha256
    {
        return Err(invalid());
    }
    complete_payload(target, payload)?;
    let cache = cache_dir(data_dir, true)?;
    let _lease = lock(&cache)?;
    // Recheck after acquiring the lease. Two running editors can request the
    // same update; an earlier download must not overwrite a later receipt.
    if !is_current(target) {
        return Err(invalid());
    }
    let path = receipt(&cache, target);
    let prior = existing(&path, target)?;
    if prior
        .as_ref()
        .is_some_and(|old| old.compatible(target) && !newer(candidate, &old.version))
    {
        return Ok(false);
    }
    let next = Envelope {
        format: FORMAT.into(),
        core_version: CORE.into(),
        id: target.id.into(),
        locale: target.locale.into(),
        base_version: target.base_version.into(),
        base_sha256: target.base_sha256,
        version: candidate.into(),
        sha256,
        payload: payload.into(),
    };
    let mut file = tempfile::NamedTempFile::new_in(&cache).map_err(io_error)?;
    serde_json::to_writer(file.as_file_mut(), &next).map_err(|error| error.to_string())?;
    if file.as_file().metadata().map_err(io_error)?.len() > MAX_ENVELOPE {
        return Err(invalid());
    }
    file.as_file().sync_all().map_err(io_error)?;
    if cache_dir(data_dir, false)? != cache
        || !crate::update::private_data_member(file.path())
        || !is_current(target)
    {
        return Err(invalid());
    }
    // Never replace an unrelated/corrupted file even if it appeared during
    // our write. Ordinary RustCode writers are serialized by updates.lock.
    let latest = existing(&path, target)?;
    #[cfg(unix)]
    if !crate::update::revalidate_official_language_lease(&cache, &_lease) {
        return Err(invalid());
    }
    match (&prior, &latest) {
        (None, None) => {
            file.persist_noclobber(&path)
                .map_err(|e| io_error(e.error))?;
        }
        (Some(old), Some(current))
            if old.version == current.version
                && old.sha256 == current.sha256
                && old.base_sha256 == current.base_sha256
                && old.base_version == current.base_version
                && old.core_version == current.core_version =>
        {
            file.persist(&path).map_err(|error| io_error(error.error))?;
        }
        _ => return Err(invalid()),
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    fn payload(target: &Target, translation: &str) -> String {
        let base = fs::read_to_string(translation_path(&target.dir, target.locale)).unwrap();
        let mut entries: std::collections::BTreeMap<String, String> =
            serde_json::from_str(&base).unwrap();
        assert!(
            entries
                .insert("Plain Text".into(), translation.into())
                .is_some()
        );
        serde_json::to_string(&entries).unwrap()
    }

    fn source(id: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../plugins")
            .canonicalize()
            .unwrap()
            .join(id)
    }
    fn loaded(dir: &Path, text: &str) -> Plugin {
        let manifest = super::super::manifest::Manifest::parse(text).unwrap();
        let mut p = Plugin::new(
            "manually-copied-pack".into(),
            dir.to_path_buf(),
            manifest.name.clone(),
        );
        p.id = manifest.id.clone();
        p.version = manifest.version.clone();
        p.author = manifest.author.clone();
        p.manifest = Some(Rc::new(manifest));
        p
    }
    fn target(plugin: &Plugin, text: &str) -> Option<Target> {
        identify(
            plugin,
            &plugin.manifest.as_ref()?.contributes.translations[0],
            text,
        )
    }
    fn fixture() -> (tempfile::TempDir, PathBuf, Target) {
        // A sandbox/CI system temp directory may be writable by unrelated
        // accounts. Use a distinct ephemeral profile child on Windows.
        #[cfg(windows)]
        let tmp = tempfile::Builder::new()
            .prefix("rustcode-official-update-test-")
            .tempdir_in(std::env::home_dir().unwrap())
            .unwrap();
        #[cfg(unix)]
        let tmp = {
            use std::os::unix::fs::PermissionsExt;
            tempfile::Builder::new()
                .permissions(fs::Permissions::from_mode(0o700))
                .tempdir().unwrap()
        };
        let root = tmp.path().canonicalize().unwrap();
        let dir = root.join("manually-added");
        fs::create_dir_all(dir.join("i18n")).unwrap();
        let shipped = source("japanese-language-pack");
        let manifest = fs::read_to_string(shipped.join("plugin.toml")).unwrap();
        let text = fs::read_to_string(shipped.join("i18n/ja.json")).unwrap();
        fs::write(dir.join("plugin.toml"), &manifest).unwrap();
        fs::write(dir.join("i18n/ja.json"), &text).unwrap();
        let target =
            target(&loaded(&dir, &manifest), &text).expect("official copied language pack");
        (tmp, root.join("data"), target)
    }

    #[test]
    fn generated_fingerprints_match_all_shipped_sources() {
        assert_eq!(fingerprints::SHIPPED.len(), 9);
        for &(id, locale, base, manifest_sha, text_sha) in fingerprints::SHIPPED {
            let dir = source(id);
            let manifest = fs::read_to_string(dir.join("plugin.toml")).unwrap();
            let text = fs::read_to_string(translation_path(&dir, locale)).unwrap();
            assert_eq!(
                from_hex(manifest_sha),
                Some(normalized_hash(&manifest)),
                "{id}"
            );
            assert_eq!(from_hex(text_sha), Some(normalized_hash(&text)), "{id}");
            let p = loaded(&dir, &manifest);
            let t = target(&p, &text).unwrap_or_else(|| panic!("{id} failed official recognition"));
            assert_eq!((t.id, t.locale, t.base_version), (id, locale, base));
            assert!(
                validate_payload(&text).is_ok(),
                "{id} is not a valid update payload"
            );
        }
    }

    #[test]
    fn renamed_official_copy_and_crlf_are_allowed_but_modified_pack_is_not() {
        let (_tmp, _data, original) = fixture();
        let manifest = fs::read_to_string(original.dir.join("plugin.toml")).unwrap();
        let text = fs::read_to_string(translation_path(&original.dir, original.locale)).unwrap();
        let to_crlf = |s: &str| s.replace("\r\n", "\n").replace('\n', "\r\n");
        fs::write(original.dir.join("plugin.toml"), to_crlf(&manifest)).unwrap();
        fs::write(
            translation_path(&original.dir, original.locale),
            to_crlf(&text),
        )
        .unwrap();
        assert_eq!(
            target(&loaded(&original.dir, &manifest), &text),
            Some(original.clone())
        );
        let modified = format!("{text}\n ");
        assert!(target(&loaded(&original.dir, &manifest), &modified).is_none());
        fs::write(translation_path(&original.dir, original.locale), &modified).unwrap();
        assert!(!is_current(&original));
        fs::write(translation_path(&original.dir, original.locale), &text).unwrap();
        let fork = format!("{manifest}\n# user edit");
        fs::write(original.dir.join("plugin.toml"), &fork).unwrap();
        assert!(!is_current(&original));
        assert!(target(&loaded(&original.dir, &fork), &text).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn official_overlay_works_with_private_lock_under_umask() {
        if !crate::update::isolated_umasks("plugin::official_packs::tests::official_overlay_works_with_private_lock_under_umask") {
            return;
        }
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let (_tmp, data, target) = fixture();
        let first = payload(&target, "Plain code");
        let second = payload(&target, "Raw text");
        let original = fs::read(translation_path(&target.dir, target.locale)).unwrap();
        assert!(apply_overlay(&data, &target, "1.0.1", hash(&first), &first).unwrap());
        let cache = cache_dir(&data, false).unwrap();
        let path = cache.join("updates.lock");
        assert_eq!(fs::metadata(&cache).unwrap().mode() & 0o777, 0o700);
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        let old = fs::metadata(&path).unwrap().ino();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o664)).unwrap();
        assert!(apply_overlay(&data, &target, "1.1.0", hash(&second), &second).unwrap());
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        assert_eq!(fs::metadata(&path).unwrap().ino(), old);
        assert_eq!(read_overlay(&data, &target), Some(second));
        assert_eq!(fs::read(translation_path(&target.dir, target.locale)).unwrap(), original);
    }

    #[test]
    fn displayed_language_pack_version_tracks_verified_installed_overlay() {
        let (_tmp, data, target) = fixture();
        let manifest_path = target.dir.join("plugin.toml");
        let manifest_bytes = fs::read(&manifest_path).unwrap();
        let manifest_text = std::str::from_utf8(&manifest_bytes).unwrap();
        let translation_path = translation_path(&target.dir, target.locale);
        let original = fs::read(&translation_path).unwrap();
        let updated = payload(&target, "Overlay text");
        let create_host = || {
            let mut host = super::super::PluginHost::default();
            host.set_data_dir(&data);
            host.plugins.push(loaded(&target.dir, manifest_text));
            host.register_translations();
            host
        };

        crate::i18n::set_language("ja");
        let mut host = create_host();
        assert_eq!(host.plugins[0].display_version(), "1.0.0");
        assert_eq!(host.official_targets, vec![target.clone()]);
        assert!(apply_overlay(&data, &target, "1.0.1", hash(&updated), &updated).unwrap());
        host.register_translations();
        assert_eq!(host.plugins[0].display_version(), "1.0.1");
        assert_eq!(host.plugins[0].version, "1.0.0");
        assert_eq!(host.plugins[0].manifest.as_ref().unwrap().version, "1.0.0");
        assert_eq!(crate::i18n::t("Plain Text"), "Overlay text");
        assert_eq!(host.official_targets, vec![target.clone()]);

        // A fresh host discovers the verified receipt without another download.
        let mut restarted = create_host();
        assert_eq!(restarted.plugins[0].display_version(), "1.0.1");
        restarted.plugins[0].enabled = false;
        restarted.register_translations();
        assert_eq!(restarted.plugins[0].display_version(), "1.0.1");
        assert_eq!(crate::i18n::effective_language(), "en");
        assert!(restarted.official_targets.is_empty());
        restarted.plugins[0].enabled = true;
        restarted.register_translations();
        assert_eq!(crate::i18n::t("Plain Text"), "Overlay text");

        // An incompatible or corrupt receipt must never claim the updated version.
        let cache = cache_dir(&data, false).unwrap();
        let path = receipt(&cache, &target);
        let mut record: Envelope = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        record.sha256 = [0; 32];
        let corrupt = serde_json::to_vec(&record).unwrap();
        fs::write(&path, &corrupt).unwrap();
        restarted.register_translations();
        assert_eq!(restarted.plugins[0].display_version(), "1.0.0");
        assert_ne!(crate::i18n::t("Plain Text"), "Overlay text");
        assert_eq!(fs::read(&path).unwrap(), corrupt);
        assert_eq!(fs::read(&manifest_path).unwrap(), manifest_bytes);
        assert_eq!(fs::read(&translation_path).unwrap(), original);
        crate::i18n::set_language("en");
    }

    #[test]
    fn overlays_keep_base_intact_and_do_not_downgrade() {
        let (_tmp, data, t) = fixture();
        let first = payload(&t, "Plain code");
        let later = payload(&t, "Raw text");
        let (first, later) = (first.as_str(), later.as_str());
        let before = fs::read(translation_path(&t.dir, t.locale)).unwrap();
        assert_eq!(current_version(&data, &t), t.base_version);
        assert!(read_overlay(&data, &t).is_none());
        assert!(apply_overlay(&data, &t, "1.0.1", hash(first), first).unwrap());
        assert_eq!(
            read_installed(&data, &t),
            Some(("1.0.1".into(), first.into()))
        );
        assert!(apply_overlay(&data, &t, "1.1.0", hash(later), later).unwrap());
        assert!(!apply_overlay(&data, &t, "1.0.2", hash(first), first).unwrap());
        assert!(!apply_overlay(&data, &t, "1.1.0", hash(first), first).unwrap());
        assert_eq!(read_overlay(&data, &t).as_deref(), Some(later));
        assert_eq!(
            fs::read(translation_path(&t.dir, t.locale)).unwrap(),
            before
        );
        assert!(is_current(&t));
        let cache = cache_dir(&data, false).unwrap();
        let _lease = lock(&cache).unwrap();
        assert!(apply_overlay(&data, &t, "1.2.0", hash(first), first).is_err());
        assert_eq!(current_version(&data, &t), "1.1.0");
    }

    #[test]
    fn rejects_invalid_update_without_touching_user_data() {
        let (_tmp, data, t) = fixture();
        let first = payload(&t, "Plain code");
        let first = first.as_str();
        let too_big = "x".repeat(MAX_PAYLOAD as usize + 1);
        let locked = serde_json::to_string(&std::collections::BTreeMap::from([(
            crate::i18n::LOCKED_KEYS[0],
            "Not a real approval",
        )]))
        .unwrap();
        for text in [
            "{",
            "[]",
            r#"{"x":{"nested":"value"}}"#,
            r#"{"x":"first","x":"second"}"#,
            r#"{"x":7}"#,
            r#"{"x":""}"#,
            r#"{"Plain Text":"valid but incomplete"}"#,
            r#"{"x":"bad\u202e"}"#,
            r#"{"Saved {name}":"Saved"}"#,
            locked.as_str(),
            too_big.as_str(),
        ] {
            assert!(apply_overlay(&data, &t, "1.1.0", hash(text), text).is_err());
        }
        assert!(apply_overlay(&data, &t, "1.1.0", [0; 32], first).is_err());
        assert!(apply_overlay(&data, &t, "01.1.0", hash(first), first).is_err());
        assert!(apply_overlay(&data, &t, "1.0.0", hash(first), first).is_err());
        assert!(!data.exists());
        assert!(is_current(&t));
    }

    #[test]
    fn corrupt_or_foreign_receipt_is_not_overwritten() {
        let (_tmp, data, t) = fixture();
        let first = payload(&t, "Plain code");
        let later = payload(&t, "Raw text");
        let (first, later) = (first.as_str(), later.as_str());
        let cache = cache_dir(&data, true).unwrap();
        let path = receipt(&cache, &t);
        fs::write(&path, b"personal unrelated file").unwrap();
        assert!(read_overlay(&data, &t).is_none());
        assert!(apply_overlay(&data, &t, "1.1.0", hash(first), first).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"personal unrelated file");
        fs::remove_file(&path).unwrap();
        assert!(apply_overlay(&data, &t, "1.1.0", hash(first), first).unwrap());
        let mut record: Envelope = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        record.locale = "other".into();
        let changed = serde_json::to_vec(&record).unwrap();
        fs::write(&path, &changed).unwrap();
        assert!(read_overlay(&data, &t).is_none());
        assert!(apply_overlay(&data, &t, "1.2.0", hash(later), later).is_err());
        assert_eq!(fs::read(path).unwrap(), changed);
    }

    #[test]
    fn stale_core_or_baseline_falls_back_and_changed_base_refuses_update() {
        let (_tmp, data, t) = fixture();
        let first = payload(&t, "Plain code");
        let later = payload(&t, "Raw text");
        let (first, later) = (first.as_str(), later.as_str());
        assert!(apply_overlay(&data, &t, "1.1.0", hash(first), first).unwrap());
        let path = receipt(&cache_dir(&data, false).unwrap(), &t);
        let mut record: Envelope = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        record.core_version = "0.0.0".into();
        fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
        assert!(read_overlay(&data, &t).is_none());
        // The official release can publish the same plugin version to a new
        // core. An incompatible previous receipt must not block that update.
        assert!(apply_overlay(&data, &t, "1.1.0", hash(later), later).unwrap());
        assert_eq!(
            read_installed(&data, &t),
            Some(("1.1.0".into(), later.into()))
        );
        let mut record: Envelope = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        record.sha256 = [0; 32];
        fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
        assert!(read_overlay(&data, &t).is_none());
        assert!(apply_overlay(&data, &t, "1.3.0", hash(first), first).is_err());
        fs::write(translation_path(&t.dir, t.locale), b"{}").unwrap();
        assert!(!is_current(&t));
        assert!(apply_overlay(&data, &t, "1.4.0", hash(first), first).is_err());
    }

    #[cfg(unix)]
    fn shared_dir(path: &Path) {
        use std::os::unix::fs::PermissionsExt;
        fs::create_dir(path).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o777)).unwrap();
    }

    #[cfg(windows)]
    fn shared_dir(path: &Path) {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::{
            Foundation::LocalFree,
            Security::{
                Authorization::{
                    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
                },
                SECURITY_ATTRIBUTES,
            },
            Storage::FileSystem::CreateDirectoryW,
        };
        let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        // Deliberately shared only for a newly created empty fixture, never
        // change permissions of the actual user's data or installation.
        let acl: Vec<u16> = "D:P(A;OICI;FA;;;OW)(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;WD)"
            .encode_utf16()
            .chain([0])
            .collect();
        unsafe {
            let mut sd = std::ptr::null_mut();
            assert_ne!(
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    acl.as_ptr(),
                    SDDL_REVISION_1,
                    &mut sd,
                    std::ptr::null_mut()
                ),
                0
            );
            let attrs = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: sd,
                bInheritHandle: 0,
            };
            let created = CreateDirectoryW(name.as_ptr(), &attrs);
            LocalFree(sd);
            assert_ne!(created, 0);
        }
    }

    #[test]
    fn shared_writable_ancestor_cannot_supply_official_cache_provenance() {
        let (_tmp, data, t) = fixture();
        let first = payload(&t, "Plain code");
        assert!(apply_overlay(&data, &t, "1.1.0", hash(&first), &first).unwrap());
        let original = receipt(&cache_dir(&data, false).unwrap(), &t);
        let shared = data.parent().unwrap().join("shared-parent");
        shared_dir(&shared);
        let other_data = shared.join("data");
        let other_cache = other_data.join(CACHE);
        // Even a syntactically valid envelope with the correct digest from a
        // real update must never be trusted merely because its JSON is valid.
        fs::create_dir_all(&other_cache).unwrap();
        let forged = receipt(&other_cache, &t);
        fs::copy(&original, &forged).unwrap();
        let before = fs::read(&forged).unwrap();
        assert!(read_overlay(&other_data, &t).is_none());
        assert!(apply_overlay(&other_data, &t, "1.2.0", hash(&first), &first).is_err());
        assert_eq!(fs::read(forged).unwrap(), before);
        assert_eq!(read_overlay(&data, &t), Some(first));
    }
    #[cfg(unix)]
    #[test]
    fn links_are_not_official_or_update_destinations() {
        use std::os::unix::fs::symlink;
        let (_tmp, data, t) = fixture();
        let first = payload(&t, "Plain code");
        let first = first.as_str();
        let parent = data.parent().unwrap();
        let outside = parent.join("outside");
        fs::create_dir(&outside).unwrap();
        fs::create_dir(&data).unwrap();
        fs::create_dir(outside.join("stays")).unwrap();
        symlink(&outside, data.join(CACHE)).unwrap();
        assert!(apply_overlay(&data, &t, "1.1.0", hash(first), first).is_err());
        assert!(!outside.join(format!("{}.json", t.id)).exists());
        let alias = parent.join("alias");
        symlink(&t.dir, &alias).unwrap();
        let manifest = fs::read_to_string(t.dir.join("plugin.toml")).unwrap();
        let text = fs::read_to_string(translation_path(&t.dir, t.locale)).unwrap();
        assert!(target(&loaded(&alias, &manifest), &text).is_none());
    }
}
