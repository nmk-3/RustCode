<div align="center">

<img src="docs/images/screenshot-ja.png" alt="RustCode のようこそ画面" width="800">

# RustCode

**Rust だけで作った、Windows 向けの軽量な VS Code 風コードエディターです。**<br>
Rhai、Python、JavaScript など、好きな言語のプラグインで機能を足せます。

[![CI](https://github.com/nmk-3/RustCode/actions/workflows/ci.yml/badge.svg)](https://github.com/nmk-3/RustCode/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Platform: Windows](https://img.shields.io/badge/platform-Windows%2010%2F11%20x64-lightgrey)

[English](README.md) | 日本語

</div>

## 特徴

- **エディター** — 左右分割、ドラッグできるタブ、複数選択、正規表現の検索・置換、ミニマップ、パンくず、固定表示の見出し、Markdown プレビュー
- **言語機能** — 言語サーバーによる入力候補、ホバー、定義へ移動、問題の表示、整形
- **Git** — ステージ(ファイル単位・変更のかたまり単位)、コミット、ブランチ、退避、差分表示、取得・取り込み・送信
- **ターミナルと実行** — PowerShell の統合ターミナル。F5 で開いているファイルやプロジェクトを実行
- **プラグイン** — コマンド、画面、配色テーマ、言語、ひな形を追加。権限は利用者が許可
- **11 の配色テーマ**と、ファイル・言語のアイコン
- **英語以外に 9 言語**の表示
- **安全が既定** — 信頼していないフォルダーは「制限モード」で開きます

## はじめかた

1. [Releases](https://github.com/nmk-3/RustCode/releases) から `RustCode-v*-windows-x64.zip` を入手します。
2. 好きな場所に展開します。`plugins` フォルダーは `rustcode.exe` と同じ場所に置いたままにします。
3. `rustcode.exe` を実行します。

exe にはコード署名がないため、初回に Windows の SmartScreen の警告が出ることがあります。設定は exe の隣の `data` フォルダーに保存します。

### あると使える機能

| 使いたいもの | 入れるもの |
|---|---|
| ソース管理 | PATH 上の `git` |
| Rust | `rustup component add rust-analyzer` |
| Python | `pylsp` または `pyright` |
| JavaScript / TypeScript | `typescript-language-server` |
| C / C++ | `clangd` |

動作を確認している言語サーバーは、いまのところ `rust-analyzer` だけです。

## 主なキー操作

| キー | 動作 |
|---|---|
| `Ctrl+Shift+P` | コマンドパレット |
| `Ctrl+P` | ファイルへ移動 |
| `Ctrl+Shift+O` | フォルダーを開く |
| `Ctrl+S` | 保存 |
| `Ctrl+F` / `Ctrl+H` | 検索 / 置換 |
| `Ctrl+B` / `Ctrl+J` | サイドバー / パネルの表示 |
| `Ctrl+\` | 画面の分割 |
| `F12` | 定義へ移動 |
| `F5` / `Ctrl+Shift+B` | 実行 / ビルド |
| `Ctrl+,` | 設定 |

すべての一覧は「ヘルプ → キーボード ショートカット」で確認できます。

## 表示言語

言語パックはデータだけのプラグインです。日本語、简体中文、繁體中文、한국어、Français、Deutsch、Español、Português (Brasil)、Русский を同梱しています。

設定の既定は「**自動**」で、OS の言語に合うパックを使います。パックが 1 つだけならそれを使い、複数あってどれも合わなければ英語です。自分で選ぶには、コマンドパレットから「表示言語の設定」(Configure Display Language)を実行します。安全に関わる確認画面の一部は、常に英語で表示します。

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

詳しくは [PLUGINS.md](PLUGINS.md)、[外部プロセス型](docs/plugins-process.md)、[画面の部品](docs/plugins-ui.md)。

## ソースからビルドする

Rust(stable、MSVC ツールチェーン)、Visual Studio の C++ ビルドツール、Windows SDK が必要です。

```powershell
git clone https://github.com/nmk-3/RustCode.git
cd RustCode
.\build.ps1      # リリースビルド → dist\rustcode.exe
```

```powershell
cd editor
cargo test
cargo clippy --all-targets
```

`.\package.ps1` で配布用の zip を作ります。

## フォルダー構成

| 場所 | 中身 |
|---|---|
| `editor/` | アプリ本体(egui / eframe) |
| `plugins/` | 同梱の言語パック |
| `sdk/` | 外部プロセス型プラグインの SDK と例 |
| `docs/` | プラグインの資料、翻訳キー、画像 |

## ライセンス

[MIT](LICENSE) © 2026 nmk-3
