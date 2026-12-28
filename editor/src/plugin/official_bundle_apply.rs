//! A verified runtime plugin replacement, not an installer. The host owns
//! the exclusive owner scan and plugin lease and has stopped the runtime
//! and revoked its old approval before calling apply. No code runs here.
use crate::update::identity::parse_version as numbers;
use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::official_bundle::{self as stock, Bundle, MARKER, MAX_RECEIPT, Receipt};
use super::official_bundle_release::Ready;

const CACHE: &str = ".rustcode-official-runtime";
const PENDING: &str = "pending.json";
const SAVED: &str = "previous-receipt.json";
const SCHEMA: &str = "rustcode-official-runtime-transaction-v1";
const CORE: &str = env!("CARGO_PKG_VERSION");
const MAX_JOURNAL: u64 = 6 * MAX_RECEIPT + 4096;
type Result<T> = std::result::Result<T, String>;

fn invalid() -> String {
    "Invalid or changed official plugin update state".into()
}
fn io_error(e: std::io::Error) -> String {
    e.to_string()
}
fn present(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(io_error(e)),
    }
}
fn newer(b: &Receipt, a: &Receipt) -> bool {
    a.id == b.id
        && matches!((numbers(&a.core_version),numbers(&b.core_version)),(Some(a),Some(b)) if a<=b)
        && matches!((numbers(&a.version),numbers(&b.version)),(Some(a),Some(b)) if b>a)
        && matches!((a.release_tag.strip_prefix('v').and_then(numbers), b.release_tag.strip_prefix('v').and_then(numbers)), (Some(a), Some(b)) if b > a)
}
fn single_folder(name: &str) -> bool {
    if name.is_empty()
        || name.len() > 255
        || name.starts_with('.')
        || name.starts_with(' ')
        || name.ends_with(['.', ' '])
        || name.chars().any(|c| {
            c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        })
    {
        return false;
    }
    let mut c = Path::new(name).components();
    if !matches!(c.next(), Some(Component::Normal(_))) || c.next().is_some() {
        return false;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_lowercase();
    !matches!(
        stem.as_str(),
        "con" | "prn" | "aux" | "nul" | "conin$" | "conout$"
    ) && !((stem.starts_with("com") || stem.starts_with("lpt"))
        && matches!(
            &stem[3..],
            "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
        ))
}

fn root_dir(root: &Path) -> Result<PathBuf> {
    let abs = std::path::absolute(root).map_err(io_error)?;
    stock::private_root(&abs)?;
    let canonical = abs.canonicalize().map_err(io_error)?;
    stock::private_root(&canonical)?;
    Ok(canonical)
}
fn make_dir(path: &Path, allow_existing: bool) -> Result<()> {
    stock::private_root(path.parent().ok_or_else(invalid)?)?;
    #[cfg(unix)]
    let created = {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(path)
    };
    #[cfg(windows)]
    let created = fs::create_dir(path);
    if let Err(e) = created
        && !(allow_existing && e.kind() == std::io::ErrorKind::AlreadyExists)
    {
        return Err(io_error(e));
    }
    stock::private_root(path)
}
fn sync_dir(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        fs::File::open(path)
            .and_then(|f| f.sync_all())
            .map_err(io_error)
    }
    #[cfg(windows)]
    {
        let _ = path;
        Ok(())
    }
}
fn move_dir(from: &Path, to: &Path) -> Result<()> {
    stock::private_root(from)?;
    stock::private_root(to.parent().ok_or_else(invalid)?)?;
    if present(to)? || !crate::update::move_directory_no_replace(from, to) {
        return Err(invalid());
    }
    Ok(())
}
fn write_record(path: &Path, bytes: &[u8], replace: bool) -> Result<()> {
    use std::io::Write;
    let dir = path.parent().ok_or_else(invalid)?;
    stock::private_root(dir)?;
    if replace && present(path)? {
        stock::checked(path, false)?;
    }
    let mut file = tempfile::NamedTempFile::new_in(dir).map_err(io_error)?;
    file.write_all(bytes).map_err(io_error)?;
    file.as_file().sync_all().map_err(io_error)?;
    stock::checked(file.path(), false)?;
    if replace {
        file.persist(path).map_err(|e| io_error(e.error))?;
    } else {
        file.persist_noclobber(path)
            .map_err(|e| io_error(e.error))?;
    }
    sync_dir(dir)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    schema: String,
    folder: String,
    old: String,
    new: String,
    prior: Option<String>,
}
struct Recorded {
    old: Receipt,
    new: Receipt,
    prior: Option<Receipt>,
}
impl Journal {
    fn create(ready: &Ready, folder: String, prior: Option<&[u8]>) -> Result<Self> {
        let text = |bytes: &[u8]| {
            std::str::from_utf8(bytes)
                .map(str::to_owned)
                .map_err(|_| invalid())
        };
        Ok(Self {
            schema: SCHEMA.into(),
            folder,
            old: text(&ready.installed_receipt_bytes)?,
            new: text(&ready.bundle.receipt_bytes)?,
            prior: prior.map(text).transpose()?,
        })
    }
    fn parse(&self) -> Result<Recorded> {
        if self.schema != SCHEMA || !single_folder(&self.folder) {
            return Err(invalid());
        }
        let old = stock::parse_receipt(self.old.as_bytes())?;
        let new = stock::parse_receipt(self.new.as_bytes())?;
        if !newer(&new, &old) || numbers(&new.core_version) > numbers(CORE) {
            return Err(invalid());
        }
        let prior = self
            .prior
            .as_ref()
            .map(|s| stock::parse_receipt(s.as_bytes()))
            .transpose()?;
        if prior
            .as_ref()
            .is_some_and(|p| p.id != old.id || numbers(&p.version) > numbers(&new.version))
        {
            return Err(invalid());
        }
        Ok(Recorded { old, new, prior })
    }
}
struct Slots {
    home: PathBuf,
    staging: PathBuf,
    replacement: PathBuf,
    previous: PathBuf,
    retiring: PathBuf,
    saved: PathBuf,
}
impl Slots {
    fn new(cache: &Path, id: &str) -> Self {
        let home = cache.join(id);
        Self {
            staging: home.join("staging"),
            replacement: home.join("replacement"),
            previous: home.join("previous"),
            retiring: home.join("retiring"),
            saved: home.join(SAVED),
            home,
        }
    }
}
fn with_context<T>(result: Result<T>, root: &Path) -> Result<T> {
    result.map_err(|e| {
        format!(
            "{e}. Preserve the contents of the official plugin recovery folder: {}",
            root.join(CACHE).display()
        )
    })
}

