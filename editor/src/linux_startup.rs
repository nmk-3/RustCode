//! Check the optional X11 keyboard library before winit can panic on its absence.
//! RustCode enables both default Linux backends and does not force either one.

const X11_KEYBOARD_ERROR: &str = "Cannot start on X11: libxkbcommon-x11 could not be loaded. On Ubuntu/Debian, run 'sudo apt install libxkbcommon-x11-0', then restart RustCode.";

#[cfg(target_os = "linux")]
pub(super) fn check() -> Result<(), &'static str> {
    check_with(
        |key| std::env::var(key).is_ok_and(|value| !value.is_empty()),
        x11_keyboard_available,
    )
}

fn check_with(
    env_present: impl Fn(&str) -> bool,
    keyboard_available: impl FnOnce() -> bool,
) -> Result<(), &'static str> {
    // Mirror winit 0.30's unforced selection, including inherited Wayland sockets.
    // A Wayland session often also advertises DISPLAY for Xwayland.
    if !env_present("WAYLAND_DISPLAY")
        && !env_present("WAYLAND_SOCKET")
        && env_present("DISPLAY")
        && !keyboard_available()
    {
        return Err(X11_KEYBOARD_ERROR);
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn x11_keyboard_available() -> bool {
    // Match the sonames and required entry points in xkbcommon-dl 0.4.2's X11 loader.
    // Do not link to the library: Wayland-only machines need not have it installed.
    [c"libxkbcommon-x11.so.0", c"libxkbcommon-x11.so"]
        .into_iter()
        .any(|soname| {
            // SAFETY: the names are NUL-terminated constants. These are the same system
            // libraries winit loads; the temporary loader reference is closed exactly once.
            unsafe {
                let handle = libc::dlopen(soname.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL);
                if handle.is_null() {
                    return false;
                }
                let complete = [
                    c"xkb_x11_setup_xkb_extension",
                    c"xkb_x11_get_core_keyboard_device_id",
                    c"xkb_x11_keymap_new_from_device",
                    c"xkb_x11_state_new_from_device",
                ]
                .into_iter()
                .all(|name| !libc::dlsym(handle, name.as_ptr()).is_null());
                libc::dlclose(handle);
                complete
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_x11_library_reports_install_action_but_present_library_passes() {
        let x11 = |key: &str| key == "DISPLAY";
        let err = check_with(x11, || false).unwrap_err();
        assert!(err.contains("sudo apt install libxkbcommon-x11-0"));
        assert_eq!(check_with(x11, || true), Ok(()));
    }

    #[test]
    fn wayland_and_headless_never_load_the_x11_library() {
        for vars in [
            &["DISPLAY", "WAYLAND_DISPLAY"][..],
            &["DISPLAY", "WAYLAND_SOCKET"][..],
            &["WAYLAND_DISPLAY"][..],
            &[][..],
        ] {
            assert_eq!(
                check_with(|key| vars.contains(&key), || panic!("unexpected X11 probe")),
                Ok(())
            );
        }
    }
}
