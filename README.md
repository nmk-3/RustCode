# RustCode

[English](#english) | [日本語](#日本語)

<a id="english"></a>

## English

A VS Code-like code editor built with Rust and egui. Features can be added with plugins.

### Download

Get `RustCode-v*-windows-x64.zip` from the [Releases](../../releases) page, extract it anywhere and run `rustcode.exe`. Keep the `plugins` folder next to the exe (settings are saved in a `data` folder there). Windows 10/11 x64. The exe is not code-signed, so SmartScreen may warn on first start. Git features need `git` on PATH.

### Display language

The UI is English unless a language pack is installed. The setting defaults to **Automatic**: the installed pack that matches your OS language is used; if only one pack is installed it is used as is; if several are installed and none matches, the UI stays English. Pin `English` (or any language) to override this. Packs are plugins (no code, no permissions). Nine packs are bundled in `plugins\`:

| Language | Folder |
|---|---|
| 日本語 (ja) | `plugins\japanese-language-pack` |
| 简体中文 (zh-CN) | `plugins\chinese-simplified-language-pack` |
| 繁體中文 (zh-TW) | `plugins\chinese-traditional-language-pack` |
| 한국어 (ko) | `plugins\korean-language-pack` |
| Français (fr) | `plugins\french-language-pack` |
| Deutsch (de) | `plugins\german-language-pack` |
| Español (es) | `plugins\spanish-language-pack` |
| Português (Brasil) (pt-BR) | `plugins\portuguese-brazil-language-pack` |
| Русский (ru) | `plugins\russian-language-pack` |

Each folder has its own README. The language list shows every installed pack by its own name.


1. Open the Command Palette (Ctrl+Shift+P) and run `Preferences: Configure Display Language`, or open Settings and pick **Display Language**.
2. Choose `Automatic` (default), `English` or one of the installed languages (for example `日本語` or `Deutsch`).

If the pack is not installed, the Settings language row tells you to install one from the Extensions view. To write your own pack, see [Language packs](PLUGINS.md#14-language-packs--言語パック) and `plugins\japanese-language-pack\README.md`. All translatable strings are listed in `docs\i18n-keys.json`.

### Run and build

Double-click `RustCode.bat` (it starts `dist\rustcode.exe`, building it if missing). Drag a folder or file onto it to open it. To rebuild, run `.\build.ps1`. For development, `. .\env.ps1` loads the toolchain in the current window, then use `cd editor; cargo test`. From Git Bash: `bash check.sh build`, `bash check.sh test`, `bash check.sh clippy --all-targets`. Building needs Rust (stable, MSVC), the Visual Studio C++ build tools and the Windows SDK. `.\package.ps1` makes the release zip.

### Overview

- **Title bar, activity bar, sidebar**: menus, command center, Explorer, search, Source Control, Extensions.
- **Editor**: two groups, draggable tabs, breadcrumbs, minimap, sticky headings, find/replace with regular expressions, multiple selections, line operations.
- **Bottom panel**: Problems, Output, Terminal (PowerShell).
- **Status bar**: Restricted Mode, branch, problems, cursor position, indentation, encoding (UTF-8 / UTF-8 with BOM / Shift_JIS), line endings, language, color theme, notification history.
- **Color themes**: Dark Modern (default), Dark+, One Dark, Dracula, Nord, Tokyo Night, Midnight, Light Modern, Light+, Paper, Solarized Light. Plugins can add more.
- **Language features**: completions, hover, go to definition, diagnostics and formatting through language servers (rust-analyzer, pylsp/pyright, typescript-language-server and clangd are used when installed and on PATH).
- **Source control**: stage, commit, amend/undo, discard (to the Recycle Bin), branches, stash, diff tabs, fetch/pull/push, hunk staging.
- **Folder trust**: untrusted folders open in Restricted Mode; language servers and repository hooks do not run until you trust the folder.
- **Run**: F5 runs the open file or project, Ctrl+Shift+B builds; the Run menu has Test.

Everything is in the menus and the Command Palette (Ctrl+Shift+P). Help > Keyboard Shortcuts lists every key. Common keys: Ctrl+P go to file, Ctrl+Shift+O open folder, Ctrl+S save, Ctrl+B sidebar, Ctrl+J panel, Ctrl+F / Ctrl+H find / replace, Ctrl+G go to line, F12 go to definition, Ctrl+, settings.

### Plugins

Put plugins in the `plugins` folder, or use Extensions > Create New / Install from Folder. Plugins are Rhai scripts (sandboxed) or any language over JSON on stdin/stdout (`runtime = "process"`), and can also contribute only data (themes, languages, snippets, language packs). Plugins that use files, the network, the clipboard or external programs must declare `permissions` and wait until you approve them. **A plugin with the `process` permission can do anything you can do on this PC**; approve only authors you trust. See [PLUGINS.md](PLUGINS.md) and [docs/plugins-process.md](docs/plugins-process.md).

### Folders

| Folder | Contents |
|---|---|
| `editor\` | Source code |
| `plugins\` | Bundled plugins (nine language packs) |
| `sdk\` | Python / JavaScript libraries and examples for process plugins |
| `docs\` | Plugin documentation and the translation key list |
| `dist\` | Built `rustcode.exe` |
| `data\` | Settings, trusted folders, plugin approvals and storage |
| `rustup\`, `cargo\`, `target\` | The Rust toolchain and build output for this folder |

---

<a id="日本語"></a>

## 日本語

Rust 製の、VS Code 風コーディングエディターです。プラグインで機能を追加できます。


### ダウンロード

[Releases](../../releases) から `RustCode-v*-windows-x64.zip` を入手し、好きな場所に展開して `rustcode.exe` を実行します。`plugins` フォルダーは exe と同じ場所に置いたままにしてください(設定はそこの `data` に保存されます)。対応は Windows 10/11(x64)です。コード署名がないため、初回に SmartScreen の警告が出ることがあります。Git の機能には PATH 上の `git` が必要です。
### 表示言語
画面は、言語パックが入っていなければ英語です。設定の既定は「Automatic」(自動)で、OS の言語に合う言語パックがあればそれを使います。パックが 1 つだけ入っているときはそれを使い、複数あって OS の言語に合うものがないときは英語のままです。言語を選べば、その選択が優先されます。言語パックはプラグイン(コードなし・権限なし)で、次の 9 つを `plugins\` に同梱しています。

日本語、简体中文、繁體中文、한국어、Français、Deutsch、Español、Português (Brasil)、Русский(フォルダー名は上の英語の表のとおり)。言語の一覧には、入っているパックがそれぞれの言語の名前で並びます。

1. コマンドパレット (Ctrl+Shift+P) で「Preferences: Configure Display Language」(日本語パック適用後は「基本設定: 表示言語の設定」)を実行するか、設定の「Display Language」(表示言語)を開きます。
2. 「自動」(既定)、「English」、または入っている言語(「日本語」「Deutsch」など)から選びます。

パックが入っていないときは、設定の言語の欄に「拡張機能から言語パックを入れてください」と出ます。自分の言語パックの作り方は [PLUGINS.md の言語パックの章](PLUGINS.md#14-language-packs--言語パック) と `plugins\japanese-language-pack\README.md` を見てください。翻訳できる文字列の一覧は `docs\i18n-keys.json` です。

以下のメニューやコマンドの名前は、日本語パックを使ったときの表示です(英語のままの場合は、対応する英語の名前を探してください)。

### 起動

`RustCode.bat` をダブルクリックします。フォルダーやファイルをドラッグして起動すると、それを開きます。

`RustCode.bat` は `dist\rustcode.exe` を起動します(なければビルドします)。ソースコードを更新したあとは、下の手順でビルドし直してください。

### ビルド

```powershell
.\build.ps1
```

開発するときは、先に環境を読み込んでから cargo を使います(このウィンドウだけに効きます)。

```powershell
. .\env.ps1
```

```powershell
cd editor; cargo test
```

Git Bash からは、`bash check.sh build` / `bash check.sh test` / `bash check.sh clippy --all-targets` が使えます。Python と Node.js が見つかれば、外部プロセス型プラグインのテストでも使います(なければ、そのテストは「飛ばします」と表示して終わります)。

必要なもの: Visual Studio の C++ ビルドツールと Windows SDK(このPCには導入済み)。

### 画面

- **タイトルバー**: メニュー、中央のファイル検索、分割・パネル・サイドバーの切り替えボタン。ドラッグで移動、ダブルクリックで最大化、ウィンドウの端をドラッグして大きさを変えられます。
- **アクティビティバーとサイドバー**: エクスプローラー、フォルダー全体の検索、ソース管理、拡張機能。
- **エディター**: 左右 2 分割、タブ(ドラッグで並べ替え・分割間の移動、中クリックで閉じる、右クリックでメニュー)、パンくずリスト、ミニマップ、固定表示される見出し。
- **下部パネル**: 問題、出力、ターミナル(最大化できます)。
- **ステータスバー**: 制限モード、ブランチ、エラーと警告の数、カーソル位置、字下げ、文字コード、改行コード、言語、配色テーマ、通知の履歴。押すと変更や関連する画面を開けます。
- **配色テーマ**: Dark Modern(既定)、Dark+、One Dark、Dracula、Nord、Tokyo Night、Midnight(深い青の夜)、Light Modern、Light+、Paper(紙のようなあたたかい明るさ)、Solarized Light。どれも文字と面のコントラストを検査してあります(本文 4.5 以上、補助の文字 3 以上)。「基本設定: 配色テーマ」(上下キーで試せます)か設定画面で切り替えます。
- **デザイン**: 角丸・余白・影・文字の大きさは `theme.rs` の「トークン」で一元管理。ホバーや選択は 150ms でなめらかに動き、動いている間だけ再描画します。UI の書体は Segoe UI Variable、コードは Cascadia Code(なければ Cascadia Mono か Consolas)、日本語は游ゴシック UI で補います。
- **表示の切り替え**: 「表示」メニューから、折り返し、ミニマップ、空白文字、インデントガイド、Zen モードなど。

### 主な操作

すべての操作はメニューとコマンドパレット(Ctrl+Shift+P)にあります。キーの一覧は「ヘルプ > キーボード ショートカット」でも確認できます。

#### 全般

| キー | 動作 |
|---|---|
| Ctrl+Shift+P | コマンドパレット |
| Ctrl+P | ファイルへ移動(`>` でコマンド、`:行番号` で移動) |
| Ctrl+Shift+O | フォルダーを開く |
| Ctrl+R | 最近使ったフォルダー |
| Ctrl+N / Ctrl+O / Ctrl+S / Ctrl+Shift+S | 新規 / 開く / 保存 / 名前を付けて保存 |
| Ctrl+W / Ctrl+Shift+T | タブを閉じる / 閉じたタブを開き直す |
| Ctrl+Tab / Ctrl+Shift+Tab | 次 / 前のタブ |
| Ctrl+\\ / Ctrl+1 / Ctrl+2 | 分割 / 左 / 右のグループ |
| Ctrl+B / Ctrl+J | サイドバー / ターミナルの表示 |
| Ctrl+Shift+E / F / G / X | エクスプローラー / 検索 / ソース管理 / 拡張機能 |
| Ctrl+Shift+M / Ctrl+Shift+U | 問題 / 出力 |
| Ctrl+, | 設定 |
| Ctrl+= / Ctrl+- / Ctrl+0 | 文字を大きく / 小さく / 元に戻す |

#### 編集

| キー | 動作 |
|---|---|
| Ctrl+F / Ctrl+H | 検索 / 置換(正規表現では `$1` などが使えます) |
| F3 / Shift+F3 | 次 / 前の一致 |
| Alt+C / Alt+W / Alt+R | 大文字小文字の区別 / 単語単位 / 正規表現の切り替え |
| Ctrl+Alt+Enter | すべて置換 |
| Ctrl+G | 行へ移動 |
| Ctrl+/ | 行コメントの切り替え |
| Alt+↑ / Alt+↓ | 行の移動 |
| Shift+Alt+↑ / Shift+Alt+↓ | 行のコピー |
| Ctrl+Shift+K | 行の削除 |
| Ctrl+L / Ctrl+D | 行を選択 / 次の一致を選択 |
| Ctrl+] / Ctrl+[ | インデント / インデント解除 |
| Ctrl+Enter / Ctrl+Shift+Enter | 下 / 上に行を追加 |
| Ctrl+Shift+\\ | 対応する括弧へ移動 |
| Alt+Z | 右端で折り返す |
| Ctrl+Shift+V | Markdown のプレビューを横に開く |

行番号を押すと行を選べます(ドラッグで複数行)。行の連結、並べ替え、大文字・小文字の変換、行末の空白の削除は「編集」メニューにあります。

字下げはファイルの内容から判定します。判定できないときは設定に従います。ステータスバーの「スペース: 4」などから、開いているファイルだけ変えることもできます。文字コード(UTF-8 / UTF-8 with BOM / Shift_JIS)と改行コード(LF / CRLF)もステータスバーから変更でき、次の保存で反映されます。

色分けとコメントの形は拡張子から判定します。ステータスバーの言語名(またはコマンドの「編集: 言語の変更」)で、ファイルごとに選べます。

開いているフォルダーの中のファイルがほかのプログラムに書き換えられると、未保存の変更がなければ自動で読み直します。

`settings.json` はコマンドの「基本設定: settings.json を開く」で編集でき、保存するとすぐ反映されます。

### 言語機能

| キー | 動作 |
|---|---|
| Ctrl+Space | 入力候補 |
| Shift+F1 | ホバー情報 |
| F12、Ctrl+クリック | 定義へ移動 |
| F8 / Shift+F8 | 次 / 前の問題 |
| Shift+Alt+F | ドキュメントの整形 |

フォルダーを開くと、対応する言語サーバーを使います。

| 言語 | 言語サーバー |
|---|---|
| Rust | rust-analyzer(`rustup component add rust-analyzer`) |
| Python | pylsp または pyright(PATH にあれば) |
| JavaScript / TypeScript | typescript-language-server(PATH にあれば) |
| C / C++ | clangd(PATH にあれば) |

このPCで動作を確認しているのは rust-analyzer だけです。言語サーバーがないファイルでは、本文中の単語・キーワード・ひな形から入力候補を出します。

rust-analyzer 用のビルド結果は `data\lsp-target\` に置きます。大きくなることがありますが、RustCode を閉じている間は削除してかまいません。

### ソース管理(Git)

`git` が PATH にある必要があります。

- ステージ、ステージの解除、コミット(Ctrl+Enter)、直前のコミットの修正と取り消し
- 変更の破棄(必ず確認し、今の内容はごみ箱にも残します)
- ブランチの切り替え・作成・削除(ステータスバーのブランチ名から)、退避(stash)して切り替え
- 差分のタブ(左右に並べる / 1 列)、変更のかたまりごとのステージ
- 行番号の横の変更の印、エクスプローラーとタブの状態表示
- Alt+F5 / Shift+Alt+F5 で次 / 前の変更箇所へ
- 履歴のコミットを押すと、変わったファイルが並び、押すと親のコミットとの差分を開きます
- 取得(フェッチ)、取り込み(プル)、送信(プッシュ)、ブランチの公開。強制の送信はしません。取り込みは、無視しているファイル(`.env` など)を上書きしません
- フックや通信が終わらないときは、「中止」(またはコマンドの「Git: 実行中の操作を中止」)で止められます

認証が必要な送受信は、Git に登録した認証情報を使います。うまくいかないときは、ターミナルで一度 `git fetch` を実行してください。リベースの途中の状態は扱えないので、競合するリベースは中止します。

### フォルダーの信頼

フォルダーの中には、開いた人の PC で動くプログラム(言語サーバーが実行するビルドスクリプトやマクロ、git のフックやフィルター)を書けます。RustCode は、次のように扱います。

- 信頼していないフォルダーでは、ステータスバーに「制限モード」と出て、言語サーバーを起動しません
- git の状態を読むだけの操作では、フックやリポジトリのフィルターを実行しません
- コミットや切り替えなどで、リポジトリの中のプログラムが動く場合は、一覧を出して確認します

信頼の付与は、右下の確認、「制限モード」の表示、コマンドの「フォルダー: このフォルダーを信頼する」から行います。取り消しは「ファイル > 信頼しているフォルダー…」です。信頼したフォルダーの中のフォルダーも信頼されます。F5 の実行やビルドは、信頼の有無にかかわらず、押した時点でプロジェクトのプログラムを実行します。

### 実行とターミナル

| キー | 動作 |
|---|---|
| F5 | 開いているファイル(またはプロジェクト)を実行 |
| Ctrl+Shift+B | ビルド |

テストは「実行」メニューの「テスト」です。実行の前に、保存先のあるファイルは保存します。

- `.py` `.js` `.ps1` `.bat` `.go` `.html` などは、そのファイルを実行します(`python` や `node` などは別途必要です)。
- `Cargo.toml` のあるプロジェクトは `cargo run` / `build` / `test`、`package.json` や `go.mod` があれば対応するコマンドを使います。

ターミナルは PowerShell です。フォルダー内に `rustup\` があり PATH に `cargo` がなければ、その環境を追加します。

### プラグイン

`plugins` フォルダーに置きます。拡張機能の画面の「新規作成」で、次のひな形を選んで作れます(コマンド、サイドバーの画面、Python、JavaScript、配色テーマ、言語とひな形)。
「フォルダーからインストール」で、ほかの人が作ったプラグインも取り込めます。

- **Rhai スクリプト**(既定): 外から隔離された安全な環境で動きます。書き方は [PLUGINS.md](PLUGINS.md)。
- **どの言語でも**(`runtime = "process"`): Python、JavaScript(Node.js)、Go、実行ファイルなど、標準入出力で JSON をやり取りできる言語で書けます。同じ機能を使えます。書き方は [docs/plugins-process.md](docs/plugins-process.md)。Python と JavaScript 用の小さなライブラリは `sdk\` にあり、動く例は `sdk\examples\` にあります。
- **権限**: フォルダーの読み書き、PC 内のファイル、外部プログラム、通信、クリップボードを使うプラグインは、`plugin.toml` に `permissions` を宣言し、利用者が確認画面で許可するまで動きません(自動では許可されません。許可は拡張機能の画面で取り消せます)。

**注意**: `process` の権限(外部プロセス型は必須)を許可したプラグインは、**あなたのアカウントでできることを何でもできます**。信頼できる作者のものだけを許可してください。

### フォルダー構成

| 場所 | 中身 |
|---|---|
| `editor\` | ソースコード |
| `plugins\` | 同梱のプラグイン(言語パック9種) |
| `sdk\` | 外部プロセス型プラグイン用の Python / JavaScript のライブラリと、動く例(`examples\`) |
| `docs\` | プラグインの詳しい資料(外部プロセス型、画面の部品) |
| `dist\` | ビルドした `rustcode.exe` |
| `data\` | 設定、信頼したフォルダーの一覧、プラグインの許可と保存領域、言語サーバーの作業領域 |
| `rustup\`, `cargo\`, `target\` | このフォルダー専用の Rust 環境とビルド出力 |

---

## License / ライセンス

[MIT](LICENSE) © 2026 nmk-3