// Full packages must also be free from unexpected alternate streams,
// user-defined xattrs, hard links or protected metadata before they are moved
// into a slot that a later verified rotation may remove.
fn verify_tree(path: &Path, r: &Receipt, raw: &[u8]) -> Result<()> {
    stock::verify_tree(path, r, raw)?;
    if !crate::update::stock_data_member(path, true) {
        return Err(invalid());
    }
    for name in stock::directories(r) {
        if !crate::update::stock_data_member(&path.join(name), true) {
            return Err(invalid());
        }
    }
    for name in std::iter::once(MARKER).chain(r.files.iter().map(|f| f.path.as_str())) {
        if !crate::update::stock_data_member(&path.join(name), false) {
            return Err(invalid());
        }
    }
    Ok(())
}

/// Remove a known stock subset in an isolated slot. A crash may have
/// interrupted a prior cleanup. Verify every remaining entry before removing
/// any, and never use recursive deletion or follow an unexpected path.
fn retire_subset(path: &Path, r: &Receipt, raw: &[u8]) -> Result<()> {
    if !present(path)? {
        return Ok(());
    }
    stock::private_root(path)?;
    if !crate::update::stock_data_member(path, true) {
        return Err(invalid());
    }
    if stock::parse_receipt(raw)? != *r {
        return Err(invalid());
    }
    let dirs = stock::directories(r);
    let mut todo = vec![String::new()];
    let mut remaining_files = Vec::new();
    let mut remaining_dirs = std::collections::BTreeSet::new();
    let verify_leaf = |name: &str, entry: &Path| -> Result<()> {
        stock::checked(entry, false)?;
        if !crate::update::stock_data_member(entry, false) {
            return Err(invalid());
        }
        if name == MARKER {
            if stock::read_checked(entry, MAX_RECEIPT)? != raw {
                return Err(invalid());
            }
        } else {
            let i = r
                .files
                .binary_search_by(|f| f.path.as_str().cmp(name))
                .map_err(|_| invalid())?;
            stock::verify_file(entry, &r.files[i])?;
        }
        Ok(())
    };
    while let Some(relative) = todo.pop() {
        let folder = path.join(&relative);
        stock::checked(&folder, true)?;
        for item in fs::read_dir(&folder).map_err(io_error)? {
            let item = item.map_err(io_error)?;
            let name = item.file_name().into_string().map_err(|_| invalid())?;
            let key = if relative.is_empty() {
                name
            } else {
                format!("{relative}/{name}")
            };
            let entry = item.path();
            if dirs.contains(key.as_str()) {
                stock::checked(&entry, true)?;
                if !crate::update::stock_data_member(&entry, true) {
                    return Err(invalid());
                }
                remaining_dirs.insert(key.clone());
                todo.push(key);
            } else {
                verify_leaf(&key, &entry)?;
                remaining_files.push(key);
            }
        }
    }
    for name in remaining_files {
        let entry = path.join(&name);
        stock::private_root(entry.parent().ok_or_else(invalid)?)?;
        verify_leaf(&name, &entry)?;
        fs::remove_file(entry).map_err(io_error)?;
    }
    for name in remaining_dirs.iter().rev() {
        let dir = path.join(name);
        stock::checked(&dir, true)?;
        if !crate::update::stock_data_member(&dir, true) {
            return Err(invalid());
        }
        fs::remove_dir(dir).map_err(io_error)?;
    }
    fs::remove_dir(path).map_err(io_error)?;
    sync_dir(path.parent().ok_or_else(invalid)?)
}

