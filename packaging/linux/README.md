# RustCode for Linux

[日本語](https://github.com/nmk-3/RustCode/blob/main/packaging/linux/README.ja.md)

Portable x86-64 build for Ubuntu Desktop 24.04, Debian 13, or other Linux desktops with glibc 2.39 or later. Linux moves out of preview with the release after v0.3.3. Ubuntu Desktop 24.04 x86-64 is the tested baseline (X11 and Wayland); Debian 13 and other distributions are not all individually verified. Actual Japanese IME conversion was not confirmed in the validation VM. Rust and administrator privileges are not required.

## Install and launch

The archive is unsigned. Verify it against the accompanying SHA-256 checksum before extracting:

```sh
sha256sum -c RustCode-v*-linux-x86_64.tar.xz.sha256
```

Extract the entire archive into a directory you own and run `./rustcode` from the extracted folder (optionally pass a file or project directory as an argument). Keep the bundled `plugins` directory alongside the executable.

## Storage and updates

- **Data locations:** Preferences are stored in `~/.config/rustcode` (`$XDG_CONFIG_HOME`), runtime data in `~/.local/share/rustcode/data`, and user plugins in `~/.local/share/rustcode/plugins` (`$XDG_DATA_HOME`). Setting `RUSTCODE_HOME` switches to a portable root.
- **Confirmed archive updates:** On supported archives in a directory you own, each update asks for confirmation. The updater verifies the archive, keeps the current installation path, and retains at most one managed previous package for recovery. If the existing recovery backup cannot be verified, the updater refuses to replace the current package. Save your work and quit RustCode to apply an approved update, then start RustCode from the usual location again to see that version's release notes once.
- **Manual updates:** For older archives such as v0.3.0, or if the directory cannot be updated safely, verify the new `.tar.xz` and extract it manually in a directory you own. Do not run RustCode with `sudo` to update it.

## Requirements and notes

- A graphical X11 or Wayland session and working graphics libraries are required.
- **X11:** Install `libxkbcommon-x11-0`.
- **File dialogs:** Opening a file/folder or using Save As requires a working `xdg-desktop-portal` file chooser backend or `zenity`.
- **File metadata on save:** The editor copies and verifies visible ordinary `user.*` extended attributes (up to 256 attributes and 1 MiB of values) when replacing a file. It refuses a replacement if visible protected or unsupported attributes, a non-plain ACL, or special mode bits cannot be safely preserved. This is not a guarantee for privileged attributes hidden by the filesystem.
- **Fonts:** Install a CJK font (for example `fonts-noto-cjk`) for Japanese, Chinese, or Korean text.
- **VM graphics fallback:** If a VM hits graphics errors, try:
  ```sh
  LIBGL_ALWAYS_SOFTWARE=1 WGPU_BACKEND=opengl ./rustcode
  ```
- **Integrations:** Opening the file manager requires `xdg-utils` (`xdg-open`). Git integration requires `git`. External plugins require their own interpreter.
- **Run (F5):** Uses the declared interpreter for executable `.sh` scripts and `/bin/sh` for non-executable `.sh` files. Each Run starts a fresh shell rather than typing into a live terminal session.
