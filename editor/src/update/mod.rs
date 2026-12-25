//! Installed Windows and explicitly confirmed archive updates have separate policies.
mod archive;
mod archive_apply;
#[cfg(windows)]
mod archive_helper;
mod archive_release;
mod archive_unpack;
#[cfg(windows)]
mod windows;

use eframe::egui;

// Hold the shared installation lease before settings or plug-ins are loaded.
static PREPARED: std::sync::Mutex<Option<archive_apply::Installation>> =
    std::sync::Mutex::new(None);

pub(crate) fn preflight() -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        match archive_apply::Installation::detect_startup() {
            Ok(installation) => {
                let Ok(mut prepared) = PREPARED.lock() else {
                    return false;
                };
                *prepared = installation;
                return true;
            }
            Err(_) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Err(_) => {
                eprintln!(
                    "RustCode: An update may be in progress. Try opening RustCode again in a moment."
                );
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
        Self {
            #[cfg(windows)]
            installed: windows::Updater::new(),
            archive: PREPARED
                .lock()
                .ok()
                .and_then(|mut prepared| prepared.take())
                .map(archive::ArchiveUpdater::new),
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
        self.archive
            .as_ref()
            .and_then(archive::ArchiveUpdater::changelog)
    }
    pub fn acknowledge_changelog(&mut self) -> bool {
        #[cfg(target_os = "macos")]
        if self.mac_notes.body().is_some() {
            return self.mac_notes.acknowledge();
        }
        self.archive
            .as_mut()
            .is_none_or(archive::ArchiveUpdater::acknowledge_changelog)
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
