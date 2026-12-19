# RustCode

English | [日本語](README.ja.md)

A VS Code-like code editor built with Rust and egui. Features can be added with plugins.

## Download

Get `RustCode-v*-windows-x64.zip` from the [Releases](../../releases) page, extract it anywhere and run `rustcode.exe`. Keep the `plugins` folder next to the exe (settings are saved in a `data` folder there). Windows 10/11 x64. The exe is not code-signed, so SmartScreen may warn on first start. Git features need `git` on PATH.

## Display language

The UI is English unless a language pack is installed. The setting defaults to **Automatic**: the installed pack that matches your OS language is used; if only one pack is installed it is used as is; if several are installed and none matches, the UI stays English. Pin `English` (or any language) to override this. Packs are plugins (no code, no permissions). Nine packs are bundled in `plugins\`:

| Language | Folder |
|---|---|
| 日本語 (ja) | `plugins\japanese-language-pack` |
| 简体中文 (zh-CN) | `plugins\chinese-simplified-language-pack` |
| 繁體中文 (zh-TW) | `plugins\chinese-traditional-language-pack` |
| 한국어 (ko) | `plugins\korean-language-pack` |
| Français (fr) | `plugins\french-language-pack` |
| Deutsch (de) | `plugins\german-language-pack` |
| Español (es) | `plugins\spanish-language-pack` |
| Português (Brasil) (pt-BR) | `plugins\portuguese-brazil-language-pack` |
| Русский (ru) | `plugins\russian-language-pack` |

Each folder has its own README. The language list shows every installed pack by its own name.

1. Open the Command Palette (Ctrl+Shift+P) and run `Preferences: Configure Display Language`, or open Settings and pick **Display Language**.
2. Choose `Automatic` (default), `English` or one of the installed languages (for example `日本語` or `Deutsch`).

If the pack is not installed, the Settings language row tells you to install one from the Extensions view. To write your own pack, see [Language packs](PLUGINS.md#14-language-packs--言語パック) and `plugins\japanese-language-pack\README.md`. All translatable strings are listed in `docs\i18n-keys.json`.

## Run and build

Double-click `RustCode.bat` (it starts `dist\rustcode.exe`, building it if missing). Drag a folder or file onto it to open it. To rebuild, run `.\build.ps1`. For development, `. .\env.ps1` loads the toolchain in the current window, then use `cd editor; cargo test`. From Git Bash: `bash check.sh build`, `bash check.sh test`, `bash check.sh clippy --all-targets`. Building needs Rust (stable, MSVC), the Visual Studio C++ build tools and the Windows SDK. `.\package.ps1` makes the release zip.

## Overview

- **Title bar, activity bar, sidebar**: menus, command center, Explorer, search, Source Control, Extensions.
- **Editor**: two groups, draggable tabs, breadcrumbs, minimap, sticky headings, find/replace with regular expressions, multiple selections, line operations.
- **Bottom panel**: Problems, Output, Terminal (PowerShell).
- **Status bar**: Restricted Mode, branch, problems, cursor position, indentation, encoding (UTF-8 / UTF-8 with BOM / Shift_JIS), line endings, language, color theme, notification history.
- **Color themes**: Dark Modern (default), Dark+, One Dark, Dracula, Nord, Tokyo Night, Midnight, Light Modern, Light+, Paper, Solarized Light. Plugins can add more.
- **Language features**: completions, hover, go to definition, diagnostics and formatting through language servers (rust-analyzer, pylsp/pyright, typescript-language-server and clangd are used when installed and on PATH).
- **Source control**: stage, commit, amend/undo, discard (to the Recycle Bin), branches, stash, diff tabs, fetch/pull/push, hunk staging.
- **Folder trust**: untrusted folders open in Restricted Mode; language servers and repository hooks do not run until you trust the folder.
- **Run**: F5 runs the open file or project, Ctrl+Shift+B builds; the Run menu has Test.

Everything is in the menus and the Command Palette (Ctrl+Shift+P). Help > Keyboard Shortcuts lists every key. Common keys: Ctrl+P go to file, Ctrl+Shift+O open folder, Ctrl+S save, Ctrl+B sidebar, Ctrl+J panel, Ctrl+F / Ctrl+H find / replace, Ctrl+G go to line, F12 go to definition, Ctrl+, settings.

## Plugins

Put plugins in the `plugins` folder, or use Extensions > Create New / Install from Folder. Plugins are Rhai scripts (sandboxed) or any language over JSON on stdin/stdout (`runtime = "process"`), and can also contribute only data (themes, languages, snippets, language packs). Plugins that use files, the network, the clipboard or external programs must declare `permissions` and wait until you approve them. **A plugin with the `process` permission can do anything you can do on this PC**; approve only authors you trust. See [PLUGINS.md](PLUGINS.md) and [docs/plugins-process.md](docs/plugins-process.md).

## Folders

| Folder | Contents |
|---|---|
| `editor\` | Source code |
| `plugins\` | Bundled plugins (nine language packs) |
| `sdk\` | Python / JavaScript libraries and examples for process plugins |
| `docs\` | Plugin documentation and the translation key list |
| `dist\` | Built `rustcode.exe` |
| `data\` | Settings, trusted folders, plugin approvals and storage |
| `rustup\`, `cargo\`, `target\` | The Rust toolchain and build output for this folder |

---

## License

[MIT](LICENSE) © 2026 nmk-3
