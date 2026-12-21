# Chinese (Traditional) Language Pack / 繁體中文 語言套件

## English

RustCode selects the display language automatically by default. Permission prompts remain in English. This plugin adds a Traditional Chinese (Taiwan) translation of the UI (menus, commands, settings, dialogs, messages), using the terminology of VS Code zh-TW. It runs no code and needs no permissions.

### Enable

1. Put this folder (`chinese-traditional-language-pack`) in RustCode's `plugins` folder, or use `Plugins: Install from Folder…` in the Command Palette and pick this folder.
2. Run `Plugins: Reload` (or restart RustCode).
3. Command Palette (`Ctrl+Shift+P`) -> `Preferences: Configure Display Language` -> `繁體中文`. Or open Settings -> `Display Language`. Choose `English` to go back. The choice is saved as `"display_language": "en"` in `settings.json`.

### How it was made

`i18n/zh-TW.json` is a flat `{ "English text": "Translation" }` object that translates every key listed in `docs/i18n-keys.json`. Placeholders such as `{name}` and `{count}` are kept exactly as in the key. Product and technical names (RustCode, Rhai, PLUGINS.md, Git, Cargo, shortcut names, file names) are left as is. The words used to pick notification icons (`cannot`, `failed`, `error`, ...) are translated to the wording used in the messages. The permission and folder-trust prompts always stay in English. See section 14 of `PLUGINS.md` for how to make your own pack.

## 繁體中文

RustCode 預設會自動選擇顯示語言。此外掛程式提供繁體中文 (台灣) 介面，用詞依循 VS Code zh-TW；權限提示仍以英文顯示。此外掛程式不會執行程式碼，也不需要權限。

### 啟用方式

1. 將此資料夾 (`chinese-traditional-language-pack`) 放進 RustCode 的 `plugins` 資料夾，或在命令選擇區執行 `Plugins: Install from Folder…` 並選取此資料夾。
2. 執行 `Plugins: Reload`，或重新啟動 RustCode。
3. 命令選擇區 (`Ctrl+Shift+P`) -> `Preferences: Configure Display Language` -> `繁體中文`。也可以從「設定」的「顯示語言」選擇。要切回英文請選 `English`。選擇會以 `"display_language": "en"` 儲存在 `settings.json`。

### 製作方式

`i18n/zh-TW.json` 是扁平的 `{ "英文原文": "譯文" }` 物件，涵蓋 `docs/i18n-keys.json` 中的所有鍵。`{name}`、`{count}` 等預留位置與原文完全一致。RustCode、Rhai、PLUGINS.md、Git、Cargo、快速鍵名稱和檔案名稱等產品與技術名稱保持原樣。用來判斷通知圖示的詞 (`cannot`、`failed`、`error` 等) 已譯為訊息中使用的措辭。權限確認和資料夾信任確認一律維持英文。自製語言套件的方法請見 `PLUGINS.md` 第 14 節。
