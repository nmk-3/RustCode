<div align="center">

<img src="docs/images/screenshot-en.png" alt="RustCode welcome screen" width="800">

# RustCode

**A lightweight, VS Code-style code editor for Windows, written entirely in Rust.**<br>
Extend it with plugins in Rhai, Python, JavaScript or any language.

[![CI](https://github.com/nmk-3/RustCode/actions/workflows/ci.yml/badge.svg)](https://github.com/nmk-3/RustCode/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Platform: Windows](https://img.shields.io/badge/platform-Windows%2010%2F11%20x64-lightgrey)

English | [日本語](README.ja.md)

</div>

## Features

- **Editor** — split view, draggable tabs, multiple selections, regex find/replace, minimap, breadcrumbs, sticky headings, Markdown preview.
- **Language support** — completions, hover, go to definition, diagnostics and formatting through language servers.
- **Git** — stage (whole files or hunks), commit, branches, stash, side-by-side diffs, fetch / pull / push.
- **Terminal and run** — built-in PowerShell terminal; F5 runs the open file or project.
- **Plugins** — commands, panels, themes, languages and snippets, with explicit permissions.
- **11 color themes** and file / language icons.
- **9 display languages** besides English.
- **Safe by default** — folders you have not trusted open in Restricted Mode.

## Getting started

1. Download `RustCode-v*-windows-x64.zip` from [Releases](https://github.com/nmk-3/RustCode/releases).
2. Extract it anywhere. Keep the `plugins` folder next to `rustcode.exe`.
3. Run `rustcode.exe`.

The exe is not code-signed, so Windows SmartScreen may warn on first start. Settings are saved in a `data` folder next to the exe.

### Optional tools

| For | Install |
|---|---|
| Source control | `git` on PATH |
| Rust | `rustup component add rust-analyzer` |
| Python | `pylsp` or `pyright` |
| JavaScript / TypeScript | `typescript-language-server` |
| C / C++ | `clangd` |

Only `rust-analyzer` has been tested so far.

## Keyboard shortcuts

| Key | Action |
|---|---|
| `Ctrl+Shift+P` | Command Palette |
| `Ctrl+P` | Go to file |
| `Ctrl+Shift+O` | Open folder |
| `Ctrl+S` | Save |
| `Ctrl+F` / `Ctrl+H` | Find / replace |
| `Ctrl+B` / `Ctrl+J` | Toggle sidebar / panel |
| `Ctrl+\` | Split editor |
| `F12` | Go to definition |
| `F5` / `Ctrl+Shift+B` | Run / build |
| `Ctrl+,` | Settings |

**Help → Keyboard Shortcuts** lists all of them.

## Display language

Language packs are data-only plugins: 日本語, 简体中文, 繁體中文, 한국어, Français, Deutsch, Español, Português (Brasil) and Русский are bundled.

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

You need Rust (stable, MSVC toolchain), the Visual Studio C++ build tools and the Windows SDK.

```powershell
git clone https://github.com/nmk-3/RustCode.git
cd RustCode
.\build.ps1      # release build → dist\rustcode.exe
```

```powershell
cd editor
cargo test
cargo clippy --all-targets
```

`.\package.ps1` creates the release zip. Source comments are written in Japanese.

## Project layout

| Path | Contents |
|---|---|
| `editor/` | The application (egui / eframe) |
| `plugins/` | Bundled language packs |
| `sdk/` | SDKs and examples for process plugins |
| `docs/` | Plugin documentation, translation keys, images |

## License

[MIT](LICENSE) © 2026 nmk-3
