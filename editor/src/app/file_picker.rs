use std::path::PathBuf;

use super::App;

impl App {
    // Keep only a weak reference: eframe owns the native window and can replace it.
    #[cfg(target_os = "linux")]
    pub(super) fn remember_picker_window(&mut self, window: Option<&std::sync::Arc<winit::window::Window>>) {
        self.picker_window = window.map(std::sync::Arc::downgrade).unwrap_or_default();
    }

    /// rfd returns None both for Cancel and when it cannot display any chooser.
    pub(super) fn choose_path(
        &mut self,
        dialog: rfd::FileDialog,
        pick: impl FnOnce(rfd::FileDialog) -> Option<PathBuf>,
    ) -> Option<PathBuf> {
        #[cfg(target_os = "linux")]
        {
            // rfd stores raw handles internally. Keep the real Wayland window alive
            // until the synchronous portal request and xdg-foreign export are finished.
            // X11 and headless/fallback behavior remain unchanged.
            let parent = self.picker_window.upgrade().filter(|window| linux::is_wayland(window));
            let dialog = match &parent {
                Some(window) => dialog.set_parent(window.as_ref()),
                None => dialog,
            };
            let (path, failed) = linux::observe(|| pick(dialog));
            drop(parent);
            if path.is_none() && failed {
                self.notify(linux::HELP);
            }
            path
        }
        #[cfg(not(target_os = "linux"))]
        pick(dialog)
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::cell::Cell;
    use std::sync::Once;
    use winit::raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};

    pub(super) fn is_wayland(window: &winit::window::Window) -> bool {
        matches!(window.window_handle().map(|handle| handle.as_raw()), Ok(RawWindowHandle::Wayland(_)))
            && matches!(window.display_handle().map(|handle| handle.as_raw()), Ok(RawDisplayHandle::Wayland(_)))
    }

    pub(super) const HELP: &str = "Cannot open the file chooser. Set up xdg-desktop-portal with a file chooser backend, or install zenity.";
    // rfd 0.17.2: portal errors are logged in child modules; this exact module logs
    // an ERROR on the caller's thread when the final zenity fallback returns Err.
    // Ordinary dismissal (including zenity's Cancel exit status) is NOT an error.
    const FINAL_BACKEND: &str = "rfd::backend::xdg_desktop_portal";
    thread_local! { static FAILED: Cell<Option<bool>> = const { Cell::new(None) }; }

    struct DialogLog;
    impl log::Log for DialogLog {
        fn enabled(&self, meta: &log::Metadata<'_>) -> bool {
            meta.level() == log::Level::Error && meta.target() == FINAL_BACKEND
        }
        fn log(&self, record: &log::Record<'_>) {
            if self.enabled(record.metadata()) && FAILED.get().is_some() {
                FAILED.set(Some(true));
            }
        }
        fn flush(&self) {}
    }

    pub(super) fn observe<T>(pick: impl FnOnce() -> T) -> (T, bool) {
        static INIT: Once = Once::new();
        INIT.call_once(|| {
            // No application logger is otherwise installed. Do not replace a host
            // logger or change its filter. If one is added, forward its records here.
            if log::set_logger(&DialogLog).is_ok() {
                log::set_max_level(log::LevelFilter::Error);
            }
        });
        struct Restore(Option<bool>);
        impl Drop for Restore {
            fn drop(&mut self) { FAILED.set(self.0); }
        }
        let _restore = Restore(FAILED.replace(Some(false)));
        (pick(), FAILED.get() == Some(true))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn ignores_recovered_portal_errors_and_unrelated_threads() {
            let (_, failed) = observe(|| {
                log::error!(target: "rfd::backend::xdg_desktop_portal::portal", "first backend failed");
                std::thread::spawn(|| log::error!(target: FINAL_BACKEND, "other dialog failed")).join().unwrap();
            });
            assert!(!failed);
            assert!(observe(|| log::error!(target: FINAL_BACKEND, "final failure")).1);
            assert!(!observe(|| ()).1);
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    /// Run the real command dispatch and locked rfd in fresh processes. Neither the
    /// desktop bus nor zenity on the developer's machine is contacted.
    #[test]
    fn native_picker_commands() {
        const CASE: &str = "RUSTCODE_TEST_NATIVE_PICKER_CASE";
        const FILE: &str = "RUSTCODE_TEST_NATIVE_PICKER_FILE";
        if let Ok(mode) = std::env::var(CASE) {
            let ctx = eframe::egui::Context::default();
            let mut app = App::with_settings(Default::default());
            app.new_file();
            if mode == "selected" {
                app.run_command("file.open", Some(&ctx));
                let file = PathBuf::from(std::env::var_os(FILE).unwrap());
                assert!(app.docs.iter().any(|d| d.path.as_ref() == Some(&file)));
                assert!(app.toasts.is_empty());
            } else {
                for id in ["file.openFolder", "file.open", "file.saveAs", "file.save", "plugins.install"] {
                    app.toasts.clear();
                    app.run_command(id, Some(&ctx));
                    if mode == "missing" {
                        assert!(app.toasts.iter().any(|t| t.0.message == linux::HELP), "{id}");
                    } else {
                        assert_eq!(mode, "cancel");
                        assert!(app.toasts.is_empty(), "{id}");
                    }
                    assert!(app.explorer.root().is_none());
                    assert!(app.docs[0].path.is_none());
                }
            }
            return;
        }

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("selected file.txt");
        std::fs::write(&file, b"selected").unwrap();
        let executable = dir.path().join("zenity");
        for mode in ["missing", "cancel", "selected"] {
            if mode != "missing" {
                let script = if mode == "cancel" {
                    "#!/bin/sh\nexit 1\n"
                } else {
                    "#!/bin/sh\nprintf '%s\\n' \"$RUSTCODE_TEST_NATIVE_PICKER_FILE\"\n"
                };
                std::fs::write(&executable, script).unwrap();
                std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
            }
            let out = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "app::file_picker::tests::native_picker_commands", "--nocapture"])
                .env(CASE, mode)
                .env(FILE, &file)
                .env("RUSTCODE_HOME", dir.path())
                .env("PATH", dir.path())
                .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/dev/null")
                .env_remove("DISPLAY")
                .env_remove("WAYLAND_DISPLAY")
                .output().unwrap();
            assert!(out.status.success(), "{mode}: {}", String::from_utf8_lossy(&out.stderr));
        }
    }
}
