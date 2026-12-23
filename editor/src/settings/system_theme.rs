//! Capture the native appearance once, before startup can save settings or paint a frame.
//! A stored theme name (including Dark Modern or a plugin theme) always wins.
use winit::window::Theme;

pub(super) fn initial(window_theme: Option<Theme>) -> &'static str {
    // Winit doesn't report the desktop-wide preference on X11/Wayland.
    #[cfg(target_os = "linux")]
    let window_theme = window_theme.or_else(portal_theme);
    name(window_theme)
}

fn name(preference: Option<Theme>) -> &'static str {
    match preference {
        Some(Theme::Light) => "Light Modern",
        Some(Theme::Dark) | None => super::FALLBACK_THEME,
    }
}

#[cfg(target_os = "linux")]
fn portal_theme() -> Option<Theme> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let present = |key| std::env::var_os(key).is_some_and(|v| !v.is_empty());
    if !present("DBUS_SESSION_BUS_ADDRESS") || !(present("DISPLAY") || present("WAYLAND_DISPLAY")) {
        return None;
    }
    // Optional GLib helper, no shell or PATH lookup. Do not delay startup waiting
    // for a missing portal service. Read only a tiny, typed answer from the bus.
    let mut child = Command::new("/usr/bin/gdbus")
        .args([
            "call",
            "--session",
            "--timeout",
            "1",
            "--dest",
            "org.freedesktop.portal.Desktop",
            "--object-path",
            "/org/freedesktop/portal/desktop",
            "--method",
            "org.freedesktop.portal.Settings.Read",
            "org.freedesktop.appearance",
            "color-scheme",
        ])
        .current_dir("/")
        .env("LC_ALL", "C")
        .env_remove("G_DBUS_DEBUG")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + Duration::from_millis(200);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) => return None,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    // Do not block on an inherited pipe if an unusual portal helper leaves a writer open.
    use std::os::fd::AsRawFd;
    let mut stdout = child.stdout.take()?;
    let mut poll = libc::pollfd {
        fd: stdout.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: a valid, borrowed stdout fd and a single initialized pollfd, with no wait.
    if unsafe { libc::poll(&mut poll, 1, 0) } <= 0 || poll.revents & libc::POLLIN == 0 {
        return None;
    }
    let mut bytes = [0; 64];
    let n = stdout.read(&mut bytes).ok()?;
    portal_answer(std::str::from_utf8(&bytes[..n]).ok()?.trim())
}

#[cfg(any(target_os = "linux", test))]
fn portal_answer(output: &str) -> Option<Theme> {
    match output {
        "(<<uint32 1>>,)" | "(<uint32 1>,)" => Some(Theme::Dark),
        "(<<uint32 2>>,)" | "(<uint32 2>,)" => Some(Theme::Light),
        _ => None, // 0 = no preference; errors and malformed replies are not light.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selects_native_modern_theme_or_falls_back_to_dark() {
        assert_eq!(name(Some(Theme::Light)), "Light Modern");
        assert_eq!(name(Some(Theme::Dark)), "Dark Modern");
        assert_eq!(name(None), "Dark Modern");
    }

    #[test]
    fn parses_only_known_portal_preferences() {
        assert_eq!(portal_answer("(<<uint32 2>>,)"), Some(Theme::Light));
        assert_eq!(portal_answer("(<uint32 1>,)"), Some(Theme::Dark));
        for unknown in ["(<<uint32 0>>,)", "(<uint32 3>,)", "error 2", ""] {
            assert_eq!(portal_answer(unknown), None);
        }
    }
}
