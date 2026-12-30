# Changelog

## v1.1.0

**RustCode 1.1.0 brings built-in language intelligence, code folding, and reviewed workspace-wide editing without a separate language-server installation.**

### Update summary (en)

- **Built-in rx-lsp**: One lightweight, on-demand language-server process for 18 languages and formats, with no external server download or installation.
- **Navigation & symbols**: Find references, browse document and workspace symbols, and rename identifiers with safeguards against ambiguous or stale edits.
- **Editing & search**: Fold and unfold code blocks, and review and apply selected replacements across workspace files.
- **Reliability & localization**: Track closed-file changes, preserve workspace trust and edit validation, and update all nine bundled language packs.

### Update summary (ja)

- **内蔵 rx-lsp**: 18言語・形式を必要時に起動する1つの軽量言語サーバーで処理。外部言語サーバーのダウンロードやインストールは不要です。
- **ナビゲーション・シンボル**: 参照検索、ファイル内・ワークスペース内のシンボル一覧、曖昧な対象や古い編集内容を確認する名前変更に対応。
- **編集・検索**: コードの折りたたみ・展開、ワークスペース内の置換内容を確認して選択した箇所に適用できる機能を追加。
- **信頼性・翻訳**: 閉じたファイルの変更監視、ワークスペースの信頼確認と編集検証を維持し、同梱9言語パックを更新。

### What's changed

