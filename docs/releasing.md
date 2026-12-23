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

The packaging script reads the version from `editor/Cargo.toml` and the matching section in `CHANGELOG.md`. Keep `editor/Cargo.lock` in sync. Use a stable three-part version, for example `0.1.0` and `## v0.1.0`.

- The default build downloads the pinned [Inno Setup 7 compiler](https://github.com/jrsoftware/issrc/releases/tag/is-7_1_1), checks its SHA-256 before running it and extracts it in portable mode. The compiler is removed with the staging folder.
- Packaging uses `target-dist-release` unless `CARGO_TARGET_DIR` is already set. The output files are in `dist`. Close any running copy of `dist\rustcode.exe` before rebuilding.
- To use an existing compiler, run `.\package.ps1 -CompilerPath 'C:\Program Files\Inno Setup 7\ISCC.exe'`. To build just the portable package, use `.\package.ps1 -PortableOnly`.
- Run the installation test in a clean Windows account with no existing RustCode installation or shortcuts. It temporarily registers the app in a disposable directory, checks the Start menu shortcut, compares the installed files against the ZIP, reinstalls over a modified file and uninstalls. It verifies that settings and a custom plugin survive both operations. `-Launch` also opens and closes both builds. Omit this switch on a headless runner.
- For an upgrade test, pass `-UpgradeFrom` followed by the path to a trusted, older RustCode Setup EXE. The test installs the old build first, then checks that Setup picks the same directory and preserves the settings and custom plugin.

## Publish from GitHub

1. Commit the changes and push `main`. Wait for the **check**, **check-linux**, **package**, and **package-linux** jobs in [CI](https://github.com/nmk-3/RustCode/actions/workflows/ci.yml). The **RustCode-windows-x64** and **RustCode-linux-x86_64** artifacts contain the builds, their checksums and the release notes.
2. In GitHub Desktop, open **History**, right-click the tested commit, choose **Create Tag** and enter the matching tag, for example `v0.1.0`. Push the tag to origin.
3. [Release](https://github.com/nmk-3/RustCode/actions/workflows/release.yml) repeats CI on the tag and creates a **draft** using the tested artifacts. A mismatched version or a failed job stops the release.
4. Open [Releases](https://github.com/nmk-3/RustCode/releases) and inspect the draft. Check that the setup EXE and portable ZIP each have their matching `.sha256` file. Also verify the Linux tarball and its matching checksum. Test the downloaded builds on a clean Windows account and an Ubuntu 24.04 desktop, then choose **Publish release** when ready.

The release files are currently unsigned. Compare checksums with the files from the **same build**. If signing is added later, sign before calculating hashes and testing the packages. Keep the Inno Setup `AppId` unchanged across upgrades.

## 公開前の確認

GitHub Desktop から `main` に変更を送信し、CI の **check**、**check-linux**、**package**、**package-linux** がすべて成功してから、そのコミットに `v0.1.0` のようなタグを付けて送信します。タグ名は `editor/Cargo.toml` のバージョンに `v` を付けたものです。GitHub Actions が作るのは下書きまでです。Windows のインストーラー・ZIP、Linux の `tar.xz` と各 `.sha256`（計 6 点）を確認し、ダウンロードしたものを試してから公開します。

## Linux 開発ビルド

Linux x86_64 はプレビューです。ポータブルな tar.xz を配布し、インストーラーと自動更新は提供しません。Ubuntu のネイティブ依存は [CI の Linux ジョブ](../.github/workflows/ci.yml) とそろえてください。Rust の安定版、Git、Node.js、Python 3 を使用します。

```sh
rustup component add clippy rust-analyzer rust-src
cargo clippy --manifest-path editor/Cargo.toml --locked --all-targets -- -D warnings
RUSTCODE_I18N_STRICT=1 cargo test --manifest-path editor/Cargo.toml --locked
cargo run --manifest-path editor/Cargo.toml --locked
```

- 設定には `$XDG_CONFIG_HOME/rustcode`（既定は `~/.config/rustcode`）を使います。実行時データとユーザープラグインは、それぞれ `$XDG_DATA_HOME/rustcode/data` と `$XDG_DATA_HOME/rustcode/plugins`（既定のデータルートは `~/.local/share`）に分かれます。`RUSTCODE_HOME` によるポータブル構成を優先します。
- ヘッドレス CI ではビルド、回帰テスト、SDK を検証します。X11 と Wayland のタイトルバー・ターミナル・ファイルダイアログ・クリップボードは各デスクトップで別に確認します。ファイルマネージャーで表示する機能には `xdg-utils` の `xdg-open` が必要です。Wayland のプラグイン向けクリップボードはコンポジターが対応するプロトコルに依存します。
- 配布アーカイブをビルドするには、Ubuntu 24.04 x86_64 で `bash packaging/linux/package.sh` を実行します。既定の出力は `dist/` です。タグでビルドする場合は `RUSTCODE_RELEASE_TAG=v0.2.1` のように指定します。
- 公開前に `sha256sum -c RustCode-v*-linux-x86_64.tar.xz.sha256` で確認し、展開後に `./rustcode` を実行します。CI は X11 のウィンドウ表示を確認します。Ubuntu の実デスクトップまたは VirtualBox 上で起動、編集、保存、ターミナル、ファイルダイアログとクリップボードを確認してください。Wayland は別セッションで確認します。

## macOS development preview (experimental)

The separate **macOS Preview** workflow builds and tests native Apple Silicon and Intel targets. See [the preview build instructions](../packaging/macos/README.md). This is not part of the stable release workflow until native desktop and packaging validation are complete. Do not replace the existing Windows/Linux release assets with preview builds.
