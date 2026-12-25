<div align="center">

# RustCode

**A lightweight code editor built with Rust, for Windows, Linux and macOS.**<br>
Edit side by side, run commands in the integrated terminal and review Git changes in one window.

[![CI](https://github.com/nmk-3/RustCode/actions/workflows/ci.yml/badge.svg)](https://github.com/nmk-3/RustCode/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Platforms: Windows, Linux preview, macOS preview](https://img.shields.io/badge/platform-Windows%20%7C%20Linux%20preview%20%7C%20macOS%20preview-lightgrey)

**[Download latest release](https://github.com/nmk-3/RustCode/releases)** · [Install](#install) · [Keyboard shortcuts](#keyboard-shortcuts) · [Plugins](#plugins) · [日本語](README.ja.md)

<img src="docs/images/screenshot-en.png" alt="RustCode welcome screen" width="900">

</div>

## Install

Open [Releases](https://github.com/nmk-3/RustCode/releases) and choose a download under **Assets** for Windows 10/11 (x64), Linux x86-64 (preview), or macOS (preview).

| Download | First launch |
| --- | --- |
| **Windows Installer** · `RustCode-v…-windows-x64-setup.exe` | Run Setup and open **RustCode** from Start. Installs for your account without administrator access. The desktop shortcut is optional. |
| **Windows Portable** · `RustCode-v…-windows-x64.zip` | Extract the entire ZIP to a writable folder and run `rustcode.exe`. Keep `plugins` next to the executable. |
| **Linux x86-64 (preview)** · `RustCode-v…-linux-x86_64.tar.xz` | For Ubuntu Desktop 24.04 / Debian 13 (glibc 2.39+). Extract the archive and run `./rustcode`. No installer is needed. |
| **macOS Apple Silicon (preview)** · `RustCode-v…-macos-arm64-preview.zip` | For Macs with an Apple M-series chip. Verify the ZIP, then extract the entire `RustCode.app` bundle. |
| **macOS Intel (preview)** · `RustCode-v…-macos-x86_64-preview.zip` | For Macs with an Intel processor. Verify and extract the ZIP as above. |

**On Mac:** Check **Apple menu → About This Mac** for the chip or processor. Download the ZIP's matching `.sha256` and verify with `shasum -a 256 -c RustCode-v0.3.1-macos-arm64-preview.zip.sha256` (Intel: replace `arm64` with `x86_64`; use the version you downloaded). Both builds target macOS 14.0 and later; not every version or hardware combination has been tested. The app is ad-hoc signed, not Developer ID signed or notarized; Gatekeeper may block launch. See the [macOS preview notes](packaging/macos/README.md).

The Windows installer and editor are unsigned. Windows SmartScreen may show a warning. Use `Get-FileHash .\filename.exe -Algorithm SHA256` in PowerShell to compare a download with its `.sha256` file. GitHub’s **Source code** archives require [building from source](#building-from-source).

**First project** · Use `⌘` instead of `Ctrl` for these three shortcuts on Mac. Press `Ctrl+Shift+O` to open a folder. Use `Ctrl+P` to find a file or `Ctrl+Shift+P` to browse commands. Only trust folders whose contents you know.

**Updates and removal** · Installer builds check GitHub for stable updates automatically (verified with SHA-256) and apply them when you close the last RustCode window. After a successful version upgrade, the release notes appear once on the next launch; a fresh install does not show upgrade notes. Turn automatic updates off in **Settings → Updates** or check manually via **Help → Check for Updates**. You can also close RustCode and run a new installer over the existing installation. Uninstall from **Settings → Apps**. Settings in `data` and your own plugin folders in `plugins` stay in the installation folder, normally `%LOCALAPPDATA%\Programs\RustCode`.

**Archive updates** · Supported Windows ZIP, Linux and Mac builds ask before **each** update. Declining leaves your current copy unchanged. The updater verifies the new archive before applying it to the same installation path. It keeps at most one managed previous package for recovery instead of accumulating old installations. If an existing recovery backup cannot be verified, the update is refused without replacing your current package. Save your work and close RustCode to apply an approved update. Open RustCode again from its usual location; the first launch after a successful update shows that version’s release notes once. In-app updates require a recognized package in a user-writable location; they do not request administrator access. For older archives (including v0.3.0), custom builds or locations that cannot be updated safely, download and verify the matching package manually. Windows ZIP updates preserve `data` and separately added personal plugin folders; modified bundled files or unknown extra files may prevent an automatic update. Linux normally uses separate XDG directories, and Mac normally uses Application Support. For a manual update, back up the settings and personal plugins first. On Mac, Gatekeeper still applies.

**Windows ZIP recovery** · If RustCode’s original folder is missing after an interrupted update, keep its adjacent private `.rustcode-updates-…` recovery folder intact. Identify the cache belonging to that exact installation, using the path reported by RustCode; do not guess if there are multiple caches. If the original installation is still present, open it normally instead of invoking the helper. If it is missing, close RustCode and all its helper processes, then use PowerShell (without administrator privileges):

```powershell
& '<affected cache path>\rustcode-archive-helper.exe' --internal-rustcode-archive-recover-v1
```

Replace the placeholder with the full path of the affected cache. Do not move the helper or add arguments. Wait for it to finish and check whether the original folder has been restored; if so, open the original RustCode normally. If recovery is refused or the original folder is still missing, preserve the entire cache and any remaining files and seek help before making changes. This recovery procedure does not guarantee recovery from hardware failure or power loss.

On Linux/X11 install libxkbcommon-x11-0; the file chooser requires a desktop portal backend or zenity.

## Features

- **Editor** — split view, draggable tabs, multiple selections, regex find/replace, minimap, breadcrumbs, sticky headings, Markdown preview.
- **Language support** — completions, hover, go to definition, diagnostics and formatting through language servers.
- **Git** — stage (whole files or hunks), commit, branches, stash, side-by-side diffs, fetch / pull / push.
- **Terminal and run** — integrated terminal (PowerShell on Windows; your shell on macOS/Linux); F5 runs the open file or project.
- **Plugins** — commands, panels, themes, languages and snippets, with explicit permissions.
- **11 color themes** and file / language icons.
- **9 display languages** besides English.
- **Safe by default** — folders you have not trusted open in Restricted Mode.

## Optional tools

| For | Install |
|---|---|
| Source control | `git` on PATH |
| Rust | `rustup component add rust-analyzer rust-src` |
| Python | `pylsp` or `pyright` |
| JavaScript / TypeScript | `typescript-language-server` |
| C / C++ | `clangd` |

Only `rust-analyzer` has been tested so far.

## Keyboard shortcuts

The table lists Windows/Linux defaults. On macOS, use `⌘` instead of `Ctrl` for common commands: `⌘P` opens a file, `⌥⌘F` opens Replace and `⌃⌘F` toggles full screen. The menus show the current bindings.

| Key | Action |
|---|---|
| `Ctrl+Shift+P` | Command Palette |
| `Ctrl+P` | Go to file |
| `Ctrl+Shift+O` | Open folder |
| `Ctrl+S` | Save |
| `Ctrl+F` / `Ctrl+H` | Find / replace |
| `Ctrl+B` / `Ctrl+J` | Toggle sidebar / terminal |
| `Ctrl+\` | Split editor |
| `F12` | Go to definition |
| `F5` / `Ctrl+Shift+B` | Run / build |
| `Ctrl+,` | Settings |

**Help → Keyboard Shortcuts** lists all of them.

## Display language

Language packs are data-only plugins: 日本語, 简体中文, 繁體中文, 한국어, Français, Deutsch, Español, Português (Brasil) and Русский are available. The Windows installer extracts only its chosen language (English is built in), while the Windows ZIP, Linux and macOS archives still carry all nine. The new installer updater extracts only the currently effective supported RustCode language. The first update from an older version such as v0.3.0 uses the previous Setup language, because the older updater supplies no language argument. Updates refresh the three files of the selected bundled pack; previously installed nonselected packs and personal plugin folders are not removed. The single Setup download still contains all language options. Official language packs can also receive independent, compatibility-matched translation updates from the official RustCode-Plugins release repository: RustCode downloads only the active recognized pack, verifies its SHA-256, and stores the new translation as data without replacing the bundled plugin. Application auto-update settings also control these checks. Future official source-code plugins installed from a published package can also receive compatible verified updates. RustCode checks their official release receipt and exact installed contents, asks before replacing code, and requires fresh permissions where applicable. Modified or third-party plugins remain manual; updates are unavailable when the required storage protections cannot be verified.

The default setting, **Automatic**, uses the pack that matches your OS language. If only one pack is installed it is used; if several are installed and none matches, the UI stays in English. To choose yourself, run **Configure Display Language** from the Command Palette. Some security and destructive-action prompts are always shown in English.

## Plugins

Create one from the Extensions view, or drop a folder into `plugins`.

| Kind | Description |
|---|---|
| Rhai script | Runs sandboxed inside the editor |
| Process (`runtime = "process"`) | Any language, JSON over stdin/stdout. SDKs for Python and JavaScript are in [`sdk/`](sdk) |
| Data only | Themes, languages, snippets, language packs |

Plugins that need files, the network, the clipboard or external programs must declare `permissions` and do nothing until you approve them.

> [!WARNING]
> A plugin with the `process` permission can do anything you can do on your PC. Only approve authors you trust.

Guides: [PLUGINS.md](PLUGINS.md) · [Process plugins](docs/plugins-process.md) · [Plugin UI](docs/plugins-ui.md) (in Japanese, except the language pack chapter)

## Building from source

For Linux x86_64 source builds and packaging (`packaging/linux/package.sh`), see the [Linux build and verification notes](docs/releasing.md#linux-開発ビルド).

For a native Mac build, see [Build the macOS preview](packaging/macos/README.md) (`bash packaging/macos/package.sh`).

For a Windows build, you need Rust (stable, MSVC toolchain), the Visual Studio C++ build tools and the Windows SDK.

```powershell
git clone https://github.com/nmk-3/RustCode.git
cd RustCode
.\build.ps1      # release build → dist\rustcode.exe
```

```powershell
cd editor
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
```

From the repository root, `.\package.ps1` builds Setup, the portable ZIP and SHA-256 files. It downloads a pinned [Inno Setup](https://jrsoftware.org/inno-setup/downloads) compiler to a temporary folder. See the [release guide](docs/releasing.md) for offline compiler selection, testing and publishing. Source comments are written in Japanese.

## Project layout

| Path | Contents |
|---|---|
| `editor/` | The application (egui / eframe) |
| `plugins/` | Bundled language packs |
| `sdk/` | SDKs and examples for process plugins |
| `docs/` | Plugin documentation, translation keys, images |
| `installer/` | Windows setup definition and installation tests |

## Feedback

[Report a bug](https://github.com/nmk-3/RustCode/issues/new?template=bug.yml) or [suggest a feature](https://github.com/nmk-3/RustCode/issues/new?template=feature.yml). English and Japanese reports are welcome.

## License

[MIT](LICENSE) © 2026 nmk-3

Binary distributions include `THIRD-PARTY-NOTICES.txt` for dependencies, fonts and syntax definitions.
