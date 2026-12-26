//! Update checks and downloads run off the GUI thread; applying a package always
//! requires an explicit decision bound to its exact version and digest.
use crate::update::identity::parse_version as numbers;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

use super::archive_apply::{Installation, Ready};
use super::archive_release::{self, ArchiveRelease, Failure};
use super::archive_unpack;
use crate::i18n::{t, tf};
use eframe::egui;

const CURRENT: &str = env!("CARGO_PKG_VERSION");
const INTERVAL: Duration = Duration::from_secs(12 * 60 * 60);
const RETRY: Duration = Duration::from_secs(60 * 60);
const MAX_NOTES: u64 = 64 * 1024;

enum Message {
    Checked(Result<Option<ArchiveRelease>, Failure>),
    Prepared(Result<Ready, Failure>),
}
struct Job {
    inbox: mpsc::Receiver<Message>,
    stop: Arc<AtomicBool>,
    manual: bool,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

pub(super) struct ArchiveUpdater {
    installation: Installation,
    job: Option<Job>,
    offered: Option<ArchiveRelease>,
    ready: Option<Ready>,
    next: Option<Instant>,
    notes: Notes,
    outcome: Option<String>,
}

fn failure_message(failure: Failure, manual: bool) -> Option<String> {
    match failure {
        Failure::Cancelled => None,
        Failure::Network if !manual => None,
        Failure::Network => Some(t("Could not check for updates. Try again later.").into_owned()),
        Failure::Invalid => {
            Some(t("Could not verify the update. Nothing was installed.").into_owned())
        }
        Failure::Disk => Some(
            t("Could not save the update. Check your disk space and permissions.").into_owned(),
        ),
    }
}

fn ready_message(version: &str, path: &Path) -> String {
    tf(
        "RustCode {version} is ready. Quit RustCode to install it at {path}.",
        &[("version", &version), ("path", &path.display())],
    )
}

impl ArchiveUpdater {
    pub(super) fn new(installation: Installation) -> Self {
        #[cfg(not(target_os = "macos"))]
        let notes = Notes::open(&installation);
        #[cfg(target_os = "macos")]
        let notes = Notes::default();
        let outcome = read_outcome(&installation);
        Self {
            installation,
            job: None,
            offered: None,
            ready: None,
            next: Some(Instant::now() + Duration::from_secs(5)),
            notes,
            outcome,
        }
    }
    fn schedule(&mut self, ctx: &egui::Context, delay: Duration) {
        self.next = Some(Instant::now() + delay);
        ctx.request_repaint_after(delay);
    }
    fn cancel(&mut self) {
        self.job = None;
        self.offered = None;
        self.ready = None;
        self.next = None;
    }

    fn launch(
        &mut self,
        ctx: &egui::Context,
        manual: bool,
        work: impl FnOnce(&AtomicBool) -> Message + Send + 'static,
    ) -> Result<(), Failure> {
        let (sender, inbox) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = stop.clone();
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("rustcode-archive-update".into())
            .spawn(move || {
                let result = work(&cancelled);
                let _ = sender.send(result);
                ctx.request_repaint();
            })
            .map_err(|_| Failure::Disk)?;
        self.job = Some(Job {
            inbox,
            stop,
            manual,
        });
        self.next = None;
        Ok(())
    }
    fn check(&mut self, ctx: &egui::Context, manual: bool) -> Result<(), Failure> {
        let kind = self.installation.kind;
        self.launch(ctx, manual, move |_| {
            Message::Checked(archive_release::latest(CURRENT, kind))
        })
    }

