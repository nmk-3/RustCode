//! Installed Windows and explicitly confirmed archive updates have separate policies.
mod archive;
mod archive_apply;
#[cfg(windows)]
mod archive_helper;
mod archive_release;
mod archive_unpack;
pub(crate) mod identity;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::installer_language;

use eframe::egui;

/// Create missing application-owned state directories with private permissions.
/// Do not change the permissions of any pre-existing user or system directory.
pub(crate) fn create_private_dirs(path: &std::path::Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(path)
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(path)
    }
}

#[cfg(unix)]
fn prepare_user_dirs() {
    // Before settings and plugin owner locks create their parents under the
    // caller's umask. Ordinary writes retain their established error handling.
    let data = crate::paths::data_dir();
    for path in [
        crate::paths::config_dir(),
        data.join("plugin-storage"),
        crate::paths::plugins_dir(),
    ] {
        if let Err(error) = create_private_dirs(&path) {
            eprintln!("RustCode: Could not prepare state directory {}: {error}", path.display());
        }
    }
}

#[cfg(all(unix, test))]
#[test]
fn new_state_dirs_are_private_under_common_umasks() {
    if !isolated_umasks("update::new_state_dirs_are_private_under_common_umasks") {
        return;
    }
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let dir = tempfile::tempdir().unwrap();
    let existing = dir.path().join("existing");
    std::fs::create_dir(&existing).unwrap();
    std::fs::set_permissions(&existing, std::fs::Permissions::from_mode(0o775)).unwrap();
    let path = existing.join("new/data/plugin-storage");
    create_private_dirs(&path).unwrap();
    assert_eq!(std::fs::metadata(&existing).unwrap().mode() & 0o777, 0o775);
    for path in [existing.join("new"), existing.join("new/data"), path] {
        assert_eq!(std::fs::metadata(path).unwrap().mode() & 0o777, 0o700);
    }
}

// Reuse the archive updater's exact directory and redirect policies for
// explicitly installed, pinned language server binaries.
pub(crate) fn ensure_managed_directory(path: &std::path::Path) -> std::io::Result<()> {
    archive_apply::ensure_dir(path).map_err(|_| std::io::Error::other("Unsafe managed language server directory"))
}
pub(crate) fn official_asset_redirect(url: &str) -> bool {
    archive_release::github_asset(url)
}

// Shared checks for owner-controlled plugin update storage.
pub(crate) fn trusted_data_ancestor(path: &std::path::Path) -> bool {
    archive_apply::trusted_data_ancestor(path).is_ok()
}

pub(crate) fn private_data_member(path: &std::path::Path) -> bool {
    archive_apply::private_data_member(path).is_ok()
}
#[cfg(unix)]
pub(crate) fn repair_legacy_plugin_owner_lease(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::ffi::OsStrExt;
    let parent = path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    let name = std::ffi::CString::new(path.file_name().ok_or(std::io::ErrorKind::InvalidInput)?.as_bytes())?;
    let file = archive_apply::posix_lease(parent, &name, false).map_err(|_| std::io::Error::other("Cannot repair legacy plugin owner lease"))?;
    file.unlock()?;
    Ok(file)
}
pub(crate) fn move_directory_no_replace(from: &std::path::Path, to: &std::path::Path) -> bool {
    archive_apply::publish(from,to).is_ok()
}
#[cfg(unix)]
pub(crate) fn exchange_directories(a: &std::path::Path, b: &std::path::Path) -> bool {
    archive_apply::exchange(a,b).is_ok()
}
pub(crate) fn runtime_mutation_allowed() -> bool {
    archive_apply::runtime_mutation_allowed()
}
pub(crate) fn stock_data_member(path: &std::path::Path, directory: bool) -> bool {
    archive_apply::stock_metadata(path,directory).is_ok()
}

#[cfg(target_os = "linux")]
pub(crate) fn equal_stock_labels(a: &std::path::Path, b: &std::path::Path) -> bool {
    archive_apply::same_linux_label(a, b).is_ok()
}

#[cfg(unix)]
pub(crate) fn official_language_lease(cache: &std::path::Path) -> Result<std::fs::File, String> {
    archive_apply::posix_lease(cache, c"updates.lock", false).map_err(|error| {
        if error == archive_release::Failure::Invalid {
            "Invalid official language-pack update".to_owned()
        } else {
            "Another official language update is in progress".to_owned()
        }
    })
}

#[cfg(unix)]
pub(crate) fn revalidate_official_language_lease(cache: &std::path::Path, lease: &std::fs::File) -> bool {
    archive_apply::revalidate_posix_lease(cache, c"updates.lock", lease, false).is_ok()
}