fn saved_receipt(slots: &Slots) -> Result<Option<Vec<u8>>> {
    if present(&slots.saved)? {
        Ok(Some(stock::read_checked(&slots.saved, MAX_RECEIPT)?))
    } else {
        Ok(None)
    }
}
fn check_saved(slots: &Slots, prior: Option<&str>, also: Option<&str>) -> Result<()> {
    let bytes = saved_receipt(slots)?;
    let old = prior.map(str::as_bytes);
    if bytes.as_deref() == old || also.is_some_and(|s| bytes.as_deref() == Some(s.as_bytes())) {
        Ok(())
    } else {
        Err(invalid())
    }
}

fn existing_previous(slots: &Slots, old: &Receipt, target: &Receipt) -> Result<Option<Vec<u8>>> {
    let saved = saved_receipt(slots)?;
    if present(&slots.previous)? != saved.is_some() {
        return Err(invalid());
    }
    if let Some(raw) = &saved {
        let receipt = stock::parse_receipt(raw)?;
        if receipt.id != old.id || numbers(&receipt.version) > numbers(&target.version) {
            // Never retire a newer backup to install an earlier version.
            return Err(invalid());
        }
        // An explicitly confirmed newer update may rotate a verified previous
        // package even after the user manually restored an older active one.
        // Keep the normal journal/backup recovery checks and exact receipt.
        verify_tree(&slots.previous, &receipt, raw)?;
    }
    Ok(saved)
}

fn restore_backup(slots: &Slots, recorded: &Recorded, journal: &Journal) -> Result<()> {
    check_saved(slots, journal.prior.as_deref(), None)?;
    match (&recorded.prior, &journal.prior) {
        (None, None) => {
            if present(&slots.previous)? || present(&slots.retiring)? {
                return Err(invalid());
            }
        }
        (Some(prior), Some(raw)) => {
            if present(&slots.retiring)? {
                if present(&slots.previous)? {
                    return Err(invalid());
                }
                verify_tree(&slots.retiring, prior, raw.as_bytes())?;
                move_dir(&slots.retiring, &slots.previous)?;
            }
            verify_tree(&slots.previous, prior, raw.as_bytes())?;
        }
        _ => return Err(invalid()),
    }
    Ok(())
}

fn finish_new(active: &Path, slots: &Slots, r: &Recorded, j: &Journal) -> Result<()> {
    verify_tree(active, &r.new, j.new.as_bytes())?;
    if present(&slots.staging)? {
        return Err(invalid());
    }
    check_saved(slots, j.prior.as_deref(), Some(&j.old))?;
    if present(&slots.replacement)? {
        // Unix exchanged the directories, but had not yet moved its old
        // stock copy into the permanent rollback slot.
        if present(&slots.previous)? {
            return Err(invalid());
        }
        verify_tree(&slots.replacement, &r.old, j.old.as_bytes())?;
        move_dir(&slots.replacement, &slots.previous)?;
    }
    verify_tree(&slots.previous, &r.old, j.old.as_bytes())?;
    if present(&slots.retiring)? && r.prior.is_none() {
        return Err(invalid());
    }
    // Leave the authenticated old receipt outside the old plugin tree.
    // This is the reference when a later update rotates that generation.
    if saved_receipt(slots)?.as_deref() != Some(j.old.as_bytes()) {
        write_record(&slots.saved, j.old.as_bytes(), true)?;
    }
    if present(&slots.retiring)? {
        retire_subset(
            &slots.retiring,
            r.prior.as_ref().ok_or_else(invalid)?,
            j.prior.as_ref().ok_or_else(invalid)?.as_bytes(),
        )?;
    }
    Ok(())
}

fn finish_old(active: &Path, slots: &Slots, r: &Recorded, j: &Journal) -> Result<()> {
    if !present(active)? {
        #[cfg(not(windows))]
        return Err(invalid());
        #[cfg(windows)]
        {
            // Windows cannot atomically exchange two nonempty directories.
            // If termination landed between its two no-clobber moves,
            // restore the authenticated old plugin, never finish an
            // unconfirmed install from a file-path in the journal.
            check_saved(slots, j.prior.as_deref(), None)?;
            verify_tree(&slots.previous, &r.old, j.old.as_bytes())?;
            verify_tree(&slots.replacement, &r.new, j.new.as_bytes())?;
            if present(&slots.staging)? {
                return Err(invalid());
            }
            if let (Some(prior), Some(raw)) = (&r.prior, &j.prior) {
                verify_tree(&slots.retiring, prior, raw.as_bytes())?;
            } else if present(&slots.retiring)? {
                return Err(invalid());
            }
            move_dir(&slots.previous, active)?;
        }
    }
    verify_tree(active, &r.old, j.old.as_bytes())?;
    restore_backup(slots, r, j)?;
    // Only an original complete staged bundle (or a subset remaining after
    // an interrupted cleanup) is eligible for removal.
    if present(&slots.staging)? && present(&slots.replacement)? {
        return Err(invalid());
    }
    retire_subset(&slots.staging, &r.new, j.new.as_bytes())?;
    retire_subset(&slots.replacement, &r.new, j.new.as_bytes())
}

