# Releasing RustCode

Run these commands from the repository root on Windows with stable Rust (x86_64 MSVC), the Visual Studio C++ build tools and the Windows SDK. Install Git, Python 3 and Node.js for the integration tests.

## Build and verify

```powershell
rustup component add clippy rust-analyzer rust-src
cd editor
cargo clippy --locked --all-targets -- -D warnings
$env:RUSTCODE_I18N_STRICT = '1'
cargo test --locked
cd ..
.\package.ps1
.\installer\Test-Package.ps1 -Launch
```

The packaging script reads the version from `editor/Cargo.toml` and the matching section in `CHANGELOG.md`. Keep `editor/Cargo.lock` in sync. Use a stable three-part version, for example `0.3.2` and `## v0.3.2`.

- The default build downloads the pinned [Inno Setup 7 compiler](https://github.com/jrsoftware/issrc/releases/tag/is-7_1_1), checks its SHA-256 before running it and extracts it in portable mode. The compiler is removed with the staging folder.
- Packaging uses `target-dist-release` unless `CARGO_TARGET_DIR` is already set. The output files are in `dist`. Close any running copy of `dist\rustcode.exe` before rebuilding.
- To use an existing compiler, run `.\package.ps1 -CompilerPath 'C:\Program Files\Inno Setup 7\ISCC.exe'`. To build just the portable package, use `.\package.ps1 -PortableOnly`.
- Run the installation test in a clean Windows account with no existing RustCode installation or shortcuts. It temporarily registers the app in a disposable directory, checks the Start menu shortcut, compares common and selected-language files against the ZIP by hash, tests fresh English with an empty local plugin folder, representative language choices (pass `-AllLanguages` for all ten native choices), preserves nonselected legacy packs, reinstalls over a modified file and uninstalls. It verifies that settings and a custom plugin survive both operations. `-Launch` also opens and closes both builds. Omit this switch on a headless runner.
- For an upgrade test, pass `-UpgradeFrom` followed by the path to a trusted, older RustCode Setup EXE. The test installs the old build first, then checks that Setup picks the same directory, preserves the settings and custom plugin, and records the old/target versions only for a verified upgrade. Use this with a trusted previous release before publishing. A fresh install must have no upgrade record, and a same-version reinstall must not create an upgrade record. Confirm that the updated app shows release notes once and an untouched fresh install shows none. The installer uses the previous Setup language if no `/LANG` is supplied (including legacy v0.3.0 upgrades); the new updater should pass the current effective supported language. Explicit `/LANG` overrides the previous choice. The single Setup asset embeds all language choices but extracts only the selected pack; existing nonselected packs are not removed.

## Compact update summary

For every new version section in `CHANGELOG.md`, include two compact summaries
before the full details: the exact headings `### Update summary (en)` and
`### Update summary (ja)`. Use exactly four one-line rows per heading in this
format, with localized labels and descriptions:

```markdown
### Update summary (en)

- **Updates**: One concise sentence describing the update.
- **Safety**: One concise sentence describing safety changes.
- **Performance**: One concise sentence describing performance changes.
- **Interface**: One concise sentence describing interface changes.

### Update summary (ja)

- **更新**: 更新内容を簡潔に説明します。
- **安全性**: 安全性に関する変更を説明します。
- **パフォーマンス**: 性能に関する変更を説明します。
- **インターフェース**: 操作画面の変更を説明します。
```

- The headings are fixed ASCII markers and each block ends at the next
  `###` heading or the end of the version section. The four labels may vary
  with the release, but the two languages must describe the same changes.
- Keep each label to 1–80 UTF-8 bytes and each description to 1–320 UTF-8
  bytes, with no embedded line breaks, links, HTML or Markdown formatting in
  the text. Only the label's `**` delimiters are markup. Prefer short sentences
  that fit a compact window; don't copy long installation instructions into
  the summary rows.
- Keep the existing full release details, limitations, installation/update
  steps and links below the summaries. All platforms continue to package the
  entire matching version section as `RELEASE_NOTES.md` (64 KiB maximum);
  the compact dialog reads these rows without changing the underlying format.
  Preview both English and Japanese summaries and check that **View full
  changelog** still opens the full details. Existing notes without the new
  format remain readable; don't rewrite published releases or historical
  sections just to add summaries.

今後のリリースでは、各バージョンの変更履歴に上記の英語・日本語の
要約を4項目ずつ追加してください。見出しは固定、項目名は80バイト以内、
説明は320バイト以内の短い一行とし、詳細な変更内容やインストール方法・
注意点は従来どおり残します。

### Official language-pack compatibility

When the translation catalog or bundled pack bytes change, regenerate the
LF-normalized SHA-256 fingerprints of the shipped manifests and translation
files in `editor/src/plugin/official_fingerprints.rs`, then run strict i18n
and official-pack recognition tests. Before publishing the next core version,
prepare the matching catalog and assets in the separate
[RustCode-Plugins](https://github.com/nmk-3/RustCode-Plugins) distribution
repository for that **exact** core version. Preserve published releases and
historical receipt assets; do not reuse old release assets or tags as if they
were compatible with the new core.

Setup intentionally retains nonselected existing language packs. Older pack
bytes may no longer match a newer core's official fingerprints, so official
updating can refuse them safely until the chosen pack is refreshed by the
matching installer or manually from the appropriate trusted package. Do not
delete or overwrite unrelated user plugins to make recognition succeed.
See [Official plugins](official-plugins.md) for the distribution trust model.

## Publish from GitHub

1. Commit the changes and push `main`. Wait for the **check**, **check-linux**, **package**, and **package-linux** jobs in [CI](https://github.com/nmk-3/RustCode/actions/workflows/ci.yml). Also wait for both native jobs in [macOS Preview](../.github/workflows/macos-preview.yml). The Windows and Linux CI and the two macOS jobs build separate platform artifacts.
2. In GitHub Desktop, open **History**, right-click the tested commit, choose **Create Tag** and enter the matching tag, for example `v0.3.2`. Push the tag to origin.
3. [Release](https://github.com/nmk-3/RustCode/actions/workflows/release.yml) repeats Windows/Linux CI and runs the two native macOS jobs on the tag. Once they pass, it creates a **draft** using the tested artifacts. A mismatched version or a failed job stops the release.
4. Open [Releases](https://github.com/nmk-3/RustCode/releases) and inspect the draft. Count **10 uploaded assets**: Windows Setup and portable ZIP, Linux tarball, and the Apple Silicon and Intel macOS ZIPs, each with its matching `.sha256`. GitHub-generated source archives are not counted. Verify the sidecars against the downloads. Test on a clean Windows account, an Ubuntu 24.04 desktop, and an Apple Silicon Mac or native ARM64 VM; report what was actually tested. Intel may remain CI-only while its distribution is a preview. For a stable release, leave the GitHub prerelease checkbox clear (Apple Silicon is a stable distribution from v0.3.2; Intel Mac and Linux remain previews). Then choose **Publish release**.

The Windows binaries are unsigned. macOS bundles are ad-hoc signed, not Developer ID signed or notarized. Gatekeeper may block downloaded apps. Compare checksums with the files from the **same build**. If signing is added later, sign before calculating hashes and testing the packages. Keep the Inno Setup `AppId` unchanged across upgrades.

## 公開前の確認

`main` の Windows・Linux CI と macOS Preview（Apple Silicon / Intel）が成功したコミットに、`editor/Cargo.toml` と一致する `v0.3.2` のようなタグを付けて送信します。タグの Release ワークフローは再検証して下書きを作ります。Windows のインストーラー・ZIP、Linux の `tar.xz`、Mac 2 種の ZIP と各 `.sha256`（配布物 5 種・計 10 点）をダウンロードして照合し、対象 OS で試してから公開します。v0.3.2 から Apple Silicon は正式版、Intel Mac と Linux はプレビュー版です。Intel は CI を維持し、実機検証は省略可能とします。

## Linux 開発ビルド

Linux x86_64 はプレビューです。インストーラーではなく、ポータブルな tar.xz を配布します。Ubuntu のネイティブ依存は [CI の Linux ジョブ](../.github/workflows/ci.yml) とそろえてください。Rust の安定版、Git、Node.js、Python 3 を使用します。

```sh
rustup component add clippy rust-analyzer rust-src
cargo clippy --manifest-path editor/Cargo.toml --locked --all-targets -- -D warnings
RUSTCODE_I18N_STRICT=1 cargo test --manifest-path editor/Cargo.toml --locked
cargo run --manifest-path editor/Cargo.toml --locked
```

- 設定には `$XDG_CONFIG_HOME/rustcode`（既定は `~/.config/rustcode`）を使います。実行時データとユーザープラグインは、それぞれ `$XDG_DATA_HOME/rustcode/data` と `$XDG_DATA_HOME/rustcode/plugins`（既定のデータルートは `~/.local/share`）に分かれます。`RUSTCODE_HOME` によるポータブル構成を優先します。
- ヘッドレス CI ではビルド、回帰テスト、SDK を検証します。X11 と Wayland のタイトルバー・ターミナル・ファイルダイアログ・クリップボードは各デスクトップで別に確認します。ファイルマネージャーで表示する機能には `xdg-utils` の `xdg-open` が必要です。Wayland のプラグイン向けクリップボードはコンポジターが対応するプロトコルに依存します。
- 配布アーカイブをビルドするには、Ubuntu 24.04 x86_64 で `bash packaging/linux/package.sh` を実行します。既定の出力は `dist/` です。タグでビルドする場合は `RUSTCODE_RELEASE_TAG=v0.3.2` のように指定します。
- 公開前に `sha256sum -c RustCode-v*-linux-x86_64.tar.xz.sha256` で確認し、展開後に `./rustcode` を実行します。CI は X11 のウィンドウ表示を確認します。Ubuntu の実デスクトップまたは VirtualBox 上で起動、編集、保存、ターミナル、ファイルダイアログとクリップボードを確認してください。Wayland は別セッションで確認します。

## macOS packages

The release workflow uses the same native Apple Silicon and Intel jobs as **macOS Preview**. Verify `RustCode-v0.3.2-macos-arm64-preview.zip` and `RustCode-v0.3.2-macos-x86_64-preview.zip` separately with their own sidecars. Keep both architectures alongside the Windows and Linux assets. Retain the historical -preview.zip filenames for compatibility with existing automatic updaters; the filename does not change Apple Silicon release status. See [the macOS build and Finder smoke-test instructions](../packaging/macos/README.md). Both builds target macOS 14.0; that is not evidence that every supported OS/hardware combination works.

## Archive update metadata and verification

- **Archive marker and release notes:** Check the top-level package directory of the Windows ZIP and Linux `tar.xz`, and `RustCode.app/Contents/Resources/` of both Mac ZIPs, for `rustcode-archive.json` and `RELEASE_NOTES.md`. The marker must contain the packaged Cargo version and the matching kind (`windows-x64-zip`, `linux-x86_64`, `macos-arm64`, or `macos-x86_64`). `RELEASE_NOTES.md` must contain only that release's `CHANGELOG.md` section (at most 64 KiB of UTF-8).
- **Hash manifests:** The Windows ZIP includes `rustcode-plugins.sha256` (sorted SHA-256 list for bundled plugin files). Both the Windows ZIP and Linux `tar.xz` include `rustcode-payload.sha256` (sorted SHA-256 list of every managed payload file except the marker and the payload list itself, including `RELEASE_NOTES.md`). The Mac bundle relies on its ad-hoc signature instead of an extra payload list. Windows Setup installs the same `RELEASE_NOTES.md` and includes none of the archive markers or hash manifests.
- **Pre-release smoke tests:** No new standalone release assets are needed. Before publishing, verify all digests and file paths, then smoke-test update confirmation and deferral, a successful same-path update to the matching architecture, one-time release notes on restart, a second update (confirming at most one managed recovery backup remains), preservation of settings and personal plugins, safe refusal when an unrecognized file or backup prevents updating, and failure/rollback behavior. A static check or successful package build does not establish native updater behavior.

### Windows ZIP update recovery

Windows needs a separate helper after RustCode exits. On a supported native Windows system, make disposable installs and test both the first and second same-path update, including previous-package rotation, before releasing. Deliberately stop the update in a controlled test after the old package has been moved but before the original path is restored, with the recovery journal intact. From the affected installation's sibling owner-private `.rustcode-updates-<32 lowercase hex>` cache, run its own retained helper:

```powershell
& '<affected cache path>\rustcode-archive-helper.exe' --internal-rustcode-archive-recover-v1
```

Substitute the actual full cache path; use only that cache's own helper and no additional arguments. This mode is recovery-only: it must restore the verified old package where the original root is absent, not apply a new version or download anything. Confirm the exit status (`0` on success, `1` on refusal) and reopen the restored original executable. Verify user data and personal plugins, and test refusal of a modified journal or backup, an active RustCode instance, or an existing original root. Test with a known original helper binary, not one whose trust has been lost. Test the explicit recovery path on Windows, not only the platform-independent manifest checks.

Do not instruct users to delete the private recovery cache or bypass validation. If recovery is refused, preserve the entire cache (including `previous`, `replacement`, `retiring`, `swap.json`, the pending ticket, and the original helper if present) and any surviving installation files for support. If the original root is still present, the explicit recovery mode is not appropriate; verified interrupted-update recovery may be attempted by normal startup instead. These are release verification requirements, not a claim of crash-proof or power-loss-safe recovery.
