# External Process Plugins (Write Plugins in Any Language)

[日本語](https://github.com/nmk-3/RustCode/blob/main/docs/plugins-process.ja.md)

In addition to Rhai scripts, RustCode plugins can **run as separate programs**. You can use Python, JavaScript (Node.js), Go, Rust, C#, PowerShell, or any other language that can read and write standard input and output. RustCode exchanges one line of JSON at a time with the plugin over standard input and output (JSON-RPC 2.0).

These plugins can use the same features as Rhai plugins (editor operations, reading and writing folders, running external programs, network communications, clipboard access, UI widgets, and more), with the same permission system.

> **Important safety warning**
> An external process plugin is an ordinary program running outside RustCode. Granting the `"process"` permission allows the plugin to **do anything your user account can do** (read and write files, access the network, launch other programs, and so on). Declarations of other permissions, such as `workspace.read`, are only promises that the plugin itself must honor. RustCode cannot restrict the external program's actions. **Only approve plugins from authors you trust.**
> You approve each plugin separately in a confirmation dialog and can revoke approval from the Extensions view. Approval is never automatic, including for templates and examples.

## Table of Contents

1. [Getting Started](#1-getting-started)
2. [plugin.toml](#2-plugintoml)
3. [Permissions and Approval](#3-permissions-and-approval)
4. [SDK (Python / JavaScript)](#4-sdk-python--javascript)
5. [Communication Protocol](#5-communication-protocol)
6. [Host API Reference](#6-host-api-reference)
7. [Asynchronous Operations and Results](#7-asynchronous-operations-and-results)
8. [UI Widgets](#8-ui-widgets)
9. [Writing Plugins in Other Languages](#9-writing-plugins-in-other-languages)
10. [Limits, Shutdown, and Debugging](#10-limits-shutdown-and-debugging)

## 1. Getting Started

Open **Create New** in the Extensions view and select **Python** or **JavaScript (Node.js)** as the template type. Enter a name and click **Create** to generate the following files in `plugins\<name>\` (where the name is the plugin name).

| File | Purpose |
|---|---|
| `plugin.toml` | Plugin definition, including its startup command and permissions |
| `main.py` / `main.js` | Main plugin code |
| `rustcode.py` / `rustcode.js` | A small library that handles communication for you (no editing required) |

After creation, RustCode asks whether to allow the plugin to run. Review the details before clicking **Allow** (there is a brief delay before the button becomes available, to prevent accidental approval). Once you approve it, the plugin starts, and a command like "Name: Insert Greeting" appears in the Command Palette.

After editing the code, choose "Plugins: Reload" in the Command Palette to apply the changes. To add a plugin folder created by someone else, use "Install from Folder" in the Extensions view. Installing it alone does not run it; the same approval dialog appears.

The [`sdk\examples\`](https://github.com/nmk-3/RustCode/tree/main/sdk/examples) folder in the source repository contains ready-to-run examples. The Windows package includes these files; on Linux and macOS, obtain them from the repository. The in-app templates already include the SDK.

| Example | Purpose |
|---|---|
| `python-todo` | Find TODO / FIXME comments throughout the folder, display them in a tree, and open the selected line (sidebar view, status bar, Problems panel, Explorer context menu) |
| `js-json-tools` | Show the results of formatting, minifying, or sorting the keys of JSON in a new tab. Report invalid JSON in the Problems panel (settings, context menu, quick pick) |
| `python-web-tools` | Display the contents of a URL in a new tab, copy paths or text to the clipboard, and run an external program (git) (`network` / `clipboard` / `process`) |

## 2. plugin.toml

The following fields extend the Rhai manifest format ([PLUGINS.md](../PLUGINS.md)).

```toml
id = "my-plugin"
name = "私のプラグイン"
version = "1.0.0"
description = "説明"

runtime = "process"                  # 省略すると "rhai"
command = ["python", "main.py"]      # 起動するプログラムと引数
permissions = ["process", "workspace.read"]

[[settings]]                         # 設定画面に出る項目(プラグインから config.get で読む)
key = "keywords"
type = "string"                      # boolean | number | string | text | select
title = "集める言葉"
default = "TODO,FIXME"

[[commands]]
id = "scan"
title = "私のプラグイン: 調べる"
keybinding = "Ctrl+Alt+O"            # 省略できる

[[contributes.views]]                # サイドバー(sidebar)か下のパネル(panel)の画面
id = "board"
title = "ボード"
location = "sidebar"

[[contributes.menus]]                # 右クリックなどのメニュー
location = "editor/context"          # editor/context | explorer/context | editor/title
command = "scan"
selection = true                     # 選択があるときだけ(editor/context)
extensions = ["json"]                # この拡張子のときだけ
resource = "file"                    # any | file | folder(explorer/context)
```

- `runtime = "process"` requires `command` and `"process"` in `permissions`. If either is missing, loading the plugin fails.
- If `command[0]` contains `/` or `\`, it is a path relative to the plugin folder (`["tools/server.exe"]`). If it is just a name (`"python"` or `"node"`), RustCode looks for it on PATH. **A file with the same name in the plugin folder or the current folder is not picked up** (to ensure that the program name in the confirmation dialog matches the program that actually runs). The extension can be omitted (searched in the order `.exe` `.com` `.cmd` `.bat`).
- The working directory at startup is the plugin folder. The `RUSTCODE_PLUGIN_ID` and `RUSTCODE_PLUGIN_DIR` environment variables are set. `PYTHONUTF8=1` is also set, so Python reads and writes UTF-8 even on Japanese Windows. In addition, to avoid depending on the open folder, RustCode sets `NoDefaultCurrentDirectoryInExePath=1` and the `GIT_CONFIG_COUNT` `GIT_CONFIG_KEY_n` `GIT_CONFIG_VALUE_n` environment variables to enforce Git settings (`core.fsmonitor=false` `core.hooksPath=/dev/null` `safe.bareRepository=explicit`). Even if the plugin launches Git itself, programs specified by the repository's settings do not run (Git hooks are disabled).
- If `function` in `[[commands]]` is omitted, it defaults to the `id` with `-` replaced by `_`. In an external process plugin, `function` is only provided for reference; commands are identified by their `id`.
- Themes, language definitions (`[[contributes.languages]]`) and snippets (`[[contributes.snippets]]`) can be added through `plugin.toml` alone, without writing code. They are loaded even if permission has not been granted.

## 3. Permissions and Approval

There are six permissions you can declare in `permissions`.

| Permission | What it allows |
|---|---|
| `workspace.read` | List, search, and read files in the open folder |
| `workspace.write` | Create, modify, rename, and delete files in the open folder |
| `fs` | Operate on files anywhere on the computer (absolute paths such as `C:\…` or `/…`) |
| `process` | Run external programs. **Also required to start an external process plugin** |
| `network` | HTTP / HTTPS communications |
| `clipboard` | Read and write the clipboard |

- If a plugin uses a feature whose required permission was declared but has not been granted, its request is rejected with error `-32001` (DENIED).
- Approval is stored in `data\plugin-permissions.json` along with the plugin ID, folder, startup `command`, and set of permissions. **If the set of permissions or `command` changes, RustCode asks again for approval** (editing the contents of a script does not trigger another prompt).
- At startup, RustCode only notifies you that plugins are awaiting approval. The confirmation dialog opens when you create, install, or enable a plugin, run its command, or click the link on its card. Revoke approval in the Extensions view.
- External process plugins cannot modify RustCode's settings folder (`data\`), other plugin folders, or `.git` through the RustCode API (that is, when they use the host's functions). However, this restriction does not apply when the process itself opens files directly (see the safety warning above).
- A plugin can invoke commands of other plugins through `commands.run` only if those commands fall within the permissions granted to the calling plugin.

## 4. SDK (Python / JavaScript)

[`sdk\python\rustcode.py`](https://github.com/nmk-3/RustCode/blob/main/sdk/python/rustcode.py) and [`sdk\javascript\rustcode.js`](https://github.com/nmk-3/RustCode/blob/main/sdk/javascript/rustcode.js) are single-file libraries that handle communication. They use only the standard library; copy them into the plugin folder (the templates already include them).

> **Caution**
> - External calls are asynchronous. The selection at the time a request is sent may differ from the selection that `editor.replaceSelection` actually modifies. Specifying `path` does not detect a changed selection within the same file.
> - The external process templates below only open their results in a new tab. Previously created templates and third-party plugins are not automatically updated.
> - Linux filenames that cannot be represented losslessly in UTF-8 are omitted from file listings and searches.

### Python

```python
import rustcode

@rustcode.command("hello")                    # plugin.toml の [[commands]] の id
def hello(context, arg):
    if context.get("selectionTruncated", True):
        rustcode.window.notify("選択内容が省略されたため、新しいタブは作成しません")
        return
    name = context["selection"] or "世界"
    rustcode.editor.new_document(f"こんにちは、{name}!")

@rustcode.on("save")                          # イベント
def on_save(context, data):
    print("保存:", context["name"])           # print() は「出力」パネルに出る

@rustcode.on_ui                               # command のない部品の操作
def on_ui(event, context):
    ...

rustcode.run()                                # 最後に呼ぶ
```

- A request waits for its result and then returns the value (errors raise `rustcode.RustCodeError`; the error code is in `.code`). Calls received while waiting are processed in order after the current function finishes.
- Names follow Python conventions (`editor.replace_selection`, `workspace.read_file`, `window.quick_pick` …). Argument names also use lowercase letters and underscores.
- For requests that deliver multiple results, pass a callback: `rustcode.process.spawn(["git", "log"], callback)`, `rustcode.timers.start(callback, 1000, repeat=True)`. The callback receives `{"task", "ok", "value", "error", "done", "context"}`.
- Exceptions do not stop the plugin. Tracebacks appear in the Output panel, and command failures also generate notifications.
- You can call features not listed above using `rustcode.call("method name", argument=value)`.

### JavaScript (Node.js)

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

rustcode.onUi(async (event, context) => {});

rustcode.run();
```

- Requests return Promises (failures produce `RustCodeError` with the error number in `.code`). Handlers run concurrently, so use `await` to sequence operations that must run in order.
- Names follow JavaScript conventions (`editor.replaceSelection`, `workspace.readFile`, `window.quickPick` …). To avoid colliding with Node's `process`, the external-program API is **`rustcode.processes`**.
- Requests that deliver multiple results: `await rustcode.processes.spawn(["git", "log"], callback)`, `await rustcode.timers.start(callback, 1000, true)`.
- You can also call features not listed using `rustcode.call("method name", {arguments})`.

## 5. Communication Protocol

- Exchange **one JSON value per line** over standard input and output (UTF-8, using `\n` for line endings).
- Non-JSON lines the plugin writes to standard output are logged in the Output panel as `Output: …`. Lines from standard error appear as they are in the Output panel (non-UTF-8 text is interpreted as Shift_JIS). **To prevent `print` from corrupting the protocol, the SDK redirects standard output to standard error.**
- A line received from the plugin is limited to 32 MB. Exceeding this limit stops the plugin.
- The format is JSON-RPC 2.0 (`"jsonrpc": "2.0"` may be omitted). Respond to requests with an `id`; do not return a response to notifications without an `id` (if a notification fails, the reason appears in the Output panel). The `id` can be a string or a number.

### Startup Sequence

1. RustCode starts the program and immediately sends `initialize`.

```json
{"jsonrpc":"2.0","id":"initialize","method":"initialize","params":{
  "protocol":1,
  "plugin":{"id":"my-plugin","name":"私のプラグイン","dir":"C:\\...\\plugins\\my-plugin"},
  "permissions":["process","workspace.read"],
  "commands":["scan"]}}
```

2. The plugin **returns the list of events it wants to receive**.

```json
{"jsonrpc":"2.0","id":"initialize","result":{"events":["save","open"]}}
```

Event names: `startup` `open` `save` `change` `close` `activeEditor` `config` `workspace`. Events occurring before the response are queued (up to 100, excluding `change`), then only the events the plugin requested are delivered after the response. Since `change` fires for each input change, subscribe to it only when truly needed. If there is no response after 10 seconds, RustCode reports this in the Output panel.

### From RustCode to the Plugin

All of the following are requests with an `id` (a string like `"command:1"`). **When processing finishes, respond using that same `id`** (`result` can be any value; use `error` for failures). Responses can be delayed and need not arrive in order. If a command or UI operation ends with an `error`, RustCode also notifies the user.

| method | params | When it is sent |
|---|---|---|
| `command` | `{id, function, arg, context}` | A command was run. `id` is the short command ID, and `arg` is the value passed from a menu or elsewhere (null if absent) |
| `event` | `{name, data, context}` | An event the plugin subscribed to. `data` contains the event-specific value |
| `ui` | `{event, context}` | Interaction with a widget without a `command`. `event` is described below |

There are two notifications (no response required).

| method | params | When it is sent |
|---|---|---|
| `task` | `{task, ok, value / error, done, context}` | A subsequent result from a request that delivers multiple results (described later) |
| `shutdown` | `{}` | The plugin must shut down. If it has not stopped after 0.5 seconds, RustCode forcibly stops it together with its child processes |

**`context`** (editor state when the call was made):

```json
{"path":"C:\\work\\a.txt","name":"a.txt","language":"Plain Text","line":3,"col":5,
 "selection":"選択中の文字","selectionTruncated":false,"workspace":"C:\\work"}
```

- If there is no file, `path` is `""`. `line` and `col` are 1-based. The document body is not included because it can be large; read it with `editor.getText` if needed. `selection` is limited to 1 MB (if exceeded, `selectionTruncated` is set), and the full selection can be read with `editor.getSelection`.
- **When editing in response to an asynchronous result, specify `path`.** If the user has switched to a different file while waiting, `editor.setText` and similar methods fail instead of modifying the wrong file.

**The `event` in `ui`**:

```json
{"plugin":"my-plugin","view":"board","widget":"items","kind":"select","value":"3","command":null,"arg":null}
```

`kind` is `click` (button), `change` (an input, checkbox, or dropdown value changed), `submit` (Enter in an input field), `select` (an item in a list, tree, or table), or `open` (the view was first displayed). A `view` of `""` identifies a panel on a card in the Extensions view. If a widget has a `command`, the command arrives as a `command` request instead of `ui` (a button's `arg` is passed as `arg`; for other widgets, `{view, widget, kind, value, arg}` is passed as `arg`).

**The `data` in `event`**: `open` `save` `close` `activeEditor` carry `{path}`; `config` carries `{key, value}` (a setting changed); all others carry null. The current file and selection are available in `context`.

### From the Plugin to RustCode

Include an `id` to receive a response. Requests without an `id` are notifications (no response).

```json
{"jsonrpc":"2.0","id":7,"method":"workspace.readFile","params":{"path":"src/main.rs"}}
{"jsonrpc":"2.0","id":7,"result":"fn main() {}\n"}
{"jsonrpc":"2.0","id":8,"error":{"code":-32001,"message":"workspace.read の権限が許可されていません"}}
```

| code | Meaning |
|---|---|
| -32602 | Invalid parameters |
| -32601 | Unknown method |
| -32001 | Permission denied (DENIED) |
| -32002 | Operation failed (FAILED; file not found, folder not open, etc.) |
| -32003 | Read or write failure (IO) |
| -32004 | Size or count limit exceeded (LIMIT) |
| -32005 | Currently unavailable (UNAVAILABLE) |

Responses do not necessarily arrive in request order (slower requests return later). When writing a plugin, distinguish them using `id`.

## 6. Host API Reference

Parameter names in `params` use camelCase. Where permission is required, it is listed in the table. The arrow (→) in the result column denotes the value of `result`.

### Editor and Window (No Permissions Required)

| method | params | Result |
|---|---|---|
| `editor.get` | | → `{path, name, language, line, col, selection, text, workspace}` |
| `editor.getText` / `editor.getSelection` | | → string |
| `editor.setText` | `text`, `path?` | Replace the entire text of the displayed file |
| `editor.replaceSelection` | `text`, `path?` | Replace the selected range (insert if there is no selection) |
| `editor.goto` | `line`, `col` | 1-based positions |
| `editor.open` | `path` | Open a file (`fs` is required outside the folder. Reading the opened tab's text with `editor.getText` or similar methods requires `workspace.read` or `fs`) |
| `editor.newDocument` | `text`, `language?` | Open a new untitled tab with the supplied content (to display results). `language` is a name or extension such as `"json"` `"diff"` `"rust"`. Up to 8 MB. Up to two calls per invocation, combined with `file.new` |
| `editor.setDecorations` | `decorations`, `path?` | Decorate lines or ranges. `{line, col?, endLine?, endCol?, kind: highlight\|underline\|line\|gutter\|after, color?, hover?, text?}` (`color` is `#RRGGBB` or `error` `warning` `info` `success` `accent`; `text` is the text shown at the end of a line by `after`). Pass an empty array to clear decorations |
| `editor.setDiagnostics` | `diagnostics`, `path?` | Problems panel entries and squiggles. `{line, col?, endLine?, endCol?, severity: error\|warning\|info\|hint, message}` |
| `languages.setCompletions` | `language`, `items` | Completion suggestions. `language` is an extension or `"*"`. `{label, insert?, detail?}` |
| `commands.run` | `command`, `arg?` | Run another command (full ID: `plugin.<id>.<command>`, or a built-in command). `file.save` writes to disk, so it requires `workspace.write` (`fs` for a file outside the folder) |
| `window.notify` | `message` | Show a notification |
| `log` | `message` | Log to the Output panel |
| `window.setStatus` | `id?`, `text`, `tooltip?`, `command?` | Status bar item (one per `id`; clear it with `text` set to `""`) |
| `window.setPanel` | `widgets` | Panel on the plugin's card in the Extensions view |
| `window.setView` | `view`, `widgets` | Content of a view declared with `[[contributes.views]]` |
| `window.viewValues` | `view?` | → current input widget values `{widget id: value}` |
| `window.showView` | `view` | Open the view |
| `window.quickPick` | `items`, `title?`, `placeholder?`, `multiple?` | **Asynchronous** → selected value (an array for `multiple`) or null. Items are strings or `{label, description?, detail?, value?}` |
| `window.inputBox` | `title?`, `prompt?`, `value?`, `placeholder?`, `password?` | **Asynchronous** → string or null |
| `window.confirm` | `message`, `title?`, `buttons?` | **Asynchronous** → text of the pressed button or null |

### Settings, Storage, and Timers (No Permissions Required)

| method | params | Result |
|---|---|---|
| `config.get` | `key` | Current value from `[[settings]]` |
| `storage.get` / `storage.set` / `storage.keys` | `key` / `key`, `value` (null deletes) / | Per-plugin storage (persists after the app exits) |
| `timers.start` | `delayMs`, `repeat?` | **Stream** → `{task}`. Unless `repeat` is enabled, one `task` notification (`done: true`) arrives after `delayMs` |
| `tasks.cancel` | `task` | Stop an asynchronous operation or timer |

### Files in the Open Folder (`workspace.*`)

Paths are relative to the open folder (separated by `/`). The API cannot access paths outside the folder, targets of links or junctions, `data\`, or other plugin folders.

| method | params | Permission | Result |
|---|---|---|---|
| `workspace.root` | | None | → path of the folder or `""` |
| `workspace.list` | `path?`, `recursive?` | `workspace.read` | **Asynchronous** → `[{name, path, isDir, size}]`. Excludes entries ignored by `.gitignore` and `.git` |
| `workspace.findFiles` | `pattern`, `limit?` | `workspace.read` | **Asynchronous** → array of paths (glob) |
| `workspace.search` | `query`, `regex?`, `caseSensitive?`, `include?`, `limit?` | `workspace.read` | **Asynchronous** → `[{path, line, col, endCol, text}]` |
| `workspace.readFile` | `path` | `workspace.read` | → string (detects UTF-8 / Shift_JIS; line endings are `\n`). Up to 16 MB |
| `workspace.stat` | `path` | `workspace.read` | → `{exists, isFile, isDir, size, modifiedMs}` |
| `workspace.writeFile` | `path`, `text` | `workspace.write` | Preserves the encoding and line endings of an existing file |
| `workspace.createDir` | `path` | `workspace.write` | |
| `workspace.rename` | `from`, `to` | `workspace.write` | |
| `workspace.delete` | `path`, `permanent?` | `workspace.write` | **Asynchronous**. Moves to the Recycle Bin by default |

### Files on the Computer (`fs.*`, `fs` Permission)

Only drive-qualified absolute paths such as `C:\...` are accepted (use `network` for network locations). `fs.readFile` `fs.writeFile` `fs.list` `fs.stat` `fs.createDir` `fs.rename` (`from` `to`) `fs.delete` (`permanent?`). Results have the same shapes as `workspace.*`. **No permission allows modifying `data\` or other plugin folders.** The contents of `data\` cannot be read either, because it holds storage and setting values belonging to other plugins.

### External Programs (`process` Permission)

| method | params | Result |
|---|---|---|
| `process.exec` | `command` (array), `cwd?`, `stdin?`, `timeoutMs?` | **Asynchronous** → `{code, stdout, stderr, truncated}`. Network locations cannot be used for `cwd` or the program's path |
| `process.spawn` | `command` (array), `cwd?` | **Stream** → `{task}` |
| `process.write` | `task`, `data?`, `close?` | Send to standard input of the process started with `spawn`. `close` closes the input |

- `command` is an array of strings (`["git", "status"]`). No shell is involved, so shell quoting is unnecessary.
- A `process.spawn` `task` receives `{type: "stdout"\|"stderr", data}`, then finally `{type: "exit", code}` with `done: true`. If cancellation with `tasks.cancel` succeeds, the child process is stopped and the SDK unregisters the callback. Do not depend on an exit notification after cancellation. In Python, `rustcode.process.write(task, close=True)` closes standard input without sending data.
- Child processes started through this API do not remain running when the plugin stops (disabling, reloading, or exiting the app).

### Network (`network` Permission)

| method | params | Result |
|---|---|---|
| `http.request` | `url`, `method?`, `headers?`, `body?`, `timeoutMs?` | **Asynchronous** → `{status, headers, body, truncated}` |

Only `http://` and `https://` are supported. Responses are limited to 16 MB. The default timeout is 30 seconds (maximum 5 minutes).

### Clipboard (`clipboard` Permission)

`clipboard.readText` → string, `clipboard.writeText` (`text`).

## 7. Asynchronous Operations and Results

RustCode performs time-consuming requests (folder scanning, running programs, network communications, dialogs) **on separate threads without blocking the UI**. From the plugin's point of view, there are three types of operations.

1. **Immediate**: `result` is returned immediately (`editor.getText` and similar methods).
2. **Delayed (asynchronous)**: A response to the request's `id` is returned when the result is ready. You may issue other requests in the meantime. The Python SDK waits for the response before returning; the JavaScript SDK resolves its Promise.
3. **Multiple results (stream)**: `{"task": 7}` is returned immediately, followed by **`task` notifications** later.

```json
{"method":"task","params":{"task":7,"ok":true,"value":{"type":"stdout","data":"abc\n"},"done":false,"context":{...}}}
{"method":"task","params":{"task":7,"ok":true,"value":{"type":"exit","code":0},"done":true,"context":{...}}}
{"method":"task","params":{"task":7,"ok":false,"error":{"code":-32002,"message":"..."},"done":true,"context":{...}}}
```

- `done: true` marks the end of that `task`.
- Each plugin may have up to 64 concurrent operations. Additional requests are rejected with -32004 (LIMIT).
- Disabling, reloading, or exiting the app cancels all running operations.

## 8. UI Widgets

The `widgets` passed to `window.setPanel` / `window.setView` are arrays of the following widgets. `type` selects the widget type.

| type | Main fields |
|---|---|
| `label` | `text`, `tone` (`normal` `dim` `info` `success` `warning` `error`) |
| `heading` | `text` |
| `separator` | |
| `button` | `id`, `text`, `command`, `arg`, `primary` |
| `input` | `id`, `label`, `value`, `placeholder`, `multiline` |
| `checkbox` | `id`, `label`, `checked` |
| `dropdown` | `id`, `label`, `options`, `selected` |
| `list` | `id`, `items`: `[{id, label, detail, icon}]` |
| `tree` | `id`, `nodes`: `[{id, label, detail, icon, expanded, children}]` |
| `table` | `id`, `columns`, `rows` |
| `progress` | `value` (0–1), `label` |
| `markdown` | `text` |
| `slider` | `id`, `label`, `min`, `max`, `step`, `value` |
| `row` | `children` (arranged horizontally) |
| `section` | `id`, `title`, `expanded`, `children` (collapsible group) |
| `canvas` | `id`, `width`, `height`, `shapes` (draw shapes; the clicked position arrives in a `select` event) |

Inputs, checkboxes, dropdowns, lists, trees, and tables can also include `command` and `arg`. If provided, that command is run when the widget is operated. Otherwise, a `ui` call occurs (with `kind` of `change` `submit` `select`). See [plugins-ui.md](plugins-ui.md) for detailed formats and limits.

Every call to `window.setView` replaces the entire view content. Read entered text using `window.viewValues`.

## 9. Writing Plugins in Other Languages

The SDK is simply a wrapper around the protocol. You can write a plugin in any language using these steps.

1. Read standard input one line at a time and parse each line as JSON.
2. Respond to `initialize` with the events you want to receive.
3. When `command` `event` `ui` arrives, handle it and respond with the same `id`.
4. Write requests to standard output as one line of JSON and immediately `flush` the output. Send debugging output to standard error.
5. Exit when `shutdown` arrives (also exit if standard input closes).

A minimal PowerShell example (`command = ["powershell", "-NoProfile", "-File", "main.ps1"]`, `permissions = ["process"]`):

```powershell
[Console]::InputEncoding = [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
while ($null -ne ($line = [Console]::In.ReadLine())) {
    $message = $line | ConvertFrom-Json
    switch ($message.method) {
        'initialize' {
            @{ jsonrpc = '2.0'; id = $message.id; result = @{ events = @() } } | ConvertTo-Json -Compress -Depth 5
        }
        'command' {
            @{ jsonrpc = '2.0'; method = 'window.notify'; params = @{ message = 'PowerShell から' } } | ConvertTo-Json -Compress -Depth 5
            @{ jsonrpc = '2.0'; id = $message.id; result = $null } | ConvertTo-Json -Compress -Depth 5
        }
        'shutdown' { exit 0 }
    }
}
```

If you need to wait for a request's result (for example, to use the result from `editor.getText`), continue reading standard input until you receive a response with the `id` associated with your request. Keep any other calls received while waiting so you can process them later (the SDK's implementation is a useful reference).

## 10. Limits, Shutdown, and Debugging

- **Process shutdown:** When a plugin is disabled or reloaded, or the app shuts down normally, RustCode sends `shutdown` and waits 0.5 seconds. If the plugin is still running, RustCode forcibly terminates its owned child processes as a group.
  - **Windows:** Processes are managed by a Job Object, so even if the app is forcibly terminated, child and grandchild processes do not remain running.
  - **Linux:** During normal shutdown, processes are stopped as a process group. Direct child processes receive a parent-death notification configured with `PR_SET_PDEATHSIG` (descendants that have left the group and independently launched processes are not covered by this guarantee).
  - **macOS:** During normal shutdown, RustCode stops the process group it owns (automatic termination upon a forced app exit is not guaranteed, and detached descendants are not guaranteed to stop).
- If a plugin exits or crashes, its exit code and last error output appear in the Extensions view and Output panel. RustCode does not restart it automatically (use "Plugins: Reload" to start it again). A plugin that closes standard output but continues running is stopped after 2 seconds.
- If a plugin does not read what RustCode sends and 64 MB accumulates, RustCode stops the plugin. Conversely, if RustCode cannot keep up with the plugin's output, RustCode delays reading it, which blocks the plugin's output (the plugin is not terminated).
- **Debugging**: Output from `print` (Python) and `console.log` (Node), standard error, and exception tracebacks appear in the Output panel prefixed with `[plugin ID]`. To inspect the communication itself, run `python main.py` in a terminal and paste in `{"jsonrpc":"2.0","id":"initialize","method":"initialize","params":{"protocol":1,"plugin":{"id":"x","name":"x","dir":"."},"permissions":[],"commands":[]}}` to see the response.
- If the plugin cannot start (for example, `python` is not on PATH), the reason appears in the Extensions view. RustCode also warns when the required program cannot be found while creating a template.
- The protocol version is the `protocol` in `initialize` (currently 1). This number increases when incompatible changes are made.
