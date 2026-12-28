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
- **macOS:** Check **Apple menu → About This Mac** for **Chip** (Apple Silicon) or **Processor** (Intel). Select the matching ZIP and verify the `.sha256` file with `shasum -a 256 -c RustCode-v1.0.1-macos-arm64-preview.zip.sha256` (Intel: replace `arm64` with `x86_64`; adjust the version to match the download). Both builds target macOS 14.0 and later. Apple Silicon is tested in an ARM64 macOS VM and has been stable since v0.3.2. **Intel distribution resumes in v1.0.0, but operation on a physical Intel Mac has not been verified.** Intel CI builds and automated tests are required before publication; they are not a substitute for desktop testing. The historical `-preview.zip` filenames are retained for updater compatibility. The app is ad-hoc signed, not Developer ID signed or notarized, so Gatekeeper may block launch. See the [macOS notes](packaging/macos/README.md).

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

- **Editor** — split view, draggable tabs, multiple selections, regex find/replace, minimap, breadcrumbs, sticky headings, Markdown preview.
- **Language support** — completions, hover, go to definition, diagnostics and formatting through language servers.
- **Git** — stage (whole files or hunks), commit, branches, stash, side-by-side diffs, fetch / pull / push.
- **Terminal and run** — integrated terminal (PowerShell on Windows; your shell on macOS/Linux); F5 runs the open file or project.
- **Plugins** — commands, panels, themes, languages and snippets, with explicit permissions.
- **11 color themes** and file / language icons.
- **9 display languages** besides English.
- **Safe by default** — folders you have not trusted open in Restricted Mode.

## Optional tools

| For | Install / launcher |
|---|---|
| Source control | `git` on PATH |
| Rust | `rustup component add rust-analyzer rust-src` |
| Python | `pylsp` or `pyright` |
| JavaScript / TypeScript | `typescript-language-server` |
| C / C++ | `clangd` |
| Go (`.go`, `go.mod`, `go.work`) | [gopls](https://go.dev/gopls/) (`gopls serve`) |
| HTML / CSS (SCSS, Less) / JSON (JSONC) | [VS Code language servers](https://github.com/hrsh7th/vscode-langservers-extracted) (`npm install -g vscode-langservers-extracted`); `vscode-html-language-server`, `vscode-css-language-server` and `vscode-json-language-server` with `--stdio` |
| Java | [Eclipse JDT LS](https://github.com/eclipse-jdtls/eclipse.jdt.ls#running-from-command-line-with-wrapper-script) (`jdtls`; a native `jdtls.exe` launcher is required on Windows). Use a compatible JDK and wrapper. RustCode supplies separate temporary configuration and workspace-data directories for each JDT LS session; unsafe or inaccessible temporary locations are refused. |
| C# | [csharp-ls](https://github.com/razzmatazz/csharp-language-server), version 0.30.0 or later supporting `csharp-ls server --stdio` (0.30.0 requires the .NET 11 SDK) |
| PHP | [Phpactor](https://phpactor.readthedocs.io/en/master/usage/standalone.html) (`phpactor language-server`; compatible PHP runtime) |
| Ruby | [Ruby LSP](https://shopify.github.io/ruby-lsp/editors.html) (`ruby-lsp`; compatible Ruby and project gems; Ruby files, `Gemfile` and `Rakefile`) |
| Swift | [SourceKit-LSP](https://github.com/swiftlang/sourcekit-lsp) (`sourcekit-lsp`; compatible Swift toolchain or Xcode) |
| Kotlin | [Official Kotlin LSP](https://github.com/Kotlin/kotlin-lsp#install-kotlin-lsp-cli) (`intellij-server --stdio`, falling back to an installed `kotlin-lsp --stdio` alias); obtain the compatible standalone server and runtime under its own terms |
| Bash | [Bash Language Server](https://github.com/bash-lsp/bash-language-server) (`bash-language-server start`; Node.js, optional ShellCheck) |
| Lua | [LuaLS](https://luals.github.io/wiki/usage/) (`lua-language-server`; complete distribution) |

The additional language servers are optional external tools: RustCode does not bundle, download or install them. Install their launchers and required runtimes separately according to the linked instructions, put their absolute installation directories on PATH, then restart RustCode. It launches only the server needed for an opened supported file in a trusted workspace, and stops it when the last open file of that server kind is closed. External servers run with the user's permissions and may build or index projects, restore dependencies, or access the network; Ruby LSP may also update its own bundle. Only trust projects and scripts you know. JSON schema lookup is configured for local files, not automatic HTTP downloads.

Available language features depend on the server, toolchain, and project configuration. In addition to earlier `rust-analyzer` validation, real-server checks have covered the new launchers on these platforms (not a complete GUI or feature audit):

- **macOS Apple Silicon:** Go and Swift (hover); Java and Lua (completion and diagnostics); Ruby and Kotlin (completion and unsaved syntax diagnostics).
- **Windows:** HTML, CSS, JSON and C# (completion and diagnostics); Bash (completion only; ShellCheck was not installed).
- **Ubuntu 24.04:** an independent audit of the pre-fix build connected all 12 new server kinds, including Phpactor, verified their on-demand start, diagnostics, stop and reopen, and identified completion acceptance issues in HTML, CSS, PHP and Kotlin.

Targeted follow-up checks verified HTML/CSS completion acceptance via Enter and Tab on Windows, and the simple `gre` → `greet()` Kotlin completion (including undo, caret placement and cancellation) in an isolated macOS candidate. On an integrated Ubuntu 24.04 release candidate (before subsequent non-completion fixes), real Phpactor completion accepted `$fo` and `$` as `$foobar` via both Enter and Tab. The same GUI test verified default CSS completions for `font-size` and `background-color`, and HTML `aria-label` via Enter. All seven cases confirmed the expected saved text, cursor placement and exact restoration with one Undo. These checks do not imply that every language or OS configuration has passed the final integrated build.

For command-dependent Kotlin completion, RustCode accepts only a simple ASCII identifier suffix and optional empty parentheses from the selected latest candidate, as a single insertion in the same document at its unchanged version and cursor. Arbitrary server commands, general workspace edits, imports, edits to other files and complex command-based edits are not allowed.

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
