<div align="center">

# RustCode

**Windows・Linux・macOS で使える、Rust 製の軽量なコードエディターです。**<br>
ファイルを並べて編集し、内蔵ターミナルでコマンドを実行し、Git の変更を同じ画面で確認できます。

[![CI](https://github.com/nmk-3/RustCode/actions/workflows/ci.yml/badge.svg)](https://github.com/nmk-3/RustCode/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Platforms: Windows, macOS, Linux](https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-lightgrey)

**[最新版をダウンロード](https://github.com/nmk-3/RustCode/releases)** · [公式サイト](https://rustcode.net/) · [インストール](#インストール) · [主なキー操作](#主なキー操作) · [プラグイン](#プラグイン) · [English](README.md)

<img src="docs/images/screenshot-ja.png" alt="RustCode のようこそ画面" width="900">

</div>

## インストール

Windows 10 / 11（x64）、macOS（Apple Silicon・Intel）、Linux x86_64向けです。[Releases](https://github.com/nmk-3/RustCode/releases) の **Assets** から環境に合わせてダウンロードします。

| 配布ファイル | 起動方法 |
| --- | --- |
| **Windows インストーラー（推奨）** · `RustCode-v…-windows-x64-setup.exe` | セットアップを実行し、スタートメニューの **RustCode** を開きます。管理者権限は不要です。デスクトップのショートカットは任意で作成できます。 |
| **Windows ポータブル版** · `RustCode-v…-windows-x64.zip` | 書き込み可能なフォルダーにすべて展開し、`rustcode.exe` を実行します。`plugins` は exe の隣に置いてください。 |
| **Linux x86_64** · `RustCode-v…-linux-x86_64.tar.xz` | Ubuntu Desktop 24.04 / Debian 13（glibc 2.39 以上）向け。フォルダーごと展開して `./rustcode` を実行します。インストーラーは不要です。 |
| **macOS Apple Silicon** · `RustCode-v…-macos-arm64-preview.zip` | M シリーズのチップを搭載した Mac 用です。ZIP を検証し、`RustCode.app` を丸ごと展開します。 |
| **macOS Intel（実機未検証）** · `RustCode-v…-macos-x86_64-preview.zip` | Intel プロセッサを搭載した Mac 用です。ZIP を検証し、`RustCode.app` を丸ごと展開します。 |

**OS ごとの注意点**

- **Windows:** インストーラーと本体は未署名のため、Windows SmartScreen の警告が出ることがあります。ダウンロード後は PowerShell で `Get-FileHash .\ファイル名.exe -Algorithm SHA256` を実行し、同名の `.sha256` と照合してください。GitHub の **Source code** は[自分でビルドする方向け](#ソースからビルドする)です。
- **Linux:** X11 では `libxkbcommon-x11-0` が必要です。ファイル選択ダイアログには動作する `xdg-desktop-portal` のファイル選択バックエンド、または `zenity` が必要です。v0.3.4 から Linux は正式版です。検証済みの基準は Ubuntu Desktop 24.04 x86_64 です。他の glibc 2.39 以上のディストリビューション・デスクトップ環境のすべてを検証したわけではなく、監査 VM での日本語 IME の実変換は未確認です。詳しくは [Linux 版の詳細](packaging/linux/README.ja.md)を参照してください。
- **macOS:** 「この Mac について」で「チップ」（Apple Silicon）または「プロセッサ」（Intel）を確認し、対応する ZIP を `shasum -a 256 -c RustCode-v1.1.0-macos-arm64-preview.zip.sha256` で照合してください（Intel は `arm64` を `x86_64` に変更し、バージョンは入手したものに合わせます）。両方とも macOS 14.0 以降を対象としています。Apple Silicon は ARM64 macOS VM で動作確認済みで v0.3.2 から正式版です。**Intel 版は v1.0.0 で配布を再開しましたが、Intel Mac 実機での動作は未検証です。** Intel CI のビルド・自動テストの成功を公開条件とし、実機検証とは区別します。両 ZIP の歴史的な `-preview.zip` ファイル名は既存自動更新との互換性のため維持します。アドホック署名のみで Developer ID 署名・公証はなく、Gatekeeper により起動できない場合があります。詳しくは [macOS 版の詳細](packaging/macos/README.md)を参照してください。

**最初の操作**　`Ctrl+Shift+O`（Mac は `⌘⇧O`）でフォルダーを開き、`Ctrl+P`（`⌘P`）でファイル検索、`Ctrl+Shift+P`（`⌘⇧P`）でコマンド一覧を開けます。内容がわかるフォルダーだけを信頼してください。

### 更新・アンインストール

- **Windows インストーラー版:** GitHub の安定版を自動で確認し（SHA-256 検証）、最後の RustCode ウィンドウを閉じたときに適用します。バージョン更新に成功した後の初回起動では変更履歴を一度だけ表示します（新規インストールでは表示しません）。自動更新は **設定 → 更新** でオフにでき、**ヘルプ → 更新を確認** から手動確認も可能です。RustCode を閉じて新しいインストーラーを上書き実行することもできます。削除は Windows の **設定 → アプリ** から行い、`data` 内の設定と `plugins` の自作プラグインはインストール先（既定は `%LOCALAPPDATA%\Programs\RustCode`）に残ります。
- **アーカイブ版（Windows ZIP・Linux・macOS）:** 更新のたびに確認が出ます（後回しにすれば現在の版をそのまま使えます）。配布物を検証してから現在のインストール先を変えずに新版を適用し、復旧用に管理する直前のパッケージは最大 1 世代です。既存の復旧用バックアップを安全に確認できない場合は置き換えを中止します。承認後は作業を保存して RustCode を終了し、普段と同じ場所から起動するとその版の変更履歴が一度だけ表示されます。
  - アプリ内更新の対象は安全性を確認できる自分所有の場所にある対応パッケージのみで、管理者権限は要求しません。Windows ZIP 版と macOS 版の自動更新はユーザープロファイルまたはホーム配下の対応場所に限られ、D ドライブ直下のフォルダーや /Applications などは手動更新してください。v0.3.0 などの旧アーカイブ、自作ビルド、安全に更新できない配置では手動でダウンロード・SHA-256 検証して更新してください。
  - macOS の一部環境では v0.3.2 / v0.3.3 が正常なアーカイブを更新検証で拒否することがあります。その場合は RustCode を終了し、Mac のアーキテクチャに合う ZIP と SHA-256 を照合し、個人データをバックアップして手動更新してください。Gatekeeper は無効にしないでください。Windows ZIP の旧版でも、OS が所有する安全なプロファイル祖先が拒否される場合は手動更新してください。
  - Linux のアーカイブ更新は `umask 0002` でも専用のロックと展開用ディレクトリを保護して作成します。安全な専用キャッシュ内にある確認済みの空の旧ロックだけを修復し、共有されている場所や安全性を確認できないインストール先・データ領域の権限は変更せず、更新を拒否します。
  - Windows ZIP 版は `data` と追加した個人用プラグインを保持します（同梱ファイルの変更や想定外ファイルがあると自動更新を中止する場合があります）。Linux は XDG ディレクトリ、macOS は Application Support に設定を保存します。手動更新の前は設定と個人用プラグインをバックアップしてください。Mac の Gatekeeper の扱いは変わりません。

<details>
<summary><strong>Windows ZIP 版で更新が中断された場合の復旧手順</strong></summary>

更新が中断されて元の RustCode フォルダーが見つからない場合は、同じ親フォルダー内の復旧フォルダー `.rustcode-updates-…` を削除せず残してください。RustCode が表示したパスから対象の復旧フォルダーを特定し、複数ある場合は推測で実行しないでください。元のインストール先が残っている場合は、ヘルパーを使わず通常どおり起動してください。

元のフォルダーがない場合は、すべての RustCode 本体・ヘルパーのプロセスを終了した上で、管理者権限を使わず PowerShell で次を実行します。

```powershell
& '<対象の復旧フォルダーのパス>\rustcode-archive-helper.exe' --internal-rustcode-archive-recover-v1
```

`<対象の復旧フォルダーのパス>` は実際のフルパスに置き換え、ヘルパーを移動したり引数を追加したりしないでください。元のフォルダーが戻ったら普段と同じ場所から RustCode を開きます。復旧を拒否された場合や元に戻らない場合は、復旧フォルダー全体と残っているファイルを変更せずサポートへご相談ください。機器故障や電源断からの復旧を保証するものではありません。

</details>

## 特徴

- **エディター** — 左右分割、ドラッグできるタブ、複数選択、正規表現の検索・置換、ファイルを横断して置換レビュー、コードの折りたたみ、ミニマップ、パンくず、固定表示の見出し、Markdown プレビュー
- **言語機能** — 内蔵 rx-lsp 1.0.0 による入力候補、ホバー、定義へ移動、参照、シンボル一覧、名前変更、診断。外部言語サーバーの導入は不要
- **Git** — ステージ(ファイル単位・変更のかたまり単位)、コミット、ブランチ、退避、差分表示、取得・取り込み・送信
- **ターミナルと実行** — Windows では PowerShell、macOS・Linux ではユーザーのシェルを使う内蔵ターミナル。F5 で開いているファイルやプロジェクトを実行
- **プラグイン** — コマンド、画面、配色テーマ、言語、ひな形を追加。権限は利用者が許可
- **11 の配色テーマ**と、ファイル・言語のアイコン
- **英語以外に 9 言語**の表示
- **安全が既定** — 信頼していないフォルダーは「制限モード」で開きます

## 内蔵言語機能

RustCode には、独自の字句・宣言解析を行う Rust 製言語サーバー **rx-lsp 1.0.0** が標準で含まれています。信頼済みワークスペースで対応ファイルを開くと、共通の1つの言語サーバーが必要時に起動します。言語機能のための追加ダウンロードや別途インストール、外部コンパイラ・実行環境は不要です。

| 言語・形式 | 対応ファイル |
|---|---|
| Rust | `.rs` |
| Python | `.py`、`.pyi`、`.pyw` |
| JavaScript / TypeScript | `.js`、`.mjs`、`.cjs`、`.ts`、`.mts`、`.cts`、`.jsx`、`.tsx` |
| C / C++ | `.c`、`.h`、`.cc`、`.cpp`、`.cxx`、`.hh`、`.hpp`、`.hxx` |
| Go / Java / C# | `.go`、`.java`、`.cs` |
| PHP / Ruby | `.php`、`.rb`、`.rake`、`.gemspec`、`Gemfile`、`Rakefile` |
| Swift / Kotlin | `.swift`、`.kt`、`.kts` |
| Bash / Lua | `.sh`、`.bash`、`.lua` |
| HTML / CSS / JSON | `.html`、`.htm`、`.css`、`.scss`、`.json`、`.jsonc`、`.json5` |

補完、ホバー、定義・参照、シグネチャヘルプ、アウトライン、名前変更、診断の対応範囲は言語・構文ごとに異なります。rx-lsp はコンパイラや完全な型チェッカーではありません。構造・正規表現の診断に加え、対応構文に限定した意味解析やドキュメント全体のコード整形を提供します。コンパイラ相当の解析、任意の構文の整形、一般的なコードアクションには対応しません。参照が不明確な場合は推測で名前変更をせず、変更候補は適用前にご確認ください。ワークスペースの索引作成には上限があり、シンボリックリンクや生成物・依存関係のディレクトリを除外します。内蔵言語サーバーはソース・ビルドスクリプト・マクロ・正規表現を実行せず、ネットワーク通信も行いません。

**外部言語サーバー（任意）**。設定 → 言語サーバー → 言語サーバーの選択から、既存の外部実行ファイルを言語ごとに選択できます（C/C++、JavaScript/TypeScript はそれぞれ共通のプロバイダーです）。絶対パスと引数（1行につき1つ。シェル構文ではありません）を入力し、解決されたパスと引数を確認して有効にします。実行ファイルと引数の通常の変更を指紋で検出し、不明・変更された実行ファイルは再承認が必要です。指紋による検証はサンドボックスではなく、ローカルでの同時置換に対する完全な実行ファイル同一性の保証でもありません。既定は内蔵 rx-lsp で、自動検索・ダウンロード・インストール・代替起動は行いません。外部サーバーは信頼済みワークスペースで必要時に起動し、OS権限でファイルの読み取り・プロジェクトコード実行・通信を行う可能性があります。現在のワークスペース外に置かれた信頼できるローカル実行ファイルを指定してください（Windows は .exe のみで、.cmd や .bat は不可）。ツールチェーン固有の初期化設定やラッパーは自動設定しません。同じ設定から内蔵 rx-lsp へ戻せます。

「実行 → 言語サーバーを使用」で有効・無効を切り替え、「実行 → 言語サーバーを再起動」で再起動できます。従来のワークスペースの信頼確認は維持され、信頼済みプロジェクトでは Git のフックやフィルターが実行される場合があります。

### 任意の開発ツール

Git 連携には PATH 上の `git` が必要です。プロジェクトを実行・ビルドする場合は、使用する言語のコンパイラや実行環境が別途必要です。内蔵言語機能とは独立しています。

## 主なキー操作

表は Windows・Linux の既定値です。Mac の一般的な操作は `Ctrl` の代わりに `⌘` を使います。ファイル検索は `⌘P`、置換は `⌥⌘F`、フルスクリーンは `⌃⌘F` です。現在の割り当てはメニューで確認できます。

| キー | 動作 |
|---|---|
| `Ctrl+Shift+P` | コマンドパレット |
| `Ctrl+P` | ファイルへ移動 |
| `Ctrl+Shift+O` | フォルダーを開く |
| `Ctrl+S` | 保存 |
| `Ctrl+F` / `Ctrl+H` | 検索 / 置換 |
| `Ctrl+B` / `Ctrl+J` | サイドバー / ターミナルの表示切り替え |
| `Ctrl+\` | 画面の分割 |
| `F12` / `Shift+F12` | 定義へ移動 / 参照検索 |
| `F2` | シンボルの名前変更 |
| `Ctrl+Shift+H` | ファイルを横断して置換 |
| `Ctrl+Shift+[` / `Ctrl+Shift+]` | コード折りたたみ / 展開 |
| `F5` / `Ctrl+Shift+B` | 実行 / ビルド |
| `Ctrl+,` | 設定 |

すべての一覧は「ヘルプ → キーボード ショートカット」で確認できます。

## 表示言語

言語パックはデータだけのプラグインで、**日本語**、**简体中文**、**繁體中文**、**한국어**、**Français**、**Deutsch**、**Español**、**Português (Brasil)**、**Русский** の 9 言語に対応しています（英語は本体内蔵）。

- **既定の選択:** **自動** では OS の言語に合うパックを使います（パックが 1 つだけならそれを使用、複数あって一致しなければ英語）。自分で選ぶにはコマンドパレットから「表示言語の設定」（Configure Display Language）を実行します。安全に関わる確認画面の一部は常に英語で表示されます。
- **インストーラーとアーカイブの違い:** Windows インストーラーは全言語を含む単一の配布物ですが、新規インストール時は選択したパックだけを展開し、アプリ内更新では現在有効な対応言語だけを更新します（v0.3.0 以前からの初回更新は前回のセットアップ言語を使用）。選択外の既存パックや自作プラグインは削除しません。Windows ZIP・Linux・macOS 版には引き続き全 9 言語を同梱します。
- **公式プラグインの個別更新:** 認識済みの公式言語パックは [RustCode-Plugins](https://github.com/nmk-3/RustCode-Plugins) から互換性・SHA-256 を検証した翻訳データだけを個別更新でき、同梱ファイルには触れず管理データとして保存します。将来の公式実行型プラグインも配布記録と全ファイルを照合し、利用者の確認と権限再承認を経て更新できます。変更済み・第三者製や安全な保存先を確認できない場合は手動更新です。自動更新設定で無効にでき、詳細は [公式プラグインの配布と更新](https://github.com/nmk-3/RustCode/blob/main/docs/official-plugins.ja.md)を参照してください。

## プラグイン

拡張機能の画面の「新規作成」で作るか、フォルダーを `plugins` に置きます。

| 種類 | 説明 |
|---|---|
| Rhai スクリプト | エディター内の隔離された環境で動きます |
| 外部プロセス(`runtime = "process"`) | どの言語でも可。標準入出力で JSON をやり取りします。Python と JavaScript の SDK は [`sdk/`](sdk) にあります |
| データのみ | 配色テーマ、言語、ひな形、言語パック |

ファイル、通信、クリップボード、外部プログラムを使うプラグインは `permissions` の宣言が必要で、許可するまで動きません。

> [!WARNING]
> `process` の権限を許可したプラグインは、あなたの PC でできることを何でもできます。信頼できる作者のものだけを許可してください。

詳しくは [プラグインの作り方（日本語）](https://github.com/nmk-3/RustCode/blob/main/PLUGINS.ja.md)、[外部プロセス型](https://github.com/nmk-3/RustCode/blob/main/docs/plugins-process.ja.md)、[画面の部品](https://github.com/nmk-3/RustCode/blob/main/docs/plugins-ui.ja.md)、[公式プラグインの配布と更新](https://github.com/nmk-3/RustCode/blob/main/docs/official-plugins.ja.md)。

## ソースからビルドする

Linux x86_64 向けのソースビルドや配布アーカイブ作成（`packaging/linux/package.sh`）は [Linux 開発ビルドの手順](docs/releasing.md#linux-開発ビルド) を参照してください。

macOS のネイティブビルドと ZIP の作成方法は [macOS 版の手順](packaging/macos/README.md)（`bash packaging/macos/package.sh`）を参照してください。

Windows でビルドするには Rust(stable、MSVC ツールチェーン)、Visual Studio の C++ ビルドツール、Windows SDK が必要です。

```powershell
git clone https://github.com/nmk-3/RustCode.git
cd RustCode
.\scripts\build.ps1      # リリースビルド → dist\rustcode.exe
```

```powershell
cd editor
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
```

ビルド後は `scripts/RustCode.bat` をダブルクリックするか、ファイルやフォルダーをドラッグ＆ドロップして起動できます。

リポジトリの先頭で `.\packaging\windows\package.ps1` を実行すると、インストーラー、ポータブル ZIP、それぞれの SHA-256 を作ります。指定バージョンの [Inno Setup](https://jrsoftware.org/inno-setup/downloads) を一時フォルダーにダウンロードします。手元のコンパイラーを使う方法や検証・公開の手順は[リリース手順](docs/releasing.md)を参照してください。

## フォルダー構成

| 場所 | 中身 |
|---|---|
| `editor/` | アプリ本体（`egui` / `eframe`） |
| `plugins/` | 同梱の言語パック |
| `sdk/` | 外部プロセス型プラグインの SDK と例 |
| `docs/` | プラグインの資料、リリース・更新ガイド、翻訳キー、画像 |
| `scripts/` | Windows の起動・開発ビルド・環境設定 |
| `packaging/` | Windows・Linux・macOS 向けの配布スクリプトと案内 |

## フィードバック

[不具合の報告](https://github.com/nmk-3/RustCode/issues/new?template=bug.yml) と[機能の提案](https://github.com/nmk-3/RustCode/issues/new?template=feature.yml) は日本語・英語のどちらでも書けます。

## ライセンス

[MIT](LICENSE) © 2026 nmk-3

配布物には依存ライブラリ、フォント、構文定義などのライセンス情報をまとめた `THIRD-PARTY-NOTICES.txt` が入っています。
