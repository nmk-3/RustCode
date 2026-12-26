# Plugin UI Reference

[日本語](https://github.com/nmk-3/RustCode/blob/main/docs/plugins-ui.ja.md)

This reference describes the data structures for the UI that plugins can display (panels, sidebars, dialogs, the status bar, menus, settings, editor decorations, and Problems), and how user interactions are delivered. The **data structures are the same** for Rhai and external processes (such as Python and JavaScript).
Pass maps `#{ ... }` and arrays `[ ... ]` in Rhai, or JSON in an external process. The code examples retain their original sample strings and comments.

For information about permissions and the file, process, and network APIs, see [PLUGINS.md](../PLUGINS.md) and
[plugins-process.md](plugins-process.md). All features described in this document **can be used without permissions**.

- UI API names (JSON-RPC method names for external processes / function names for Rhai)

| Purpose | Method | Rhai |
| --- | --- | --- |
| Panel in an Extensions card | `window.setPanel {widgets}` | `set_panel([...])` |
| Content of a view (`[[contributes.views]]`) | `window.setView {view, widgets}` | `set_view("id", [...])` |
| Open a view | `window.showView {view}` | `show_view("id")` |
| Current values of input fields and other widgets | `window.viewValues {view}` | `view_values("id")` |
| Status bar | `window.setStatus {id, text, tooltip, command}` | `set_status(...)` |
| Selection | `window.quickPick {title, placeholder, items, multiple}` | `quick_pick(...)` |
| Text input | `window.inputBox {title, prompt, value, placeholder, password}` | `input_box(...)` |
| Confirmation | `window.confirm {title, message, buttons}` | `confirm(...)` |
| Editor decorations | `editor.setDecorations {path?, decorations}` | `set_decorations(...)` |
| Diagnostics in Problems | `editor.setDiagnostics {path?, diagnostics}` | `set_diagnostics(...)` |

---

## 1. Widgets

Pass an **array of widgets** to `set_panel` / `set_view`. Each widget is a map whose `type` determines its kind.
Numeric and Boolean values supplied for `text` `label` `detail` `title`, for a table's `rows` `columns`, and for `options` are automatically converted to strings.

```rhai
set_view("main", [
    #{ type: "heading", text: "プロジェクト" },
    #{ type: "input", id: "name", label: "名前", placeholder: "例: my-app", command: "create" },
    #{ type: "row", children: [
        #{ type: "button", text: "作成", primary: true, command: "create" },
        #{ type: "button", text: "取り消し", command: "cancel" },
    ]},
]);
```

### Common fields

- **`command`**: The `id` (short ID) of a command in this plugin's `[[commands]]`. When specified, the command is executed when the user interacts with the widget.
  Specifying any command that does not belong to this plugin makes `set_view` / `set_panel` return an error.
- Interactions with **widgets without a `command`** are delivered to `on_ui(event)` (described below).
- **`arg`**: Attach any JSON value to a widget. The command can receive it (`command_arg()` receives the button's `arg` unchanged).
- For inputs, checkboxes, dropdowns, and sliders, omitting the value from the widget definition (omitting `value` / `checked` / `selected`)
  **preserves the user's input when the UI is redrawn**. Specifying the value overwrites the user's input.

### Widget types

| type | Main fields | Description |
| --- | --- | --- |
| `label` | `text`, `tone` | Text. `tone`: `normal` (default) `dim` `info` `success` `warning` `error` |
| `heading` | `text` | Heading |
| `separator` | | Divider |
| `button` | `id`, `text`, `command`, `arg`, `primary` | Button. `primary: true` uses a prominent color |
| `input` | `id`, `label`, `value`, `placeholder`, `multiline`, `command`, `arg` | Input field. Submit with Enter (Ctrl+Enter for multiline input) |
| `checkbox` | `id`, `label`, `checked`, `command`, `arg` | Checkbox |
| `dropdown` | `id`, `label`, `options`, `selected`, `command`, `arg` | Choices (`options` is an array of strings) |
| `slider` | `id`, `label`, `min`, `max`, `step`, `value`, `command`, `arg` | Slider. `min < max` is required. A `step` of 0 allows continuous values. Notifies **once when released** |
| `list` | `id`, `items`, `command`, `arg` | List. `items`: `{id, label, detail, icon}`. If `id` is omitted, `label` is used |
| `tree` | `id`, `nodes`, `command`, `arg` | Tree. `nodes`: `{id, label, detail, icon, expanded, children}` (up to 8 levels deep) |
| `table` | `id`, `columns`, `rows`, `command`, `arg` | Table. `rows` is an array of string arrays. Clicking a row reports its row number |
| `progress` | `value`, `label` | Progress indicator. `value` ranges from 0.0 to 1.0. Omit it for an indeterminate, continuously animated indicator |
| `markdown` | `text` | Markdown (headings, bold text, code, tables, quotes, lists, and links). Does not load images |
| `row` | `children` | Horizontal arrangement |
| `section` | `id`, `title`, `expanded`, `children` | Collapsible group with a heading (expanded by default) |
| `canvas` | `id`, `width`, `height`, `shapes`, `command`, `arg` | Drawing surface for arbitrary shapes (described below) |

Icons (the `icon` of a `list` / `tree` item or the `icon` of a view) can be any of the following:
`puzzle star heart list check clock bug database globe terminal bolt book tag pin grid chart refresh chat eye flag bulb search branch gear plus trash play error warning info bell folder file preview`.
A value such as `"file:main.rs"` displays the icon for that file type. Text of up to 2 characters (such as emoji) is displayed as-is.
An unrecognized name uses the default icon.

Markdown links support only `http` / `https` / `mailto`. Clicking a link **displays its destination and asks for confirmation**
(to prevent a plugin without network permissions from sending information by embedding it in a link URL).

### canvas (shapes)

`shapes` is an array of shapes. Coordinates originate at the top left, measured in points. Omit `width` to fill the available width; if the specified width does not fit, the drawing is scaled down.
The default `height` is 120, and width and height are constrained to 1–4000. Clicking the canvas reports the position **in the coordinates of the definition** as `{x, y}` via `select`.

| kind | Fields |
| --- | --- |
| `rect` | `x y w h fill stroke width radius` |
| `circle` | `x y r fill stroke width` |
| `line` | `points: [[x,y],...] color width` |
| `polygon` | `points fill stroke width` (only convex polygons can be filled) |
| `text` | `x y text color size align` (`align`: `left` `center` `right`. `y` is the top edge of the text) |

Colors are `"#RRGGBB"` `"#RRGGBBAA"`, or a named theme color:
`text dim accent error warning info success background border` (these follow theme changes).

```rhai
set_view("chart", [#{ type: "canvas", id: "bars", height: 80, command: "pick", shapes: [
    #{ kind: "rect", x: 0, y: 0, w: 300, h: 80, fill: "background", stroke: "border" },
    #{ kind: "rect", x: 10, y: 30, w: 40, h: 50, fill: "accent", radius: 3 },
    #{ kind: "text", x: 10, y: 8, text: "売上", color: "dim", size: 12 },
]}]);
```

### Limits

Each view supports up to 500 widgets, a combined total of 5,000 list, tree, table, shape, and other items, and 8 levels of nesting.
The view definition is limited to 2 MB, and the combined size of `arg` values to 1 MB. Exceeding a limit makes `set_view` / `set_panel` return an error
(the previous view content remains in place). Each string is truncated to 2,000 characters (20,000 for Markdown and input values, and 200 for `id`), because drawing long strings every frame can freeze the UI.

---

## 2. Handling interactions

Interactions are delivered in one of two ways.

### (1) Widget with a `command` → that command is executed

- **Button**: `command_arg()` (the command's `arg` in an external process) receives the widget's `arg` unchanged.
- **Other widgets** (inputs, checkboxes, dropdowns, sliders, lists, trees, tables, and canvas): the argument is the following map.

```json
{ "view": "main", "widget": "name", "kind": "submit", "value": "入力した文字", "arg": <部品の arg> }
```

An input does not execute its `command` as the user is typing (its value is delivered to `on_ui` as a `change` event).
The command is executed with `kind: "submit"` **when the user submits with Enter (Ctrl+Enter for multiline input)**.

### (2) Widget without a `command` → `on_ui(event)` is called

```rhai
fn on_ui(e) {
    // e.plugin  e.view  e.widget  e.kind  e.value  e.command  e.arg
    if e.kind == "open" { set_view("main", [ ... ]); }
    if e.widget == "name" && e.kind == "change" { set_status("入力中: " + e.value); }
}
```

| `kind` | When | `value` |
| --- | --- | --- |
| `open` | The view is **displayed for the first time** (sidebar or panel view; once after startup) | None |
| `click` | A button is clicked | None |
| `change` | The value of an input, checkbox, dropdown, or slider changes | New value |
| `submit` | Enter / Ctrl+Enter in an input | Entered text |
| `select` | An item in a list or tree, a table row, or the canvas is clicked | Item `id` (a table returns a **zero-based row number**, and the canvas returns `{x, y}`) |

`view` is the view's `id`. The panel in an Extensions card uses `""`. When a `change` event arrives,
the values from `view_values("view id")` (`{widget id: value}`) have already been updated. Use `panel_values()` for the panel in an Extensions card.

---

## 3. Views (`[[contributes.views]]`)

```toml
[[contributes.views]]
id = "main"
title = "プロジェクト"
icon = "folder"        # 省略可。上のアイコン名
location = "sidebar"   # "sidebar"(既定。アクティビティバーのアイコン)か "panel"(下部パネルのタブ)
```

- `icon` is optional; use one of the icon names listed above. `location` defaults to `sidebar`.
- `sidebar` adds an icon to the Activity Bar; clicking it displays the view in the sidebar. `panel` is a tab next to Problems and Output.
- Define the contents of the view with `set_view("main", [...])`. When it is first displayed, `on_ui` receives an `open` event, which is the time to create its contents.
- "View: (view title)" is added to the Command Palette. To open the view from Rhai, use `show_view("main")`.
- If a plugin is awaiting permission approval or failed to load, its view explains why it is unavailable (with a "Review Permissions" button if approval is pending).
- View content is shared for rendering, keeping per-frame overhead low even with hundreds of widgets.

---

## 4. Dialogs

Every dialog displays **the name of the plugin that opened it** (so the dialog cannot be mistaken for an application dialog).
The result is delivered to the callback function supplied as the last argument as `result` (`result.ok`, `result.value`).
Cancellation (Esc, clicking outside, or Cancel) returns `()` for `value` (null in an external process).

While a dialog is open, **keystrokes do not reach the editor** (only the dialog receives input).
If the application's own dialog (such as a permission confirmation) or the Command Palette is open, the plugin dialog waits until it is dismissed.

### quick_pick

```rhai
quick_pick("開くファイル", ["a.txt", #{ label: "b.txt", description: "メモ", detail: "最終更新 昨日", value: 2 }], "picked");
fn picked(r) { if r.ok && r.value != () { notify(`選択: ${r.value}`); } }

// 複数選択: 選んだ値の配列が届く
quick_pick(#{ title: "削除する", items: ["a", "b", "c"], multiple: true, placeholder: "絞り込み" }, "picked");
```

- An item may be a string, or `{label, description, detail, value}`. If `value` is omitted, `label` is returned.
- Type to filter items (space-separated terms are combined with AND, case is ignored, and `label` `description` `detail` are searched). Select with Up/Down or PageUp/PageDown and confirm with Enter.
- With `multiple`, check items by clicking them or pressing **Ctrl+Space** (**Cmd+Shift+Space** on macOS), then confirm with Enter or OK. The result is an array of the selected values.
- Values not in the list are not accepted; the dialog is canceled instead.

### input_box

```rhai
input_box("名前を入力", "既定の値", "named");
input_box(#{ title: "トークン", prompt: "貼り付けてください", password: true }, "named");
```

- The initial value is selected so the user can immediately replace it. Pressing Enter while an IME composition is active commits the composition.
- `password: true` hides the input and displays **"What you type is passed to the plugin {plugin}."**
  (The contents of a password input field are passed to that plugin. Only enter passwords for plugins you trust.)

### confirm

```rhai
confirm("削除しますか?", ["削除", "やめる"], "answered");   // 先頭のボタンが主な操作
fn answered(r) { if r.value == "削除" { ... } }
```

- The first button is the primary action.
- For approximately the first 0.4 seconds after the dialog appears, it does not accept Enter or clicks (to prevent accidental interaction while the user was typing).
- If buttons are omitted, they default to OK and Cancel.

### How to stop repeated dialogs

If the same plugin opens 3 or more dialogs within 30 seconds, the following appears below its dialog:
**"Disable this plugin (stops the dialogs)"**. Users cannot become trapped by a plugin that continuously opens dialogs.

---

## 5. Status bar

```rhai
set_status("ビルド: 成功");                                   // 区画 1 つ
set_status("build", "ビルド: 成功");                          // id を付けると複数の区画を出せる
set_status(#{ id: "build", text: "ビルド: 成功", tooltip: "押すと再ビルド", command: "rebuild" });
```

- The one-argument form sets a single status bar item. Providing an `id` lets you create multiple items.
- An empty `text` removes that status bar item. The displayed text is limited to 60 characters.
- With a `command`, clicking the item executes that command (otherwise it opens the Extensions view).
- The tooltip displays the `tooltip` and the plugin ID.

---

## 6. Menus

```toml
[[contributes.menus]]
location = "editor/context"      # エディターの右クリック
command = "format"
title = "整形する"                 # 省略するとコマンドの title
selection = true                 # 選択があるときだけ(エディター)
extensions = ["md", "txt"]       # この拡張子のファイルだけ(省略ですべて)
resource = "any"                 # "any"(既定) "file" "folder"(エクスプローラー向け)
```

The `title` defaults to the command's title. `selection` restricts the editor menu item to when text is selected. `extensions` restricts the item to files with those extensions (omit it to allow all extensions). For the Explorer, `resource` can be `any` (default), `file`, or `folder`.

There are 3 possible values for `location`.

| location | Where it appears |
| --- | --- |
| `editor/context` | Editor context menu |
| `explorer/context` | Context menu for files and folders in the Explorer |
| `editor/title` | Buttons on the right side of the editor tabs (text buttons, up to 4) |

The command receives `{ "path": "C:\\...\\a.md", "isDir": false }` as its argument (the target path).
For an editor menu, this is the path of the open file (`path` is null for an unsaved file).

---

## 7. Settings (`[[settings]]`)

```toml
[[settings]]
key = "level"
type = "number"      # boolean number string text(複数行) select
title = "レベル"
description = "1〜5 で指定します"
default = 3
min = 1
max = 5
# select は options = ["a", "b"]
```

The supported `type` values are `boolean`, `number`, `string`, `text` (multiline), and `select`. For `select`, supply the available `options`.

Settings appear under Plugins in the Settings page, grouped under a heading for each plugin (they can also be opened from Settings on the plugin's Extensions card).
Text and numbers are saved when the user stops typing (after approximately 0.6 seconds, or when the window closes), and are reported via `on_config({key, value})`.
Out-of-range values and values of the wrong type are not saved. Read values with `get_setting("level")` (`config.get` for external processes).

---

## 8. Editor decorations and diagnostics

Use `set_decorations(items)` (for the currently displayed file) or `set_decorations(path, items)` (for that specific file) to mark up editor text. Pass an empty array to clear the decorations.
**Line and column numbers are 1-based** (columns count characters, including full-width characters as one character).

```rhai
set_decorations([
    #{ line: 3, col: 5, end_col: 12, kind: "highlight", color: "warning", hover: "ここを確認" },
    #{ line: 7, kind: "line", color: "#4466aa" },
    #{ line: 9, kind: "gutter", color: "error", hover: "ブックマーク" },
    #{ line: 10, kind: "after", text: "  ← 後で直す", color: "dim" },
]);
```

| `kind` | How it is drawn |
| --- | --- |
| `highlight` (default) | Fills the background of the range |
| `underline` | Underlines the range |
| `line` | Background of the entire line (also appears in the marks at the right edge) |
| `gutter` | Circular mark next to the line number (also appears in the marks at the right edge) |
| `after` | Displays `text` in a muted color at the end of the line (first line only, up to 200 characters) |

- Omitting `end_line` `end_col` extends the range to the end of the same line (if `col` is also omitted, the entire line). Ranges outside the document are clamped.
- `color`: `"#RRGGBB"` or a named theme color (`error` `warning` `info` `success` `accent`, etc.).
- `hover`: Displays a tooltip when the pointer hovers over the decoration (up to 5 overlapping decorations at the same position are combined).
- Only the visible part of the document is drawn, allowing even thousands of decorations to remain lightweight.

`set_diagnostics(items)` supplies **diagnostics that appear in the Problems panel**.
`{ line, col, end_line, end_col, severity: "error"|"warning"|"info"|"hint", message }`.
Like language-server diagnostics, they appear as squiggles in the editor and are included in the error and warning counts of the Problems panel and status bar
(the source field shows the plugin's name). Clicking a diagnostic navigates to its position.

---

## 9. Extensions view (cards)

In the sidebar's Extensions view, plugins appear as cards (name, author, version, description, permissions, command buttons,
`set_panel` content, Settings, and Open Source).

- Plugins that require permissions display their approval status and Review Permissions / Revoke approval controls. **Permissions are granted only when the user confirms them in the approval dialog.**
- A plugin does not execute code while approval is pending or after approval is revoked. Its `set_panel` and views remain empty and display "Waiting for permission approval." until approval is complete.
- If an external-process plugin exits unexpectedly during use, its card shows the reason in red.

---

## 10. Development recommendations

- You can provide the entire view definition each time you rebuild a view (replacing the previous definition). If widget `id` values remain unchanged, existing user input is preserved.
- Do not duplicate `id` values in a view (widgets with the same `id` share their values or selection).
- Do not perform heavy work directly in UI updates. Use asynchronous APIs (such as `process.exec`), then call `set_view` in the completion callback.
- Avoid updating the view dozens of times per second (roughly once per frame at most is a good rule of thumb).