// Run permission regressions in isolated copies of the test executable.
// umask is process-wide: never change it in the parallel test runner.
#[cfg(all(test, unix))]
pub(crate) fn isolated_umasks(test: &str) -> bool {
    const CHILD: &str = "RUSTCODE_TEST_ISOLATED_UMASK";
    if std::env::var(CHILD).ok().as_deref() == Some(test) {
        return true;
    }
    use std::os::unix::process::CommandExt;
    for mask in [0o022, 0o002] {
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command.args(["--exact", test, "--nocapture", "--test-threads=1"])
            .env(CHILD, test)
            .env_remove("RUSTCODE_HOME");
        // SAFETY: umask is async-signal-safe and runs only in the child
        // between fork and exec. The parent's mask is unchanged.
        unsafe {
            command.pre_exec(move || {
                libc::umask(mask);
                Ok(())
            });
        }
        let output = command.output().unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed; 0 failed"),
            "umask {mask:o}: {stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    false
}

// Hold the shared installation lease before settings or plug-ins are loaded.
static PREPARED: std::sync::Mutex<Option<archive_apply::Installation>> =
    std::sync::Mutex::new(None);

static STARTUP_NOTICE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

#[cfg(unix)]
fn startup_notice(text: String) {
    if let Ok(mut notice) = STARTUP_NOTICE.lock() {
        *notice = Some(text);
    }
}

pub(crate) fn preflight() -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        match archive_apply::Installation::detect_startup() {
            Ok(installation) => {
                let Ok(mut prepared) = PREPARED.lock() else {
                    return false;
                };
                *prepared = installation;
                #[cfg(unix)]
                prepare_user_dirs();
                return true;
            }
            Err(error) if error != archive_release::Failure::Invalid && std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Err(error) => {
                let text = archive_apply::startup_error_message(error);
                eprintln!("RustCode: {text}");
                // Release builds on Windows have no console. Use the native
                // error dialog also for desktop launches on macOS/Linux.
                #[cfg(target_os = "linux")]
                let desktop = std::env::var_os("DISPLAY").is_some()
                    || std::env::var_os("WAYLAND_DISPLAY").is_some();
                #[cfg(not(target_os = "linux"))]
                let desktop = true;
                if desktop {
                    rfd::MessageDialog::new()
                        .set_title("RustCode")
                        .set_level(rfd::MessageLevel::Error)
                        .set_description(&text)
                        .show();
                }
                return false;
            }
        }
    }
}

#[cfg(windows)]
pub(crate) fn archive_helper_entry() -> Option<i32> {
    archive_helper::entry()
}

#[derive(Default)]
pub(crate) struct Updater {
    #[cfg(windows)]
    installed: windows::Updater,
    archive: Option<archive::ArchiveUpdater>,
    #[cfg(target_os = "macos")]
    mac_notes: archive::Notes,
}

impl Updater {
    pub fn new() -> Self {
        let archive = PREPARED
            .lock()
            .ok()
            .and_then(|mut prepared| prepared.take())
            .map(archive::ArchiveUpdater::new);
        Self {
            #[cfg(windows)]
            installed: if archive.is_none() { windows::Updater::new() } else { windows::Updater::default() },
            archive,
            #[cfg(target_os = "macos")]
            mac_notes: archive::Notes::open_mac(),
        }
    }
    pub fn check_now(&mut self, ctx: &egui::Context, enabled: bool) -> String {
        if let Some(updater) = &mut self.archive {
            return updater.check_now(ctx, enabled);
        }
        #[cfg(windows)]
        {
            self.installed.check_now(ctx, enabled)
        }
        #[cfg(not(windows))]
        {
            let _ = (ctx, enabled);
            crate::i18n::t("Automatic updates require a supported archive or installer installation of RustCode.").into_owned()
        }
    }
    pub fn poll(&mut self, ctx: &egui::Context, enabled: bool) -> Option<String> {
        if let Ok(mut notice) = STARTUP_NOTICE.lock()
            && let Some(text) = notice.take()
        {
            return Some(text);
        }
        if let Some(updater) = &mut self.archive {
            return updater.poll(ctx, enabled);
        }
        #[cfg(windows)]
        {
            self.installed.poll(ctx, enabled)
        }
        #[cfg(not(windows))]
        {
            let _ = (ctx, enabled);
            None
        }
    }
    pub fn offer(&self) -> Option<&str> {
        self.archive
            .as_ref()
            .and_then(archive::ArchiveUpdater::offer)
    }
    pub fn offer_destination(&self) -> Option<String> {
        self.archive.as_ref()?.offer_destination()
    }
    pub fn confirm(&mut self, ctx: &egui::Context, enabled: bool, accept: bool) -> Option<String> {
        self.archive.as_mut()?.confirm(ctx, enabled, accept)
    }
    pub fn changelog(&self) -> Option<&str> {
        #[cfg(target_os = "macos")]
        if let Some(body) = self.mac_notes.body() {
            return Some(body);
        }
        if let Some(updater) = &self.archive {
            return updater.changelog();
        }
        #[cfg(windows)]
        { self.installed.changelog() }
        #[cfg(not(windows))]
        { None }
    }
    pub fn acknowledge_changelog(&mut self) -> bool {
        #[cfg(target_os = "macos")]
        if self.mac_notes.body().is_some() {
            return self.mac_notes.acknowledge();
        }
        if let Some(updater) = &mut self.archive {
            return updater.acknowledge_changelog();
        }
        #[cfg(windows)]
        { self.installed.acknowledge_changelog() }
        #[cfg(not(windows))]
        { true }
    }
    pub fn on_exit(&mut self, enabled: bool) {
        if let Some(updater) = self.archive.take() {
            updater.on_exit(enabled);
            return;
        }
        #[cfg(windows)]
        self.installed.on_exit(enabled);
        #[cfg(not(windows))]
        let _ = enabled;
    }
}