fn recover_at(root: &Path, cache: &Path) -> Result<()> {
    stock::private_root(root)?;
    stock::private_root(cache)?;
    let journal = cache.join(PENDING);
    if !present(&journal)? {
        return Ok(());
    }
    let raw = stock::read_checked(&journal, MAX_JOURNAL)?;
    let j: Journal = serde_json::from_slice(&raw).map_err(|_| invalid())?;
    let r = j.parse()?;
    let active = root.join(&j.folder);
    let slots = Slots::new(cache, &r.old.id);
    stock::private_root(&slots.home)?;
    // Both possible visible trees are exact authenticated packages. A
    // modified/unknown folder is never overwritten to recover the journal.
    if present(&active)? && verify_tree(&active, &r.new, j.new.as_bytes()).is_ok() {
        finish_new(&active, &slots, &r, &j)?;
    } else {
        finish_old(&active, &slots, &r, &j)?;
    }
    sync_dir(root)?;
    sync_dir(&slots.home)?;
    if stock::read_checked(&journal, MAX_JOURNAL)? != raw {
        return Err(invalid());
    }
    fs::remove_file(journal).map_err(io_error)?;
    sync_dir(cache)
}

/// Called under the exclusive owner scan, before listing or retiring absent
/// plugin owners. An interrupted move must never look like user deletion.
/// The ordinary no-journal path touches neither plugin contents nor ACLs.
pub(super) fn recover_pending(
    root: &Path,
    lock: impl FnOnce(&str) -> Result<fs::File>,
) -> Result<()> {
    let pending = root.join(CACHE).join(PENDING);
    if !present(&pending)? {
        return Ok(());
    }
    let result = (|| {
        if !crate::update::runtime_mutation_allowed() {
            return Err(invalid());
        }
        let root = root_dir(root)?;
        let cache = root.join(CACHE);
        stock::private_root(&cache)?;
        let journal = cache.join(PENDING);
        let raw = stock::read_checked(&journal, MAX_JOURNAL)?;
        let j: Journal = serde_json::from_slice(&raw).map_err(|_| invalid())?;
        let recorded = j.parse()?;
        // Acquire the owner lease for the ID actually recorded in this
        // immutable, private journal before touching any plugin directory.
        let _lease = lock(&recorded.old.id)?;
        if stock::read_checked(&journal, MAX_JOURNAL)? != raw {
            return Err(invalid());
        }
        recover_at(&root, &cache)
    })();
    with_context(result, root)
}

fn apply_verified(root: &Path, active: &Path, ready: &Ready) -> Result<()> {
    let before = &ready.installed;
    let after = &ready.bundle.receipt;
    if after.core_version != CORE
        || !newer(after, before)
        || stock::parse_receipt(&ready.installed_receipt_bytes)? != *before
        || stock::parse_receipt(&ready.bundle.receipt_bytes)? != *after
    {
        return Err(invalid());
    }
    if active.parent() != Some(root) {
        return Err(invalid());
    }
    let folder = active
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| single_folder(s))
        .ok_or_else(invalid)?
        .to_owned();
    verify_tree(active, before, &ready.installed_receipt_bytes)?;
    let cache = root.join(CACHE);
    make_dir(&cache, true)?;
    let slots = Slots::new(&cache, &before.id);
    make_dir(&slots.home, true)?;
    if present(&cache.join(PENDING))?
        || present(&slots.staging)?
        || present(&slots.replacement)?
        || present(&slots.retiring)?
    {
        return Err(invalid());
    }
    let prior = existing_previous(&slots, before, after)?;
    let j = Journal::create(ready, folder, prior.as_deref())?;
    j.parse()?;
    // A fixed isolated staging name prevents accumulating abandoned new
    // packages. On an interrupted *build* leave any ambiguous partial file
    // there for the owner rather than recursively removing it.
    make_dir(&slots.staging, false)?;
    if let Err(e) = stage_bundle(&ready.bundle, &slots.staging) {
        let _ = retire_subset(&slots.staging, after, &ready.bundle.receipt_bytes);
        return Err(e);
    }
    #[cfg(target_os = "linux")]
    if !crate::update::equal_stock_labels(active, &slots.staging)
        || !crate::update::equal_stock_labels(active, &slots.home)
    {
        // Directory exchange moves the label itself; never relabel to make
        // an incompatible update work. Fail safely, retaining old content.
        let _ = retire_subset(&slots.staging, after, &ready.bundle.receipt_bytes);
        return Err(invalid());
    }
    // Recheck both current and prior generations immediately before
    // committing the journal that gives us permission to move them.
    verify_tree(active, before, &ready.installed_receipt_bytes)?;
    if existing_previous(&slots, before, after)? != prior {
        return Err(invalid());
    }
    let bytes = serde_json::to_vec(&j).map_err(|_| invalid())?;
    if bytes.len() as u64 > MAX_JOURNAL {
        return Err(invalid());
    }
    write_record(&cache.join(PENDING), &bytes, false)?;
    let result = (|| {
        move_dir(&slots.staging, &slots.replacement)?;
        if prior.is_some() {
            move_dir(&slots.previous, &slots.retiring)?;
        }
        #[cfg(unix)]
        {
            if !crate::update::exchange_directories(active, &slots.replacement) {
                return Err(invalid());
            }
            move_dir(&slots.replacement, &slots.previous)?;
        }
        #[cfg(windows)]
        {
            move_dir(active, &slots.previous)?;
            move_dir(&slots.replacement, active)?;
        }
        sync_dir(root)?;
        sync_dir(&slots.home)
    })();
    let recovery = recover_at(root, &cache);
    let installed = verify_tree(active, after, &ready.bundle.receipt_bytes).is_ok();
    match recovery {
        Ok(()) if installed => Ok(()),
        Ok(()) => Err(result
            .err()
            .map_or_else(invalid, |e| format!("Original plugin restored: {e}"))),
        Err(e) if installed => Err(format!(
            "New plugin files are in place, but recovery requires attention before the plugin may start: {e}"
        )),
        Err(e) => Err(format!("Plugin recovery is incomplete: {e}")),
    }
}

