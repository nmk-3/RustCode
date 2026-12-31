<div align="center">

# RustCode

**A lightweight code editor built with Rust, for Windows, Linux and macOS.**<br>
Edit side by side, run commands in the integrated terminal and review Git changes in one window.

[![CI](https://github.com/nmk-3/RustCode/actions/workflows/ci.yml/badge.svg)](https://github.com/nmk-3/RustCode/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Platforms: Windows, macOS, Linux](https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-lightgrey)

**[Download latest release](https://github.com/nmk-3/RustCode/releases)** · [Official website](https://rustcode.net/) · [Install](#install) · [Keyboard shortcuts](#keyboard-shortcuts) · [Plugins](#plugins) · [日本語](README.ja.md)

<img src="docs/images/screenshot-en.png" alt="RustCode welcome screen" width="900">

</div>

## Install

Open [Releases](https://github.com/nmk-3/RustCode/releases) and choose a download under **Assets** for Windows 10/11 (x64), macOS Apple Silicon / Intel, or Linux x86-64.

| Download | First launch |
| --- | --- |
| **Windows Installer** · `RustCode-v…-windows-x64-setup.exe` | Run Setup and open **RustCode** from Start. Installs for your account without administrator access. The desktop shortcut is optional. |
| **Windows Portable** · `RustCode-v…-windows-x64.zip` | Extract the entire ZIP to a writable folder and run `rustcode.exe`. Keep `plugins` next to the executable. |
| **Linux x86-64** · `RustCode-v…-linux-x86_64.tar.xz` | For Ubuntu Desktop 24.04 / Debian 13 (glibc 2.39+). Extract the archive and run `./rustcode`. No installer is needed. |
| **macOS Apple Silicon** · `RustCode-v…-macos-arm64-preview.zip` | For Macs with an Apple M-series chip. Verify the ZIP, then extract the entire `RustCode.app` bundle. |
| **macOS Intel (physical device unverified)** · `RustCode-v…-macos-x86_64-preview.zip` | For Macs with an Intel processor. Verify the ZIP, then extract the entire `RustCode.app` bundle. |

**Platform notes**

- **Windows:** The installer and editor are unsigned, so Windows SmartScreen may show a warning. Compare downloads against their `.sha256` file in PowerShell with `Get-FileHash .\filename.exe -Algorithm SHA256`. GitHub’s **Source code** archives require [building from source](#building-from-source).
- **Linux:** On X11, install `libxkbcommon-x11-0`. File dialogs require a working `xdg-desktop-portal` file chooser backend or `zenity`. Linux is stable from v0.3.4; Ubuntu Desktop 24.04 x86-64 is the tested baseline. Other glibc 2.39+ distributions and desktop environments have not all been tested; actual Japanese IME conversion remains unverified in the audit VM. See the [Linux notes](packaging/linux/README.md).
- **macOS:** Check **Apple menu → About This Mac** for **Chip** (Apple Silicon) or **Processor** (Intel). Select the matching ZIP and verify the `.sha256` file with `shasum -a 256 -c RustCode-v1.1.0-macos-arm64-preview.zip.sha256` (Intel: replace `arm64` with `x86_64`; adjust the version to match the download). Both builds target macOS 14.0 and later. Apple Silicon is tested in an ARM64 macOS VM and has been stable since v0.3.2. **Intel distribution resumed in v1.0.0, but operation on a physical Intel Mac has not been verified.** Intel CI builds and automated tests are required before publication; they are not a substitute for desktop testing. The historical `-preview.zip` filenames are retained for updater compatibility. The app is ad-hoc signed, not Developer ID signed or notarized, so Gatekeeper may block launch. See the [macOS notes](packaging/macos/README.md).

**First project** · Press `Ctrl+Shift+O` (`⌘⇧O` on Mac) to open a folder, `Ctrl+P` (`⌘P`) to find a file, or `Ctrl+Shift+P` (`⌘⇧P`) to browse commands. Only trust folders whose contents you know.

### Updates and removal

- **Windows installer:** Checks GitHub for stable updates automatically (SHA-256 verified) and applies them when you close the last RustCode window. After a successful version upgrade, the release notes appear once on the next launch (a fresh install does not show upgrade notes). Turn automatic updates off in **Settings → Updates** or check manually via **Help → Check for Updates**, or close RustCode and run a newer installer over the existing installation. Uninstall from **Settings → Apps**; settings in `data` and personal plugin folders in `plugins` stay in the installation folder (normally `%LOCALAPPDATA%\Programs\RustCode`).
- **Archive builds (Windows ZIP, Linux, macOS):** Ask before **each** update; declining leaves your current copy unchanged. The updater verifies the new archive, updates in place at the same installation path, and retains at most one managed previous package for recovery. If an existing recovery backup cannot be verified, the update is refused without replacing your current package. Save your work and close RustCode to apply an approved update, then reopen it from its usual location to see that version’s release notes once.
  - Requires a recognized package in a safe, user-owned location (never requests administrator access). On Windows ZIP and macOS, automatic archive updates require a supported location below your user profile/home; other locations (such as a portable folder directly on D: or /Applications) require manual updates. Older archives (including v0.3.0), custom builds, or locations that cannot be updated safely require a manual download and SHA-256 verification.
  - On affected macOS versions, v0.3.2 and v0.3.3 may reject a valid app update during archive verification. If the app reports an update verification failure, close RustCode, verify the ZIP matching your Mac architecture from Releases, back up personal data, and install the new bundle manually without disabling Gatekeeper. Affected Windows ZIP clients may also need a manual update when safe OS-owned profile ancestors are rejected.
  - Linux archive updates create private locks and staging directories even with `umask 0002`. Only a verified empty legacy lock in a private cache can be repaired automatically; shared or unverifiable installation and data locations are still refused, not re-permissioned.
  - Windows ZIP updates preserve `data` and separately added personal plugin folders; modified bundled files or unknown extra files may prevent an automatic update. Linux stores user data under XDG directories and macOS uses Application Support. Before updating manually, back up settings and personal plugins first. On Mac, Gatekeeper still applies.

<details>
<summary><strong>Windows ZIP interrupted-update recovery</strong></summary>

If RustCode’s original folder is missing after an interrupted update, keep its adjacent private `.rustcode-updates-…` recovery folder intact. Identify the cache belonging to that exact installation using the path reported by RustCode (do not guess if there are multiple caches). If the original installation is still present, open it normally instead of invoking the helper.

If the original folder is missing, close RustCode and all its helper processes, then run in PowerShell (without administrator privileges):

```powershell
& '<affected cache path>\rustcode-archive-helper.exe' --internal-rustcode-archive-recover-v1
```

Replace the placeholder with the full path of the affected cache. Do not move the helper or add arguments. Wait for it to finish and check whether the original folder has been restored; if so, open the original RustCode normally. If recovery is refused or the original folder is still missing, preserve the entire cache and any remaining files and seek help before making changes. This procedure does not guarantee recovery from hardware failure or power loss.

</details>

## Features

- **Editor** — split view, draggable tabs, multiple selections, regex find/replace, reviewed Replace in Files, code folding, minimap, breadcrumbs, sticky headings, Markdown preview.
- **Language support** — built-in rx-lsp 1.0.0 provides completion, hover, definition, references, document/workspace symbols, rename and diagnostics in supported files, without separate language-server installation.
- **Git** — stage (whole files or hunks), commit, branches, stash, side-by-side diffs, fetch / pull / push.
- **Terminal and run** — integrated terminal (PowerShell on Windows; your shell on macOS/Linux); F5 runs the open file or project.
- **Plugins** — commands, panels, themes, languages and snippets, with explicit permissions.
- **11 color themes** and file / language icons.
- **9 display languages** besides English.
- **Safe by default** — folders you have not trusted open in Restricted Mode.

## Built-in language support

RustCode includes **rx-lsp 1.0.0**, a Rust language server using its own lexer and declaration analysis. One shared worker starts on demand for supported files in a trusted workspace. Nothing needs to be downloaded or installed separately for language intelligence; external compilers and runtimes are not needed for rx-lsp.

| Language or format | Supported file types |
|---|---|
| Rust | `.rs` |
| Python | `.py`, `.pyi`, `.pyw` |
| JavaScript / TypeScript | `.js`, `.mjs`, `.cjs`, `.ts`, `.mts`, `.cts`, `.jsx`, `.tsx` |
| C / C++ | `.c`, `.h`, `.cc`, `.cpp`, `.cxx`, `.hh`, `.hpp`, `.hxx` |
| Go / Java / C# | `.go`, `.java`, `.cs` |
| PHP / Ruby | `.php`, `.rb`, `.rake`, `.gemspec`, `Gemfile`, `Rakefile` |
| Swift / Kotlin | `.swift`, `.kt`, `.kts` |
| Bash / Lua | `.sh`, `.bash`, `.lua` |
| HTML / CSS / JSON | `.html`, `.htm`, `.css`, `.scss`, `.json`, `.jsonc`, `.json5` |

Completion, hover, definition, references, signature help, outline, rename and diagnostics vary by language and construct. rx-lsp is not a compiler or full type checker. It provides structural, regular-expression and bounded semantic diagnostics, and full-document formatting for supported syntax subsets. Compiler-grade analysis, arbitrary formatting and general code actions are not available. It avoids guessing a rename when references are uncertain; review proposed edits before applying them. Workspace indexing is bounded and skips symbolic links and generated/dependency directories. The built-in language server does not execute source, build scripts, macros, or regular expressions, and does not use the network.

**Optional external language servers.** Settings → Language Server → Language server provider lets you explicitly select an existing external executable for a language family (C/C++ and JavaScript/TypeScript share their respective provider). Enter the absolute executable path and literal arguments, one per line (not shell syntax), review the resolved path and arguments, then enable it. The executable and arguments are fingerprinted to detect ordinary changes, and a missing or changed executable requires review again. Fingerprinting does not sandbox the server or prove its identity against concurrent local replacement. The default remains bundled rx-lsp; there is no automatic server discovery, download, installation, or fallback. External servers start on demand only for a trusted workspace and run with your OS permissions; they may read files, execute project code, or access the network. Use a trusted local executable outside the current workspace (Windows requires a native .exe, not .cmd or .bat). Toolchain-specific initialization settings and executable wrappers are not automatically configured. Switch back to bundled rx-lsp in the same settings card.

Enable or disable language support with **Run → Use Language Server**, or restart it with **Run → Restart Language Server**. The existing workspace trust requirement remains: Git hooks and filters may run in trusted projects.

### Optional development tools

Git integration still needs `git` on PATH. Running and building projects still requires the appropriate compiler, interpreter or toolchain for that project. These are separate from built-in language intelligence.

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
| `F12` / `Shift+F12` | Go to definition / Find references |
| `F2` | Rename symbol |
| `Ctrl+Shift+H` | Replace in Files |
| `Ctrl+Shift+[` / `Ctrl+Shift+]` | Fold / unfold code |
| `F5` / `Ctrl+Shift+B` | Run / build |
| `Ctrl+,` | Settings |

**Help → Keyboard Shortcuts** lists all of them.

## Display language

Language packs are data-only plugins available for **日本語**, **简体中文**, **繁體中文**, **한국어**, **Français**, **Deutsch**, **Español**, **Português (Brasil)**, and **Русский** (English is built in).

- **Default selection:** **Automatic** uses the pack matching your OS language (if only one pack is installed, it is used; if several are installed and none matches, the UI stays in English). Choose a language manually via **Configure Display Language** in the Command Palette. Some security and destructive-action prompts are always shown in English.
- **Installer vs. archives:** The single Windows Setup download embeds all language options but extracts only the chosen pack on a fresh install, and updates refresh only the currently effective supported language (the first update from v0.3.0 or earlier uses the previous Setup language). Existing nonselected packs and personal plugin folders are not removed. Windows ZIP, Linux, and macOS archives still bundle all nine packs.
- **Official plugin updates:** Recognized official language packs can receive independent, SHA-256 verified translation updates from [RustCode-Plugins](https://github.com/nmk-3/RustCode-Plugins) stored as isolated data without touching bundled files. Future official source-code plugins installed from a published package can also receive verified updates after receipt/tree verification, explicit confirmation, and fresh permission review. Modified or third-party plugins (and locations whose storage protections cannot be verified) remain manual. Application auto-update settings control these checks; see [official plugin distribution](docs/official-plugins.md).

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

Guides: [PLUGINS.md](PLUGINS.md) · [Process plugins](docs/plugins-process.md) · [Plugin UI](docs/plugins-ui.md) · [Official plugin updates](docs/official-plugins.md) · [日本語のプラグイン開発ガイド](https://github.com/nmk-3/RustCode/blob/main/PLUGINS.ja.md)

## Building from source

For Linux x86_64 source builds and packaging (`packaging/linux/package.sh`), see the [Linux build and verification notes](docs/releasing.md#linux-開発ビルド).

For a native Mac build, see [Build for macOS](packaging/macos/README.md) (`bash packaging/macos/package.sh`).

For a Windows build, you need Rust (stable, MSVC toolchain), the Visual Studio C++ build tools and the Windows SDK.

```powershell
git clone https://github.com/nmk-3/RustCode.git
cd RustCode
.\scripts\build.ps1      # release build → dist\rustcode.exe
```

```powershell
cd editor
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
```

After building, double-click `scripts/RustCode.bat` or drop a file or folder onto it to launch the local build.

From the repository root, `.\packaging\windows\package.ps1` builds Setup, the portable ZIP and SHA-256 files. It downloads a pinned [Inno Setup](https://jrsoftware.org/inno-setup/downloads) compiler to a temporary folder. See the [release guide](docs/releasing.md) for offline compiler selection, testing and publishing. Source comments are written in Japanese.

## Project layout

| Path | Contents |
|---|---|
| `editor/` | The application (`egui` / `eframe`) |
| `plugins/` | Bundled language packs |
| `sdk/` | SDKs and examples for process plugins |
| `docs/` | Plugin documentation, release/update guides, translation keys, images |
| `scripts/` | Windows launcher, development build and environment helpers |
| `packaging/` | Windows, Linux and macOS packaging scripts and guides |

## Feedback

[Report a bug](https://github.com/nmk-3/RustCode/issues/new?template=bug.yml) or [suggest a feature](https://github.com/nmk-3/RustCode/issues/new?template=feature.yml). English and Japanese reports are welcome.

## License

[MIT](LICENSE) © 2026 nmk-3

Binary distributions include `THIRD-PARTY-NOTICES.txt` for dependencies, fonts and syntax definitions.