- **Language intelligence**: The application now includes [rx-lsp 1.0.0](https://github.com/nmk-3/rx-lsp), written in Rust. A single shared worker starts when a supported file is opened in a trusted workspace. It supports Rust, Python, JavaScript, TypeScript, C, C++, Go, Java, C#, PHP, Ruby, Swift, Kotlin, Bash, Lua, HTML, CSS and JSON. Completion, hover, definitions, references, signature help, outline, rename, folding and diagnostics depend on language and construct.
- **No separate installation**: Removed the external language-server setup flow and automatic provider discovery. Existing downloaded language-server directories are not deleted or used automatically. Building/running a project still requires its own compiler or interpreter. The built-in server uses static analysis and does not execute project code or regular expressions or use the network. It is not a full type checker; bounded semantic diagnostics and full-document formatting for supported syntax subsets are available, but compiler-grade diagnostics, arbitrary formatting and general code actions are not provided. Unsupported features are unavailable rather than simulated.
- **Navigation and editing**: Reference results and document/workspace symbols provide navigation across the workspace. Rename uses checked edit ranges and confirmation when appropriate; uncertain references can be refused. Code folding is available from the gutter and keyboard commands. Replace in Files (`Ctrl+Shift+H`) shows a review of matches and lets you select a file or occurrence before applying changes as unsaved, undoable editor buffers. Stale or unsafe edits are refused. Review edits before saving.
- **Migration and safety**: Existing workspace trust and permission rules remain in effect. The server retires when no longer needed; bounded file watching updates its index. Language intelligence does not require network access, but trusting a folder still permits Git hooks and filters to run. The nine bundled language packs reflect the new interface; downloadable official packs target the exact core version.

### Install or update

Use Help → Check for Updates or the verified package for your operating system. Save your work, back up settings and personal plugins before manual replacement, and verify the corresponding SHA-256 file.

- Windows 10/11 x64: `RustCode-v1.1.0-windows-x64-setup.exe` or `RustCode-v1.1.0-windows-x64.zip`.
- Linux x86-64: `RustCode-v1.1.0-linux-x86_64.tar.xz` (Ubuntu Desktop 24.04 tested; glibc 2.39+).
- macOS 14 or later: `RustCode-v1.1.0-macos-arm64-preview.zip` for Apple Silicon or `RustCode-v1.1.0-macos-x86_64-preview.zip` for Intel. **Physical Intel Mac operation remains unverified.** The historical ZIP names remain unchanged for updater compatibility.

Keep operating-system security protections enabled. Automatic archive updates remain limited to verified supported installation locations. Previously installed external language-server data is left untouched.

### 日本語での変更点・更新方法

内蔵 rx-lsp 1.0.0 は独自の静的解析により18言語・形式を処理します。外部言語サーバーの追加導入は不要です。既存の外部言語サーバー保存先は削除せず、自動使用もしません。プロジェクトの実行・ビルドに必要なコンパイラや実行環境は別途必要です。対応構文に限定した意味解析・診断やドキュメント全体のコード整形に対応しますが、完全な型検査、コンパイラ相当の診断、任意の構文の整形、一般的なコードアクションは対象外です。

参照検索・シンボル一覧・名前変更・コード折りたたみを追加しました。ファイルを横断して置換（`Ctrl+Shift+H`）では選択したファイルや一致箇所の変更をレビューし、未保存でUndo可能な編集として適用します。曖昧な参照や安全性を確認できない変更は拒否する場合があります。

ヘルプから更新を確認するか、対応する配布物とSHA-256を照合して手動更新してください。Apple Silicon・IntelのMac版を用意しますが、**Intel Mac実機での動作は未検証です。** OSの保護機能は無効にしないでください。

### Verification and limitations / 検証範囲

The integrated pre-release source was tested on Ubuntu Linux x86-64 (1,303 successful Rust tests) and macOS Apple Silicon (1,327 successful Rust tests), with zero failures and strict Clippy checks on both platforms. Native same-executable worker tests covered all 18 listed languages/formats. Windows and Intel macOS release-package CI, installation, upgrade/restart, and physical Intel Mac operation remain separate verification requirements. These results do not guarantee every filesystem, desktop, input method or language construct.

統合ソース候補はUbuntu Linux x86-64で1,303件、Apple Silicon macOSで1,327件のRustテストに成功し、失敗0件、両OSで厳格なClippy検証に成功しました。実際の同一実行ファイルの言語サーバーで18言語・形式の通信も確認しています。WindowsおよびIntel Macの配布CI、インストール、更新・再起動経路、Intel Mac実機の確認は別途必要です。すべてのファイルシステム・デスクトップ・入力方式・言語構文の動作を保証するものではありません。

[Full changelog](https://github.com/nmk-3/RustCode/compare/v1.0.1...v1.1.0) · [日本語の使い方](https://github.com/nmk-3/RustCode/blob/v1.1.0/README.ja.md) · [Report a bug](https://github.com/nmk-3/RustCode/issues/new/choose)

## v1.0.1

**RustCode 1.0.1 reduces memory use and improves rendering and reliability across Windows, macOS and Linux.**

### Update summary (en)

- **Memory & rendering**: Reduce duplicate text layouts, selection and rendering allocations, font and UI caches; improve large-file and idle memory use.
- **Editor, LSP & terminal**: Improve editing, IME handling, completion, navigation, Markdown previews and terminal clipboard/restart behavior.
- **Git & Explorer**: Display Git-ignored files and folders in a subdued color instead of hiding them, and improve Git and file-path operations.
- **Platform & UI**: Improve Windows font loading, safe configuration aliases and recent-folder handling; repair the macOS Finder icon and refine the About dialog.

### Update summary (ja)

- **メモリ・描画**: テキスト配置、選択範囲の描画、フォントやUIキャッシュの重複を減らし、大きなファイルと起動時のメモリ使用量を改善。
- **エディター・LSP・ターミナル**: 編集、IME処理、補完、移動、Markdownプレビュー、端末のコピーや再起動を改善。
- **Git・エクスプローラー**: Gitの除外対象を非表示にせず控えめな色で表示し、Git操作とパス処理の信頼性を改善。
- **OS・UI**: Windowsフォントの読込み、安全な設定フォルダーのリンクと最近開いたフォルダーの処理、MacのFinderアイコン、About画面を改善。

### What's changed

This update focuses on lightweight rendering, reliability, and fixes identified during independent reviews. It retains the existing editing and safety limits. The nine bundled language packs remain unchanged; downloadable official packs must target the exact core version.

In passive testing with the same 100,000-line Rust file (6,888,890 bytes), the measured memory indicators were 250.45 MiB Windows working set, 302.18 MiB Linux RSS, and 139.75 MiB macOS physical footprint. These are different OS-specific metrics rather than directly comparable measurements. The existing plain highlighting mode for files over 1 MiB is unchanged.

### Install or update

Use Help → Check for Updates or the verified package for your operating system. Save your work, back up settings and personal plugins before manual replacement, and verify the corresponding SHA-256 file.

- Windows 10/11 x64: `RustCode-v1.0.1-windows-x64-setup.exe` or `RustCode-v1.0.1-windows-x64.zip`.
- Linux x86-64: `RustCode-v1.0.1-linux-x86_64.tar.xz` (Ubuntu Desktop 24.04 tested; glibc 2.39+).
- macOS 14 or later: `RustCode-v1.0.1-macos-arm64-preview.zip` for Apple Silicon or `RustCode-v1.0.1-macos-x86_64-preview.zip` for Intel. **Physical Intel Mac operation remains unverified.** The historical ZIP names are retained for updater compatibility.

Keep OS security protections enabled. Automatic archive updates remain limited to verified supported installation locations. Unsafe or shared configuration locations may still be refused rather than having their permissions weakened.

### 日本語での変更点・更新方法

同じ10万行のRustファイル（6,888,890バイト）を開いた静止時のメモリ指標は、WindowsのWorking Set 250.45 MiB、LinuxのRSS 302.18 MiB、macOSのphysical footprint 139.75 MiBでした。OSごとに指標が異なり、直接比較はできません。1 MiBを超えるファイルの簡易ハイライト表示は従来通りです。

既存の編集・安全性に関する制限は維持し、同梱9言語パックは変更していません。ヘルプから更新を確認するか、対応する配布物とSHA-256を照合して手動更新してください。Apple Silicon・IntelのMac版を引き続き配布しますが、**Intel Mac実機での動作は未検証です。** 安全性を確認できない共有設定フォルダー等は引き続き拒否する場合があります。

### Verification and limitations / 検証範囲

The pre-release source candidate passed 3,433 Rust and SDK checks across Windows, Ubuntu Linux and Apple Silicon macOS with zero failures, and strict Clippy checks passed. Release-package CI, installation and real update/restart paths remain separate checks. Physical Intel Mac operation and every filesystem, network and native input-method configuration have not been individually verified.

公開準備前のソース候補はWindows・Ubuntu Linux・Apple Silicon macOSのRust・SDK検証計3,433件に成功し、失敗0件、厳格なClippy検証も成功しました。最終配布物のCI、インストール、実際の更新・再起動経路は別途確認する必要があります。Intel Mac実機、すべてのファイルシステム・ネットワーク・入力方式の動作を保証するものではありません。

[Full changelog](https://github.com/nmk-3/RustCode/compare/v1.0.0...v1.0.1) · [日本語の使い方](https://github.com/nmk-3/RustCode/blob/v1.0.1/README.ja.md) · [Report a bug](https://github.com/nmk-3/RustCode/issues/new/choose)

## v1.0.0

**RustCode 1.0.0 marks the first major stable release, focused on reliability, safety and bug fixes across Windows, macOS and Linux.**

Intel Mac distribution resumes in this release. **Physical Intel Mac operation has not been verified.** Intel builds and automated tests are separate release CI requirements.

### Update summary (en)

- **Files & updates**: Improve safe saving, FAT32 compatibility, file identity checks and interrupted-update recovery.
- **Editor & LSP**: Fix completion, formatting, diagnostics, navigation and editing behavior; clarify the file search limit.
- **Terminal & Git**: Improve terminal output and selection, Git operations and cross-platform file handling.
- **Plugins & stability**: Strengthen permission checks, process and storage cleanup, and error handling; resume Intel Mac distribution (physical device unverified).

### Update summary (ja)

- **保存・更新**: 安全な保存、FAT32互換性、ファイルの同一性確認、更新時の復旧を改善。
- **エディター・LSP**: 補完、整形、診断、移動、編集を修正し、ファイル検索の上限を明示。
- **ターミナル・Git**: 端末の出力と選択、Git操作、OS間のファイル処理を改善。
- **プラグイン・安定性**: 権限検証、プロセスと保存データの管理、エラー処理を強化。Intel Mac版の配布を再開（実機未検証）。

### What's changed

This version consolidates fixes from independent source and native-platform audits. It focuses on existing functionality rather than adding major new features.

- **File and data safety**: Correct saving on verified local Windows FAT32 volumes, retain pending recovery files when their identity does not permit safe cleanup, and improve concurrent-change detection and metadata preservation. Preserve the existing 8 MiB editable-document limit and the plugin API's bounded 32 MiB existing-file format read. Unsupported or ambiguous filesystems and metadata can still be refused safely.
- **Updates and lifecycle**: Improve Windows ZIP path handling and archive recovery, limit cleanup to verified owned update files, and strengthen update cancellation, settings and shutdown handling. Previously published clients that cannot apply a verified archive may need a manual update.
- **Editor and language servers**: Improve completion acceptance, range validation, formatting, search, navigation, undo, diagnostics and language-server process retirement. Keep the Quick Open scan limit at 20,000 files and show a notice when results may be incomplete.
- **Git, terminal and platform integration**: Improve repository operations and path validation, terminal output retention, scrolling and wide-character selection, and Linux/macOS native behavior.
- **Plugins and configuration**: Strengthen permission and path checks, process confinement, storage and error handling. Update the nine bundled language packs and keep English as the built-in language. No new executable official plugins are included in this release.

### Install or update

Use Help → Check for Updates or the matching package from the official release. Save your work, back up settings and personal plugins before manual replacement, and verify the matching SHA-256 file.

- Windows 10/11 x64: `RustCode-v1.0.0-windows-x64-setup.exe` or `RustCode-v1.0.0-windows-x64.zip`.
- Linux x86-64: `RustCode-v1.0.0-linux-x86_64.tar.xz` (Ubuntu Desktop 24.04 is the tested baseline; glibc 2.39 or later).
- macOS 14 or later: `RustCode-v1.0.0-macos-arm64-preview.zip` for Apple Silicon or `RustCode-v1.0.0-macos-x86_64-preview.zip` for Intel. **Physical Intel Mac operation is unverified.** Both historical filenames are retained for updater compatibility. The app is ad-hoc signed, not Developer ID signed or notarized. Gatekeeper may block launch; leave it enabled.

Automatic archive updates remain restricted to eligible protected installation locations; unsupported locations need manual updates. If the previous version cannot update automatically, use a verified full package. Keep recovery folders when troubleshooting an interrupted update.

### 日本語での変更点・更新方法

RustCode 1.0.0 は、独立した監査と三OSの検証で発見した不具合への対応をまとめた正式版です。大きな新機能の追加より既存機能の安定性・安全性を優先しています。

- 保存・更新：WindowsのFAT32保存、実行パスの大文字・小文字によるZIP更新不良、更新中断からの復旧を改善。安全に確認できない復旧ファイルは保持します。通常エディターの8 MiB上限は維持し、プラグインの既存32 MiB範囲の書込みを修正しました。
- エディター・言語サーバー：補完、整形、診断、移動、Undoなどを改善。Ctrl+Pのファイル検索は2万件の上限を維持し、上限に達すると案内を表示します。
- Git・ターミナル・プラグイン：パス・権限・プロセス・端末出力や選択、設定と復旧処理の不具合を修正し、同梱9言語パックも更新しました。
- 配布対象：Windows 10/11 x64、Linux x86-64、macOS 14以降（Apple Silicon・Intel）。Intel版は配布再開しますが、**Intel Mac実機での動作は未検証です。** 両ZIPの歴史的な `-preview.zip` ファイル名は既存更新との互換性のため維持しています。

ヘルプから更新を確認するか、対応する配布物とSHA-256を照合して手動更新してください。更新に失敗した場合は設定・個人用プラグインと復旧フォルダーを保持してから、検証済みのパッケージを使用してください。GatekeeperなどOSの保護は無効にしないでください。

### Verification and limitations / 検証範囲

The pre-release source passed 3,159 native regression tests across Windows, Apple Silicon macOS and Ubuntu Linux with zero failures and strict Clippy checks. Targeted native checks covered local FAT32 saves, macOS file metadata and terminal behavior, selected language servers, and Linux X11/Wayland file dialogs, saves and terminal output. Release package CI and actual upgrade/restart paths are separate checks. Physical Intel Mac operation, native Japanese IME conversion, exFAT and SELinux enforcing were not verified in this audit; not every supported OS configuration or language server has been individually tested.

公開前のソース検証ではWindows・Apple Silicon macOS・Ubuntu Linuxの合計3,159件に成功し、失敗0件・厳格なClippy検証も成功しました。FAT32保存、Macの保存属性と端末、一部実言語サーバー、LinuxのX11/Waylandのファイル選択・保存・端末を確認済みです。今回の確認にはIntel Mac実機、正式配布物によるすべての更新・再起動経路、日本語IMEの実変換、exFAT、SELinux enforcing、全環境・全言語サーバーの実機検証は含まれません。

[Full changelog](https://github.com/nmk-3/RustCode/compare/v0.3.4...v1.0.0) · [日本語の使い方](https://github.com/nmk-3/RustCode/blob/v1.0.0/README.ja.md) · [Report a bug](https://github.com/nmk-3/RustCode/issues/new/choose)

## v0.3.4

**RustCode 0.3.4 improves update and file-saving safety across platforms, makes terminal resizing more reliable, and brings Linux x86-64 out of preview.**

### Update summary (en)

- **Updates**: Fix Windows ZIP recovery and macOS archive verification while preserving existing safety checks.
- **File safety**: Preserve supported metadata, detect concurrent edits, and avoid overwriting files during Explorer renames.
- **Terminal & dialogs**: Improve terminal history reflow, line drawing and selection; attach Wayland dialogs to the editor window.
- **Platforms & plugins**: Linux becomes stable; Intel Mac distribution ends. Official plugins can find exact compatible releases in history.

### Update summary (ja)

- **更新**: Windows ZIPの復旧処理とMacのアーカイブ検証を修正し、安全性を維持。
- **ファイルの安全性**: 対応する属性を保持し、同時編集を検出。名前変更時の上書きも防止。
- **ターミナル・ダイアログ**: 履歴の再整形、罫線、選択を改善。Waylandのファイル選択を親ウィンドウに関連付け。
- **対応OS・プラグイン**: Linuxを正式版に。Intel Macの配布を終了し、公式プラグインは互換リリースを履歴から検索。

### What's changed

- **Archive updates**: Correct macOS tar archive-listing compatibility and align Windows ZIP recovery's ancestor checks with the updater's existing ownership policy. Safe, OS-owned profile ancestors no longer fail solely because they are not owned by the current user. Verification of the managed installation, protected paths, archive contents and signatures remains in place. Already-published affected clients may reject a valid package and need a manual update to get these fixes.
- **File preservation**: Linux saves preserve and verify supported ordinary user extended attributes. macOS saves preserve compatible UTF-8 TextEncoding declarations when saving UTF-8, including UTF-8 BOM. Existing Unix document saves recheck file identity, metadata and content; Windows rechecks native file identity and change data immediately before replacement. Unsupported metadata, unsafe permissions or detected concurrent changes cause refusal rather than silently discarding data. These checks do not promise an atomic compare-and-swap against every external writer.
- **Path handling and renames**: Distinguish actual case-sensitive Windows entries in language server and Git handling; ordinary local aliases are recognized when verified. Plugin diagnostics and decorations do not guess aliases for arbitrary unknown paths. Explorer uses exclusive, non-overwriting renames on Windows and Linux, matching macOS's existing safety approach. Unsupported filesystems or ambiguous names can still refuse operations safely.
- **Integrated terminal**: Reflow primary-screen history when the terminal width changes; improve DEC line drawing, wide-character copying, selection, alternate-screen cursor clamping and pending-wrap handling. History remains bounded and very large resizes can evict older lines. Alternate-screen applications still control their own redraw.
- **Linux Wayland**: Associate native file/folder chooser dialogs with the actual editor window and keep its parent handle alive for the dialog. X11 behavior is unchanged.
- **Official plugin distribution**: Check up to 32 recent official stable releases for the exact running core and requested plugin, instead of relying only on GitHub's latest-release designation. New official plugin releases target one core version rather than republishing older payloads; historical releases stay available. Only the active eligible language pack and installed eligible executable plugins are checked; existing verification and executable-plugin confirmation remain required. v0.3.3 and earlier clients may miss compatible plugin releases that are no longer the latest and may need a core upgrade or manual plugin installation.
- **Official platforms**: Linux x86-64 is now a stable distribution, with Ubuntu Desktop 24.04 as the tested X11/Wayland baseline. Apple Silicon remains stable and retains the historical `-preview.zip` asset name for updater compatibility. v0.3.3 was the final official Intel Mac preview; existing releases remain available, but no new Intel packages or official updates are provided.
- **Developer workflow**: Organize local launcher, build and environment helpers under `scripts/` and Windows packaging under `packaging/windows/`. The distribution archive layout and public guide paths are unchanged.

### Install or update on Windows 10 or 11 (x64)

Use **Help → Check for Updates** or automatic updates. For a manual update, close RustCode and run **`RustCode-v0.3.4-windows-x64-setup.exe`** over the existing installation. The portable package is **`RustCode-v0.3.4-windows-x64.zip`**. Verify its matching .sha256 before extracting the complete archive into a writable folder. If an earlier Windows ZIP client rejects a safe profile-owned installation during recovery or verification, back up settings and personal plugins and update manually. Automatic archive updates do not require administrator privileges and are restricted to eligible safe locations. Unsigned Windows builds may trigger a SmartScreen warning.

### Install on Linux (x86-64)

On Ubuntu Desktop 24.04, Debian 13 or another x86-64 desktop with glibc 2.39+, verify and extract **`RustCode-v0.3.4-linux-x86_64.tar.xz`**, then run `./rustcode`. X11 requires `libxkbcommon-x11-0` on Ubuntu/Debian. File dialogs need a working desktop portal with a file chooser backend or `zenity`. Wayland clipboard and input-method support depend on the desktop environment. Ubuntu Desktop 24.04 (X11 and Wayland) is the tested baseline; actual Japanese IME conversion in the audit VM and all other distribution/compositor combinations have not been verified.

### Install on macOS (Apple Silicon)

In **Apple menu → About This Mac**, check that the Mac has an Apple chip. Verify **`RustCode-v0.3.4-macos-arm64-preview.zip`** with `shasum -a 256 -c RustCode-v0.3.4-macos-arm64-preview.zip.sha256`, then extract the full RustCode.app bundle. Apple Silicon targets macOS 14.0 and later; not every version or hardware configuration has been tested. The historical `-preview.zip` filename does not indicate preview status. The bundle is ad-hoc signed, not Developer ID signed or notarized; Gatekeeper may block launch. Intel Macs can use the historical [v0.3.3](https://github.com/nmk-3/RustCode/releases/tag/v0.3.3) preview, but the ARM build cannot run on Intel and official Intel updates have ended.

If v0.3.2 or v0.3.3 on macOS rejects an otherwise valid archive, quit RustCode, verify the downloaded Apple Silicon ZIP, back up personal data and install the new bundle manually. Leave Gatekeeper enabled. Automatic archive updates require an eligible safe user-owned location below the home directory; `/Applications` is not eligible.

### Verification and limitations

The changes were checked with strict source tests on Windows, Ubuntu and an Apple Silicon macOS VM, as well as targeted native file, terminal and Wayland dialog checks. In an isolated Mac test, a patched client identifying as v0.3.2 accepted and installed the official v0.3.3 package at the same path while preserving its previous bundle and personal data. The operating system did not complete the subsequent app relaunch, so the post-update restart and release-notes display were not verified in that test. This was not a live v0.3.3-to-v0.3.4 update. Full release package CI, target-platform smoke tests, Japanese IME conversion across desktop environments, and other update/restart paths must not be inferred from these checks.

### 日本語での更新方法

Windows ZIP版の復旧処理とmacOSのアーカイブ検証を修正し、既存の安全性検証を維持しました。保存時の対応属性の保持や同時編集の検出、Windowsの大文字・小文字を区別するファイルの扱い、Windows/Linuxの上書きしない名前変更を改善しました。ターミナルの履歴再整形・罫線・選択、Waylandの親ウィンドウ付きファイル選択に対応しました。公式プラグインは本体と完全一致する互換リリースを最大32件の履歴から探し、新しい配布は対象本体1バージョンにまとめます。v0.3.3以前は最新リリースのみを参照するため、互換パックの手動導入または本体更新が必要になる場合があります。

- **Windows**：Setup版は自動更新または新しいSetupの上書き実行が可能です。ZIP版はSHA-256を照合して展開します。旧ZIP版で安全なプロファイル祖先の検証・復旧が拒否される場合は、個人データを控えて手動更新してください。
- **Linux**：v0.3.4から正式版です。x86-64・glibc 2.39以上が対象で、検証済みの基準はUbuntu Desktop 24.04（X11・Wayland）です。他の全環境や監査VMでの日本語IMEの実変換までは確認できていません。
- **macOS**：Apple Silicon用 `arm64` ZIPと同名の .sha256 を照合し、アプリ全体を展開してください。旧自動更新との互換性のため `-preview.zip` の名前を維持しています。Intelの最後の公式プレビュー版はv0.3.3で、過去の配布は残しますが、新しいIntel版・公式更新はありません。旧Mac版で正常なアーカイブが拒否される場合は、終了して個人データをバックアップし、検証済みZIPから手動更新してください。Gatekeeperは無効にしないでください。
- **確認範囲**：三OSでの厳格なソーステスト、対象機能の実機検証を行いました。修正済みの隔離Macクライアントで公式v0.3.3を同じ場所に適用し旧バンドル・個人データを保持しましたが、その後のアプリ再起動はOS側の起動処理で止まり、起動後の変更履歴表示は未確認です。公開v0.3.3からv0.3.4への実更新や全環境の動作を保証するものではありません。

[Full changelog](https://github.com/nmk-3/RustCode/compare/v0.3.3...v0.3.4) · [日本語の使い方](https://github.com/nmk-3/RustCode/blob/v0.3.4/README.ja.md) · [Report a bug](https://github.com/nmk-3/RustCode/issues/new/choose)

## v0.3.3

**RustCode 0.3.3 improves source control readability, accurately displays independent language-pack updates, and separates English and Japanese documentation.**

### Update summary (en)

- **Source control**: Read longer commit subjects, timestamps and rounded branch/tag badges more easily.
- **Scrollbars**: A slimmer scrollbar and reserved space keep source control entries clear.
- **Language packs**: Plugin details show the verified installed language-pack update version.
- **Documentation**: English guides are the default, with separate Japanese versions and links.

### Update summary (ja)

- **ソース管理**: コミット履歴を読みやすくし、日時やブランチ・タグの表示を整理。
- **スクロールバー**: 細いバーと専用の余白で変更一覧や履歴との重なりを修正。
- **言語パック**: プラグイン詳細に検証済みの更新後バージョンを表示。
- **ドキュメント**: 英語を標準に、日本語版を別のガイドとして整理。

### What's changed

- **Source control**: Commit subjects can wrap to two lines, with separate timestamps and rounded reference badges. Narrow panels trim or omit badges without hiding their full values from existing tooltips. The scrollbar has a fixed right gutter and clips content away from the bar; existing expand, diff and context menu actions are preserved.
- **Official language packs**: Display the version from a compatible, validated installed language-pack overlay in plugin details, including a verified disabled pack. Invalid or unavailable overlay data falls back to the stock version. Bundled manifests and update verification rules are unchanged.
- **Documentation**: The plugin development guide, plugin UI and process references, official plugin distribution guide, release guide and Linux guide now have English defaults and separate Japanese editions. The code examples and API/permission contracts match across both languages. Japanese guides are available online; the packaged document filenames and archive layout remain compatible with earlier automatic updaters.
- **Website**: Visit the official site at [rustcode.net](https://rustcode.net/) for downloads, product details and documentation links.

### Install or update on Windows 10 or 11 (x64)

Use **Help → Check for Updates** or automatic updates. For a manual update, close RustCode and run **`RustCode-v0.3.3-windows-x64-setup.exe`** over the existing installation. For portable builds, verify and extract **`RustCode-v0.3.3-windows-x64.zip`** to a writable folder. Back up settings and personal plugins first. Both downloads have matching .sha256 files; unsigned Windows builds may trigger a SmartScreen warning.

### Install on Linux (x86-64 preview)

On Ubuntu Desktop 24.04, Debian 13 or another x86-64 desktop with glibc 2.39+, verify and extract **`RustCode-v0.3.3-linux-x86_64.tar.xz`**, then run `./rustcode`. X11 requires `libxkbcommon-x11-0` on Ubuntu/Debian. File dialogs need a working desktop portal with a file chooser backend or `zenity`. Wayland clipboard support depends on the compositor.

### Install on macOS (Apple Silicon; Intel preview)

In **Apple menu → About This Mac**, check **Chip** or **Processor**. Choose **`RustCode-v0.3.3-macos-arm64-preview.zip`** for Apple Silicon or **`RustCode-v0.3.3-macos-x86_64-preview.zip`** for Intel. Verify the matching .sha256 with `shasum -a 256 -c RustCode-v0.3.3-macos-arm64-preview.zip.sha256` (Intel: replace `arm64` with `x86_64`). Extract the entire RustCode.app bundle. Apple Silicon is stable from v0.3.2; Intel remains in preview. The historical -preview filenames are retained for automatic updater compatibility. Both builds target macOS 14.0 or later. The application is ad-hoc signed, not Developer ID signed or notarized; Gatekeeper may block launch.

Eligible v0.3.1 and later archive installations support confirmed automatic updates. Use a verified manual update if your installation does not meet the updater's safety checks.

### 日本語での更新方法

ソース管理の履歴でコミット件名を最大2行表示し、日時や角丸のブランチ・タグを整理しました。スクロールバーは細くし、専用の右余白を確保して変更一覧や履歴に重ならないようにしました。公式言語パックは検証済みの実際の更新バージョンをプラグイン詳細に表示します。また、プラグイン開発やLinux導入など6種類のガイドを英語標準・日本語別文書に整理しました。公式サイト [rustcode.net](https://rustcode.net/) も公開しました。

- **Windows**：自動更新または「ヘルプ → 更新の確認」を利用できます。手動の場合は新しいSetupを既存のインストール先で実行し、ZIP版はSHA-256を照合して展開してください。
- **Linux**：x86-64・glibc 2.39以上が対象です。SHA-256を照合して展開し、`./rustcode` を実行します。
- **macOS**：Apple Siliconはv0.3.2から正式版、Intelはプレビュー版です。旧版自動更新との互換性のためファイル名は従来どおりです。Apple Siliconは `arm64`、Intelは `x86_64` のZIPを選び、同名の .sha256 と照合して展開します。macOS 14.0以上が対象で、アドホック署名のみのためGatekeeperが起動を止める場合があります。
- **アーカイブ版**：v0.3.1以降は条件を満たす場合に確認付き自動更新できます。検証できないインストール先は手動更新が必要です。設定と自作プラグインは更新前に控えてください。

[Full changelog](https://github.com/nmk-3/RustCode/compare/v0.3.2...v0.3.3) · [日本語の使い方](https://github.com/nmk-3/RustCode/blob/v0.3.3/README.ja.md) · [Report a bug](https://github.com/nmk-3/RustCode/issues/new/choose)

## v0.3.2

**RustCode 0.3.2 expands on-demand language server support, improves editing and update reliability, and reduces unnecessary memory allocations.**

### Update summary (en)

- **Language servers**: Support for 12 more on-demand language servers, with improved completion.
- **Editor**: Drag selections scroll automatically; safer handling of long lines and IME input.
- **Reliability**: Safer close, plugin imports, Linux and macOS archive updates.
- **Performance & UI**: Fewer temporary allocations, compact release notes and Mac shortcuts.

### Update summary (ja)

- **言語サーバー**: 12種類のLSPを必要時のみ起動し、補完も改善。
- **エディター**: 選択中の自動スクロール、長い行とIME入力の安全性向上。
- **安定性**: 終了時のデータ保護、プラグイン、Linux・Macの更新を改善。
- **軽量化・UI**: 一時メモリを削減し、変更履歴とMacのショートカットを改善。

### What's changed

- **Language servers**: Added on-demand integration for Go, HTML, CSS, JSON, Java, C#, PHP, Ruby, Swift, Kotlin, Bash and Lua. Servers must be installed separately; RustCode starts only the matching server in a trusted workspace and stops it when the last matching document closes.
- **Completion and diagnostics**: Improved LSP position validation, CSS/HTML hyphenated completions and PHP variable insertion. Added bounded pull diagnostics for compatible Ruby and Kotlin servers, clearer timeout handling, and narrowly scoped Kotlin completion application. Complex command-driven and multi-file edits remain unsupported.
- **Editing**: Automatically scroll vertically and horizontally while dragging a text selection beyond the editor viewport; horizontal scrolling applies when wrapping is off. Split panes are independent. Prevent unsafe oversized text layouts and preserve existing document contents. Committed IME text is saved without saving an unfinished composition.
- **Data protection and updates**: Protect unsaved documents when closing an obscured or minimized window. Linux and macOS archive and official-pack updates use private locks and staging permissions regardless of collaborative umask. Incompatible metadata, modified stock files and uncertain ownership still cause safe refusal.
- **Plugin safety**: Bound nested Rhai module loading, compilation and evaluation budgets while preserving existing permissions and errors.
- **Performance**: Reuse shared buffers and rendering helpers, avoid unnecessary path and search allocations, and reduce transient allocations for LSP diagnostics. No fixed memory-use reduction is promised.
- **Interface**: Compact bilingual post-update release notes with a link to the complete release; improved default macOS completion and plugin-selection shortcut (Cmd+Shift+Space), leaving customized shortcuts intact. Updated official translations.

### Install or update on Windows 10 or 11 (x64)

From v0.3.1, use **Help → Check for Updates** or the automatic update setting. For a manual update, close RustCode and run **`RustCode-v0.3.2-windows-x64-setup.exe`** over the existing installation. For the portable version, verify and extract **`RustCode-v0.3.2-windows-x64.zip`** to a writable folder. Back up settings and personal plugins first. Both downloads have matching .sha256 files; unsigned builds may trigger a Windows SmartScreen warning.

### Install on Linux (x86-64 preview)

On Ubuntu Desktop 24.04, Debian 13 or another x86-64 desktop with glibc 2.39+, verify and extract **`RustCode-v0.3.2-linux-x86_64.tar.xz`**, then run `./rustcode`. X11 needs `libxkbcommon-x11-0` on Ubuntu/Debian. File dialogs need a desktop portal with a file chooser backend or `zenity`. Wayland clipboard support depends on the compositor. Eligible v0.3.1 archives support confirmed automatic updates; use a manual update if the installation fails validation.

### Install on macOS (Apple Silicon; Intel preview)

In **Apple menu → About This Mac**, check **Chip** or **Processor**. Choose **`RustCode-v0.3.2-macos-arm64-preview.zip`** for Apple Silicon or **`RustCode-v0.3.2-macos-x86_64-preview.zip`** for Intel. Verify the matching .sha256 with `shasum -a 256 -c RustCode-v0.3.2-macos-arm64-preview.zip.sha256` (Intel: replace `arm64` with `x86_64`). Extract the entire RustCode.app bundle. Apple Silicon moves out of preview in v0.3.2; Intel remains a preview. Both ZIP filenames retain the historical -preview suffix for existing auto-updater compatibility. Both builds target macOS 14.0 or later. The app is ad-hoc signed, not Developer ID signed or notarized; Gatekeeper may block launch. Eligible v0.3.1 archives support confirmed automatic updates.

### 日本語での更新方法

Go、HTML、CSS、JSON、Java、C#、PHP、Ruby、Swift、Kotlin、Bash、Lua の言語サーバーに対応しました。外部サーバーは別途インストールが必要で、信頼済みワークスペースで該当ファイルを開いた際だけ起動し、最後の該当ファイルを閉じると停止します。CSS・HTML・PHP・Kotlinの補完やRuby・Kotlinの診断を改善しました。文字選択中の自動スクロール、長い行の表示保護、IME変換中の保存保護、最小化時の未保存確認、Linux・Macの更新権限、Rhaiプラグインの読み込み制限を改善しました。検索や診断などの一時メモリ割り当てを削減し、変更履歴を読みやすく整理しました。Macの既定の補完・プラグイン選択キーは Cmd+Shift+Space です。安全に処理できないファイル権限・属性は従来通り拒否します。

- **Windows**：v0.3.1からは自動更新または「ヘルプ → 更新の確認」を利用できます。手動なら新しい Setup を既存のインストール先で実行し、ZIP版はSHA-256を照合して展開してください。
- **Linux**：x86-64・glibc 2.39 以上が対象です。SHA-256 を照合して展開し、`./rustcode` を実行します。
- **Mac**：Apple Silicon は v0.3.2 から正式版、Intel はプレビュー版です。旧版の自動更新との互換性のためファイル名は従来通りです。Apple Silicon は `arm64`、Intel は `x86_64` の ZIP を選び、同名の .sha256 と照合して展開します。macOS 14.0 以上が対象で、アドホック署名のみのため Gatekeeper が起動を止める場合があります。
- **アーカイブ版**：v0.3.1は確認付き自動更新に対応します。検証できないインストール先は手動更新が必要です。設定と自作プラグインは更新前に控えてください。

[Full changelog](https://github.com/nmk-3/RustCode/compare/v0.3.1...v0.3.2) · [日本語の使い方](https://github.com/nmk-3/RustCode/blob/v0.3.2/README.ja.md) · [Report a bug](https://github.com/nmk-3/RustCode/issues/new/choose)

## v0.3.1

**RustCode 0.3.1 introduces confirmed automatic updates for supported portable builds, improves workspace and plugin safety, and stabilizes interface layouts.**

### Update summary (en)

- **Auto-updates**: Confirmed auto-updates for Windows ZIP, Linux and macOS.
- **Official language packs**: Update the active compatible official language pack independently.
- **Safety & memory**: Safer saves and plugins; fewer allocations in search and diagnostics.
- **Usability & UI**: More stable panel widths and improved settings and sidebar links.

### Update summary (ja)

- **自動更新**: Windows ZIP・Linux・macOSの確認付き自動更新に対応。
- **公式言語パック**: 使用中の対応言語パックを個別に更新できます。
- **安全性・省メモリ**: 保存・プラグイン安全性、検索・診断のメモリ使用を改善。
- **操作性・UI**: スクロールバーによる横幅変動や設定UIを改善。

### What's changed

- **Automatic updates**: Windows ZIP, Linux x86-64 and macOS preview packages can check for stable updates and install a verified archive after confirmation and normal exit. Updates keep the same installation location and retain at most one managed previous package for recovery. Modified or unrecognized managed files can prevent automatic updates.
- **Release notes**: All supported distributions now show the new version's release notes once after a successful update. Windows Setup continues to use its existing verified installer mechanism.
- **Language packs on Windows**: A fresh Setup installation extracts only the chosen language pack; English is built in. The new updater refreshes the currently effective supported language. Existing nonselected packs, settings and separately installed personal plugins are preserved. Recognized official language packs can receive compatible, verified translation-only updates independently of the application from the official plugin release repository.
- **Official plugin distribution**: Future official source-code plugins can be checked for compatible updates using their published receipt and exact installed tree. Code replacement requires confirmation and fresh permission review; the confirmation shows the plugin description, installed and available versions, and a link to the official release notes. Third-party or modified plugins remain manual.
- **Workspace and plugin safety**: Strengthened permission persistence and revocation, plugin storage recovery, save/reload validation, workspace trust, and Git and language server checks.
- **Resource use**: Bounded snippet expansion and diagnostic rendering; reduced unnecessary allocations in search, Markdown and diff processing.
- **Interface**: Plugin cards, keyboard shortcut settings and permission review panels keep their content widths stable when scrollbars appear or disappear. Extension links stay at the bottom of the sidebar when space allows. Improved the Windows package verification to check the correct files for each distribution.

### Install or update on Windows 10 or 11 (x64)

If you installed v0.3.0 with automatic updates enabled, close all RustCode windows after the update downloads, or use **Help → Check for Updates**. For a manual update, close RustCode and run **`RustCode-v0.3.1-windows-x64-setup.exe`** over the existing installation. For the portable version, verify and extract **`RustCode-v0.3.1-windows-x64.zip`** to a writable folder. Older portable builds need a manual update to this version before using the new automatic updater; back up personal data and plugins first. Both downloads have matching .sha256 files; unsigned builds may trigger a Windows SmartScreen warning.

### Install on Linux (x86-64 preview)

On Ubuntu Desktop 24.04, Debian 13 or another x86-64 desktop with glibc 2.39+, verify and extract **`RustCode-v0.3.1-linux-x86_64.tar.xz`**, then run `./rustcode`. X11 needs `libxkbcommon-x11-0` on Ubuntu/Debian. File dialogs need a desktop portal with a file chooser backend or `zenity`. Wayland clipboard support depends on the compositor. Upgrade manually from v0.3.0 before using confirmed automatic updates.

### Install on macOS (Apple Silicon or Intel preview)

In **Apple menu → About This Mac**, check **Chip** or **Processor**. Choose **`RustCode-v0.3.1-macos-arm64-preview.zip`** for Apple Silicon or **`RustCode-v0.3.1-macos-x86_64-preview.zip`** for Intel. Download the matching .sha256, verify with `shasum -a 256 -c RustCode-v0.3.1-macos-arm64-preview.zip.sha256` (Intel: replace `arm64` with `x86_64`), and extract the entire RustCode.app bundle. Both builds target macOS 14.0 or later. The app is ad-hoc signed, not Developer ID signed or notarized; Gatekeeper may block launch. Upgrade manually from v0.3.0 before using confirmed automatic updates.

### 日本語での更新方法

v0.3.1 では Windows ZIP・Linux x86_64・Mac プレビュー版に、利用者の確認と SHA-256 検証を伴う自動更新を追加しました。更新先は現在の場所のまま、復旧用として管理する直前の版は最大一つです。更新が成功した後の起動時に変更履歴を一度表示します。Windows インストーラー版にも更新履歴表示を追加し、新規インストール時は選択した言語パックだけを入れるようにしました（英語は標準搭載）。新版からの自動更新では使用中の対応言語パックだけを更新し、既存の未選択言語パックや自作プラグイン、設定は削除しません。認識済みの公式言語パックは公式プラグイン配布リポジトリから、本体との互換性と SHA-256 を確認して翻訳データだけを個別更新できます。将来の公式実行型プラグインは公式配布記録と全ファイルを照合し、利用者の確認と権限の再承認を経て個別更新できます。更新確認画面ではプラグインの説明、現在版と更新後の版、公式リリースの変更履歴へのリンクを表示します。第三者製や変更済みのプラグインは手動更新のままです。プラグイン権限・保存・ワークスペースの信頼と Git/LSP 処理の安全性を強化し、検索・スニペット・診断などのメモリ使用を抑える対策を追加しました。プラグイン一覧、ショートカット設定、権限確認のスクロールバーによる横幅の変動を修正し、画面に余裕がある場合はプラグイン一覧の操作リンクを下部に固定しました。

- **Windows**：v0.3.0 のインストーラー版は自動更新が有効ならダウンロード後に全ウィンドウを閉じて更新できます。手動なら新しい Setup を既存のインストール先で実行してください。旧ポータブル版は新版を手動で展開してから自動更新を利用できます。設定と自作プラグインは事前に控えてください。
- **Linux**：x86-64・glibc 2.39 以上が対象です。SHA-256 を照合して `tar.xz` を展開し、`./rustcode` を実行します。v0.3.0 からは初回のみ手動更新が必要です。
- **Mac**：Apple Silicon は `arm64`、Intel は `x86_64` の ZIP を選び、同名の .sha256 と照合して展開します。macOS 14.0 以上が対象で、アドホック署名のみのため Gatekeeper が起動を止める場合があります。v0.3.0 からは初回のみ手動更新が必要です。

[Full changelog](https://github.com/nmk-3/RustCode/compare/v0.3.0...v0.3.1) · [日本語の使い方](https://github.com/nmk-3/RustCode/blob/v0.3.1/README.ja.md) · [Report a bug](https://github.com/nmk-3/RustCode/issues/new/choose)


## v0.3.0

**RustCode now has a macOS preview for Apple Silicon and Intel. Windows and Linux builds are still available.**

### What's changed

- **macOS desktop**: Open documents from Finder, reveal the selected file in Finder, and use native window controls and the macOS menu bar. The Window menu supports Minimize and Zoom; shortcut hints use the Mac key names.
- **Editing on Mac**: Control-click opens context menus. Saving preserves supported extended attributes and file flags; when RustCode cannot safely preserve metadata, it leaves the original in place.
- **Interface**: The default theme follows the system appearance unless you select a theme. Menus have slimmer scrollbars, the recent-folders list is simpler, and the View menu uses the available window height.
- **Editor and settings**: Split editor proportions are preserved when resizing the window, and reopening a split starts with equal panes. Settings navigation adapts to translated labels, and the Reset All button stays clear of the scrollbar. Search the command palette by English or translated command names.
- **Extensions and Git**: Compact, expandable extension cards show details on demand. Permission prompts have clearer descriptions, separators, and command and path boxes. Unavailable commit buttons are easier to distinguish in both light and dark themes. Fixed the malformed first line of the plugin guide.

### Install or update on Windows 10 or 11 (x64)

If you installed v0.2.1 with automatic updates enabled, close all RustCode windows after the update downloads, or use **Help → Check for Updates**. For a manual update, close RustCode and run **`RustCode-v0.3.0-windows-x64-setup.exe`** over the existing installation. For the portable version, extract **`RustCode-v0.3.0-windows-x64.zip`** to a writable folder. Both downloads have a matching `.sha256`; Windows may show a SmartScreen warning for these unsigned builds.

### Install on Linux (x86-64 preview)

On Ubuntu Desktop 24.04, Debian 13 or another x86-64 desktop with glibc 2.39+, verify and extract **`RustCode-v0.3.0-linux-x86_64.tar.xz`**, then run `./rustcode`. X11 needs `libxkbcommon-x11-0` on Ubuntu/Debian. File dialogs need a desktop portal with a file chooser backend or `zenity`. Wayland clipboard support depends on the compositor. Linux does not auto-update.

### Install on macOS (Apple Silicon or Intel preview)

In **Apple menu → About This Mac**, check **Chip** or **Processor**. For Apple Silicon, choose **`RustCode-v0.3.0-macos-arm64-preview.zip`**; for Intel, choose **`RustCode-v0.3.0-macos-x86_64-preview.zip`**. Download the matching `.sha256`, verify in the download folder with `shasum -a 256 -c RustCode-v0.3.0-macos-arm64-preview.zip.sha256` (Intel: replace `arm64` with `x86_64`), and extract the entire `RustCode.app` bundle. Both builds target macOS 14.0 or later; not every macOS version or hardware combination has been tested. The app is ad-hoc signed, not Developer ID signed or notarized, so Gatekeeper may block launch. The preview does not auto-update.

### 日本語での更新方法

v0.3.0 では Apple Silicon・Intel 向けに macOS プレビュー版を追加しました。Finder からファイルを開く操作、Mac 標準のウィンドウ操作やショートカット表記、Control＋クリックに対応しています。対応する拡張属性を保持できない場合は、元ファイルを置き換えません。各 OS で、既定の配色がシステム設定に従うようになり、メニュー、最近開いたフォルダーの表示も改善しました。ウィンドウのサイズ変更時に分割エディターの比率を維持し、再分割時は左右を均等にします。設定一覧は翻訳後の文字幅に合わせ、リセットボタンとスクロールバーの重なりを解消しました。コマンドパレットでは翻訳された名前に加え英語でも検索できます。拡張機能カードの折りたたみ表示、権限確認、コミットできないときのボタンの見やすさを改善し、プラグインガイド冒頭の表の位置を修正しました。

- **Windows**：v0.2.1 のインストーラー版は自動更新が有効ならダウンロード後に全ウィンドウを閉じて更新できます。手動なら Setup を今のインストール先に入れます。ポータブル版は ZIP をすべて展開してください。
- **Linux**：x86-64・glibc 2.39 以上が対象です。SHA-256 を確認し、`tar.xz` を展開して `./rustcode` を実行してください。自動更新はありません。
- **Mac**：「この Mac について」でチップを確認し、Apple Silicon は `arm64`、Intel は `x86_64` のプレビュー ZIP を選んでください。同名の `.sha256` と照合してから展開します。ビルドの下限は macOS 14.0 で、すべてのバージョン・実機での動作を確認したものではありません。アドホック署名のみで Developer ID 署名・公証はなく、Gatekeeper により起動できない場合があります。自動更新はありません。

[Full changelog](https://github.com/nmk-3/RustCode/compare/v0.2.1...v0.3.0) · [日本語の使い方](https://github.com/nmk-3/RustCode/blob/v0.3.0/README.ja.md) · [Report a bug](https://github.com/nmk-3/RustCode/issues/new/choose)

## v0.2.1

**RustCode 0.2.1 adds customizable keyboard shortcuts, improves notifications and plugin management, fixes editor and interface interactions, and reduces memory use.**

### What's changed

- **Keyboard shortcuts**: Customize, search and reset shortcuts from **Settings → Keyboard Shortcuts**. Conflicting and reserved keys are protected, and menus and tooltips reflect the current assignments. Improved handling of AltGr, IME input and terminal shortcuts.
- **Notifications and plugins**: Redesigned the notification center with clearer spacing, severity icons and paths. Notification history keeps its order independently of dismissed or expired popups. Improved the Create New Plugin dialog, added **Open Plugins Folder**, and fixed plugin selection, shortcut labels and dialog cancellation.
- **Editor and search**: Improved narrow Find and Replace layouts so the selected match stays visible. Long search results and Quick Open entries expose their full names or paths. Fixed copying from the selected side of a Git diff, Markdown heading anchors and Go to Line column previews.
- **Interface and navigation**: Added Git configuration file icons, improved Explorer selection and folder creation, corrected breadcrumb and tab actions, and reset settings scroll position when changing categories. Improved keyboard focus, accessibility metadata and translated layouts.
- **Safety and reliability**: Prevented unintended shortcut fallback, protected settings when changes cannot be saved, and blocked file drops while confirmation dialogs are open. Improved opening the plugin directory on Windows and Linux.
- **Memory use**: Reduced allocations in syntax highlighting, UTF-8 file loading and shortcut handling while preserving editing and file-saving behavior.

### Install or update on Windows 10 or 11 (x64)

If you installed v0.2.0 with automatic updates enabled, close all RustCode windows after the update downloads. You can also use **Help → Check for Updates**.

For a manual install, close RustCode and run **`RustCode-v0.2.1-windows-x64-setup.exe`** from **Assets**. Choose your existing installation folder to keep your settings and plugins. For the portable version, extract **`RustCode-v0.2.1-windows-x64.zip`** to a writable folder and run `rustcode.exe`.

The installer and editor are unsigned, so Windows may show a SmartScreen warning. Each download has a matching `.sha256` file.

### Install on Linux (x86-64 preview)

Use Ubuntu Desktop 24.04, Debian 13, or another x86-64 Linux desktop with glibc 2.39 or later. Verify the matching SHA-256, extract the entire **`RustCode-v0.2.1-linux-x86_64.tar.xz`** archive, and run `./rustcode` from its directory.

On X11, install `libxkbcommon-x11-0` on Ubuntu or Debian. File choosers need a desktop portal with a file chooser backend or `zenity`. Wayland clipboard support depends on the compositor and its protocols. Linux has no installer or automatic updates.

### 日本語での更新方法

v0.2.1 ではショートカットの変更・検索・リセット機能を追加し、通知一覧、プラグイン作成画面、プラグインフォルダーへのリンク、Git 設定ファイルのアイコンを改善しました。検索・置換、設定のスクロール、Git 差分のコピー、エクスプローラー、ダイアログの操作や翻訳表示の不備を修正し、構文ハイライト・ファイル読み込み・ショートカット処理の不要なメモリ確保も削減しました。

v0.2.0 のインストーラー版で自動更新がオンの場合、ダウンロード後にすべてのウィンドウを閉じると更新されます。手動で更新する場合は RustCode を閉じ、**Assets** の **`RustCode-v0.2.1-windows-x64-setup.exe`** を今のインストール先に入れてください。ポータブル版は ZIP をすべて展開して使えます。

Linux は Ubuntu Desktop 24.04 や Debian 13 などで、ハッシュを確認して **`RustCode-v0.2.1-linux-x86_64.tar.xz`** を展開し、デスクトップの端末から `./rustcode` を実行してください。X11 では `libxkbcommon-x11-0`、ファイル選択にはデスクトップポータルのバックエンドまたは `zenity` が必要です。Linux の自動更新には対応していません。

[Full changelog](https://github.com/nmk-3/RustCode/compare/v0.2.0...v0.2.1) · [日本語の使い方](https://github.com/nmk-3/RustCode/blob/v0.2.1/README.ja.md) · [Report a bug](https://github.com/nmk-3/RustCode/issues/new/choose)

## v0.2.0

**RustCode 0.2.0 adds its first Linux x86-64 preview, improves workspace safety, refines the interface and language support, and reduces unnecessary work in the editor.**

### What's changed

- **Linux support**: Edit and save files, browse workspaces, use the integrated terminal, Git, language servers and plugins on Linux. Settings and data follow the XDG base directories. Improved startup and file chooser error messages when required desktop components are missing.
- **Workspace safety**: Strengthened workspace trust and Git checks, file-saving safeguards, and plugin process handling. Security-sensitive confirmation text remains intentionally fixed in English.
- **Interface**: Refined commit, deletion, close, exit, permission and trust dialogs with consistent warning icons, compact buttons and backdrop dimming. Improved the File menu and color theme previews.
- **Localization**: Fixed missing translation calls and improved adaptive label, button and dialog layouts across the nine bundled language packs.
- **File and folder icons**: Added recognizable language and file-type logos, including Docker and Makefile. Folder colors can be enabled from **Settings → Appearance → Folder Colors**; this is off by default.
- **Performance**: Reduced unnecessary allocations and copies during file saving, replacement, document lookup, command palette filtering, diagnostic counting, terminal rendering and Markdown previews.

### Install or update on Windows 10 or 11 (x64)

If you installed v0.1.2 with automatic updates enabled, close all RustCode windows after the update downloads. You can also use **Help → Check for Updates**.

For a manual install, close RustCode and run **`RustCode-v0.2.0-windows-x64-setup.exe`** from **Assets**. Choose your existing installation folder to keep your settings and plugins. For the portable version, extract **`RustCode-v0.2.0-windows-x64.zip`** to a writable folder and run `rustcode.exe`.

The installer and editor are unsigned, so Windows may show a SmartScreen warning. Each download has a matching `.sha256` file.

### Install on Linux (x86-64 preview)

Use Ubuntu Desktop 24.04, Debian 13, or another x86-64 Linux desktop with glibc 2.39 or later. Verify the matching SHA-256, extract the entire **`RustCode-v0.2.0-linux-x86_64.tar.xz`** archive, and run `./rustcode` from its directory.

On X11, install `libxkbcommon-x11-0` on Ubuntu or Debian. File choosers need a desktop portal with a file chooser backend or `zenity`. Wayland clipboard support depends on the compositor and its protocols. Linux has no installer or automatic updates.

### 日本語での更新方法

v0.2.0 では Linux x86_64 プレビューを追加し、ワークスペースの安全性、確認ダイアログ、翻訳と表示サイズ、言語・ファイルアイコン、フォルダーの色分け設定（既定はオフ）を改善しました。保存・置換・文書検索・パレット・診断・ターミナルなどの不要な処理やメモリ確保も削減しています。

v0.1.2 のインストーラー版で自動更新がオンの場合、ダウンロード後にすべてのウィンドウを閉じると更新されます。手動で更新する場合は RustCode を閉じ、**Assets** の **`RustCode-v0.2.0-windows-x64-setup.exe`** を今のインストール先に入れてください。ポータブル版は ZIP をすべて展開して使えます。

Linux は Ubuntu Desktop 24.04 や Debian 13 などで、ハッシュを確認して **`RustCode-v0.2.0-linux-x86_64.tar.xz`** を展開し、デスクトップの端末から `./rustcode` を実行してください。X11 では `libxkbcommon-x11-0`、ファイル選択にはデスクトップポータルのバックエンドまたは `zenity` が必要です。Linux の自動更新には対応していません。

[Full changelog](https://github.com/nmk-3/RustCode/compare/v0.1.2...v0.2.0) · [日本語の使い方](https://github.com/nmk-3/RustCode/blob/v0.2.0/README.ja.md) · [Report a bug](https://github.com/nmk-3/RustCode/issues/new/choose)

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