    pub(super) fn check_now(&mut self, ctx: &egui::Context, enabled: bool) -> String {
        if !enabled {
            return t("Turn on Automatic Updates in Settings to check for updates.").into_owned();
        }
        if let Some(ready) = &self.ready {
            return ready_message(&ready.release.version, &self.installation.root);
        }
        if self.offered.is_some() {
            ctx.request_repaint();
        } else if let Some(job) = &mut self.job {
            job.manual = true;
        } else if self.check(ctx, true).is_err() {
            return t("Could not check for updates. Try again later.").into_owned();
        }
        t("Checking for updates…").into_owned()
    }
    pub(super) fn offer(&self) -> Option<&str> {
        self.offered
            .as_ref()
            .map(|release| release.version.as_str())
    }
    pub(super) fn offer_destination(&self) -> Option<String> {
        self.offered.as_ref()?;
        self.installation.root.to_str().map(str::to_owned)
    }
    pub(super) fn confirm(
        &mut self,
        ctx: &egui::Context,
        enabled: bool,
        accept: bool,
    ) -> Option<String> {
        let release = self.offered.take()?;
        if !enabled {
            self.cancel();
            return None;
        }
        if !accept {
            self.schedule(ctx, INTERVAL);
            return None;
        }
        let cache = self.installation.cache.clone();
        let message = tf(
            "Downloading RustCode {version}…",
            &[("version", &release.version)],
        );
        match self.launch(ctx, true, move |stop| {
            Message::Prepared(prepare(&cache, release, stop))
        }) {
            Ok(()) => Some(message),
            Err(error) => {
                self.schedule(ctx, RETRY);
                failure_message(error, true)
            }
        }
    }
    pub(super) fn poll(&mut self, ctx: &egui::Context, enabled: bool) -> Option<String> {
        if let Some(outcome) = self.outcome.take() {
            return Some(outcome);
        }
        if !enabled {
            self.cancel();
            return None;
        }
        if self.ready.is_some() || self.offered.is_some() {
            return None;
        }
        let Some(job) = self.job.as_ref() else {
            let now = Instant::now();
            if let Some(next) = self.next
                && next > now
            {
                ctx.request_repaint_after(next - now);
            } else if self.check(ctx, false).is_err() {
                self.schedule(ctx, RETRY);
            }
            return None;
        };
        let manual = job.manual;
        let result = match job.inbox.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => Message::Checked(Err(Failure::Network)),
        };
        self.job = None;
        match result {
            Message::Checked(Ok(Some(release))) => {
                if self.installation.root.to_str().is_none() {
                    self.schedule(ctx, RETRY);
                    return failure_message(Failure::Disk, manual);
                }
                self.offered = Some(release);
                ctx.request_repaint();
                None
            }
            Message::Checked(Ok(None)) => {
                self.schedule(ctx, INTERVAL);
                manual.then(|| t("RustCode is up to date.").into_owned())
            }
            Message::Prepared(Ok(ready)) => {
                let msg = ready_message(&ready.release.version, &self.installation.root);
                self.ready = Some(ready);
                Some(msg)
            }
            Message::Checked(Err(e)) | Message::Prepared(Err(e)) => {
                self.schedule(ctx, RETRY);
                failure_message(e, manual)
            }
        }
    }
    pub(super) fn changelog(&self) -> Option<&str> {
        self.notes.body.as_deref()
    }
    pub(super) fn acknowledge_changelog(&mut self) -> bool {
        self.notes.acknowledge()
    }

    pub(super) fn on_exit(mut self, enabled: bool) {
        if !enabled || std::thread::panicking() {
            return;
        }
        // No awaiting a download during shutdown. Only a result from an already
        // approved job can be consumed here, never a freshly checked offer.
        let ready = self.ready.take().or_else(|| {
            self.job
                .as_ref()?
                .inbox
                .try_iter()
                .find_map(|message| match message {
                    Message::Prepared(Ok(ready)) => Some(ready),
                    _ => None,
                })
        });
        if let Some(ready) = ready {
            let cache = self.installation.cache.clone();
            let version = ready.release.version.clone();
            match self.installation.apply(ready) {
                #[cfg(not(windows))]
                Ok(super::archive_apply::ApplyOutcome::Installed) => {
                    let _ = record_outcome(&cache, &version, true);
                }
                #[cfg(windows)]
                Ok(super::archive_apply::ApplyOutcome::Deferred) => {} // The helper reports its actual result.
                Err(_) => {
                    let _ = record_outcome(&cache, &version, false);
                }
            }
        }
    }
}
#[derive(serde::Serialize, serde::Deserialize)]
struct Outcome {
    version: String,
    installed: bool,
}
fn installed_message(version: &str, path: &Path) -> String {
    tf(
        "RustCode {version} was installed at {path}.",
        &[("version", &version), ("path", &path.display())],
    )
}
pub(super) fn record_outcome(cache: &Path, version: &str, installed: bool) -> std::io::Result<()> {
    let path = cache.join("last-update-outcome.json");
    if path.symlink_metadata().is_ok_and(|m| !regular(&m)) {
        return Err(std::io::Error::other("Invalid update outcome"));
    }
    let mut file = tempfile::NamedTempFile::new_in(cache)?;
    serde_json::to_writer(
        &mut file,
        &Outcome {
            version: version.to_owned(),
            installed,
        },
    )?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}
