# Releasing RustCode for Windows x64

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

The packaging script reads the version from `editor/Cargo.toml` and the matching section in `CHANGELOG.md`. Keep `editor/Cargo.lock` in sync. Use a stable three-part version, for example `0.1.0` and `## v0.1.0`.

- The default build downloads the pinned [Inno Setup 7 compiler](https://github.com/jrsoftware/issrc/releases/tag/is-7_1_1), checks its SHA-256 before running it and extracts it in portable mode. The compiler is removed with the staging folder.
- Packaging uses `target-dist-release` unless `CARGO_TARGET_DIR` is already set. The output files are in `dist`. Close any running copy of `dist\rustcode.exe` before rebuilding.
- To use an existing compiler, run `.\package.ps1 -CompilerPath 'C:\Program Files\Inno Setup 7\ISCC.exe'`. To build just the portable package, use `.\package.ps1 -PortableOnly`.
- Run the installation test in a clean Windows account with no existing RustCode installation or shortcuts. It temporarily registers the app in a disposable directory, checks the Start menu shortcut, compares the installed files against the ZIP, reinstalls over a modified file and uninstalls. It verifies that settings and a custom plugin survive both operations. `-Launch` also opens and closes both builds. Omit this switch on a headless runner.
- For an upgrade test, pass `-UpgradeFrom` followed by the path to a trusted, older RustCode Setup EXE. The test installs the old build first, then checks that Setup picks the same directory and preserves the settings and custom plugin.

## Publish from GitHub

1. Commit the changes and push `main`. Wait for both the **check** and **package** jobs in [CI](https://github.com/nmk-3/RustCode/actions/workflows/ci.yml). The **RustCode-windows-x64** artifact contains both builds, their checksums and the release notes.
2. In GitHub Desktop, open **History**, right-click the tested commit, choose **Create Tag** and enter the matching tag, for example `v0.1.0`. Push the tag to origin.
3. [Release](https://github.com/nmk-3/RustCode/actions/workflows/release.yml) repeats CI on the tag and creates a **draft** using the tested artifacts. A mismatched version or a failed job stops the release.
4. Open [Releases](https://github.com/nmk-3/RustCode/releases) and inspect the draft. Check that the setup EXE and portable ZIP each have their matching `.sha256` file. Test the downloaded builds on a clean Windows account, review the English and Japanese installation notes, then choose **Publish release** when ready.

The release files are currently unsigned. Compare checksums with the files from the **same build**. If signing is added later, sign before calculating hashes and testing the packages. Keep the Inno Setup `AppId` unchanged across upgrades.

## 公開前の確認

GitHub Desktop から `main` に変更を送信し、CI の **check** と **package** が両方成功してから、そのコミットに `v0.1.0` のようなタグを付けて送信します。タグ名は `editor/Cargo.toml` のバージョンに `v` を付けたものです。GitHub Actions が作るのは下書きまでです。インストーラー、ZIP とハッシュファイル 2 つを確認し、ダウンロードしたものを試してから公開します。
