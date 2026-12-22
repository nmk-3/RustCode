# Changelog

## v0.1.3

**RustCode 0.1.3 adds its first Linux x86-64 preview.**

- Edit and save files, browse a workspace, use the integrated terminal,
  and connect Git and language servers on a Linux desktop.
- Linux clipboard and file-manager features follow the desktop environment.
  Wayland clipboard support depends on the compositor and its protocols.
- Linux app data, preferences, and user plugins follow the XDG base directories.

### What's changed

- **Linux startup and file dialogs:** Added a clear startup error when the X11
  keyboard library is missing, and a notification when no file chooser is
  available. Improved Linux terminal, path, and packaging behavior.
- **Workspace safety:** Hardened workspace trust checks, Git operations in
  untrusted repositories, file-saving safeguards, and plugin process handling.
  Security-sensitive confirmation text remains intentionally fixed in English.
- **Interface:** Refined commit, deletion, close/exit, permission and trust
  dialogs with consistent warning icons, compact buttons and matching backdrop
  dimming. Improved the File menu's visible capacity and theme previews.
- **Localization:** Fixed missing translation calls and adapted labels, buttons
  and dialogs to different text lengths across the nine bundled language packs.
- **File and folder icons:** Added recognizable language and file-type logos,
  including Docker and Makefile icons. Folder colors can now be enabled in
  Settings under Appearance; the default is off.
- **Performance:** Reduced unnecessary allocations and copies in file saving,
  replacement, document lookup, the command palette, diagnostic counts,
  the terminal and Markdown previews, while retaining existing behavior.

### Install

- **Linux x86-64 (preview):** Ubuntu Desktop 24.04, Debian 13, or another
  x86-64 desktop with glibc 2.39 or later. Verify the matching SHA-256,
  extract the entire RustCode-v0.1.3-linux-x86_64.tar.xz archive, and run
  ./rustcode. Linux has no installer or automatic updates.
- **Windows 10 or 11 (x64):** Run RustCode-v0.1.3-windows-x64-setup.exe,
  or extract the portable ZIP and run rustcode.exe.

### 日本語

Linux x86_64 プレビューを追加しました。Ubuntu Desktop 24.04 や Debian 13
では、ハッシュを確認して tar.xz を展開し、デスクトップの端末から
./rustcode を実行してください。Linux の自動更新には対応していません。
Windows は従来どおりセットアップ EXE またはポータブル ZIP が使えます。

- Linuxの起動時に必要なライブラリが不足している場合や、ファイル選択
  ダイアログを開けない場合に案内を表示するようにしました。
- ワークスペースの信頼確認、Git操作、ファイル保存、プラグインの
  プロセス処理の安全性を改善しました。安全上固定されている英語文言は維持しています。
- コミット、削除、終了、権限・信頼確認などのダイアログを改善し、
  警告アイコン、コンパクトなボタン、背景の暗さを統一しました。
  ファイルメニューの表示範囲やテーマのプレビューも改善しました。
- 9言語パックの翻訳呼び出し漏れを修正し、翻訳の文字数に応じて
  ラベルやボタン、ダイアログのサイズを調整するようにしました。
- 主要言語、Docker、Makefileなどのファイルアイコンを刷新しました。
  設定の外観からフォルダーの色分けをオン・オフできます（既定はオフ）。
- 保存、置換、文書検索、コマンドパレット、診断、ターミナル、
  Markdownプレビューの不要なメモリ確保やコピーを削減しました。

## v0.1.2

**RustCode 0.1.2 makes file saving, Git diffs and language-server handling safer, while speeding up Quick Open, shortcuts and code completions.**

### What's changed

- **Safer file saving**: Saving never truncates an existing file if atomic replacement fails (preserving the original and keeping a complete recovery copy), checks raw on-disk SHA-256 before overwriting so same-timestamp edits are detected, refuses **Save As** over another open tab with unsaved changes, and writes `settings.json` atomically.
- **Faster Quick Open & shortcuts**: Quick Open prepares the search text once and sorts only the top 300 results (recent files still break ties). Keyboard shortcuts are parsed on load and skipped on frames without key events.
- **Documents, Git & fonts**: Open documents share their saved text with the change tracker until contents differ. Git diffs check blob and file sizes before loading, decode each side once (including partial-stage checks), and preserve UTF-8 BOMs when splicing hunks. Shared font files are loaded once across faces and weights.
- **Language server, completion & editing**: Code completion reuses memory when filtering, keeps the server's tie order, and checks the originating document snapshot before applying edits. Stale diagnostics and superseded Go-to-Definition replies are ignored, Rust nested block comments match brackets properly, and standalone `.rs` runs use a unique temporary executable that is removed on exit.
- **Search, UI & plugin SDK**: Fixed workspace search case-folding and multibyte indentation previews, improved mid-tone icon contrast and wide plugin tables, and fixed SDK `tasks.cancel`, Python `process.write(close=True)`, and older-Node JSON number preservation.

### Install or update on Windows 10 or 11 (x64)

If you installed v0.1.1 with automatic updates enabled, close all RustCode windows after the update downloads. You can also use **Help → Check for Updates**.