fn read_outcome(inst: &Installation) -> Option<String> {
    let path = inst.cache.join("last-update-outcome.json");
    let outcome: Outcome = serde_json::from_str(&read_bounded(&path, 1024)?).ok()?;
    let version = numbers(&outcome.version)?;
    let current = numbers(CURRENT)?;
    let text = if outcome.installed && version == current {
        installed_message(&outcome.version, &inst.root)
    } else if !outcome.installed && version >= current {
        tf(
            "Could not complete the update. Check the recovery folder at {path}.",
            &[("path", &inst.cache.display())],
        )
    } else {
        return None;
    };
    let _ = fs::remove_file(path);
    Some(text)
}
pub(super) fn create_stage(cache: &Path) -> Result<tempfile::TempDir, Failure> {
    let mut builder = tempfile::Builder::new();
    builder.prefix("archive-stage-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    builder.tempdir_in(cache).map_err(|_| Failure::Disk)
}

fn prepare(cache: &Path, release: ArchiveRelease, stop: &AtomicBool) -> Result<Ready, Failure> {
    let staging = create_stage(cache)?;
    let archive = staging.path().join(release.kind.filename(&release.version));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options.open(&archive).map_err(|_| Failure::Disk)?;
    archive_release::download_verified(&release, &mut file, stop)?;
    file.sync_all().map_err(|_| Failure::Disk)?;
    drop(file);
    if stop.load(Ordering::Relaxed) {
        return Err(Failure::Cancelled);
    }
    let package_root = archive_unpack::unpack(&archive, staging.path(), &release, stop)?;
    if stop.load(Ordering::Relaxed) {
        return Err(Failure::Cancelled);
    }
    Ok(Ready {
        release,
        staging,
        package_root,
    })
}

fn regular(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.is_file() && meta.file_attributes() & 0x400 == 0
    }
    #[cfg(not(windows))]
    {
        meta.is_file() && !meta.is_symlink()
    }
}
fn read_bounded(path: &Path, limit: u64) -> Option<String> {
    if !regular(&path.symlink_metadata().ok()?) {
        return None;
    }
    let mut data = Vec::new();
    File::open(path)
        .ok()?
        .take(limit + 1)
        .read_to_end(&mut data)
        .ok()?;
    if data.len() as u64 > limit {
        return None;
    }
    String::from_utf8(data).ok()
}
/// The cache is per detected install location. A fresh install records its version
/// without opening a modal, and changing to a newer build opens the bundled release
/// notes only after that build has actually started. Its acknowledgement is durable.
#[derive(Default)]
pub(super) struct Notes {
    state: Option<PathBuf>,
    body: Option<String>,
    _lease: Option<File>,
}
impl Notes {
    #[cfg(not(target_os = "macos"))]
    fn open(inst: &Installation) -> Self {
        Self::open_in(&inst.cache, &inst.root.join("RELEASE_NOTES.md"))
    }
    // Gatekeeper may run a quarantined new .app through App Translocation.
    // Read only the bundled, inert notes and keep acknowledgment in the normal
    // user config directory, independently of whether this bundle can self-update.
    #[cfg(target_os = "macos")]
    pub(super) fn open_mac() -> Self {
        match mac_notes_paths() {
            Some((cache, path)) => Self::open_in(&cache, &path),
            None => Self::default(),
        }
    }
    #[cfg(any(target_os = "macos", windows))]
    pub(super) fn body(&self) -> Option<&str> {
        self.body.as_deref()
    }

