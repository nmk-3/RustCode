# Releasing RustCode

[日本語](https://github.com/nmk-3/RustCode/blob/main/docs/releasing.ja.md)

Run these commands from the repository root on Windows with stable Rust (x86_64 MSVC), the Visual Studio C++ build tools and the Windows SDK. Install Git, Python 3 and Node.js for the integration tests.

## Build and verify

```powershell
rustup component add clippy rust-analyzer rust-src
cd editor
cargo clippy --locked --all-targets -- -D warnings
$env:RUSTCODE_I18N_STRICT = '1'
cargo test --locked
cd ..
.\packaging\windows\package.ps1
.\packaging\windows\Test-Package.ps1 -Launch
```

The packaging script reads the version from `editor/Cargo.toml` and the matching section in `CHANGELOG.md`. Keep `editor/Cargo.lock` in sync. Use a stable three-part version, for example `1.0.0` and `## v1.0.0`.

- The default build downloads the pinned [Inno Setup 7 compiler](https://github.com/jrsoftware/issrc/releases/tag/is-7_1_1), checks its SHA-256 before running it and extracts it in portable mode. The compiler is removed with the staging folder.
- Packaging uses `target-dist-release` unless `CARGO_TARGET_DIR` is already set. The output files are in `dist`. Close any running copy of `dist\rustcode.exe` before rebuilding.
- To use an existing compiler, run `.\packaging\windows\package.ps1 -CompilerPath 'C:\Program Files\Inno Setup 7\ISCC.exe'`. To build just the portable package, use `.\packaging\windows\package.ps1 -PortableOnly`.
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

For future releases, add four English and four Japanese summary rows to each
version's changelog section as shown above. Keep the headings fixed, each
label within 80 bytes, and each description within 320 bytes on one short
line. Preserve the full changes, installation instructions and cautions.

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

1. Commit the changes and push `main`. Wait for the **check**, **check-linux**, **package**, and **package-linux** jobs in [CI](https://github.com/nmk-3/RustCode/actions/workflows/ci.yml). Also wait for both native [macOS (Apple Silicon and Intel)](../.github/workflows/macos-preview.yml) matrix jobs. Each architecture builds a separate artifact.
2. Before creating a new tag, run the manual native **Ruby Windows companion review**, **Native macOS Ruby companions**, and **Native Windows and Intel Mac Kotlin review** workflows on the matching source commit. These reviews do not create release-eligible proofs. They must pass on the actual target CPU and approved installed Xcode profile, with no Rosetta substitution or SDK install. If a runner image changes or any review fails, correct the candidate or explicitly omit that managed provider before tagging; its external setup remains available. Then, in GitHub Desktop, open **History**, right-click the tested commit, choose **Create Tag** and enter the tag matching the new version. Push the tag to origin.
3. [Release](https://github.com/nmk-3/RustCode/actions/workflows/release.yml) repeats Windows/Linux CI and runs both native macOS jobs on the tag. Once they pass, it creates a **draft** using the tested artifacts. A mismatched version or a failed job stops the release.
4. Open [Releases](https://github.com/nmk-3/RustCode/releases) and inspect the draft. Count **34 uploaded assets**: 10 core assets consisting of Windows Setup and portable ZIP, Linux tarball, and separate Apple Silicon and Intel macOS ZIPs, each with its matching `.sha256`, plus 8 version-matched Go companions/checksums and 16 Linux/Windows/Apple Silicon/Intel Mac Ruby runtime/corresponding-source archives/checksums. GitHub-generated source archives are not counted. Verify the sidecars against the downloads. Test on a clean Windows account, an Ubuntu 24.04 desktop, and an Apple Silicon Mac or native ARM64 VM; report what was actually tested. Intel physical Mac operation is unverified; require its CI build, tests and package checks to pass and keep this limitation prominent. Preserve historical releases. For a stable release leave the GitHub prerelease checkbox clear. Then choose **Publish release**.

The Windows binaries are unsigned. macOS bundles are ad-hoc signed, not Developer ID signed or notarized. Gatekeeper may block downloaded apps. Compare checksums with the files from the **same build**. If signing is added later, sign before calculating hashes and testing the packages. Keep the Inno Setup `AppId` unchanged across upgrades.

## Pre-publication checklist

Tag a commit on `main` that has passed Windows and Linux CI and both macOS architecture jobs, using a tag matching `editor/Cargo.toml`. Push the tag to trigger the Release workflow; it verifies the build again and creates a draft. Download and verify all five distribution packages and their respective `.sha256` files (10 assets), plus the four matching Go companion ZIPs and sidecars (8 assets) and the Linux and two macOS Ruby runtime tar.gz archives, Windows Ruby runtime ZIP, each matching corresponding-source ZIP and all eight sidecars (16 assets). Require the same-tag hosted Windows and macOS Ruby native proofs, plus Windows and Intel Mac Kotlin reviews, to pass before any draft is created. Do not publish any partial companion set. Apple Silicon has been stable since v0.3.2; Linux x86-64 is stable from v0.3.4. Intel distribution resumes with v1.0.0 and is subject to passing CI, but physical Intel Mac operation is not verified. Keep that warning in release notes and documentation. Preserve old releases.

## Linux development build

Linux x86_64 is a stable distribution from v0.3.4. Ubuntu Desktop 24.04 is the tested baseline; report untested configurations separately. It is distributed as a portable tar.xz archive instead of an installer. Match Ubuntu's native dependencies to [the Linux CI job](../.github/workflows/ci.yml). Use stable Rust, Git, Node.js and Python 3.

```sh
rustup component add clippy rust-analyzer rust-src
cargo clippy --manifest-path editor/Cargo.toml --locked --all-targets -- -D warnings
RUSTCODE_I18N_STRICT=1 cargo test --manifest-path editor/Cargo.toml --locked
cargo run --manifest-path editor/Cargo.toml --locked
```

- Settings are stored in `$XDG_CONFIG_HOME/rustcode` (default: `~/.config/rustcode`). Runtime data and user plugins are stored separately in `$XDG_DATA_HOME/rustcode/data` and `$XDG_DATA_HOME/rustcode/plugins` (default data root: `~/.local/share`). A portable configuration specified by `RUSTCODE_HOME` takes precedence.
- Headless CI verifies builds, regression tests and the SDK. Test the title bar, terminal, file dialogs and clipboard on X11 and Wayland desktops separately. Revealing files in the file manager requires `xdg-open` from `xdg-utils`. The plugin clipboard on Wayland depends on the protocols supported by the compositor.
- To build the distribution archive, run `bash packaging/linux/package.sh` on Ubuntu 24.04 x86_64. The default output directory is `dist/`. For a tagged build, specify a tag such as `RUSTCODE_RELEASE_TAG=v1.0.0`.
- Before publishing, verify the checksum with `sha256sum -c RustCode-v*-linux-x86_64.tar.xz.sha256` and run `./rustcode` after extracting the package. CI checks X11 window rendering. On an actual Ubuntu desktop or in VirtualBox, verify startup, editing, saving, the terminal, file dialogs and clipboard. Test Wayland in a separate session.

## macOS packages

The release workflow uses native macOS matrix jobs on Apple Silicon and Intel. Verify `RustCode-v…-macos-arm64-preview.zip` and `RustCode-v…-macos-x86_64-preview.zip` with their own sidecars. Retain the historical filenames for compatibility with existing automatic updaters. See [the macOS build and Finder smoke-test instructions](../packaging/macos/README.md). Both builds target macOS 14.0; this is not evidence that every OS/hardware combination works. Intel CI verifies builds and automated checks; Intel physical-device operation and GUI interaction remain unverified. Keep v0.3.3 and earlier assets and tags unchanged, and never substitute the ARM archive for Intel.

## Archive update metadata and verification

- **Archive marker and release notes:** Check the top-level package directory of the Windows ZIP and Linux `tar.xz`, and `RustCode.app/Contents/Resources/` of each macOS ZIP, for `rustcode-archive.json` and `RELEASE_NOTES.md`. The marker must contain the packaged Cargo version and matching kind (`windows-x64-zip`, `linux-x86_64`, `macos-arm64`, or `macos-x86_64`). `RELEASE_NOTES.md` must contain only that release's `CHANGELOG.md` section (at most 64 KiB of UTF-8).
- **Hash manifests:** The Windows ZIP includes `rustcode-plugins.sha256` (sorted SHA-256 list for bundled plugin files). Both the Windows ZIP and Linux `tar.xz` include `rustcode-payload.sha256` (sorted SHA-256 list of every managed payload file except the marker and the payload list itself, including `RELEASE_NOTES.md`). The Mac bundle relies on its ad-hoc signature instead of an extra payload list. Windows Setup installs the same `RELEASE_NOTES.md` and includes none of the archive markers or hash manifests.
- **Pre-release smoke tests:** No new standalone release assets are needed. Before publishing, verify all digests and file paths, then smoke-test update confirmation and deferral, a successful same-path update to the matching architecture, one-time release notes on restart, a second update (confirming at most one managed recovery backup remains), preservation of settings and personal plugins, safe refusal when an unrecognized file or backup prevents updating, and failure/rollback behavior. A static check or successful package build does not establish native updater behavior.

### Windows ZIP update recovery

Windows needs a separate helper after RustCode exits. On a supported native Windows system, make disposable installs and test both the first and second same-path update, including previous-package rotation, before releasing. Deliberately stop the update in a controlled test after the old package has been moved but before the original path is restored, with the recovery journal intact. From the affected installation's sibling owner-private `.rustcode-updates-<32 lowercase hex>` cache, run its own retained helper:

```powershell
& '<affected cache path>\rustcode-archive-helper.exe' --internal-rustcode-archive-recover-v1
```

Substitute the actual full cache path; use only that cache's own helper and no additional arguments. This mode is recovery-only: it must restore the verified old package where the original root is absent, not apply a new version or download anything. Confirm the exit status (`0` on success, `1` on refusal) and reopen the restored original executable. Verify user data and personal plugins, and test refusal of a modified journal or backup, an active RustCode instance, or an existing original root. Test with a known original helper binary, not one whose trust has been lost. Test the explicit recovery path on Windows, not only the platform-independent manifest checks.

Do not instruct users to delete the private recovery cache or bypass validation. If recovery is refused, preserve the entire cache (including `previous`, `replacement`, `retiring`, `swap.json`, the pending ticket, and the original helper if present) and any surviving installation files for support. If the original root is still present, the explicit recovery mode is not appropriate; verified interrupted-update recovery may be attempted by normal startup instead. These are release verification requirements, not a claim of crash-proof or power-loss-safe recovery.
