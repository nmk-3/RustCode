# Writing RustCode Plugins

[日本語](https://github.com/nmk-3/RustCode/blob/main/PLUGINS.ja.md)

RustCode supports plugins that extend its functionality without recompiling the editor. Each plugin is **a single folder** containing a `plugin.toml` manifest and the program that implements its behavior.

- There are two ways to write a plugin. **Both offer the same available features and permission model.**

| Approach | `runtime` in `plugin.toml` | Features |
|---|---|---|
| **Rhai script** (default) | `"rhai"` | Written in [Rhai](https://rhai.rs/book/). Runs inside a sandbox and is easy to distribute. Plugins with no permissions run without confirmation. |
| **External process** | `"process"` | Use **any language**, including Python, JavaScript, Go, Rust, and PowerShell. Exchanges JSON-RPC over standard input and output. Requires the `process` permission. |

- Editing document text, UI (sidebar, panel, dialogs, status bar, menus), document decorations and diagnostics, completions, and adding languages, themes, and snippets are available **without permissions**.
- Reading and writing files in the workspace (`workspace.read` / `workspace.write`), accessing files on the PC (`fs`), running external programs (`process`), networking (`network`), and accessing the clipboard (`clipboard`) are available **only after the user grants permission in the application's confirmation dialog**.
- This document is the starting point. Further details are available in these documents:

| Document | Contents |
|---|---|
| [docs/plugins-ui.md](docs/plugins-ui.md) | Detailed formats and limits for UI widgets, dialogs, menus, settings, and document decorations |
| [docs/plugins-process.md](docs/plugins-process.md) | External-process communication protocol (JSON-RPC) and how to write plugins in other languages |
| [docs/official-plugins.md](https://github.com/nmk-3/RustCode/blob/main/docs/official-plugins.md) | Distribution and update specifications for official language packs and future official executable plugins |

```
plugins/
├─ my-plugin/
│  ├─ plugin.toml   … 名前、コマンド、権限、設定、貢献するものの定義
│  ├─ main.rhai     … 処理(外部プロセス型なら main.py や main.js)
│  └─ lib/util.rhai … import "lib/util" で読み込める部品(Rhai のみ。複数ファイルに分けられる)
```

## Table of Contents

1. [Quick Start](#1-quick-start)
2. [plugin.toml](#2-plugintoml)
3. [Permissions](#3-permissions)
4. [Events](#4-events)
5. [API Reference (Rhai)](#5-api-reference-rhai)
6. [Asynchronous Operations (Callbacks)](#6-asynchronous-operations-callbacks)
7. [Building a UI](#7-building-a-ui)
8. [External-Process Plugins (Python, JavaScript, and More)](#8-external-process-plugins-python-javascript-and-more)
9. [API Mapping (Rhai / JSON-RPC / SDK)](#9-api-mapping-rhai--json-rpc--sdk)
10. [Bundled Examples](#10-bundled-examples)
11. [Debugging and Troubleshooting](#11-debugging-and-troubleshooting)
12. [Notes on Writing Rhai](#12-notes-on-writing-rhai)
13. [Limits](#13-limits)
14. [Language Packs](#14-language-packs)

---

## 1. Quick Start

### Start with a Template

1. In the Extensions sidebar (Ctrl+Shift+X), click "Create New," enter a name (lowercase ASCII letters, digits, `-`, and `_`), and select a template type.

| Template | Contents | Permissions |
|---|---|---|
| Command | Rhai `main.rhai` and a command that inserts a greeting | None |
| View | Sidebar view and menu | None |
| Python | `main.py` and the SDK (`rustcode.py`) | `process` |
| JavaScript | `main.js` and the SDK (`rustcode.js`) | `process` |
| Theme | Color theme only (no code) | None |
| Language | Language and snippets only (no code) | None |

2. The template's main file (`main.rhai`, for example) opens. Edit and save it.
3. Run "Plugins: Reload" from the command palette (Ctrl+Shift+P) to apply the changes.
4. Run the command you added from the command palette.

Plugins that use permissions (including the Python and JavaScript templates) **will not run just because you created them**. They run only when you review the confirmation screen and click Allow. Neither templates nor bundled examples are granted permission automatically.
To install another author's plugin, select the folder containing `plugin.toml` with "Install from Folder" (the same confirmation appears). To disable a plugin you no longer need, clear its checkbox in the Extensions list. Its code will not execute.

### First Example (Rhai, No Permissions)

`plugins/hello/plugin.toml`

```toml
id = "hello"
name = "あいさつ"
version = "1.0.0"
description = "選択した名前にあいさつします"
author = "あなたの名前"

[[commands]]
id = "greet"
title = "あいさつ: 選択中の名前にあいさつする"
keybinding = "Ctrl+Alt+G"
function = "greet"
```

`plugins/hello/main.rhai`

```rhai
fn greet() {
    let name = selection();
    if name == "" {
        notify("名前を選択してから実行してください");
        return;
    }
    replace_selection(`こんにちは、${name}さん`);
}
```

Select the word `世界` (world) and press Ctrl+Alt+G. It is replaced with `こんにちは、世界さん` (hello, world), as written in the example.

### Next Example (With Permission: Listing TODOs in the Workspace)

`plugin.toml`

```toml
id = "todo-find"
name = "TODO 検索"
permissions = ["workspace.read"]

[[commands]]
id = "scan"
title = "TODO 検索: フォルダー全体を調べる"

[[commands]]
id = "jump"
title = "TODO 検索: 移動"
hidden = true
```

`main.rhai`

```rhai
fn scan() {
    set_status("検索中…");
    workspace_search("TODO|FIXME", #{ regex: true, limit: 200 }, "done");
}

fn done(r) {
    set_status("");
    if !r.ok { notify(r.error); return; }
    let widgets = [#{ type: "button", text: "再検索", command: "scan" }];
    for hit in r.value {
        widgets.push(#{ type: "button", text: `${hit.path}:${hit.line}  ${hit.text}`,
                        command: "jump", arg: #{ path: hit.path, line: hit.line } });
    }
    set_panel(widgets);
}

fn jump() {
    let a = command_arg();
    if a != () { open_file(a.path); goto(a.line, 1); }
}
```

Key points: a time-consuming operation (`workspace_search`) returns **without waiting**. Its result is delivered to the function named in the last argument (`"done"`). Set a button's `command` to a short command ID to run that command when clicked. Retrieve `arg` with `command_arg()`.

---

## 2. plugin.toml

| Key | Required | Description |
|---|---|---|
| `id` | Yes | Plugin identifier. Up to 64 lowercase ASCII letters, digits, `-`, and `_`. Must not duplicate another plugin ID. |
| `name` | Yes | Name shown in the plugin list |
| `version` `description` `author` | | Version, description, and author |
| `main` | | Script filename (`main.rhai` by default). Only relative paths within the plugin folder. |
| `runtime` | | `"rhai"` (default) or `"process"` |
| `command` | Required for process | Program and arguments to launch. Example: `["python", "main.py"]`. If the first element contains `/` or `\`, it is relative to the plugin folder; otherwise it is searched for on PATH (a file with the same name in the plugin folder or current folder is not picked up). |
| `permissions` | | Array of required permissions (next section). Example: `["workspace.read", "network"]`. `runtime = "process"` requires `"process"`. |

Unknown keys cause load errors so that typos can be detected. **Existing plugin.toml files continue to work without modification.**

### `[[commands]]` (Commands, Limit 64)

`[[contributes.commands]]` is equivalent.

| Key | Required | Description |
|---|---|---|
| `id` | Yes | ASCII letters, digits, `-`, and `_`, unique within the plugin. Its global form is `plugin.<pluginID>.<commandID>`. |
| `title` | Yes | Name shown in the command palette |
| `function` | | Rhai function to execute (**takes no arguments**). Defaults to the `id` with `-` replaced by `_`. For external-process plugins, only a notification is sent, and commands are identified by `id`. |
| `keybinding` | | Formats such as `"Ctrl+Alt+G"` or `"F6"`. Must include Ctrl or Alt, or be a function key. Bindings that conflict with built-in actions or other plugins, text-editing keys (Ctrl+C / X / V / A / Z / Y, and combinations of Ctrl or Ctrl+Shift with arrow keys, Home, End, PageUp, PageDown, Backspace, Delete, Enter, or Tab), search keys, and Alt+F4 are ignored (the Output panel explains why). |
| `hidden` | | If `true`, the command is not shown in the command palette (for buttons and menus only). |

> Do not give functions the same names as built-in functions (such as `json_pretty` or `notify`). Even with a different number of arguments, identical names are confusing and can lead to calling the wrong function. Use a different name, for example `function = "json_pretty_cmd"`.

### `[[settings]]` (Settings, Shown on the Settings Page)

```toml
[[settings]]
key = "level"
type = "number"          # boolean number string text select
title = "レベル"
description = "1〜5 で指定します"
default = 3
min = 1
max = 5
# select は options = ["a", "b"]
```

Read a setting from a script with `get_setting("level")`. When it changes, `on_config(e)` (`e.key` and `e.value`) is called. Values outside the allowed range or of the wrong type are not saved.

### `[[themes]]` (Color Themes)

| Key | Required | Description |
|---|---|---|
| `name` | Yes | Theme name (cannot be the same as a built-in theme) |
| `base` | | Built-in theme from which unspecified colors are inherited: `Dark Modern` `Dark+` `One Dark` `Dracula` `Nord` `Tokyo Night` `Light Modern` `Light+` `Solarized Light` |
| `dark` | | `true` for a dark theme. When omitted, follows `base`. |
| `syntax` | | Syntax highlighting: `base16-ocean.dark` `base16-eighties.dark` `base16-mocha.dark` `base16-ocean.light` `InspiredGitHub` `GitHub` `Solarized (dark)` `Solarized (light)` `OneHalfDark` `OneHalfLight` `TwoDark` `Dracula` `Nord` `Monokai Extended` `gruvbox-dark` `gruvbox-light` `Catppuccin Latte` `Catppuccin Frappe` `Catppuccin Macchiato` `Catppuccin Mocha` `Coldark-Cold` `Coldark-Dark` `zenburn` |
| Colors | | `"#RRGGBB"` (or `"#RRGGBBAA"`). |

Available color properties:

| Category | Properties |
|---|---|
| Frame | `title_bar` `title_text` `activity_bar` `activity_fg` `activity_inactive` `side_bar` `side_bar_heading` `editor_bg` `tab_bar` `tab_inactive` `tab_inactive_fg` `tab_active_border` `panel_bg` `status_bar` `status_text` `border` |
| Text and widgets | `text` `text_dim` `accent` `selection` `hover` `widget_bg` `widget_border` `focus_border` `popup_bg` `button_bg` `button_fg` `badge_bg` `badge_fg` |
| Status | `git_added` `git_modified` `git_deleted` `git_untracked` `git_conflict` `error` `warning` `info` |
| Editor | `line_highlight` `line_number` `line_number_active` `indent_guide` `indent_guide_active` `whitespace` `bracket_match` `find_match` `find_match_current` |

Theme-only plugins can omit `main.rhai`. `[[contributes.themes]]` is equivalent.

```toml
id = "deep-ocean"
name = "Deep Ocean テーマ"

[[themes]]
name = "Deep Ocean"
dark = true
editor_bg = "#0b0e14"
accent = "#59c2ff"
```

### `[contributes]` (Views, Menus, Snippets, Languages, and Keys)

| Entry | Purpose |
|---|---|
| `[[contributes.views]]` | Views shown in the sidebar or bottom panel. `id` `title` `icon` `location` (`sidebar` / `panel`). See Section 7. |
| `[[contributes.menus]]` | Adds commands to context menus or tab buttons. `location` `command` `title` `extensions` `selection` `resource`. See Section 7. |
| `[[contributes.snippets]]` | Snippets shown in completions (below) |
| `[[contributes.languages]]` | New languages (below) |
| `[[contributes.translations]]` | Language packs for the UI language (Section 14). `language` `name` `file`. They execute no code and require neither permissions nor approval. |
| `[[contributes.keybindings]]` | Assigns keys to commands. `command` (the command's `id`) and `key` |

#### Snippets

```toml
[[contributes.snippets]]
language = "md"            # 拡張子(".md" でも可)。"*" はすべて
prefix = "todo"            # 入力候補に出る名前
body = "- [ ] ${内容}$0"    # $0 はキャレット、${名前} は選択される場所、\t は字下げ 1 段
description = "TODO の行"   # 候補の右に短く出る
```

When you start typing, snippets appear among the document's words and built-in completions (you can also invoke completions with Ctrl+Space, or Cmd+Shift+Space on macOS).

#### Languages

```toml
[[contributes.languages]]
id = "mylang"
name = "My Lang"
extensions = ["ml", ".mlx"]     # 拡張子(先頭の "." は省略可)
filenames = ["MyLangfile"]      # 拡張子のないファイル名(大文字小文字は区別しません)
syntax = "Rust"                 # 色分けを借りる既存の言語(名前か拡張子)。省略すると下のキーワードなどから作ります
line_comment = "#"              # Ctrl+/ で使う行コメント
block_comment = ["(*", "*)"]    # [開き, 閉じ]
keywords = ["let", "fun"]       # 色を付ける語(入力候補にも出ます)
icon = "rust"                    # アイコン。組み込みの名前か、バッジに入れる 3 文字まで(省略すると名前の頭文字)
color = "#8a63d2"               # バッジの色(#rrggbb。省略すると名前から決まります)
```

- If `syntax` is omitted, highlighting is built from `keywords`, comments, strings (`"…"` and `'…'`), and numbers.
- Comment markers may be up to 16 characters long and must not contain whitespace.
- `icon` and `color` define the image shown in the Explorer, tabs, status bar, language selector, and Extensions list. Set `icon` to a built-in name (`rust`, `python`, `javascript`, `typescript`, `json`, `markdown`, `html`, `css`, `c`, `cpp`, `csharp`, `java`, `kotlin`, `go`, `ruby`, `php`, `swift`, `lua`, `shell`, `sql`, `xml`, `docker`, `text`, and so on) to use that language's image, or a short string such as `"ML"` to display those characters in a rounded badge. If both are omitted, the badge uses the initial of the name. Colors are automatically adjusted for readability in both light and dark themes.
- Enabling, reloading, or approving a plugin that adds a language applies the changes immediately, **including to files that are already open**.

---

## 3. Permissions

Plugins that use files, external programs, networking, or the clipboard declare permissions in `plugin.toml`.

```toml
permissions = ["workspace.read", "network"]
```

| Permission | Capabilities |
|---|---|
| `workspace.read` | Read, find, and search files within the open folder |
| `workspace.write` | Create, modify, move, and delete files within the open folder |
| `fs` | Operate on all files on the PC that the user can access (absolute paths such as `C:\…` or `/…`) |
| `process` | Run external programs. **Can do anything the user can do.** Also required to launch an external-process plugin. |
| `network` | Communicate over HTTP / HTTPS (can also send the contents of an open file elsewhere) |
| `clipboard` | Read and write the clipboard (can read copied passwords) |

**How Permission Approval Works**

- A plugin that declares permissions does not execute code until the user approves it in **the application's confirmation dialog** (definitions such as themes, snippets, languages, and menus are still loaded). The confirmation dialog shows what granting each permission allows (security-related confirmation text is always displayed in English to prevent spoofing by language packs). The Allow button can be pressed only after a short delay to avoid accidental approval.
- Permissions are saved in RustCode's configuration folder, **outside** the plugin folder. A plugin cannot modify its own permissions.
- **Changing any of the permission set, runtime type (`runtime`), launch command (`command`), or folder name requires approval again.** A different folder with the same ID does not inherit permission (the plugin loaded first claims the ID; subsequent ones cannot run because of the duplicate ID). **However, approval is bound only to these settings; it is not renewed if the script, library, or executable content referenced by `command` changes (such as `main.py` in `python main.py`).** Anyone who can modify the plugin folder can change how an approved plugin behaves. Grant permission only to plugins from trusted authors.
- Names, authors, and descriptions in the confirmation dialog replace newlines, control characters, invisible characters, and text-direction controls with spaces and truncate long values (80 characters for the name, 80 for the author, and 400 for the description; text shown in lists, such as command `title`, is treated similarly). The launch command is shown **in full**, with each argument clearly separated and invisible characters and newlines rendered visibly, for example as `\u{…}`.
- **Only a user action can open a confirmation dialog** (running a plugin command through the command palette, keys, or a menu; choosing "Review Permissions" in Extensions; installing, enabling, or reloading a plugin). If another plugin invokes a plugin awaiting approval with `run_command`, the confirmation dialog does not open; only a notification appears (this prevents repeated dialogs after rejection, waiting for an accidental approval).
- Permissions can be revoked at any time using "Revoke approval" in Extensions (the plugin stops immediately, including its external process).
- If the plugin folder is removed (even outside the app, for example with Explorer), its approval is removed the next time plugins are loaded. Another plugin with the same folder name and declaration cannot use the old approval to run without confirmation (if the plugin list could not be read, approval is retained).
- Plugins that require no permissions continue to run without confirmation.
- Calling a function without a required permission produces an error ("This operation requires the ... permission"). A plugin also cannot borrow a missing permission by calling another plugin's command with `run_command`.

**What Is Protected Regardless of Granted Permissions**

Host functions (`workspace_write`, `fs_write`, and others) cannot modify the following locations. Links, junctions, changes of letter case, and 8.3 short names do not bypass these protections.

- RustCode's configuration folder (where permission approvals and trusted-folder settings are kept). **It cannot be read either** (excluded from `workspace_read`, `fs_read`, and full-text search because it contains other plugins' storage and settings values that may include API keys. This also applies if the open folder contains the configuration folder).
- Other plugins' folders (a plugin can write to its own folder). If a link leads to another plugin's folder within the plugin's own folder, only the owner of the innermost folder can write to it.
- RustCode's own executable (`.exe`), the folder containing it, and launcher files directly inside the application folder (`.exe` `.dll` `.bat` `.cmd` `.ps1` `.lnk`, and so on, because replacing them would cause the replacement to execute on the next launch).
- The contents of `.git` folders (because installing Git hooks could execute programs during user actions).
- Network and device paths (`\\server\…`, for example; networking is covered by `network`. Device names such as `NUL`, `COM1`, and `CON` are also disallowed), and **network drives** other than the open folder (checking an unreachable drive can freeze RustCode for tens of seconds; the same applies to `editor` operations using `open_file`).

Hard links cannot be detected. However, host functions do not provide a way to create them, so only a plugin granted `process` can create hard links.

> **Important Caveat**
> A plugin granted `process` (and every external-process plugin) runs as an ordinary program outside RustCode, so **it can do anything your account can do**. The protections above and distinctions between other permissions no longer apply. `fs` can also effectively execute programs by registering them for automatic startup, for example. Verify the author and content before approving. Programs independently launched by a `process` plugin through Task Scheduler, operating-system background services, or similar mechanisms are outside the scope of RustCode's process termination.

**Measures to Prevent the Open Folder from Controlling Which Programs Are Launched (`process`)**

An external program may use the open folder as its working directory (the default for `process_exec`). An untrusted folder (such as an entire downloaded repository) may contain a mechanism to hijack programs, so RustCode takes the following measures:

- A bare program name is resolved through PATH. A file with the same name in the working directory or open folder is not launched (a fake `git` or `python` within the folder cannot replace the intended program).
- When searching PATH for a bare name, entries such as `\\server\share` and network drives are not checked (an unreachable location could freeze RustCode for tens of seconds). A name with a drive prefix, such as "D:tool", is not used because it refers to the current directory on that drive. Network locations cannot be used for the working directory (`cwd`) or program location (if the open folder itself is a network location, only paths within it may be used). This also applies to an external-process plugin's `command`. Launching from an unreachable location could delay the launch of other programs for a long time.
- Launched programs receive `NoDefaultCurrentDirectoryInExePath=1`. This prevents `cmd.exe` or `.bat` files from locating and running an executable in the working directory first.
- With a workspace open, process_exec / process_spawn require a trusted workspace and a working directory inside it, in addition to process permission. A program may launch Git (including indirectly through another program), so environment overrides cannot safely sandbox an untrusted repository. Without a workspace, the working directory must be within the approved plugin folder; known Git hooks and fsmonitor are disabled and inherited repository context is removed. Once approved, a program may still access other locations itself: these checks are not an OS process sandbox. External-process plugins are not a security sandbox: their own code runs with your account privileges after approval.
- **What cannot be prevented**: Git's `core.sshCommand` and `credential.helper`, diff / merge drivers, `make` and `npm` scripts, `python -c` / `python -m` reading `.py` files in the working directory, DLL loading, and similar behavior follow the contents of the open folder. When using a `process` plugin in an untrusted folder, check what the plugin executes.

---

## 4. Events

Defining functions with the following names makes them run automatically (there is no need to declare them in the manifest). Define them with **no arguments** or **one argument** (a map containing the event data). External-process plugins return the event names they want to receive in their `initialize` response (Section 8).

| Function | When Called | Data |
|---|---|---|
| `on_startup()` | On startup, and immediately after a plugin is reloaded or approved. | None |
| `on_open()` | When a file is newly opened | None |
| `on_save()` | After saving a file (only when the displayed tab was saved). Modifying the text here makes it unsaved again. To prevent infinite loops, neither `file.save` nor plugin commands can be executed here via `run_command`. | None |
| `on_change()` | After editing, moving the caret, or switching tabs (calls are coalesced). Keep processing lightweight. After three consecutive errors, it is not called again until reload. | None |
| `on_close(e)` | When a file is closed | `e.path` |
| `on_active_editor(e)` | When the displayed file changes | `e.path` |
| `on_config(e)` | When this plugin's setting changes | `e.key` `e.value` |
| `on_workspace(e)` | When the open folder changes | `e.path` |
| `on_ui(e)` | When a UI widget without a `command` is operated | `e.view` `e.widget` `e.kind` `e.value` … See Section 7 |

---

## 5. API Reference (Rhai)

Lines and columns are **1-based**, and columns count **characters** (a Japanese character counts as one character). Newlines are always `\n`. Functions marked `★` **require permission**. The corresponding external-process API names appear in the [Section 9 mapping table](#9-api-mapping-rhai--json-rpc--sdk).

### Reading the Editor Contents

| Function | Return Value |
|---|---|
| `get_text()` | Entire document text |
| `selection()` | Selected text (`""` if nothing is selected) |
| `cursor_line()` / `cursor_col()` | Caret line and column |
| `file_path()` / `file_name()` | Full path of the displayed file (`""` if unsaved) and filename |
| `language()` | Language name (`""` if unknown) |
| `workspace_root()` | Open folder (`""` if none) |
| `editor_state()` | Map combining the above: `#{ path, name, language, line, col, selection, text, workspace }` |

### Operating the Editor

| Function | Behavior |
|---|---|
| `set_text(s)` | Replaces the entire document text |
| `replace_selection(s)` / `insert(s)` | Replaces the selection (inserts at the caret if nothing is selected) |
| `set_text(s, path)` / `replace_selection(s, path)` | Edits only if the displayed file is `path` (use this for asynchronous results to avoid damaging another file if the tab changes in the meantime; mismatches produce an error) |
| `goto(line, col)` | Moves the caret and displays the line |
| `open_file(path)` | Opens a file. Relative paths are based on the open folder. Paths outside the folder require `fs` permission. |
| `new_document(text)` / `new_document(text, language)` | Opens a **new untitled tab** with the specified text (for displaying results). `language` is a name or extension such as `"json"` `"diff"` `"rust"` `"md"`. Up to 8 MB. |
| `run_command(id)` / `run_command(id, arg)` | Runs a command. You can specify one of your own commands by `id` alone (the command can read `arg` with `command_arg()`). Built-in commands include `file.new` `file.save` `view.toggleSidebar` `view.toggleTerminal`, and others. `file.new`, `new_document`, and plugin commands are limited to two per invocation. Command chains are limited to four levels and five seconds. |
| `notify(msg)` | Shows a notification at the bottom right (up to 500 characters and 10 lines) |
| `set_decorations(items)` / `set_decorations(path, items)` | Adds colors, underlines, markers, and end-of-line text to the document (an empty array clears them). See Section 7. |
| `set_diagnostics(items)` / `set_diagnostics(path, items)` | Diagnostics shown in the Problems panel and as wavy underlines (an empty array clears them) |
| `set_completions(language, items)` | Registers completions. `language` is an extension or `"*"`. `items` are `#{ label, insert, detail }` maps or strings. An empty array clears them. |

- During the same invocation, editing results are immediately reflected by `get_text()` and `selection()`.
- Changes to the editor are applied together after the function finishes. **If the function fails, edits and notifications are not applied.**
- After `open_file`, `new_document`, or a `run_command` that may switch files, document text cannot be edited (`goto` is still available).
- Document text cannot be modified while a file from the configuration folder or another plugin's folder is displayed.
- **`run_command("file.save")` requires write permission because it modifies a file on disk** (`workspace.write` when the displayed file is within the open folder, `fs` otherwise). A plugin without permissions can edit document text but cannot save it (the user saves it). `file.save` following `open_file` within the same invocation also requires write permission.
- **A plugin cannot modify document text in a tab newly opened by its `open_file` unless it has `workspace.write` (or `fs`).** This prevents a plugin from opening a file, modifying it through `on_open`, and relying on auto-save or another mechanism to write to disk. Text in files opened by the user can still be edited without permissions (for example, by formatting plugins). **If auto-save is enabled, those edits are also saved.**
- **A plugin cannot read document text or the selection in a tab newly opened by its `open_file` without `workspace.read` (or `fs`)** (`get_text()` `selection()` `editor_state()` return empty values). This prevents opening arbitrary files in the folder as a way to read them without permission. All plugins can still read files opened by the user.

### Display and State

| Function | Behavior |
|---|---|
| `set_status(text)` / `set_status(id, text)` / `set_status(#{ id, text, tooltip, command })` | Status bar segment (one per `id`; cleared when `text` is `""`; up to eight segments). If `command` is provided, clicking the segment runs that command. |
| `set_panel(widgets)` | Displays a panel inside the Extensions card |
| `set_view(view, widgets)` / `show_view(view)` | Defines the contents of / opens a view from `[[contributes.views]]` |
| `view_values(view)` / `panel_values()` | Current values of inputs and other widgets in a view or panel: `#{ widget id: value }` |
| `quick_pick(items, cb)` `quick_pick(title, items, cb)` `quick_pick(#{ title, placeholder, items, multiple }, cb)` | Selection dialog (the result is in `result.value` passed to `cb`; asynchronous) |
| `input_box(prompt, cb)` `input_box(prompt, value, cb)` `input_box(#{ title, prompt, value, placeholder, password }, cb)` | Text input (asynchronous) |
| `confirm(message, cb)` `confirm(message, buttons, cb)` `confirm(#{ title, message, buttons }, cb)` | Confirmation (returns the string of the button pressed; asynchronous) |
| `log(msg)` / `print(x)` / `debug(x)` | Logs to the Output bottom panel |
| `get_setting(key)` | Current value of a `[[settings]]` entry |
| `store_value(key, value)` / `load_value(key)` | Stores and retrieves a value in memory (storing `()` deletes it). **Cleared when the app exits**. Up to 256 keys, 32 MB total, and 32 levels of nesting. Functions cannot be stored. |
| `storage_set(key, value)` / `storage_get(key)` / `storage_remove(key)` / `storage_keys()` | Storage that **persists after the app exits** (per plugin; up to 1,000 keys, 5 MB total, and 32 levels of nesting; values expressible as JSON) |
| `command_arg()` | `arg` passed by a button or similar widget. Returns `()` when invoked otherwise. |

### Workspace Files (`workspace.read` / `workspace.write`) ★

Paths are relative to the open folder (separated by `/`). Paths that point outside the folder (`..`, absolute paths, or link or junction destinations) produce an **error** (including in `workspace_stat`). UTF-8, BOM-marked encodings, and Shift_JIS are detected automatically; writing to an existing file preserves its encoding and line endings (if text contains characters not representable in Shift_JIS, the write fails without modifying the file). Files larger than 16 MB or non-text files cannot be read (an error is returned).

| Function | Permission | Behavior |
|---|---|---|
| `workspace_read(path)` | read | File contents (newlines are `\n`) |
| `workspace_stat(path)` | read | `#{ exists, isFile, isDir, size, modifiedMs }` |
| `workspace_list(path, cb)` / `workspace_list(path, recursive, cb)` | read | Directory listing. Elements are `#{ name, path, isDir, size }` (asynchronous). Recursive listing excludes paths ignored by `.gitignore` and `.git`. |
| `workspace_find(pattern, cb)` / `workspace_find(pattern, limit, cb)` | read | Array of paths matching a glob (asynchronous). Uses `.gitignore` syntax: `*.rs` matches `.rs` files in any folder; `/*.rs` matches only at the root. |
| `workspace_search(query, cb)` / `workspace_search(query, options, cb)` | read | Full-text search (asynchronous). `options`: `#{ regex: true, case_sensitive: true, include: "**/*.rs", limit: 100 }`. Elements are `#{ path, line, col, endCol, text }`. |
| `workspace_write(path, text)` | write | Creates or overwrites a file (also creates intermediate folders) |
| `workspace_mkdir(path)` | write | Creates a folder (including nested folders) |
| `workspace_rename(from, to)` | write | Renames or moves (fails if the destination exists; if the destination folder does not exist, create it first with `workspace_mkdir`) |
| `workspace_delete(path, cb)` / `workspace_delete(path, permanent, cb)` | write | Moves to trash (permanently deletes when `permanent` is `true`). Asynchronous. |

Modifying a file automatically reloads open tabs that have been saved and refreshes the Explorer.

### Files Across the PC (`fs`) ★

The API has the same form as `workspace_*`, with **absolute paths beginning with a drive name** such as `"C:\\Users\\…"` (network paths cannot be used).

`fs_read(path)` `fs_stat(path)` `fs_list(path, cb)` `fs_write(path, text)` `fs_mkdir(path)` `fs_rename(from, to)` `fs_delete(path, cb)` `fs_delete(path, permanent, cb)`

### External Programs (`process`) ★

| Function | Behavior |
|---|---|
| `process_exec(command, cb)` / `process_exec(command, options, cb)` | Runs to completion and passes `#{ code, stdout, stderr, truncated }` to `cb`. `command` is `["program", "argument", …]`. `options`: `#{ cwd: "sub", stdin: "…", timeout_ms: 10000 }` (default 60 seconds). Rhai options share a roughly 4 MiB JSON conversion budget, including stdin and map overhead. Output up to 8 MB. On timeout, `result.ok` is `false`. |
| `process_spawn(command, cb)` / `process_spawn(command, options, cb)` | Calls `cb` each time output arrives. `result.value` is `#{ type: "stdout" / "stderr", data }`, followed by `#{ type: "exit", code }` at the end (`result.done` is `true`). |
| `process_write(task, text)` / `process_close(task)` | Writes to / closes the standard input of a process started with `process_spawn` |

- Pass each argument as a separate element (no shell is used, so there is no need to worry about spaces or quoting). For `cmd` features, use `["cmd", "/C", "…"]`.
- A bare program name (such as `"git"`) is resolved through PATH (programs in the open folder are not launched). Names containing `/` or `\` are based on the plugin folder. The default working directory is the open folder.
- **Failures known before launch, such as the program not being found, cause an immediate error** (catch them with `try { … } catch (e) { … }`). Failures after launch or timeouts set the callback's `result.ok` to `false`. A nonzero exit code alone leaves `result.ok` as `true`; read `result.value.code`.
- When a plugin is stopped or reloaded, the app exits, or `cancel_task` is called, launched programs are terminated **together with their children and grandchildren**.

### Networking (`network`) ★

| Function | Behavior |
|---|---|
| `http_get(url, cb)` | GET |
| `http_post(url, body, cb)` | POST (body is a string) |
| `http_request(options, cb)` | Rhai options share a roughly 4 MiB JSON conversion budget, including body and map overhead. `options`: `#{ url, method: "PUT", headers: #{ "Authorization": "…" }, body: "…", timeout_ms: 10000 }` |

The `result.value` passed to `cb` is `#{ status, headers, body, truncated }`. HTTP error statuses such as `404` are not treated as errors; inspect `status` instead. Connection failure or timeout (default 30 seconds) sets `result.ok` to `false`. Only `http://` and `https://` are supported, with a body limit of 16 MB. The response encoding follows the `charset` in `Content-Type`.

### Clipboard (`clipboard`) ★

`clipboard_text()` (reads a string), `set_clipboard(text)` (writes a string).

### Timers and Cancellation

| Function | Behavior |
|---|---|
| `after(ms, cb)` | Calls `cb` once after `ms` milliseconds |
| `every(ms, cb)` | Calls `cb` every `ms` milliseconds (at least 100 milliseconds). `result.value` is the number of times it has run. |
| `cancel_task(task)` | Stops a running asynchronous task (timer, search, process, or HTTP request). Returns `true` if stopped. |

Stopping or reloading a plugin cancels all its running tasks. A plugin can have up to 64 tasks at once.

### Strings, JSON, Regular Expressions, Paths, and Dates (No Permissions)

| Function | Return Value |
|---|---|
| `now()` / `now(format)` | Current date and time `2026-01-31 12:34:56`. `%Y` year / `%y` last two digits of year / `%m` month / `%d` day / `%H` hour / `%M` minute / `%S` second / `%a` abbreviated weekday (Sat) / `%A` full weekday (Saturday) / `%%` |
| `join(array, sep)` | String joining array elements with a separator (also `array.join(sep)`) |
| `strip(s)` / `trim_start(s)` / `trim_end(s)` | **A new string** with both-end / leading / trailing whitespace removed (the original string is unchanged; note the difference from `s.trim()` in Section 12) |
| `lines(text)` | Array of lines (a trailing newline does not add an empty line) |
| `repeat_str(s, n)` | Concatenates `s` `n` times |
| `json_parse(text)` | Converts JSON to a value (map, array, string, number, etc.). **Map keys are reordered** (Section 12). |
| `json_stringify(value)` / `json_pretty(value)` | Converts a value to a JSON string |
| `json_format(text)` / `json_format(text, indent)` / `json_compact(text)` | Formats / compacts JSON **without changing key order or the way numbers are written** (`indent` is 0–16, default 2). Invalid syntax produces an error with `line N column M`. |
| `regex_is_match(text, pattern)` | Whether it matches |
| `regex_find_all(text, pattern)` | Array of matching substrings |
| `regex_captures(text, pattern)` | First match as `[whole match, group 1, …]` (`()` if no match) |
| `regex_replace(text, pattern, with)` / `regex_replace_first(…)` | Replacement. In `with`, refer to groups with `${1}` or `${name}`. |
| `regex_split(text, pattern)` | Array of split substrings |
| `path_join(a, b)` `path_name(p)` `path_stem(p)` `path_ext(p)` `path_dir(p)` | Path-string operations (do not access files). `path_ext` does not include `.`. |

Regular expressions use Rust's `regex` syntax, including `(?i)` (lookbehind and backreferences are not supported). For any pattern, execution time is proportional to the input length.

Rhai's standard string and array functions are also available (`split` `contains` `starts_with` `index_of` `sub_string` `to_upper` `to_lower` `sort` `map` `filter` `push` `pop` `keys`, and others).

---

## 6. Asynchronous Operations (Callbacks)

Time-consuming operations (searches, external programs, network requests, timers, and dialogs) return without waiting **so the UI does not freeze**. Pass the **name of the function that receives the result (a string)** as the last argument. The return value is a task ID (`task`), which can be passed to `cancel_task`.

```rhai
fn act() {
    notify("検索します");                       // 先に実行される
    workspace_search("TODO", #{ include: "**/*.rs" }, "found");
}

fn found(result) {
    if !result.ok { notify("失敗: " + result.error); return; }
    notify(`${result.value.len} 件見つかりました`);
}
```

`result` is the following map:

| Key | Meaning |
|---|---|
| `task` | Task ID |
| `ok` | `true` on success |
| `value` | Value on success (as described by function in the tables above). `()` if a dialog was canceled. |
| `error` | Reason for failure (string) |
| `done` | `true` if this is the last result (`process_spawn` and `every` deliver repeated results) |

- **If the specified callback function is not in the script, an error is raised before the task starts**. This makes misspelled names easy to detect.
- A callback can do the same things as any other function (including starting further asynchronous operations). `run_command("file.save")` from a callback does not trigger `on_save`.
- The displayed file may have changed by the time a callback arrives. To edit document text safely, use `set_text(text, path)`.
- A callback has a time limit of 0.5 seconds (shorter than commands because callbacks may arrive as frequently as every frame). Break heavy work into steps using `after(1, "next_function")`. If three consecutive callbacks take more than 0.25 seconds (or fail), all asynchronous operations for that plugin are stopped.
- To retain state between invocations, use `store_value` / `load_value` (cleared on exit) or `storage_set` / `storage_get` (persistent). **Variables cannot be placed outside functions** (Section 12).

### Splitting Code into Multiple Files (import)

Use `import` to load `.rhai` files within the plugin folder. Write it **inside a function**.

`lib/util.rhai`

```rhai
const LIMIT = 5;                      // 外から util::LIMIT で読めます

fn shout(s) {
    s.to_upper() + "!"
}
```

`main.rhai`

```rhai
fn act() {
    import "lib/util" as util;
    notify(util::shout("hi"));        // HI!
}
```

- Names are relative paths within the folder, and the `.rhai` extension can be omitted. Only ASCII letters, digits, `_`, `-`, and the `/` separator can be used. `..`, absolute paths, drive names, and links that point outside the folder cannot be used.
- Functions in this document (such as `notify`) can also be used within modules. They have the same permissions as the plugin itself.
- A module is executed only once and its result is shared. Circular imports between modules cause an error. Each plugin can load up to 32 modules, including those currently being loaded, to a maximum depth of eight. Function recursion and imports consume the same execution budget, so combinations may stop at a shallower depth. The total module source limit is 8 MiB, with up to 64 uncached or failed import attempts per invocation (cached imports still consume the ordinary execution budget).

---

## 7. Building a UI

UI features require **no permissions**. Both Rhai and external-process plugins pass JSON in **the same format** (Rhai uses maps `#{ }` and arrays `[ ]`). This section covers the basics. Detailed formats and limits are in [docs/plugins-ui.md](docs/plugins-ui.md).

### Widgets

Pass an array of widgets to `set_panel(widgets)` (the Extensions card) or `set_view(view, widgets)` (a sidebar or panel view). Each widget is a map with a `type` specifying its kind. You can pass the entire array each time you rebuild a view.

| type | Main Properties | Description |
|---|---|---|
| `label` | `text` `tone` | Text. `tone`: `normal` `dim` `info` `success` `warning` `error` |
| `heading` | `text` | Heading |
| `separator` | | Separator line |
| `button` | `id` `text` `command` `arg` `primary` | Button |
| `input` | `id` `label` `value` `placeholder` `multiline` `command` `arg` | Text input. Submit with Enter (Ctrl+Enter for multiline inputs). |
| `checkbox` | `id` `label` `checked` `command` `arg` | Checkbox |
| `dropdown` | `id` `label` `options` `selected` `command` `arg` | Dropdown choices |
| `slider` | `id` `label` `min` `max` `step` `value` `command` `arg` | Slider (notifies once when released) |
| `list` | `id` `items` `command` `arg` | List. `items` are strings or `#{ id, label, detail, icon }` maps. |
| `tree` | `id` `nodes` `command` `arg` | Tree. `nodes` are `#{ id, label, detail, icon, expanded, children }` maps. |
| `table` | `id` `columns` `rows` `command` `arg` | Table. `rows` is an array of arrays of strings (numbers are also allowed). Clicking a row reports its **0-based row index**. |
| `progress` | `value` `label` | Progress (0.0–1.0; omit `value` for a continuously animated indicator) |
| `markdown` | `text` | Markdown (headings, bold, code, tables, quotes, lists, links) |
| `row` | `children` | Arranges children horizontally |
| `section` | `id` `title` `expanded` `children` | Collapsible group |
| `canvas` | `id` `width` `height` `shapes` `command` `arg` | Surface for drawing shapes (`rect` `circle` `line` `polygon` `text`). Reports the clicked position `#{ x, y }`. |

- For inputs, checkboxes, dropdowns, and sliders, **omit** the value (`value` `checked` `selected`) to preserve the user's input when rebuilding the view. Providing it overwrites the current value. Read current values with `view_values("view id")`.
- Limits: 500 widgets per view, 5,000 total items, eight levels of nesting, and a 2 MB definition. Exceeding these limits makes `set_view` fail and leaves the previous view unchanged.

### Receiving UI Actions

- Adding a **`command`** (the short `id` of one of your commands) to a widget makes that command run when the widget is operated. A button passes `arg` unchanged to `command_arg()`, while other widgets pass `#{ view, widget, kind, value, arg }`. Inputs trigger the command only when submitted with Enter, not during typing.
- Actions on widgets without a `command` are delivered to `on_ui(e)`. `e.kind` is `open` (first display of the view; build its contents here), `click`, `change` (on each input change), `submit`, or `select` (the `id` of a list or tree item, a table row index, or canvas coordinates `#{ x, y }`).

```rhai
fn on_ui(e) {
    if e.kind == "open" {
        set_view("main", [
            #{ type: "input", id: "name", placeholder: "名前", command: "hello" },
            #{ type: "button", text: "あいさつ", primary: true, command: "hello" },
        ]);
    }
}

fn hello() {
    let name = view_values("main").name;
    notify(`こんにちは、${name}さん`);
}
```

### Views, Menus, Settings, and Status

```toml
[[contributes.views]]
id = "main"
title = "プロジェクト"
icon = "folder"        # 省略可。名前の一覧は docs/plugins-ui.md
location = "sidebar"   # "sidebar"(アクティビティバー)か "panel"(下部パネルのタブ)

[[contributes.menus]]
location = "editor/context"   # editor/context | explorer/context | editor/title(タブ右のボタン、最大 4 つ)
command = "hello"
extensions = ["md"]           # この拡張子のときだけ(省略ですべて)
selection = true              # 選択があるときだけ(エディター)
resource = "file"             # any | file | folder(エクスプローラー)
```

A command invoked from a menu receives `#{ path, isDir }` from `command_arg()`. For the status bar use `set_status(...)`, and for settings use `[[settings]]` (Section 2).

### Dialogs

```rhai
fn act() { quick_pick("開くファイル", ["a.txt", #{ label: "b.txt", description: "メモ", value: 2 }], "picked"); }
fn picked(r) { if r.ok && r.value != () { notify(`選択: ${r.value}`); } }   // 取り消しは r.value == ()
```

Available dialogs are `quick_pick` (`multiple: true` for multiple selection), `input_box` (`password: true` to hide the input), and `confirm` (array of buttons). Dialogs display **the name of the plugin that opened them**; while a dialog is shown, keystrokes do not reach the document. Repeatedly opening dialogs within a short time reveals a "Disable this plugin" option.

### Document Decorations and Diagnostics

```rhai
set_decorations([
    #{ line: 3, col: 5, end_col: 12, kind: "highlight", color: "warning", hover: "ここを確認" },
    #{ line: 10, kind: "after", text: "  ← 後で直す", color: "dim" },
]);
set_diagnostics([#{ line: 3, col: 5, severity: "error", message: "ここが間違いです" }]);
```

- `kind`: `highlight` (background), `underline`, `line` (entire line), `gutter` (marker next to the line number), `after` (end-of-line text). `color` is `"#RRGGBB"` or a theme color name (`error` `warning` `info` `success` `accent` `dim`).
- Diagnostic `severity` is `error` `warning` `info` or `hint`. Diagnostics appear as wavy underlines and in the Problems panel, and are included in the status bar counts (the plugin name appears as the source).
- Both can be applied to a file that is not displayed by adding `path` as the first argument (`set_decorations(path, items)`). Clear them with an empty array.

---

## 8. External-Process Plugins (Python, JavaScript, and More)

With `runtime = "process"`, the plugin runs as **a separate program**. JSON is exchanged one line at a time over standard input and output (JSON-RPC 2.0). It offers **the same functionality and permission model** as Rhai (see the Section 9 mapping table).

```toml
id = "my-plugin"
name = "私のプラグイン"
runtime = "process"
command = ["python", "main.py"]
permissions = ["process"]           # 必須。ほかに必要なものも書く: ["process", "workspace.read"]
```

- The working directory is the plugin folder. The environment contains `RUSTCODE_PLUGIN_ID` and `RUSTCODE_PLUGIN_DIR` (and also `PYTHONUTF8=1`, so Python reads and writes UTF-8 even on Japanese Windows).
- **It does not launch until approved.** Once approved, the plugin **can do anything your account can do** (declarations of other permissions such as `workspace.read` are merely promises the plugin makes to follow; RustCode cannot restrict the external program's behavior).
- When a plugin is disabled, reloaded, has its permissions revoked, or the app exits, RustCode sends `shutdown` and waits 0.5 seconds. If it is still running, it is terminated **together with its child and grandchild processes**. The reason a plugin exited or crashed is shown in Extensions and the Output panel (there is no automatic restart; run "Plugins: Reload" to launch it again).

### Using the SDK (Python / JavaScript)

[`sdk\python\rustcode.py`](https://github.com/nmk-3/RustCode/blob/main/sdk/python/rustcode.py) and [`sdk\javascript\rustcode.js`](https://github.com/nmk-3/RustCode/blob/main/sdk/javascript/rustcode.js) are single-file libraries that handle communication (they use only the standard library; copy them into the plugin folder. They are included in the templates).

Because the tab or selection may change after an invocation, the examples in the external-process templates do not edit the original document; they open the result in a new tab. Templates that have already been created are not updated automatically.

Python:

```python
import rustcode

@rustcode.command("hello")                    # plugin.toml の [[commands]] の id
def hello(context, arg):
    if context.get("selectionTruncated", True):
        rustcode.window.notify("選択内容が省略されたため、新しいタブは作成しません")
        return
    name = context["selection"] or "世界"
    rustcode.editor.new_document(f"こんにちは、{name}!")

@rustcode.on("save")                          # イベント(startup open save change close activeEditor config workspace)
def on_save(context, data):
    print("保存:", context["name"])           # print() は「出力」パネルに出る

@rustcode.on_ui                               # command のない部品の操作
def on_ui(event, context):
    pass

rustcode.run()                                # 最後に呼ぶ
```

JavaScript(Node.js):

```js
const rustcode = require("./rustcode");

rustcode.command("hello", async (context, arg) => {
  if (context.selectionTruncated !== false) {
    await rustcode.window.notify("選択内容が省略されたため、新しいタブは作成しません");
    return;
  }
  const name = context.selection || "世界";
  await rustcode.editor.newDocument(`こんにちは、${name}!`);
});

rustcode.on("save", async (context, data) => {
  console.log("保存:", context.name);        // console.log は「出力」パネルに出る
});

rustcode.run();
```

- Requests (such as `rustcode.workspace.readFile(...)`) wait for the result and return a value in Python, and return a Promise in JavaScript. Failures raise `RustCodeError` (`.code` contains the error number). Exceptions do not stop the plugin, and the traceback is shown in the Output panel.
- Python names use snake_case, such as `editor.replace_selection`; JavaScript names use camelCase, such as `editor.replaceSelection` (same as the JSON-RPC method name). For external programs, Python uses `rustcode.process` and JavaScript uses **`rustcode.processes`** (to avoid conflicting with Node's `process`).
- Pass a callback for **requests that deliver repeated results** (`process.spawn`, `timers.start`): `rustcode.timers.start(callback, 300)` (once), `rustcode.timers.start(callback, 1000, repeat=True)` (repeating), `rustcode.process.spawn(["git", "log"], callback)`. The callback receives `{"task", "ok", "value", "error", "done", "context"}`, and `rustcode.tasks.cancel(task)` stops it.
- Features not listed can still be called with `rustcode.call("method name", argument_name=value)` (in JavaScript, `rustcode.call("method name", {arguments})`).
- `context` (the editor state at invocation) is `{path, name, language, line, col, selection, selectionTruncated, workspace}`. Document text is not included, so read it with `editor.get_text()` when needed. **When editing in response to asynchronous results, pass `path`** (the operation fails if the user has switched to another file).

### Communication Protocol (Writing in Other Languages)

1. RustCode sends `initialize` immediately after launching: `{"id":"initialize","method":"initialize","params":{"protocol":1,"plugin":{...},"permissions":[...],"commands":[...]}}`.
2. The plugin replies with the events it wants to receive: `{"id":"initialize","result":{"events":["save","open"]}}`.
3. RustCode delivers `command` (`{id, function, arg, context}`), `event` (`{name, data, context}`), and `ui` (`{event, context}`) with an `id`; when processing is complete, reply with the same `id`. Notifications `task` (asynchronous result) and `shutdown` (please exit) require no reply.
4. Plugins send requests using the method names in Section 9 (including an `id` yields a reply; without an `id`, it is a notification). An error is `{"error":{"code":-32001,"message":"…"}}`. Error codes: -32602 (invalid arguments), -32601 (unknown method), -32001 (missing permission), -32002 (failure), -32003 (read/write failure), -32004 (limit exceeded), -32005 (currently unavailable).
5. Standard output is reserved for communication (non-JSON lines are logged in the Output panel). Send debugging output to standard error.

Detailed formats, a minimal PowerShell example, and limits are in [docs/plugins-process.md](docs/plugins-process.md).

---

## 9. API Mapping (Rhai / JSON-RPC / SDK)

The same functionality uses the same permissions in either plugin approach. The table pairs each **JSON-RPC method name** (used by external-process plugins) with its Rhai functions. The Python SDK uses `rustcode.` + the method name in snake_case (`editor.get_text`), while the JavaScript SDK uses `rustcode.` + the method name as-is (`editor.getText`). Argument names are camelCase (`timeoutMs` `caseSensitive` `endCol`; corresponding Rhai map properties are snake_case: `timeout_ms` `case_sensitive` `end_col`). **Asynchronous** results arrive through a callback in Rhai, by waiting in Python, and through a Promise in JavaScript.

<!-- api-table -->

| Method | Rhai | Permission | Result / Notes |
|---|---|---|---|
| `editor.get` | `editor_state()` `cursor_line()` `cursor_col()` `file_path()` `file_name()` `language()` | None | `{path, name, language, line, col, selection, text, workspace}` |
| `editor.getText` | `get_text()` | None | String |
| `editor.getSelection` | `selection()` | None | String |
| `editor.setText` | `set_text(text, path)` | None | `path` is optional |
| `editor.replaceSelection` | `replace_selection(text, path)` `insert(text)` | None | `path` is optional |
| `editor.goto` | `goto(line, col)` | None | |
| `editor.open` | `open_file(path)` | None (`fs` outside the workspace; `workspace.read` to read the text of a newly opened tab) | |
| `editor.newDocument` | `new_document(text, language)` | None | `language` is optional |
| `editor.setDecorations` | `set_decorations(path, items)` | None | Clear with an empty array |
| `editor.setDiagnostics` | `set_diagnostics(path, items)` | None | Clear with an empty array |
| `languages.setCompletions` | `set_completions(language, items)` | None | |
| `commands.run` | `run_command(id, arg)` | None | Full ID: `plugin.<id>.<command>` |
| `window.notify` | `notify(message)` | None | |
| `log` | `log(message)` | None | To the Output panel |
| `window.setStatus` | `set_status(id, text)` | None | `id` `text` `tooltip` `command` |
| `window.setPanel` | `set_panel(widgets)` | None | |
| `window.setView` | `set_view(view, widgets)` | None | |
| `window.viewValues` | `view_values(view)` `panel_values()` | None | `{widget id: value}` |
| `window.showView` | `show_view(view)` | None | |
| `window.quickPick` | `quick_pick(items, callback)` | None | **Asynchronous** → selected value or null |
| `window.inputBox` | `input_box(prompt, callback)` | None | **Asynchronous** → string or null |
| `window.confirm` | `confirm(message, callback)` | None | **Asynchronous** → button string or null |
| `config.get` | `get_setting(key)` | None | |
| `storage.get` | `storage_get(key)` | None | Persists after exit |
| `storage.set` | `storage_set(key, value)` `storage_remove(key)` | None | Delete with null |
| `storage.keys` | `storage_keys()` | None | |
| `timers.start` | `after(ms, callback)` `every(ms, callback)` | None | Stream (repeats with `repeat`) |
| `tasks.cancel` | `cancel_task(task)` | None | |
| `workspace.root` | `workspace_root()` | None | |
| `workspace.list` | `workspace_list(path, recursive, callback)` | `workspace.read` | **Asynchronous** |
| `workspace.findFiles` | `workspace_find(pattern, limit, callback)` | `workspace.read` | **Asynchronous** |
| `workspace.search` | `workspace_search(query, options, callback)` | `workspace.read` | **Asynchronous** |
| `workspace.readFile` | `workspace_read(path)` | `workspace.read` | String |
| `workspace.stat` | `workspace_stat(path)` | `workspace.read` | `{exists, isFile, isDir, size, modifiedMs}` |
| `workspace.writeFile` | `workspace_write(path, text)` | `workspace.write` | |
| `workspace.createDir` | `workspace_mkdir(path)` | `workspace.write` | |
| `workspace.rename` | `workspace_rename(from, to)` | `workspace.write` | |
| `workspace.delete` | `workspace_delete(path, permanent, callback)` | `workspace.write` | **Asynchronous** |
| `fs.readFile` | `fs_read(path)` | `fs` | |
| `fs.writeFile` | `fs_write(path, text)` | `fs` | |
| `fs.list` | `fs_list(path, callback)` | `fs` | **Asynchronous** |
| `fs.stat` | `fs_stat(path)` | `fs` | |
| `fs.createDir` | `fs_mkdir(path)` | `fs` | |
| `fs.rename` | `fs_rename(from, to)` | `fs` | |
| `fs.delete` | `fs_delete(path, permanent, callback)` | `fs` | **Asynchronous** |
| `process.exec` | `process_exec(command, options, callback)` | `process` | **Asynchronous** → `{code, stdout, stderr, truncated}` |
| `process.spawn` | `process_spawn(command, options, callback)` | `process` | Stream |
| `process.write` | `process_write(task, text)` `process_close(task)` | `process` | Close input with `close` |
| `http.request` | `http_request(options, callback)` `http_get(url, callback)` `http_post(url, body, callback)` | `network` | **Asynchronous** → `{status, headers, body, truncated}` |
| `clipboard.readText` | `clipboard_text()` | `clipboard` | |
| `clipboard.writeText` | `set_clipboard(text)` | `clipboard` | |

<!-- /api-table -->

Rhai-only features: string, JSON, regular-expression, and path helper functions (Section 5), and `import`. External-process plugins use their language's standard library instead (which already provides JSON and regular expressions).

---

## 10. Bundled Examples

Only language packs (Section 14) are bundled in the `plugins` folder. Windows packages include the SDK; on Linux and macOS, download examples and standalone SDK files from the source repository. Ready-to-run examples are in [`sdk\examples\`](https://github.com/nmk-3/RustCode/tree/main/sdk/examples) (Python and JavaScript).
For Rhai plugins, use the templates generated by "Create New" in Extensions as examples.

## 11. Debugging and Troubleshooting

### Where to Look

- The **Output bottom panel** shows `log(...)`, `print(...)` (Python's `print` or Node's `console.log`), and error messages prefixed with `[plugin ID]`. Check here first.
- Errors include the **function name, line, and column** (for example, `[todo-find] done(): Variable not found: x (line 12, character 5)`). Command failures also appear as notifications.
- To test changes, run "Plugins: Reload" from the command palette. Reloading stops all running asynchronous tasks and processes and calls `on_startup`.
- Plugin cards in Extensions show load failures, pending approval, and reasons external processes stopped. "Open Source" opens `main.*`.

### Common Errors

| Symptom | Cause and Fix |
|---|---|
| "This operation requires the ... permission" | Add the permission to `permissions` in `plugin.toml`, reload, and approve it in the confirmation dialog |
| Card shows "Waiting for permission approval." | Permission has not been granted in the confirmation dialog. Click "Review Permissions". |
| `Function not found: foo (…)` | Misspelled function name, or different argument count or types (the types in parentheses are the types of the values passed). **The function does not need to be defined before it is called.** |
| `Variable not found: X` | A `let` variable outside a function is not visible from inside the function. Use `const` with a constant expression or `store_value` (Section 12). |
| Callback function is missing | A function with the specified name, such as `"done"`, has not been written |
| `Program not found: xxx` | The `command[0]` for `process_exec` or similar is not on PATH. For external-process plugins, check the first element of `command`. |
| External-process plugin does not launch | Reason appears on the card (for example, `python` is not on PATH). Try `python main.py` in a terminal. |
| Does not run or times out | Execution-time limit (two seconds for a command; 0.3 seconds for `on_change`). Break heavy work into steps with `after` or use an external-process plugin. |
| Dialog does not appear | Another dialog (such as permission confirmation) is already shown. It will appear after the earlier dialog is resolved. |

### Checking External-Process Communication

From a terminal, change to the plugin folder and run `python main.py`. Paste the following line to see the `initialize` response (the events the plugin receives).

```json
{"jsonrpc":"2.0","id":"initialize","method":"initialize","params":{"protocol":1,"plugin":{"id":"x","name":"x","dir":"."},"permissions":[],"commands":[]}}
```

### Running a Test

The bundled examples are exercised by the tests in `editor\src\plugin\bundled_tests`, in this order: **install → approve (only inside the test) → operate commands, UI, and dialogs → inspect results**. You can follow the same procedure to test your own plugin. Approval takes place **only within the test**; bundled plugins are never approved automatically.

---

## 12. Notes on Writing Rhai

- **Statements outside functions are not executed.** Inside a function, only arguments and variables defined within the function are available. Put startup work in `on_startup()`. However, **`const` outside a function** can be read by name from any function if its value is a constant expression (number, string, array, map, or calculations on these). `let` variables cannot be read this way.
  ```rhai
  const LIMIT = 5;                 // OK: どの関数からも読める
  const NAMES = ["a", "b"];
  fn act() { notify(`${LIMIT} 件 ${NAMES.len} 個`); }
  ```
- To retain values between invocations, use `store_value` / `load_value` (cleared on exit) or `storage_set` / `storage_get` (persistent).
- **`s.trim()` modifies the string itself and returns `()`** (Rhai's behavior). To use a returned value, use `strip(s)`. Similarly, `s.replace(a, b)`, `s.pad(…)`, `s.truncate(n)`, and `s.crop(…)` modify the string and return `()` (`s.to_upper()` `s.to_lower()` `s.sub_string(…)` return new strings). Array methods `push` `pop` `sort` `reverse` `truncate` also modify the original array.
- **Map keys are sorted by name, not their original order.** Reading with `json_parse` and writing with `json_stringify` reorders the keys. To format JSON while retaining its appearance, use `json_format(text)`.
- Numerical `/` is integer division (truncated) when both operands are integers (`7 / 2` is `3`). To get a decimal result, use a form such as `7.0 / 2`.
- String `len` and `sub_string(start, length)` count **characters** (a Japanese character counts as one).
- Use `for (element, index) in array { … }` to obtain array indices too. Catch failures with `try { … } catch (e) { … }` (`e` is the reason).
- `goto` uses a special syntax based on a Rhai reserved word, so it can only be used as `goto(line, col)`.
- Rhai reserved words (`go` `new` `match` `default` `spawn` `use` `with` `is` `case` `exit` `null`, and others) cannot be used as function or variable names. This is why the external-program launch function is named `process_spawn`. They cannot be used as command function names either; specify a different name, such as `function = "new_file"`.
- **Outer variables are not visible** inside a `|x| ...` passed to `map` or `filter` (`no_closure`). When you need an outer value, use `for`. Closures also cannot be stored in variables and passed around. Pass the names of result-receiving functions as strings.
- `eval`, `curry`, and `sleep` are unavailable (use `after` rather than waiting). `import` is restricted to the plugin folder as described in Section 6.
- Functions that modify document text assume that the text is **UTF-8**. Save scripts and `plugin.toml` as UTF-8 too.

---

## 13. Limits

The following limits prevent runaway execution. Exceeding them stops the operation and logs an error in the Output panel.

- Execution time (Rhai): two seconds for commands, 0.5 seconds for callbacks, 0.5 seconds for `on_startup` / `on_open` / `on_save`, and 0.3 seconds for `on_change`
- 20 million operations, function-call depth of 48
- Strings: 32 MB; array elements: four million; map entries: 100,000
- Memory growth per invocation: 512 MB
- 200 actions requested per invocation (notifications, navigation, opening files, and so on)
- 64 concurrent asynchronous operations; 16 dialogs awaiting a response (up to four per plugin so that one plugin cannot consume all slots and prevent other plugins' dialogs from appearing)
- Document decorations, diagnostics, and completions have a combined limit of 32 MB per plugin (limits on individual counts and string lengths alone could let repeated operations across files or languages grow to several GB and terminate the entire app due to insufficient memory). Exceeding the limit produces a total-size error; clearing with an empty array frees space.
- File reads: 16 MB; `new_document`: 8 MB; HTTP body: 16 MB; process output: 8 MB
- UI strings are truncated to 2,000 characters each (20,000 for markdown and input values, and 200 for widget `id`). Dialog titles are limited to one line of 200 characters, choice descriptions and supplementary text to 500 characters, document decoration `text` to 500 characters and `hover` to 2,000 characters, and diagnostic `message` to 2,000 characters (rendering long strings every frame can freeze the UI).
- `storage_set` cannot save large values (hundreds of KB or more per call) repeatedly in quick succession (the entire file is written for each save, so the rate is limited to the equivalent of 8 MB per second; exceeding it produces an error that saves are too frequent).
- If `on_change` takes more than 0.15 seconds three times in a row, it is no longer called, as with repeated failures (reload to resume). If functions receiving results from `every` / `after` / `process_*` and similar operations fail three times in a row or take more than 0.25 seconds three times in a row, all asynchronous operations for that plugin are stopped.
- Multiline `log` / `print` messages are logged in the Output panel with `[plugin ID]` on every line (they cannot masquerade as lines from another plugin or RustCode itself).
- `fs_*` and `open_file` reject paths on a network drive other than the open folder (checking an unreachable drive can freeze RustCode).
- Installation limits are 500 files and 20 MB total for Rhai plugins, and 3,000 files and 50 MB total for external-process plugins. Symbolic links, `.git`, and `__pycache__` are not copied.
- Plugins without permissions run in the sandbox but can read and write the document the user has open. Text in files opened using a plugin's `open_file` cannot be read without `workspace.read` (or `fs`), and appears empty. Files in RustCode's configuration folder cannot be opened even with permissions. Sending data elsewhere requires `network` or similar permissions. Use only plugins you trust.
- **Storage (`storage_*`) and settings (`get_setting`) are bound to the plugin ID and folder name.** Folder names are compared case-insensitively. If loading detects a removed folder or a different folder using the same ID, the previous settings are detached and the storage file `data\plugin-storage\ID.json` is moved to a distinct `data\plugin-storage\.retired-…\ID.json` each time. Earlier recovery copies are not overwritten. If another RustCode instance is using the same storage or retirement fails, switching to the new owner is canceled. Older data without an owner record is inherited by the first folder to register the ID. If API keys or similar values were stored, remember that they may remain in the retired file.
- Be careful not to mistake plugin-generated UI for RustCode's own UI. Dialogs show the plugin name (and the immutable ID when its name differs from its ID), but notifications (bottom right), status bar text (the plugin name is in its tooltip), and panel graphics (`canvas` can draw freely within its own area) can resemble RustCode's native UI. The genuine permission confirmation screen opens only as a result of user actions, in a large dialog separate from plugin UI; plugins cannot grant or revoke permissions. Plugin commands in the command palette are prefixed with the plugin ID, and sidebar view headings are suffixed with the ID (command titles already starting with `ID: ` are left as-is).

---

## 14. Language Packs

**Summary:** RustCode's UI defaults to English. Other languages can be added through language pack plugins.
Add `[[contributes.translations]]` (`language`, `name`, `file`) to `plugin.toml` and provide a
JSON object `{"English source text": "translation"}`. No code or permissions are needed, and no approval dialog appears. The chosen language is saved in the `display_language`
setting (default `"auto"` = use an installed language pack if present, otherwise English; use `"en"` to pin English) and can be switched immediately from "Display Language" in Settings or the command "Preferences: Configure Display Language".
The bundled `plugins/japanese-language-pack` is an example.

### For plugin authors

The UI language setting defaults to **Automatic**: if a language pack is installed it is used (the one matching the OS language; a single installed pack is used as is; several packs with no match fall back to English); with no pack installed the UI is English. Choose `English` to pin English even when a pack is installed.
A language pack is a plugin that contains one or more JSON translation tables and nothing else.
Bundled packs (all audited by the tests): `japanese-language-pack` (ja), `chinese-simplified-language-pack` (zh-CN), `chinese-traditional-language-pack` (zh-TW), `korean-language-pack` (ko), `french-language-pack` (fr), `german-language-pack` (de), `spanish-language-pack` (es), `portuguese-brazil-language-pack` (pt-BR) and `russian-language-pack` (ru). The Extensions view labels them "Language Pack" and shows no permission section. Folder order decides the order of the language list.

```toml
id = "my-language-pack"
name = "My Language Pack"

[[contributes.translations]]
language = "ja"            # language id: 1-16 of A-Z a-z 0-9 - _ ("en" is built in and reserved)
name = "日本語"             # the language's own name, shown in the language picker
file = "i18n/ja.json"      # relative path inside the plugin folder, must end in .json
```

- A plugin may contribute up to 8 languages; a language id may appear once per plugin. Several plugins
  may contribute the same language: their tables are merged (the plugin that loads first wins on conflicts).
- **A translations-only plugin executes no code**: no `main` script, no `[[commands]]`, no `permissions`.
  It therefore loads without any permission and without a consent dialog. (If the same plugin also has
  code or permissions, the usual approval applies and its packs are loaded only once it is approved.)
- Packs are loaded only from plugins that are installed, **enabled** and loaded without errors. They are reloaded
  whenever plugins are reloaded or enabled/disabled, so a change applies immediately (no restart).
- If the selected language's pack disappears (plugin disabled or removed), the UI falls back to English.
  The `language` setting is **not** changed, so the language returns when the pack comes back.

#### Translation file format

A flat JSON object `{"English source text": "translation"}`. The keys are the exact English strings used in the
code (see `docs/i18n-keys.json` for the full list).

```json
{
  "//": "keys starting with // are comments and are ignored",
  "Open Folder…": "フォルダーを開く…",
  "Saved {name}": "{name} を保存しました"
}
```

- Placeholders are written `{name}` (letters, digits, `_`). A translation **must use exactly the same placeholder
  names** as its key; it may reorder them. An entry whose placeholders differ is ignored (English is shown) and a
  warning is written to the Output log once, at load time. `{{` and `}}` stand for literal braces.
- Limits: file at most 2 MiB, 20 000 entries, key at most 2 000 bytes, value at most 8 000 bytes. Non-string values,
  empty translations and `//` keys are ignored. A broken file is skipped (logged); it never crashes the editor.
- Missing keys simply show English.
- Safety rules applied to every pack: control characters, invisible characters and bidirectional-text controls are
  removed from translations; a translation may not be much longer than its English text or contain more line
  breaks; at most 20 warnings are logged per file. The strings of the permission prompt, the "trust this
  folder / repository" prompts and the permission labels of the extension cards (`i18n::LOCKED_KEYS`) **cannot be
  translated**: entries for them are ignored and they are always shown in English, so that a language pack can never
  change what "Allow" means or make a risky permission look harmless. Do not include them in your pack
  (`i18n::audit` lists them under "extra").

#### Checking a pack

`i18n::audit(pack_json, keys)` (in `src/i18n.rs`) returns the keys the pack **lacks**, the keys it has that no code
uses (**extra**) and the **placeholder mismatches**. Regenerate the list of all keys from the source with:

```
unset NO_COLOR
RUSTCODE_DUMP_I18N=1 bash scripts/check.sh test dump_i18n_keys     # writes docs/i18n-keys.json
bash scripts/check.sh test every_bundled_pack                  # audits every plugins/*-language-pack: missing, extra, placeholder mismatches and layout (overlap, off-screen text) all fail
```

### For RustCode developers (Rust API)

```rust
use crate::i18n::{t, tf};   // `tr!` is exported at the crate root: `use crate::tr;`

ui.label(t("Open Folder…"));                                   // -> Cow<'static, str>
ui.label(tf("Saved {name}", &[("name", &file)]));              // -> String
ui.label(tr!("Saved {name}", name = file));                    // same as tf
const TITLE: &str = crate::i18n::mark("Display Language");     // no-op marker for const tables; show with t_dyn(TITLE)
```

- Keys are **string literals** (a scanner extracts `t("…")`, `tf("…"`, `tr!("…"` and `mark("…")`).
- Never build a sentence by concatenation; use one key with `{placeholders}`. For plurals use two keys or neutral wording.
- Strings are looked up every frame (English: no lock, no allocation), so there is no cache to invalidate.
- The language is `Settings::language` (default `"auto"`); `i18n::set_language`, `available_languages`,
  `set_packs` and `parse_pack` manage the state.