    // The successful Setup run, not a launch of the previous app, proves an upgrade.
    // That also covers upgrades from releases without a last-seen-version marker.
    #[cfg(any(windows, test))]
    pub(super) fn open_setup(cache: &Path, path: &Path, evidence: Option<(&str, &str)>) -> Self {
        let Some((previous, target)) = evidence else {
            return Self::default();
        };
        let (Some(previous), Some(current)) = (numbers(previous), numbers(CURRENT)) else {
            return Self::default();
        };
        if target != CURRENT || previous >= current {
            return Self::default();
        }
        Self::open_from(cache, path, Some(previous))
    }

    fn open_in(cache: &Path, path: &Path) -> Self {
        Self::open_from(cache, path, None)
    }

    fn open_from(cache: &Path, path: &Path, setup_previous: Option<[u16; 3]>) -> Self {
        let state = cache.join("last-seen-version");
        let lock = cache.join("release-notes.lock");
        if lock.symlink_metadata().is_ok_and(|m| !regular(&m)) {
            return Self::default();
        }
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        let Ok(lease) = options.open(lock) else {
            return Self::default();
        };
        if lease.try_lock().is_err() {
            return Self::default();
        }
        let mut notes = Self {
            state: Some(state.clone()),
            body: None,
            _lease: Some(lease),
        };
        let previous = match state.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if let Some(previous) = setup_previous {
                    // No preexisting app state, but the installer proved a real upgrade.
                    Some(previous)
                } else {
                    let _ = notes.mark();
                    notes._lease = None;
                    return notes;
                }
            }
            Ok(_) => read_bounded(&state, 32).and_then(|v| numbers(v.trim())),
            Err(_) => None,
        };
        if let (Some(previous), Some(current)) = (previous, numbers(CURRENT))
            && previous < current
        {
            notes.body = read_bounded(path, MAX_NOTES).filter(|text| !text.trim().is_empty());
        }
        if notes.body.is_none() {
            notes._lease = None;
        }
        notes
    }
    fn mark(&self) -> std::io::Result<()> {
        let Some(state) = &self.state else {
            return Ok(());
        };
        if state.symlink_metadata().is_ok_and(|m| !regular(&m)) {
            return Err(std::io::Error::other("Invalid release notes state"));
        }
        let mut file = tempfile::NamedTempFile::new_in(
            state
                .parent()
                .ok_or_else(|| std::io::Error::other("Invalid state"))?,
        )?;
        file.write_all(CURRENT.as_bytes())?;
        file.as_file().sync_all()?;
        file.persist(state).map_err(|error| error.error)?;
        Ok(())
    }
    pub(super) fn acknowledge(&mut self) -> bool {
        if self.body.take().is_none() {
            return true;
        }
        let ok = self.mark().is_ok();
        self._lease = None;
        ok
    }
}