For a manual install, close RustCode and run **`RustCode-v0.1.2-windows-x64-setup.exe`** from **Assets**. Choose your existing installation folder to keep your settings and plugins. For the portable version, extract **`RustCode-v0.1.2-windows-x64.zip`** to a writable folder and run `rustcode.exe`.

The installer and editor are unsigned, so Windows may show a SmartScreen warning. Each download has a matching `.sha256` file.

### 日本語での更新方法

v0.1.1 のインストーラー版で自動更新がオンの場合、ダウンロード後にすべてのウィンドウを閉じると更新されます。手動で更新する場合は RustCode を閉じ、**Assets** の **`RustCode-v0.1.2-windows-x64-setup.exe`** を今のインストール先に入れてください。ポータブル版は ZIP をすべて展開して使えます。

[Full changelog](https://github.com/nmk-3/RustCode/compare/v0.1.1...v0.1.2) · [日本語の使い方](https://github.com/nmk-3/RustCode/blob/v0.1.2/README.ja.md) · [Report a bug](https://github.com/nmk-3/RustCode/issues/new/choose)

## v0.1.1

**RustCode 0.1.1 adds automatic updates for the Windows installer, and improves file saving and Git workflows.** You can also select and copy text directly from Markdown previews.

### What's changed

- Installed copies of RustCode now check GitHub for stable updates automatically, verify downloads with SHA-256, and apply them when you close the last RustCode window. You can turn this off in **Settings → Updates** (`auto_update`) or check manually from **Help → Check for Updates**. Portable ZIP builds do not auto-update.
- RustCode preserves the original bytes of unchanged Shift_JIS lines more reliably. If saving would silently change `¥`, `‾` or `−` into another character, the editor now stops before writing the file.
- If a pull or an external Git operation changes the current commit, RustCode cancels the pending amend and keeps any message you edited.
- A rebase pull stops if it would overwrite untracked files. RustCode also keeps existing backups when it encounters a damaged settings file.
- The automatic language setting follows the Windows display language. More keyboard shortcuts reach PowerShell in the integrated terminal.

### Install or update on Windows 10 or 11 (x64)

Choose one download under **Assets**.

| Download | Instructions |
| --- | --- |
| **`RustCode-v0.1.1-windows-x64-setup.exe`** | Close RustCode and run the installer. If you have v0.1.0, install over it to keep your settings and custom plugins (automatic updates take effect from v0.1.1 onward). No administrator access is required. |
| `RustCode-v0.1.1-windows-x64.zip` | Extract the entire ZIP to a writable folder and run `rustcode.exe`. |

The installer and editor are unsigned, so Windows may show a SmartScreen warning. Both downloads include a separate `.sha256` file.

### 日本語での更新方法

RustCode を閉じて、**Assets** の **`RustCode-v0.1.1-windows-x64-setup.exe`** を実行してください。v0.1.0 をお使いの場合は、今のインストール先を選ぶと設定と自分で追加したプラグインを引き継げます（v0.1.1 以降は、インストーラー版で自動更新が利用できます）。管理者権限は不要です。署名がないため、Windows が警告を表示する場合があります。ポータブル版は ZIP をすべて展開して使えます。

[Full changelog](https://github.com/nmk-3/RustCode/compare/v0.1.0...v0.1.1) · [日本語の使い方](https://github.com/nmk-3/RustCode/blob/v0.1.1/README.ja.md) · [Report a bug](https://github.com/nmk-3/RustCode/issues/new/choose)

## v0.1.0

**RustCode is here.** Open a project, edit side by side, run commands in PowerShell and review your Git changes in one Windows app built with Rust.

### Download for Windows 10 or 11 (x64)

Choose one file under **Assets**.

| File | How to use it |
| --- | --- |
| **`RustCode-v0.1.0-windows-x64-setup.exe`** | Recommended. Install for your Windows account and open RustCode from Start. No administrator access required. |
| `RustCode-v0.1.0-windows-x64.zip` | Portable. Extract the whole archive to a writable folder and run `rustcode.exe`. |

The installer and editor are unsigned. Windows may show a SmartScreen warning. Each download has a matching `.sha256` file. The **Source code** archives are for building RustCode yourself.

### Highlights

- Split editors, multiple selections, regex search, a minimap and Markdown preview.
- Stage individual changes, compare files side by side and commit from the editor.
- Get completions and diagnostics from a language server. Git integration needs `git` on PATH, and Rust language support needs `rust-analyzer`.
- Choose from 11 themes and 10 interface languages. Extend RustCode with Rhai, Python, JavaScript or a program that speaks JSON.

### 日本語でのインストール

**Assets** の **`RustCode-v0.1.0-windows-x64-setup.exe`** を実行し、スタートメニューから RustCode を開きます。管理者権限は不要です。署名は付いていないため、Windows が警告を表示する場合があります。インストールせずに使う場合は ZIP をすべて展開してください。

[Getting started](https://github.com/nmk-3/RustCode#install) · [日本語の使い方](https://github.com/nmk-3/RustCode/blob/main/README.ja.md) · [Report a bug](https://github.com/nmk-3/RustCode/issues/new/choose)