fn stage_bundle(bundle: &Bundle, path: &Path) -> Result<()> {
    stock::stage(bundle, path)?;
    verify_tree(path, &bundle.receipt, &bundle.receipt_bytes)
}

// Before stopping or revoking an existing plugin, check what is already
// known without writing a stage, taking ownership, or changing any ACL.
pub(super) fn preflight(root: &Path, ready: &Ready) -> Result<()> {
    let result = (|| {
        if !crate::update::runtime_mutation_allowed() {
            return Err(invalid());
        }
        let root = root_dir(root)?;
        let original = std::path::absolute(&ready.dir).map_err(io_error)?;
        stock::private_root(&original)?;
        let active = original.canonicalize().map_err(io_error)?;
        if active.parent() != Some(&root)
            || !active
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(single_folder)
        {
            return Err(invalid());
        }
        let before = &ready.installed;
        let after = &ready.bundle.receipt;
        if after.core_version != CORE
            || !newer(after, before)
            || stock::parse_receipt(&ready.installed_receipt_bytes)? != *before
            || stock::parse_receipt(&ready.bundle.receipt_bytes)? != *after
        {
            return Err(invalid());
        }
        verify_tree(&active, before, &ready.installed_receipt_bytes)?;
        let cache = root.join(CACHE);
        if present(&cache)? {
            stock::private_root(&cache)?;
            if present(&cache.join(PENDING))? {
                return Err(invalid());
            }
            let slots = Slots::new(&cache, &before.id);
            if present(&slots.home)? {
                stock::private_root(&slots.home)?;
                if present(&slots.staging)?
                    || present(&slots.replacement)?
                    || present(&slots.retiring)?
                {
                    return Err(invalid());
                }
                existing_previous(&slots, before, after)?;
            }
        }
        Ok(())
    })();
    with_context(result, root)
}
pub(super) fn apply(root: &Path, ready: &Ready) -> Result<()> {
    let result = (|| {
        if !crate::update::runtime_mutation_allowed() {
            return Err(invalid());
        }
        let root = root_dir(root)?;
        let original = std::path::absolute(&ready.dir).map_err(io_error)?;
        stock::private_root(&original)?;
        let active = original.canonicalize().map_err(io_error)?;
        if active.parent() != Some(&root) {
            return Err(invalid());
        }
        // The host holds only this plugin's ownership lease. A journal for
        // any other ID must be recovered separately, under its own lease.
        if present(&root.join(CACHE).join(PENDING))? {
            return Err(invalid());
        }
        apply_verified(&root, &active, ready)
    })();
    with_context(result, root)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn bundle(version: &str, core: &str) -> Bundle {
        let files: BTreeMap<String, Vec<u8>> = BTreeMap::from([
            (
                "main.rhai".into(),
                format!("let version = \"{version}\"; fn on_startup() {{ notify(\"fixture started\"); }}").into_bytes(),
            ),
            (
                "plugin.toml".into(),
                format!(
                    "id='official-fixture'\nname='Fixture'\nversion='{version}'\nmain='main.rhai'\npermissions=['workspace.read']\n"
                )
                .into_bytes(),
            ),
        ]);
        let table: Vec<_> = files
            .iter()
            .map(|(path, bytes)| {
                let digest = ring::digest::digest(&ring::digest::SHA256, bytes);
                use std::fmt::Write;
                let mut hex = String::new();
                for b in digest.as_ref() {
                    write!(hex, "{b:02x}").unwrap();
                }
                serde_json::json!({"path":path,"size":bytes.len(),"sha256":hex})
            })
            .collect();
        let raw = serde_json::to_vec(&serde_json::json!({
            "schema":1,"id":"official-fixture","version":version,"core_version":core,
            "release_tag":format!("v{version}"),"files":table,
        }))
        .unwrap();
        Bundle {
            receipt: stock::parse_receipt(&raw).unwrap(),
            receipt_bytes: raw,
            files,
        }
    }
    fn ready(dir: &Path, old: &Bundle, new: Bundle) -> Ready {
        Ready {
            dir: dir.to_path_buf(),
            installed: old.receipt.clone(),
            installed_receipt_bytes: old.receipt_bytes.clone(),
            bundle: new,
        }
    }
    fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf, Bundle) {
        #[cfg(windows)]
        let tmp = tempfile::Builder::new()
            .prefix("rustcode-official-runtime-test-")
            .tempdir_in(std::env::home_dir().unwrap())
            .unwrap();
        #[cfg(unix)]
        let tmp = tempfile::tempdir().unwrap();
        let parent = tmp.path().canonicalize().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let root = parent.join("plugins");
        make_dir(&root, false).unwrap();
        let active = root.join("Official plugin");
        make_dir(&active, false).unwrap();
        let old = bundle("1.0.0", CORE);
        stage_bundle(&old, &active).unwrap();
        (tmp, root, active, old)
    }
    fn recover_test(root: &Path) -> Result<()> {
        recover_pending(root, |id| {
            assert_eq!(id, "official-fixture");
            let file = fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(root.parent().unwrap().join("fixture-owner.lock"))
                .map_err(io_error)?;
            file.try_lock().map_err(|_| invalid())?;
            Ok(file)
        })
    }
    fn prepare_interrupted(
        root: &Path,
        active: &Path,
        old: &Bundle,
        new: Bundle,
    ) -> (Slots, Ready) {
        let ready = ready(active, old, new);
        let cache = root.join(CACHE);
        make_dir(&cache, false).unwrap();
        let slots = Slots::new(&cache, &old.receipt.id);
        make_dir(&slots.home, false).unwrap();
        make_dir(&slots.replacement, false).unwrap();
        stage_bundle(&ready.bundle, &slots.replacement).unwrap();
        let j = Journal::create(
            &ready,
            active.file_name().unwrap().to_str().unwrap().to_owned(),
            None,
        )
        .unwrap();
        write_record(
            &cache.join(PENDING),
            &serde_json::to_vec(&j).unwrap(),
            false,
        )
        .unwrap();
        (slots, ready)
    }

    #[test]
    fn verified_backup_does_not_prevent_updating_after_manual_restore() {
        if !crate::update::runtime_mutation_allowed() { return; }
        let (_tmp, root, active, old) = fixture();
        let first = ready(&active, &old, bundle("1.0.5", CORE));
        apply(&root, &first).unwrap();
        let second = ready(&active, &first.bundle, bundle("1.1.0", CORE));
        apply(&root, &second).unwrap();
        // Simulate the user's manual restore. Do not touch the recovery slot.
        fs::rename(&active, root.join("manual-backup")).unwrap();
        make_dir(&active, false).unwrap();
        stage_bundle(&old, &active).unwrap();
        let older = ready(&active, &old, bundle("1.0.1", CORE));
        assert!(preflight(&root, &older).is_err());
        let update = ready(&active, &old, bundle("1.2.0", CORE));
        preflight(&root, &update).unwrap();
        apply(&root, &update).unwrap();
        verify_tree(&active, &update.bundle.receipt, &update.bundle.receipt_bytes).unwrap();
        let slots = Slots::new(&root.join(CACHE), &old.receipt.id);
        verify_tree(&slots.previous, &old.receipt, &old.receipt_bytes).unwrap();
        assert!(root.join("manual-backup").is_dir());
    }

    #[test]
    fn two_updates_replace_same_folder_keep_one_verified_previous_and_refuse_edits() {
        if !crate::update::runtime_mutation_allowed() {
            eprintln!(
                "Skipping runtime transaction fixture: elevated/root process may not replace executable plugin code"
            );
            return;
        }
        let (_tmp, root, active, old) = fixture();
        let first = ready(&active, &old, bundle("1.0.1", CORE));
        preflight(&root, &first).unwrap();
        assert!(!root.join(CACHE).exists());
        apply(&root, &first).unwrap();
        let second = ready(&active, &first.bundle, bundle("1.1.0", CORE));
        apply(&root, &second).unwrap();
        verify_tree(
            &active,
            &second.bundle.receipt,
            &second.bundle.receipt_bytes,
        )
        .unwrap();
        let slots = Slots::new(&root.join(CACHE), &old.receipt.id);
        verify_tree(
            &slots.previous,
            &first.bundle.receipt,
            &first.bundle.receipt_bytes,
        )
        .unwrap();
        assert!(!slots.retiring.exists() && !slots.replacement.exists() && !slots.staging.exists());
        assert!(!root.join(CACHE).join(PENDING).exists());
        fs::write(slots.previous.join("owner-note.txt"), b"do not delete").unwrap();
        let third = ready(&active, &second.bundle, bundle("1.2.0", CORE));
        assert!(preflight(&root, &third).is_err());
        assert!(apply(&root, &third).is_err());
        assert_eq!(
            fs::read(slots.previous.join("owner-note.txt")).unwrap(),
            b"do not delete"
        );
        verify_tree(
            &active,
            &second.bundle.receipt,
            &second.bundle.receipt_bytes,
        )
        .unwrap();
    }

    #[test]
    fn modified_running_plugin_is_not_replaced_and_preflight_writes_nothing() {
        if !crate::update::runtime_mutation_allowed() {
            eprintln!(
                "Skipping runtime transaction fixture: elevated/root process may not replace executable plugin code"
            );
            return;
        }
        let (_tmp, root, active, old) = fixture();
        let changed = active.join("main.rhai");
        fs::write(&changed, b"// locally edited").unwrap();
        let next = ready(&active, &old, bundle("1.0.1", CORE));
        assert!(preflight(&root, &next).is_err());
        assert!(apply(&root, &next).is_err());
        assert_eq!(fs::read(changed).unwrap(), b"// locally edited");
        assert!(!root.join(CACHE).exists());
    }

    #[cfg(windows)]
    #[test]
    fn missing_visible_folder_is_rolled_back_after_interruption() {
        if !crate::update::runtime_mutation_allowed() {
            eprintln!(
                "Skipping runtime transaction fixture: elevated/root process may not replace executable plugin code"
            );
            return;
        }
        let (_tmp, root, active, old) = fixture();
        let (slots, _) = prepare_interrupted(&root, &active, &old, bundle("1.0.1", CORE));
        move_dir(&active, &slots.previous).unwrap();
        assert!(!active.exists());
        recover_test(&root).unwrap();
        verify_tree(&active, &old.receipt, &old.receipt_bytes).unwrap();
        assert!(
            !slots.previous.exists()
                && !slots.replacement.exists()
                && !root.join(CACHE).join(PENDING).exists()
        );
    }

    #[cfg(unix)]
    #[test]
    fn atomic_exchange_interruption_keeps_new_and_completes_backup() {
        if !crate::update::runtime_mutation_allowed() {
            eprintln!(
                "Skipping runtime transaction fixture: elevated/root process may not replace executable plugin code"
            );
            return;
        }
        let (_tmp, root, active, old) = fixture();
        let (slots, new) = prepare_interrupted(&root, &active, &old, bundle("1.0.1", CORE));
        assert!(crate::update::exchange_directories(
            &active,
            &slots.replacement
        ));
        recover_test(&root).unwrap();
        verify_tree(&active, &new.bundle.receipt, &new.bundle.receipt_bytes).unwrap();
        verify_tree(&slots.previous, &old.receipt, &old.receipt_bytes).unwrap();
        assert!(!slots.replacement.exists() && !root.join(CACHE).join(PENDING).exists());
    }

    #[test]
    fn incomplete_rotation_never_deletes_unknown_backup_files() {
        if !crate::update::runtime_mutation_allowed() {
            eprintln!(
                "Skipping runtime transaction fixture: elevated/root process may not replace executable plugin code"
            );
            return;
        }
        let (_tmp, root, active, old) = fixture();
        let (_slots, _) = prepare_interrupted(&root, &active, &old, bundle("1.0.1", CORE));
        let slot = Slots::new(&root.join(CACHE), &old.receipt.id);
        fs::remove_file(slot.replacement.join("main.rhai")).unwrap();
        fs::write(slot.replacement.join("outside.txt"), b"personal").unwrap();
        assert!(recover_test(&root).is_err());
        verify_tree(&active, &old.receipt, &old.receipt_bytes).unwrap();
        assert!(slot.replacement.join("plugin.toml").exists());
        assert_eq!(
            fs::read(slot.replacement.join("outside.txt")).unwrap(),
            b"personal"
        );
        assert!(root.join(CACHE).join(PENDING).exists());
        fs::remove_file(slot.replacement.join("outside.txt")).unwrap(); // fixture owner removes it
        recover_test(&root).unwrap();
        assert!(!slot.replacement.exists() && !root.join(CACHE).join(PENDING).exists());
    }

    #[test]
    fn old_core_receipt_may_upgrade_but_journal_folder_cannot_escape() {
        if !crate::update::runtime_mutation_allowed() {
            eprintln!(
                "Skipping runtime transaction fixture: elevated/root process may not replace executable plugin code"
            );
            return;
        }
        let (_tmp, root, active, old) = fixture();
        // A genuinely old-core bundle cannot be staged by today's installer,
        // but its installed receipt can be authenticated from disk.
        let previous = bundle("1.0.0", "0.0.0");
        fs::write(active.join(MARKER), &previous.receipt_bytes).unwrap();
        verify_tree(&active, &previous.receipt, &previous.receipt_bytes).unwrap();
        let next = ready(&active, &previous, bundle("1.0.1", CORE));
        assert!(preflight(&root, &next).is_ok());
        let cache = root.join(CACHE);
        make_dir(&cache, false).unwrap();
        let mut j = Journal::create(&next, "Official plugin".into(), None).unwrap();
        j.folder = "../other-plugin".into();
        write_record(
            &cache.join(PENDING),
            &serde_json::to_vec(&j).unwrap(),
            false,
        )
        .unwrap();
        assert!(recover_test(&root).is_err());
        verify_tree(&active, &previous.receipt, &previous.receipt_bytes).unwrap();
        assert!(!root.parent().unwrap().join("other-plugin").exists());
        assert_eq!(old.receipt.id, previous.receipt.id);
    }
    #[test]
    fn host_update_revokes_existing_grant_preserves_storage_and_does_not_restart_other_plugins() {
        if !crate::update::runtime_mutation_allowed() {
            eprintln!("Skipping host runtime update fixture: elevated/root process");
            return;
        }
        use crate::plugin::{EditorContext, PluginHost, permission::Approval};
        let (tmp, root, active, old) = fixture();
        let home = tmp.path().canonicalize().unwrap();
        let config = home.join("config");
        let data = home.join("data");
        make_dir(&config, false).unwrap();
        make_dir(&data, false).unwrap();
        let other = root.join("other");
        make_dir(&other, false).unwrap();
        fs::write(
            other.join("plugin.toml"),
            b"id='other-fixture'\nname='Other'\nversion='1.0.0'\nmain='main.rhai'\n",
        )
        .unwrap();
        fs::write(other.join("main.rhai"), b"let ready = true;").unwrap();
        let mut host = PluginHost::default();
        host.set_paths(&config, &data);
        host.load(&root, &Default::default());
        let index = host
            .plugins
            .iter()
            .position(|p| p.id == "official-fixture")
            .unwrap();
        let other_index = host
            .plugins
            .iter()
            .position(|p| p.id == "other-fixture")
            .unwrap();
        let instance = host.plugins[other_index].info.instance;
        host.request_review("official-fixture");
        let review = host.pending_review().unwrap();
        let _ = host.approve(&review, &EditorContext::default());
        assert_eq!(host.plugins[index].approval, Approval::Granted);
        assert!(host.plugins[index].runtime.is_some());
        let storage = super::super::api::storage_path(&data, "official-fixture");
        fs::write(&storage, b"{\"personal\":true}").unwrap();
        host.runtime_updates.pending = Some(ready(&active, &old, bundle("1.0.1", CORE)));
        host.confirm_runtime_update().unwrap();
        assert_eq!(host.plugins[index].version, "1.0.1");
        assert_eq!(host.plugins[index].approval, Approval::Needed);
        assert!(host.plugins[index].runtime.is_none());
        assert_eq!(host.pending_review().unwrap().id, "official-fixture");
        assert_eq!(host.plugins[other_index].info.instance, instance);
        assert_eq!(fs::read(storage).unwrap(), b"{\"personal\":true}");
        let durable = super::super::permission::PermissionStore::load(
            config.join(super::super::PERMISSIONS_FILE),
        );
        assert_eq!(
            durable.approval("official-fixture", &host.plugins[index].grant().unwrap()),
            Approval::Needed
        );
        host.shutdown();
    }
    #[test]
    fn review_plugin_a4_2_failed_update_reports_only_a_restarted_old_runtime() {
        if !crate::update::runtime_mutation_allowed() { return; }
        let (tmp, root, active, old) = fixture();
        let home = tmp.path().canonicalize().unwrap();
        let config = home.join("config");
        let data = home.join("data");
        make_dir(&config, false).unwrap();
        make_dir(&data, false).unwrap();
        let mut host = crate::plugin::PluginHost::default();
        host.set_paths(&config, &data);
        host.load(&root, &Default::default());
        host.request_review("official-fixture");
        let review = host.pending_review().unwrap();
        let _ = host.approve(&review, &crate::plugin::EditorContext::default());
        let index = host.plugins.iter().position(|p| p.id == "official-fixture").unwrap();
        assert!(host.plugins[index].runtime.is_some());
        let before = host.plugins[index].info.instance;
        let competing = super::super::settings::checked_update_owner(&data, "official-fixture").unwrap();
        competing.try_lock_shared().unwrap();
        host.runtime_updates.pending = Some(ready(&active, &old, bundle("1.0.1", CORE)));
        let failed = host.confirm_runtime_update().unwrap_err();
        assert!(failed.restarted);
        assert!(host.plugins[index].runtime.is_some());
        assert_ne!(host.plugins[index].info.instance, before);
        assert_eq!(host.plugins[index].version, "1.0.0");
        let effects = host.updated_plugin_startup("official-fixture", &crate::plugin::EditorContext::default());
        assert!(effects.iter().any(|effect| matches!(effect, crate::plugin::PluginEffect::Notify(text) if text == "fixture started")), "{effects:?}");
        // A preflight/absent update error must never deliver Startup twice.
        let absent = host.confirm_runtime_update().unwrap_err();
        assert!(!absent.restarted);
        host.shutdown();
    }

}
