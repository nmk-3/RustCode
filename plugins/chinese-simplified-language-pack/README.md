# Chinese (Simplified) Language Pack / 简体中文 语言包

## English

RustCode selects the display language automatically by default. Permission prompts remain in English. This plugin adds a Simplified Chinese (zh-CN) translation of the UI (menus, commands, settings, dialogs, messages). It runs no code and needs no permissions.

### Install

1. Put this folder (`chinese-simplified-language-pack`) in RustCode's `plugins` folder, or use `Plugins: Install from Folder…` in the Command Palette and pick this folder.
2. Run `Plugins: Reload` (or restart RustCode).

### Select the language

- Command Palette (`Ctrl+Shift+P`) → `Preferences: Configure Display Language` → `简体中文`.
- Or open Settings → `Display Language`.
- Choose `English` to go back. The choice is saved as `"display_language": "en"` in `settings.json`.

### How it was made

- `i18n/zh-CN.json` is a flat `{ "English text": "Translation" }` object. It covers every key in `docs/i18n-keys.json` except the ones in `i18n::LOCKED_KEYS` (permission and trust prompts), which always stay in English for safety.
- Terminology follows Simplified Chinese VS Code (Explorer = 资源管理器, Source Control = 源代码管理, Command Palette = 命令面板, Problems = 问题, Terminal = 终端, Stage/Unstage = 暂存/取消暂存, and so on). "Plugin" is 插件; the sidebar view called "Extensions" is 扩展.
- Placeholders such as `{name}` and `{count}` are kept exactly as in the English text. `RustCode`, `Rhai`, `PLUGINS.md`, `Git`, file names and key names are left untranslated.
- The words used to pick a notification icon (`cannot`, `could not`, `failed`, `error`, `not found`, `unknown`, `invalid`, `no such`, `there is no`, `truncated`, `stopped`, `aborted`, `warning`, `please`, `first`) are translated to the phrasing used in the translated messages (for example `无法`, `未能`, `失败`, `未找到`, `不存在`, `请先`).
- The pack was checked against the key list: no missing keys, no extra keys, no placeholder mismatches.

To make your own pack, see section 14 of `PLUGINS.md` and the Japanese pack (`japanese-language-pack`).

## 简体中文

RustCode 默认自动选择显示语言。此插件提供简体中文界面；权限提示仍显示为英文。它不运行任何代码，也不需要权限。

### 安装

1. 将此文件夹（`chinese-simplified-language-pack`）放入 RustCode 的 `plugins` 文件夹；或在命令面板中运行“插件: 从文件夹安装…”（`Plugins: Install from Folder…`）并选择此文件夹。
2. 运行“插件: 重新加载”（`Plugins: Reload`），或重启 RustCode。

### 选择语言

- 命令面板 (`Ctrl+Shift+P`) →“首选项: 配置显示语言”（`Preferences: Configure Display Language`）→“简体中文”。
- 或在设置中找到“显示语言”（`Display Language`）。
- 选择 `English` 即可切换回英文。所选语言会以 `"display_language": "en"` 保存在 `settings.json` 中。

### 制作方式

- `i18n/zh-CN.json` 是扁平的 `{ "英文原文": "译文" }` 对象，涵盖 `docs/i18n-keys.json` 中的全部键，但不包括 `i18n::LOCKED_KEYS` 中的键（权限确认和信任确认）。出于安全考虑，这些提示始终显示英文。
- 术语遵循简体中文版 VS Code（资源管理器、源代码管理、命令面板、问题、终端、暂存/取消暂存等）。“Plugin”译为“插件”；侧边栏视图“Extensions”译为“扩展”。
- `{name}`、`{count}` 等占位符与英文原文保持完全一致。`RustCode`、`Rhai`、`PLUGINS.md`、`Git`、文件名和按键名不翻译。
- 用于判断通知图标（错误/警告）的词（`cannot`、`could not`、`failed` 等）已译为译文消息中所用的措辞（如“无法”“未能”“失败”“未找到”“不存在”“请先”）。
- 已与键列表核对：没有缺失键、没有多余键、占位符全部一致。

如需制作自己的语言包，请参阅 `PLUGINS.md` 第 14 节和日语包 (`japanese-language-pack`)。