#[cfg(target_os = "macos")]
fn mac_notes_paths() -> Option<(PathBuf, PathBuf)> {
    use std::os::unix::fs::DirBuilderExt;
    if std::env::var_os("RUSTCODE_HOME").is_some() {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    if exe.file_name()?.to_str()? != "rustcode" {
        return None;
    }
    let bundle = crate::platform::paths::macos::bundle_root(&exe)?;
    let resources = bundle.join("Contents/Resources");
    let marker: serde_json::Value = serde_json::from_str(&read_bounded(
        &resources.join("rustcode-archive.json"),
        1024,
    )?)
    .ok()?;
    let kind = if cfg!(target_arch = "aarch64") {
        "macos-arm64"
    } else {
        "macos-x86_64"
    };
    if marker.get("version")?.as_str()? != CURRENT || marker.get("kind")?.as_str()? != kind {
        return None;
    }
    let home = std::env::home_dir()?.canonicalize().ok()?;
    let cache = crate::paths::config_dir().join("archive-release-notes");
    let relative = cache.strip_prefix(&home).ok()?;
    let mut dir = home;
    super::archive_apply::protected(&dir).ok()?;
    for component in relative.components() {
        let std::path::Component::Normal(part) = component else {
            return None;
        };
        dir.push(part);
        match fs::symlink_metadata(&dir) {
            Ok(metadata) if metadata.is_dir() && !metadata.is_symlink() => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                fs::DirBuilder::new().mode(0o700).create(&dir).ok()?;
            }
            _ => return None,
        }
        super::archive_apply::protected(&dir).ok()?;
    }
    Some((dir, resources.join("RELEASE_NOTES.md")))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn version_order_is_numeric_and_canonical() {
        assert!(numbers("0.10.0") > numbers("0.9.0"));
        assert_eq!(numbers("0.01.0"), None);
        assert_eq!(numbers("0.1.0-preview"), None);
    }
    #[test]
    fn new_release_notes_are_shown_once_after_acknowledgement() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes");
        fs::write(&path, "new release").unwrap();
        assert!(Notes::open_in(dir.path(), &path).body.is_none());
        let state = dir.path().join("last-seen-version");
        assert_eq!(fs::read_to_string(&state).unwrap(), CURRENT);
        fs::write(&state, "0.0.0").unwrap();
        let mut first = Notes::open_in(dir.path(), &path);
        assert_eq!(first.body.as_deref(), Some("new release"));
        // A second concurrent instance must not display a second copy of the notes.
        assert!(Notes::open_in(dir.path(), &path).body.is_none());
        assert_eq!(fs::read_to_string(&state).unwrap(), "0.0.0");
        assert!(first.acknowledge());
        assert_eq!(fs::read_to_string(&state).unwrap(), CURRENT);
        assert!(Notes::open_in(dir.path(), &path).body.is_none());
    }
    #[test]
    fn setup_upgrade_from_legacy_version_is_shown_once_and_after_ack() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("RELEASE_NOTES.md");
        fs::write(&path, "new release").unwrap();
        let state = dir.path().join("last-seen-version");
        let evidence = Some(("0.0.0", CURRENT));

        let pending = Notes::open_setup(dir.path(), &path, evidence);
        assert_eq!(pending.body.as_deref(), Some("new release"));
        assert!(!state.exists());
        assert!(Notes::open_setup(dir.path(), &path, evidence).body.is_none());
        // Closing the app before acknowledgment must not consume the release notes.
        drop(pending);
        let mut pending = Notes::open_setup(dir.path(), &path, evidence);
        assert_eq!(pending.body.as_deref(), Some("new release"));
        assert!(pending.acknowledge());
        assert_eq!(fs::read_to_string(&state).unwrap(), CURRENT);
        assert!(Notes::open_setup(dir.path(), &path, evidence).body.is_none());
    }

    #[test]
    fn setup_requires_verified_older_version_for_current_target() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("RELEASE_NOTES.md");
        fs::write(&path, "new release").unwrap();
        let state = dir.path().join("last-seen-version");
        for evidence in [None, Some((CURRENT, CURRENT)), Some(("0.0.0", "65535.65535.65535")),
            Some(("0.0.00", CURRENT)), Some(("65535.65535.65535", CURRENT))]
        {
            assert!(Notes::open_setup(dir.path(), &path, evidence).body.is_none(), "{evidence:?}");
            assert!(!state.exists(), "fresh installations should not write an acknowledgment");
        }
        // Preserved data from an old uninstalled copy is not evidence of a new upgrade.
        fs::write(&state, "0.0.0").unwrap();
        assert!(Notes::open_setup(dir.path(), &path, None).body.is_none());
        let configured_upgrade = Notes::open_setup(dir.path(), &path, Some(("0.0.0", CURRENT)));
        assert_eq!(configured_upgrade.body.as_deref(), Some("new release"));
    }

    #[test]
    fn notes_read_is_size_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes");
        fs::write(&path, "new version").unwrap();
        assert_eq!(read_bounded(&path, 20).as_deref(), Some("new version"));
        assert_eq!(read_bounded(&path, 4), None);
    }
}
